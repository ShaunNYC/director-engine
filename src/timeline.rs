//! M2: code-first timeline / directing layer.
//!
//! A `Timeline` is a set of keyframed `Track`s plus `Cut`s, all indexed by
//! frame number — never by wall-clock time. `apply_timeline` samples every
//! track at the current `FrameTick` and writes the results to the target
//! entities, so a rendered frame is still a pure function of its frame
//! index and therefore deterministic / hash-checkable (same discipline as
//! M1's `animate_by_frame_tick`).
//!
//! Design notes:
//! * Structs are plain types (`Clone + Debug`, no Bevy types inside the
//!   timeline data itself) so they CAN be `serde`-derived later (M4 TOML
//!   scenes). No serde dependency is added here.
//! * Cuts switch the active camera *track* on ONE camera entity (its
//!   Transform follows whichever camera track is active). There is no
//!   multi-camera / render-target setup.
//! * Camera tracks come in pairs by naming convention: position track
//!   `"cam_a"` and its look-at track `"cam_a_target"` (target =
//!   `"<position-track-name>_target"`). A `Cut` names the position track.
//!   A lone look-at track (the only one in the timeline) aims the active
//!   camera without the pairing name (loop 8); a look-at that pairs with
//!   no camera track and is not the lone one is rejected at load time,
//!   as is a position track no cut ever selects — a track that can never
//!   take effect must fail loudly, never validate silently.
//! * A track's `target` names the entity it drives (`"cube"`,
//!   `"camera"`, `"key_light"`); marker components below identify those
//!   entities in the scene. M4 generalized this: TOML entities carry a
//!   [`TimelineTarget`] component with their name, so `Translation` /
//!   `RotationEuler` tracks can drive any named entity, not just the
//!   demo cube. The demo cube keeps its dedicated [`TimelineCube`]
//!   branches (untouched, so the M2 demo hashes cannot shift); an entity
//!   never carries both markers, so no transform is ever written twice.
//! * Interpolation is per-segment: the easing stored on a keyframe governs
//!   the segment *starting* at that keyframe. Outside the keyframe range
//!   the value holds (first/last keyframe). A single-keyframe track is a
//!   constant.
//!
//! M4 note: the timeline render used to build its own `App`
//! (`run_timeline_render`, mirroring `headless::run_render` because M2
//! could not edit `headless.rs`). M4 unified all three App builders into
//! `headless::run_unified` and deleted that duplication.

use crate::headless::FrameTick;
use bevy::camera::Projection;
use bevy::prelude::*;
use bevy_curve::{
    CubicCardinalSpline, CubicCurve, CubicGenerator, CubicSegment, Curve, EaseFunction, JumpAt,
};

// ---------------------------------------------------------------------------
// Easing / keyframes / tracks
// ---------------------------------------------------------------------------

/// Easing applied to one keyframe segment (the segment starting at the
/// keyframe that carries this value).
///
/// `Linear` and `Smoothstep` are the original M2 curves and keep their
/// own code path (so every pre-existing scene samples bit-identically).
/// The rest are reused from Bevy (`bevy_curve`): `Ease` wraps any
/// [`EaseFunction`] (quadratic / cubic / ... / elastic / back / bounce,
/// `Steps(n, JumpAt)` and `Elastic(omega)`), `CubicBezier` is the
/// CSS-style curve `CubicSegment::new_bezier_easing((x1, y1), (x2, y2))`.
/// `Step` holds the segment's start value until the next keyframe.
///
/// Every curve is pinned to 0 at `t <= 0` and to 1 at `t >= 1`, so a
/// keyframe's own frame always shows exactly that keyframe's value
/// (Bevy's `Steps` with `JumpAt::Start` would otherwise start at 1/n).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Easing {
    Linear,
    Smoothstep,
    /// Hold the segment's start value; jump to the next key's value
    /// exactly at the next key.
    Step,
    /// A Bevy easing curve (`bevy_curve::EaseFunction`).
    Ease(EaseFunction),
    /// CSS `cubic-bezier(x1, y1, x2, y2)`: Bevy's
    /// `CubicSegment::new_bezier_easing`. `x1`/`x2` are in [0, 1]
    /// (validated at parse), `y1`/`y2` may overshoot.
    CubicBezier([f32; 4]),
}

/// The named (parameterless) easings, in the order the docs and the
/// schema list them. `linear` / `smoothstep` / `step` are the engine's
/// own; everything else maps onto a Bevy [`EaseFunction`] variant.
/// Bevy's `Linear` and `SmoothStep` are not listed separately: they
/// are the same curves as `linear` / `smoothstep`, which stay on the
/// original code path.
pub const NAMED_EASINGS: &[(&str, Easing)] = &[
    ("linear", Easing::Linear),
    ("smoothstep", Easing::Smoothstep),
    ("step", Easing::Step),
    ("quadratic_in", Easing::Ease(EaseFunction::QuadraticIn)),
    ("quadratic_out", Easing::Ease(EaseFunction::QuadraticOut)),
    ("quadratic_in_out", Easing::Ease(EaseFunction::QuadraticInOut)),
    ("cubic_in", Easing::Ease(EaseFunction::CubicIn)),
    ("cubic_out", Easing::Ease(EaseFunction::CubicOut)),
    ("cubic_in_out", Easing::Ease(EaseFunction::CubicInOut)),
    ("quartic_in", Easing::Ease(EaseFunction::QuarticIn)),
    ("quartic_out", Easing::Ease(EaseFunction::QuarticOut)),
    ("quartic_in_out", Easing::Ease(EaseFunction::QuarticInOut)),
    ("quintic_in", Easing::Ease(EaseFunction::QuinticIn)),
    ("quintic_out", Easing::Ease(EaseFunction::QuinticOut)),
    ("quintic_in_out", Easing::Ease(EaseFunction::QuinticInOut)),
    ("smooth_step_in", Easing::Ease(EaseFunction::SmoothStepIn)),
    ("smooth_step_out", Easing::Ease(EaseFunction::SmoothStepOut)),
    ("smoother_step_in", Easing::Ease(EaseFunction::SmootherStepIn)),
    ("smoother_step_out", Easing::Ease(EaseFunction::SmootherStepOut)),
    ("smoother_step", Easing::Ease(EaseFunction::SmootherStep)),
    ("sine_in", Easing::Ease(EaseFunction::SineIn)),
    ("sine_out", Easing::Ease(EaseFunction::SineOut)),
    ("sine_in_out", Easing::Ease(EaseFunction::SineInOut)),
    ("circular_in", Easing::Ease(EaseFunction::CircularIn)),
    ("circular_out", Easing::Ease(EaseFunction::CircularOut)),
    ("circular_in_out", Easing::Ease(EaseFunction::CircularInOut)),
    ("exponential_in", Easing::Ease(EaseFunction::ExponentialIn)),
    ("exponential_out", Easing::Ease(EaseFunction::ExponentialOut)),
    ("exponential_in_out", Easing::Ease(EaseFunction::ExponentialInOut)),
    ("elastic_in", Easing::Ease(EaseFunction::ElasticIn)),
    ("elastic_out", Easing::Ease(EaseFunction::ElasticOut)),
    ("elastic_in_out", Easing::Ease(EaseFunction::ElasticInOut)),
    ("back_in", Easing::Ease(EaseFunction::BackIn)),
    ("back_out", Easing::Ease(EaseFunction::BackOut)),
    ("back_in_out", Easing::Ease(EaseFunction::BackInOut)),
    ("bounce_in", Easing::Ease(EaseFunction::BounceIn)),
    ("bounce_out", Easing::Ease(EaseFunction::BounceOut)),
    ("bounce_in_out", Easing::Ease(EaseFunction::BounceInOut)),
];

/// `JumpAt` spellings for `easing = { steps = N, jump = "..." }`.
pub const NAMED_JUMPS: &[(&str, JumpAt)] = &[
    ("start", JumpAt::Start),
    ("end", JumpAt::End),
    ("none", JumpAt::None),
    ("both", JumpAt::Both),
];

impl Easing {
    /// Map a segment-local `t` in [0, 1] through the easing curve.
    pub fn apply(&self, t: f32) -> f32 {
        match self {
            Easing::Linear => t,
            Easing::Smoothstep => t * t * (3.0 - 2.0 * t),
            other => {
                if t <= 0.0 {
                    return 0.0;
                }
                if t >= 1.0 {
                    return 1.0;
                }
                match other {
                    Easing::Step => 0.0,
                    Easing::Ease(f) => f.sample_clamped(t),
                    Easing::CubicBezier([x1, y1, x2, y2]) => {
                        CubicSegment::new_bezier_easing(Vec2::new(*x1, *y1), Vec2::new(*x2, *y2))
                            .ease(t)
                    }
                    Easing::Linear | Easing::Smoothstep => unreachable!(),
                }
            }
        }
    }

    /// The scene-file spelling: a name from [`NAMED_EASINGS`], or the
    /// table form for the parameterised curves.
    pub fn describe(&self) -> String {
        if let Some((name, _)) = NAMED_EASINGS.iter().find(|(_, e)| e == self) {
            return (*name).to_string();
        }
        match self {
            Easing::Ease(EaseFunction::Steps(n, jump)) => {
                let j = NAMED_JUMPS
                    .iter()
                    .find(|(_, x)| x == jump)
                    .map(|(s, _)| *s)
                    .unwrap_or("end");
                format!("{{ steps = {n}, jump = \"{j}\" }}")
            }
            Easing::Ease(EaseFunction::Elastic(omega)) => format!("{{ elastic = {omega} }}"),
            Easing::CubicBezier(p) => {
                format!("{{ cubic_bezier = [{}, {}, {}, {}] }}", p[0], p[1], p[2], p[3])
            }
            other => format!("{other:?}"),
        }
    }
}

/// How a Vec3 track moves between its keyframes (track-level).
/// `Linear` is the original per-component lerp. `CatmullRom` runs the
/// keys through Bevy's `CubicCardinalSpline::new_catmull_rom` (uniform
/// Catmull-Rom, tension 0.5): segment `i` joins key `i` to key `i + 1`
/// and passes through every key. Endpoint rule (Bevy's): the spline
/// adds a mirrored phantom point at each end, `P[-1] = 2 P[0] - P[1]`
/// and `P[n] = 2 P[n-1] - P[n-2]`. The parameter is uniform per
/// segment (one segment per key gap, whatever its frame length); the
/// starting key's easing still shapes the segment-local `t`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interpolation {
    Linear,
    CatmullRom,
}

impl Interpolation {
    pub fn name(&self) -> &'static str {
        match self {
            Interpolation::Linear => "linear",
            Interpolation::CatmullRom => "catmull_rom",
        }
    }
}

/// A value a track can hold. `Vec3` covers translation, Euler rotation
/// (radians, XYZ order) and camera position / look-at target; `Scalar`
/// covers one-dimensional properties (light intensity, camera fov).
/// `Bool` is for `param` tracks on on/off properties (`visible`); it
/// only ever steps (the value is the segment's start value until the
/// next keyframe's frame).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrackValue {
    Vec3(Vec3),
    Scalar(f32),
    Bool(bool),
}

impl TrackValue {
    /// Linear interpolation between two values of the same variant.
    /// Mismatched variants fall back to `a` (tracks are homogeneous in
    /// practice; `Track::sample_vec3` / `sample_scalar` return `None`
    /// for the wrong variant).
    pub fn lerp(self, other: Self, t: f32) -> Self {
        match (self, other) {
            (TrackValue::Vec3(a), TrackValue::Vec3(b)) => TrackValue::Vec3(a.lerp(b, t)),
            (TrackValue::Scalar(a), TrackValue::Scalar(b)) => {
                TrackValue::Scalar(a + (b - a) * t)
            }
            // A bool cannot blend: it holds `a` until the segment ends.
            (TrackValue::Bool(a), TrackValue::Bool(b)) => {
                TrackValue::Bool(if t >= 1.0 { b } else { a })
            }
            (a, _) => a,
        }
    }
}

/// One keyframe: the value a track holds at `frame`.
#[derive(Clone, Debug)]
pub struct Keyframe {
    pub frame: u32,
    pub value: TrackValue,
    /// Easing for the segment starting at this keyframe.
    pub easing: Easing,
}

impl Keyframe {
    pub fn vec3(frame: u32, value: Vec3, easing: Easing) -> Self {
        Self {
            frame,
            value: TrackValue::Vec3(value),
            easing,
        }
    }

    pub fn scalar(frame: u32, value: f32, easing: Easing) -> Self {
        Self {
            frame,
            value: TrackValue::Scalar(value),
            easing,
        }
    }
}

/// What kind of property a track drives. The kind decides how a sampled
/// value is applied; `target` (below) decides which entity it applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    /// Object translation (Vec3, world units).
    Translation,
    /// Object rotation as Euler angles in radians (Vec3, XYZ order),
    /// converted to a `Quat` on application.
    RotationEuler,
    /// A generic parameter track: `target` is a property address
    /// (`entity.<name>.scale`, `light.<name>.color`, `post.bloom_intensity`,
    /// ...). Resolved and validated against the table in
    /// `scene_file::params`, applied by `scene_file::params` systems
    /// after `apply_timeline` (which ignores this kind).
    Param,
    /// Camera position (Vec3). Only the currently active camera track
    /// (see `Cut`) is applied.
    CameraPosition,
    /// Camera look-at target (Vec3). The look-at track that aims the
    /// active camera is the one paired with its position track by name
    /// (`"<name>_target"`) — see [`Timeline::look_at_track_for`]. A
    /// lone look-at track (the only one in the timeline) aims the
    /// active camera whatever its name is, so a scene with a single
    /// camera never needs the pairing name. A look-at track that pairs
    /// with no camera track and is not the lone one is dead authoring:
    /// the scene loader rejects it (loop 8 — it used to validate rc=0
    /// and change zero pixels).
    CameraLookAt,
    /// A scalar property (f32): light intensity when `target` is
    /// `"key_light"`, camera fov **in radians** when `target` is
    /// `"camera"` — the Bevy `PerspectiveProjection.fov` unit, passed
    /// through unchanged (the default camera fov is 45 degrees =
    /// 0.78539816 rad; loop 8 pins the unit here because the loop-7
    /// acceptance test asked and the registry example scene
    /// `grammar-camera.toml` already renders fov in radians).
    Scalar,
}

/// The seeded procedural noise layer of a track (`[[track]]
/// noise_amplitude / noise_frequency / noise_seed / noise_octaves`):
/// an offset ADDED to the keyframed value at every frame. A pure
/// function of (seed, frame, component) — 1D value-noise fBm from
/// `fog_noise::value_noise_1d_fbm`, sampled at `seconds(frame) *
/// frequency` lattice cells with seconds at the scene `fps` — so a
/// frame-range shard, a strided render and a resumed render see the
/// same offset at frame N as a full render. Generic: it works on any
/// number or [x, y, z] track (camera, light, entity, param), and on a
/// single-keyframe track (a constant plus noise).
#[derive(Clone, Debug, PartialEq)]
pub struct TrackNoise {
    /// Peak offset per component ([x, y, z]; a number track uses
    /// `[0]`). The fBm is in [-1, 1], so the offset is in
    /// [-amplitude, +amplitude]. A component with amplitude 0 is left
    /// exactly as keyed.
    pub amplitude: [f32; 3],
    /// Lattice cells per second (Hz): the rate of the slowest octave.
    pub frequency: f32,
    pub seed: u64,
    /// fBm octaves (each doubles the frequency, halves the amplitude).
    pub octaves: u32,
    /// The scene frame rate `num / den` (frames to seconds).
    pub fps_num: u32,
    pub fps_den: u32,
    /// The amplitude was written per component (`[x, y, z]`), so it
    /// needs an [x, y, z] track (checked by the loader).
    pub per_component: bool,
}

impl TrackNoise {
    /// The offset of `component` at `frame`.
    pub fn offset(&self, frame: u32, component: usize) -> f32 {
        let a = self.amplitude[component];
        if a == 0.0 {
            return 0.0;
        }
        let secs = frame as f64 * self.fps_den as f64 / self.fps_num as f64;
        let x = secs * self.frequency as f64;
        a * crate::fog_noise::value_noise_1d_fbm(self.seed, component as u32, x, self.octaves)
    }

    /// `value` plus the offset at `frame` (bools never carry noise:
    /// the loader refuses it).
    pub fn apply(&self, value: TrackValue, frame: u32) -> TrackValue {
        match value {
            TrackValue::Scalar(x) => TrackValue::Scalar(x + self.offset(frame, 0)),
            TrackValue::Vec3(v) => TrackValue::Vec3(Vec3::new(
                v.x + self.offset(frame, 0),
                v.y + self.offset(frame, 1),
                v.z + self.offset(frame, 2),
            )),
            TrackValue::Bool(b) => TrackValue::Bool(b),
        }
    }
}

/// One keyframed property.
#[derive(Clone, Debug)]
pub struct Track {
    /// Track name, e.g. `"cube_translation"`, `"cam_a"`.
    pub name: String,
    pub kind: TrackKind,
    /// Entity this track drives: `"cube"`, `"camera"`, `"key_light"`.
    pub target: String,
    /// Keyframes, kept sorted by frame.
    pub keyframes: Vec<Keyframe>,
    /// Track-level interpolation (`Linear` unless the scene says
    /// `interpolation = "catmull_rom"`).
    pub interpolation: Interpolation,
    /// The Catmull-Rom curve through the keys (Bevy `CubicCurve`, one
    /// segment per key gap), built once by [`Track::with_interpolation`].
    /// `None` for linear tracks.
    pub spline: Option<CubicCurve<Vec3>>,
    /// The optional noise layer added on top of the keyed value
    /// ([`TrackNoise`]). `None` = the keyed value exactly, as before.
    pub noise: Option<TrackNoise>,
}

impl Track {
    pub fn new(name: &str, kind: TrackKind, target: &str, mut keyframes: Vec<Keyframe>) -> Self {
        keyframes.sort_by_key(|k| k.frame);
        Self {
            name: name.to_string(),
            kind,
            target: target.to_string(),
            keyframes,
            interpolation: Interpolation::Linear,
            spline: None,
            noise: None,
        }
    }

    /// Switch the track's interpolation. `CatmullRom` needs Vec3 keys
    /// (every one of them) and at least two keyframes; the spline is
    /// built here, once, with Bevy's `CubicCardinalSpline::new_catmull_rom`.
    pub fn with_interpolation(mut self, interpolation: Interpolation) -> Result<Self, String> {
        self.interpolation = interpolation;
        self.spline = None;
        if interpolation == Interpolation::CatmullRom {
            let mut points = Vec::with_capacity(self.keyframes.len());
            for k in &self.keyframes {
                match k.value {
                    TrackValue::Vec3(v) => points.push(v),
                    _ => {
                        return Err(
                            "interpolation = \"catmull_rom\" needs [x, y, z] keyframe values (it is a 3D spline); scalar and bool tracks interpolate linearly / step"
                                .to_string(),
                        )
                    }
                }
            }
            if points.len() < 2 {
                return Err(
                    "interpolation = \"catmull_rom\" needs at least 2 keyframes (a spline through one point is a constant)"
                        .to_string(),
                );
            }
            let curve = CubicCardinalSpline::new_catmull_rom(points)
                .to_curve()
                .map_err(|e| format!("catmull_rom spline: {e}"))?;
            self.spline = Some(curve);
        }
        Ok(self)
    }

    /// Sample the track at `frame`: hold the first keyframe before the
    /// range, hold the last keyframe after it, interpolate (with the
    /// starting keyframe's easing) between the surrounding keyframes.
    /// A Catmull-Rom track evaluates its spline segment `i` (the gap
    /// between keys `i` and `i + 1`) at the eased local parameter.
    /// The noise layer, when the track has one, is added on top.
    pub fn sample(&self, frame: u32) -> TrackValue {
        let keyed = self.sample_keys(frame);
        match &self.noise {
            None => keyed,
            Some(n) => n.apply(keyed, frame),
        }
    }

    /// The keyframed value alone (no noise layer).
    pub fn sample_keys(&self, frame: u32) -> TrackValue {
        assert!(
            !self.keyframes.is_empty(),
            "track '{}' has no keyframes",
            self.name
        );
        if frame <= self.keyframes[0].frame {
            return self.keyframes[0].value;
        }
        let last = self.keyframes.len() - 1;
        if frame >= self.keyframes[last].frame {
            return self.keyframes[last].value;
        }
        for (i, w) in self.keyframes.windows(2).enumerate() {
            let (a, b) = (&w[0], &w[1]);
            if frame >= a.frame && frame <= b.frame {
                let span = (b.frame - a.frame) as f32;
                let t = if span > 0.0 {
                    (frame - a.frame) as f32 / span
                } else {
                    0.0
                };
                if let Some(spline) = &self.spline {
                    let e = a.easing.apply(t);
                    // The segment's own endpoints are the keys exactly
                    // (coefficient `a` of a cardinal segment is P[i]),
                    // but the eased factor may be pinned to 0 / 1:
                    // return the keys themselves there.
                    if e == 0.0 {
                        return a.value;
                    }
                    if e == 1.0 {
                        return b.value;
                    }
                    return TrackValue::Vec3(spline.segments()[i].position(e));
                }
                return a.value.lerp(b.value, a.easing.apply(t));
            }
        }
        // Unreachable given the clamps above, but hold the last value.
        self.keyframes[last].value
    }

    /// `sample` as a `Vec3`, or `None` if the track holds scalars.
    pub fn sample_vec3(&self, frame: u32) -> Option<Vec3> {
        match self.sample(frame) {
            TrackValue::Vec3(v) => Some(v),
            _ => None,
        }
    }

    /// `sample` as an `f32`, or `None` if the track holds `Vec3`s.
    pub fn sample_scalar(&self, frame: u32) -> Option<f32> {
        match self.sample(frame) {
            TrackValue::Scalar(v) => Some(v),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Cuts + timeline
// ---------------------------------------------------------------------------

/// At `frame`, switch the active camera track to `camera_track_name`
/// (a `CameraPosition` track name; its look-at track is
/// `"<camera_track_name>_target"`).
#[derive(Clone, Debug)]
pub struct Cut {
    pub frame: u32,
    pub camera_track_name: String,
}

impl Cut {
    pub fn new(frame: u32, camera_track_name: &str) -> Self {
        Self {
            frame,
            camera_track_name: camera_track_name.to_string(),
        }
    }
}

/// A whole directed sequence: keyframed tracks plus camera cuts.
#[derive(Clone, Debug)]
pub struct Timeline {
    pub duration_frames: u32,
    pub tracks: Vec<Track>,
    pub cuts: Vec<Cut>,
    /// Named cameras (`[[camera]] name = ...`), in file order. Empty =
    /// the legacy convention: cuts name `camera_position` tracks and a
    /// look-at pairs as `"<track>_target"`. Non-empty = cuts name
    /// cameras, the first camera is active until a cut, and a
    /// camera's tracks are the `camera_position` / `camera_look_at`
    /// tracks with `target = "camera.<name>"`.
    pub cameras: Vec<String>,
}

impl Timeline {
    pub fn new(duration_frames: u32, tracks: Vec<Track>, mut cuts: Vec<Cut>) -> Self {
        cuts.sort_by_key(|c| c.frame);
        Self {
            duration_frames,
            tracks,
            cuts,
            cameras: Vec::new(),
        }
    }

    pub fn track(&self, name: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.name == name)
    }

    /// The `CameraLookAt` track that aims the camera driven by position
    /// track `camera_track_name` (loop 8): the track paired with it by
    /// name (`"<camera_track_name>_target"`) when one exists, else the
    /// lone look-at track in the timeline if there is exactly one —
    /// a single look-at track has no pairing to be ambiguous about, so
    /// it aims whatever camera is active. `None` when the active camera
    /// has no look-at track and there are several unpaired ones (the
    /// loader rejects that case: every surviving look-at track pairs
    /// with a reachable camera track or is the lone one).
    pub fn look_at_track_for(&self, camera_track_name: &str) -> Option<&Track> {
        if !self.cameras.is_empty() {
            // Named cameras: the look-at track targeting the camera.
            let target = format!("camera.{camera_track_name}");
            return self
                .tracks
                .iter()
                .find(|t| t.kind == TrackKind::CameraLookAt && t.target == target);
        }
        let paired = format!("{camera_track_name}_target");
        if let Some(t) = self.track(&paired) {
            return Some(t);
        }
        let look_ats: Vec<&Track> = self
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::CameraLookAt)
            .collect();
        if look_ats.len() == 1 {
            return Some(look_ats[0]);
        }
        None
    }

    /// Names of the `CameraPosition` tracks that ever drive the camera
    /// (loop 8, for the loader's dead-track check): the first position
    /// track — it is the default active camera — unless a cut at frame
    /// 0 already switches away from it (then it never applies at any
    /// rendered frame), plus every track named by a cut that fires
    /// inside the duration. A position track in neither set can never
    /// take effect.
    /// With named cameras the same rule applies to camera names: the
    /// first `[[camera]]` plus every camera a cut selects.
    pub fn reachable_camera_track_names(&self) -> Vec<&str> {
        let mut reachable: Vec<&str> = Vec::new();
        let first: Option<&str> = if self.cameras.is_empty() {
            self.tracks
                .iter()
                .find(|t| t.kind == TrackKind::CameraPosition)
                .map(|t| t.name.as_str())
        } else {
            self.cameras.first().map(|s| s.as_str())
        };
        if let Some(first) = first {
            let shadowed_at_zero = self
                .cuts
                .iter()
                .any(|c| c.frame == 0 && c.camera_track_name != first);
            if !shadowed_at_zero {
                reachable.push(first);
            }
        }
        for (i, cut) in self.cuts.iter().enumerate() {
            // A cut's camera is active on [cut.frame, next cut's frame),
            // so it takes effect only when that interval is non-empty:
            // the cut is the last one, or the next cut starts strictly
            // later (two cuts at the same frame: only the later one
            // ever applies). A cut at-or-after the duration never
            // fires (the loader rejects it separately).
            let takes_effect = cut.frame < self.duration_frames
                && (i + 1 == self.cuts.len() || self.cuts[i + 1].frame > cut.frame);
            if takes_effect && !reachable.contains(&cut.camera_track_name.as_str()) {
                reachable.push(cut.camera_track_name.as_str());
            }
        }
        reachable
    }

    /// Name of the camera position track active at `frame`: the first
    /// `CameraPosition` track by default, the latest cut at or before
    /// `frame` once a cut has been reached.
    /// With named cameras it is the active camera's NAME: the first
    /// `[[camera]]` by default, then the latest cut.
    pub fn active_camera_track_name(&self, frame: u32) -> Option<String> {
        let mut active = if self.cameras.is_empty() {
            self.tracks
                .iter()
                .find(|t| t.kind == TrackKind::CameraPosition)
                .map(|t| t.name.clone())
        } else {
            self.cameras.first().cloned()
        };
        for cut in &self.cuts {
            if frame >= cut.frame {
                active = Some(cut.camera_track_name.clone());
            } else {
                break;
            }
        }
        active
    }

    /// The `CameraPosition` track that places the camera `key` (the
    /// value [`Self::active_camera_track_name`] returns): the track
    /// named `key` in the legacy convention, the track with
    /// `target = "camera.<key>"` with named cameras.
    pub fn position_track_for(&self, key: &str) -> Option<&Track> {
        if self.cameras.is_empty() {
            return self
                .tracks
                .iter()
                .find(|t| t.name == key && t.kind == TrackKind::CameraPosition);
        }
        let target = format!("camera.{key}");
        self.tracks
            .iter()
            .find(|t| t.kind == TrackKind::CameraPosition && t.target == target)
    }

    /// First frame this timeline references that no rendered frame can ever
    /// reach, if any — `(frame, "keyframe" | "cut")`. Rendered frames are
    /// `0..duration_frames`, so:
    /// * a cut at `frame >= duration_frames` never fires;
    /// * a keyframe is dead only after the first keyframe at-or-beyond
    ///   `duration_frames` in its track — that first one still shapes the
    ///   interpolation of earlier frames (e.g. keyframes at 0 and 48 in a
    ///   48-frame scene: frame 47 interpolates 47/48 of the way), and a
    ///   lone keyframe past the end is the hold value for every frame.
    /// This is the reader of `duration_frames` besides the constructor:
    /// the scene loader calls it to reject dead authoring with the bad
    /// frame and the duration in the message, instead of silently
    /// ignoring a mistyped frame.
    pub fn out_of_range_frame(&self) -> Option<(u32, &'static str)> {
        for track in &self.tracks {
            let mut seen_at_or_beyond = false;
            for keyframe in &track.keyframes {
                if keyframe.frame >= self.duration_frames {
                    if seen_at_or_beyond {
                        return Some((keyframe.frame, "keyframe"));
                    }
                    seen_at_or_beyond = true;
                }
            }
        }
        for cut in &self.cuts {
            if cut.frame >= self.duration_frames {
                return Some((cut.frame, "cut"));
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Player resource + marker components + application system
// ---------------------------------------------------------------------------

/// Marker for the entity driven by the `Translation` / `RotationEuler`
/// tracks whose `target` is `"cube"`.
#[derive(Component)]
pub struct TimelineCube;

/// Marker for the single camera entity driven by the active camera tracks.
#[derive(Component)]
pub struct TimelineCamera;

/// Marker for the light driven by the `Scalar` track with target
/// `"key_light"`.
#[derive(Component)]
pub struct TimelineLight;

/// Marker for any named entity driven by `Translation` / `RotationEuler`
/// tracks whose `target` matches this name (M4: TOML scene entities).
/// The demo cube uses [`TimelineCube`] instead; an entity never carries
/// both, so `apply_timeline` never writes one transform twice.
#[derive(Component)]
pub struct TimelineTarget(pub String);

/// Runtime state for timeline playback. Inserted by the scene setup
/// (Startup); read and advanced by `apply_timeline` every tick.
#[derive(Resource, Debug)]
pub struct TimelinePlayer {
    pub timeline: Timeline,
    /// Camera position track currently in effect (updated from cuts).
    pub active_camera_track: String,
}

/// Loop 12 (§6): timeline-track value overrides set by behaviours
/// (`set_track_value`). A behaviour that overrides a track replaces
/// the track's sampled value from the firing tick onward, until
/// another override (or the end of the run). Absent in `director
/// render` (no behaviours run there), so the offline path is
/// untouched; present only in `director run`.
#[derive(Resource, Debug, Default)]
pub struct TrackOverrides(pub std::collections::BTreeMap<String, TrackValue>);

impl TimelinePlayer {
    pub fn new(timeline: Timeline) -> Self {
        let active_camera_track = timeline
            .active_camera_track_name(0)
            .unwrap_or_default();
        Self {
            timeline,
            active_camera_track,
        }
    }
}

/// Sample every track at the current `FrameTick` and write the results to
/// the target entities; resolve cuts (active camera track) for this frame.
/// Pure function of the frame index — no wall-clock time is read.
/// Entity tracks (`Translation` / `RotationEuler`) apply to the demo cube
/// via the `TimelineCube` branches and to any TOML entity via the
/// `TimelineTarget` query (matched by name); the two populations are
/// disjoint, so each transform is written by exactly one branch.
pub fn apply_timeline(
    tick: Res<FrameTick>,
    mut player: ResMut<TimelinePlayer>,
    mut cubes: Query<&mut Transform, (With<TimelineCube>, Without<TimelineCamera>)>,
    mut named: Query<
        (&mut Transform, &TimelineTarget),
        (Without<TimelineCube>, Without<TimelineCamera>),
    >,
    mut cameras: Query<
        (&mut Transform, &mut Projection),
        (With<TimelineCamera>, Without<TimelineCube>),
    >,
    mut lights: Query<&mut PointLight, With<TimelineLight>>,
    mut dir_lights: Query<&mut DirectionalLight, With<TimelineLight>>,
    mut spot_lights: Query<&mut SpotLight, With<TimelineLight>>,
    // Loop 12 (§6): behaviour track overrides (`set_track_value`).
    // `None` in `director render` (no behaviours run there) — the
    // override lookup is skipped entirely and sampling is exactly
    // the pre-loop-12 behaviour.
    overrides: Option<Res<TrackOverrides>>,
) {
    let frame = tick.0;
    // Clone the (small) timeline so the player resource can be mutated
    // (active camera track) while the tracks are being sampled.
    let timeline = player.timeline.clone();

    // Loop 12 (§6): sample a track's Vec3, honouring an override.
    // An override of the wrong variant cannot exist (the scene loader
    // validates the value against the track's kind at parse time), so
    // a mismatched override falls back to the sampled value.
    let sample_vec3 = |track: &Track| -> Option<Vec3> {
        if let Some(ov) = overrides
            .as_ref()
            .and_then(|o| o.0.get(&track.name))
        {
            if let TrackValue::Vec3(v) = ov {
                return Some(*v);
            }
        }
        track.sample_vec3(frame)
    };
    let sample_scalar = |track: &Track| -> Option<f32> {
        if let Some(ov) = overrides
            .as_ref()
            .and_then(|o| o.0.get(&track.name))
        {
            if let TrackValue::Scalar(v) = ov {
                return Some(*v);
            }
        }
        track.sample_scalar(frame)
    };

    // Resolve the cut for this frame first: the active camera track
    // decides which camera position / look-at tracks apply.
    if let Some(active) = timeline.active_camera_track_name(frame) {
        player.active_camera_track = active;
    }
    let active_cam = player.active_camera_track.clone();
    // The look-at track for the active camera (paired by name, else the
    // lone look-at track — see `Timeline::look_at_track_for`).
    let active_look_at = timeline
        .look_at_track_for(&active_cam)
        .map(|t| t.name.clone());
    // The position track of the active camera: the track named by the
    // cut (legacy), or the one targeting `camera.<name>` (named
    // cameras) — see `Timeline::position_track_for`.
    let active_position = timeline
        .position_track_for(&active_cam)
        .map(|t| t.name.clone());

    // Collect the camera pose from the active tracks, then write it once.
    // Position, look-at and fov are INDEPENDENT (loop 8): a look-at
    // track aims the camera from wherever it is — its position track,
    // or the pose the scene setup left it in when there is no position
    // track — and a scalar fov track re-aims the lens whether or not
    // any position/look-at track exists. All three used to be gated on
    // (position AND look-at) being present, so a look-at without a
    // paired position track and a fov without a look-at track validated
    // rc=0 and changed zero pixels.
    let mut cam_pos: Option<Vec3> = None;
    let mut cam_target: Option<Vec3> = None;
    let mut cam_fov: Option<f32> = None;

    for track in &timeline.tracks {
        match track.kind {
            // Translation / rotation apply to the demo cube (via the
            // `TimelineCube` query, only when the track targets "cube")
            // and to any named TOML entity (via the `TimelineTarget`
            // query, matched by name). The two populations are disjoint
            // (an entity never carries both markers), so each transform
            // is written at most once per track.
            TrackKind::Translation => {
                if let Some(v) = sample_vec3(track) {
                    if track.target == "cube" {
                        for mut transform in cubes.iter_mut() {
                            transform.translation = v;
                        }
                    }
                    for (mut transform, name) in named.iter_mut() {
                        if name.0 == track.target {
                            transform.translation = v;
                        }
                    }
                }
            }
            TrackKind::RotationEuler => {
                if let Some(euler) = sample_vec3(track) {
                    let rotation =
                        Quat::from_euler(EulerRot::XYZ, euler.x, euler.y, euler.z);
                    if track.target == "cube" {
                        for mut transform in cubes.iter_mut() {
                            transform.rotation = rotation;
                        }
                    }
                    for (mut transform, name) in named.iter_mut() {
                        if name.0 == track.target {
                            transform.rotation = rotation;
                        }
                    }
                }
            }
            TrackKind::CameraPosition
                if active_position.as_deref() == Some(track.name.as_str()) =>
            {
                cam_pos = sample_vec3(track);
            }
            TrackKind::CameraLookAt
                if active_look_at.as_deref() == Some(track.name.as_str()) =>
            {
                cam_target = sample_vec3(track);
            }
            TrackKind::Scalar if track.target == "key_light" => {
                if let Some(intensity) = sample_scalar(track) {
                    for mut light in lights.iter_mut() {
                        light.intensity = intensity;
                    }
                    // Same track, same value: a directional key light
                    // animates its illuminance (lux) with the same
                    // numbers. (A scene whose key light is directional
                    // would otherwise silently ignore the track.)
                    for mut light in dir_lights.iter_mut() {
                        light.illuminance = intensity;
                    }
                    // Spot lights share the point lights' units.
                    for mut light in spot_lights.iter_mut() {
                        light.intensity = intensity;
                    }
                }
            }
            TrackKind::Scalar if track.target == "camera" => {
                cam_fov = sample_scalar(track);
            }
            _ => {}
        }
    }

    // Apply each collected camera property on its own: position moves
    // the camera (rotation untouched), look-at aims it from its current
    // position, fov re-aims the lens. No property is gated on another.
    for (mut transform, mut projection) in cameras.iter_mut() {
        if let Some(pos) = cam_pos {
            transform.translation = pos;
        }
        if let Some(target) = cam_target {
            let pos = transform.translation;
            *transform = Transform::from_translation(pos).looking_at(target, Vec3::Y);
        }
        if let Some(fov) = cam_fov {
            if let Projection::Perspective(p) = &mut *projection {
                // The scalar fov track is in RADIANS — Bevy's
                // `PerspectiveProjection.fov` unit — passed through
                // unchanged (the loader rejects values outside (0, pi)).
                p.fov = fov;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Demo timeline for `setup_timeline_scene` (48 frames)
// ---------------------------------------------------------------------------

/// The timeline used by the M2 demo scene: the cube travels left-to-right
/// across the disc while turning 180 degrees, the camera orbits on the
/// front side, and at frame 24 a cut switches to a second camera angle
/// on the back side. Light intensity swells mid-sequence.
pub fn build_demo_timeline() -> Timeline {
    use std::f32::consts::PI;
    Timeline::new(
        48,
        vec![
            Track::new(
                "cube_translation",
                TrackKind::Translation,
                "cube",
                vec![
                    Keyframe::vec3(0, Vec3::new(-2.5, 0.5, 0.0), Easing::Smoothstep),
                    Keyframe::vec3(16, Vec3::new(-0.8, 0.5, 1.2), Easing::Smoothstep),
                    Keyframe::vec3(32, Vec3::new(0.8, 0.5, -1.0), Easing::Smoothstep),
                    Keyframe::vec3(47, Vec3::new(2.5, 0.5, 0.0), Easing::Linear),
                ],
            ),
            Track::new(
                "cube_rotation",
                TrackKind::RotationEuler,
                "cube",
                vec![
                    Keyframe::vec3(0, Vec3::ZERO, Easing::Linear),
                    Keyframe::vec3(47, Vec3::new(0.0, PI, 0.0), Easing::Linear),
                ],
            ),
            // Camera A (front): orbits left -> centre -> right.
            Track::new(
                "cam_a",
                TrackKind::CameraPosition,
                "camera",
                vec![
                    Keyframe::vec3(0, Vec3::new(-6.0, 3.0, 6.0), Easing::Smoothstep),
                    Keyframe::vec3(12, Vec3::new(0.0, 5.0, 9.0), Easing::Smoothstep),
                    Keyframe::vec3(23, Vec3::new(6.0, 3.0, 6.0), Easing::Linear),
                ],
            ),
            Track::new(
                "cam_a_target",
                TrackKind::CameraLookAt,
                "camera",
                vec![
                    Keyframe::vec3(0, Vec3::new(0.0, 0.5, 0.0), Easing::Linear),
                    Keyframe::vec3(47, Vec3::new(0.0, 0.5, 0.0), Easing::Linear),
                ],
            ),
            // Camera B (back): the cut target. Keyframes start at the cut
            // frame so the switch is a hard viewpoint change, not a blend.
            Track::new(
                "cam_b",
                TrackKind::CameraPosition,
                "camera",
                vec![
                    Keyframe::vec3(24, Vec3::new(-4.0, 5.0, -6.0), Easing::Smoothstep),
                    Keyframe::vec3(47, Vec3::new(4.0, 5.0, -6.0), Easing::Linear),
                ],
            ),
            Track::new(
                "cam_b_target",
                TrackKind::CameraLookAt,
                "camera",
                vec![
                    Keyframe::vec3(24, Vec3::new(0.0, 0.5, 0.0), Easing::Linear),
                    Keyframe::vec3(47, Vec3::new(0.0, 0.5, 0.0), Easing::Linear),
                ],
            ),
            // Scalar track: key-light intensity.
            Track::new(
                "key_light_intensity",
                TrackKind::Scalar,
                "key_light",
                vec![
                    Keyframe::scalar(0, 600.0, Easing::Smoothstep),
                    Keyframe::scalar(24, 1200.0, Easing::Smoothstep),
                    Keyframe::scalar(47, 600.0, Easing::Linear),
                ],
            ),
        ],
        vec![Cut::new(24, "cam_b")],
    )
}

// ---------------------------------------------------------------------------
// M4: the timeline render entry point lived here (mirroring
// `headless::run_render`); it is deleted now that `headless::run_unified`
// builds the App once for every scene kind.
// ---------------------------------------------------------------------------


#[cfg(test)]
mod easing_tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    /// Every easing maps 0 -> 0 and 1 -> 1 (the segment's keys), and its
    /// midpoint is the documented curve value.
    #[test]
    fn easings_at_0_half_1() {
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let mids: &[(&str, f32)] = &[
            ("linear", 0.5),
            ("smoothstep", 0.5),
            ("step", 0.0),
            ("quadratic_in", 0.25),
            ("quadratic_out", 0.75),
            ("quadratic_in_out", 0.5),
            ("cubic_in", 0.125),
            ("cubic_out", 0.875),
            ("cubic_in_out", 0.5),
            ("quartic_in", 0.0625),
            ("quartic_out", 0.9375),
            ("quartic_in_out", 0.5),
            ("quintic_in", 0.03125),
            ("quintic_out", 0.96875),
            ("quintic_in_out", 0.5),
            ("smooth_step_in", 0.3125),
            ("smooth_step_out", 0.6875),
            ("smoother_step_in", 0.20703125),
            ("smoother_step_out", 0.79296875),
            ("smoother_step", 0.5),
            ("sine_in", 1.0 - s),
            ("sine_out", s),
            ("sine_in_out", 0.5),
            ("circular_in", 1.0 - (0.75f32).sqrt()),
            ("circular_out", (0.75f32).sqrt()),
            ("circular_in_out", 0.5),
            ("exponential_in_out", 0.5),
            ("back_in_out", 0.5),
            ("bounce_in_out", 0.5),
            ("bounce_out", 0.71875),
            ("bounce_in", 0.28125),
        ];
        for (name, e) in NAMED_EASINGS {
            assert_eq!(e.apply(0.0), 0.0, "{name} at 0");
            assert!(close(e.apply(1.0), 1.0), "{name} at 1: {}", e.apply(1.0));
            assert_eq!(e.describe(), *name);
            if let Some((_, m)) = mids.iter().find(|(n, _)| n == name) {
                assert!(close(e.apply(0.5), *m), "{name} at 0.5: {} vs {m}", e.apply(0.5));
            }
        }
        // Every named easing has a midpoint row except the ones whose
        // midpoint is not a closed form worth pinning (exponential_in /
        // _out, elastic_*, back_in / _out); those are still finite.
        for (name, e) in NAMED_EASINGS {
            assert!(e.apply(0.5).is_finite(), "{name}");
        }
        // Parameterised forms.
        let steps = Easing::Ease(EaseFunction::Steps(4, JumpAt::End));
        assert_eq!((steps.apply(0.0), steps.apply(0.5), steps.apply(1.0)), (0.0, 0.5, 1.0));
        let both = Easing::Ease(EaseFunction::Steps(3, JumpAt::Both));
        assert!(close(both.apply(0.5), 0.5));
        let bez = Easing::CubicBezier([0.42, 0.0, 0.58, 1.0]);
        assert_eq!(bez.apply(0.0), 0.0);
        assert_eq!(bez.apply(1.0), 1.0);
        assert!((bez.apply(0.5) - 0.5).abs() < 1e-3, "{}", bez.apply(0.5));
        let el = Easing::Ease(EaseFunction::Elastic(4.0));
        assert_eq!((el.apply(0.0), el.apply(1.0)), (0.0, 1.0));
        assert_eq!(bez.describe(), "{ cubic_bezier = [0.42, 0, 0.58, 1] }");
        assert_eq!(steps.describe(), "{ steps = 4, jump = \"end\" }");
    }

    fn path() -> Vec<Keyframe> {
        vec![
            Keyframe::vec3(0, Vec3::new(0.0, 0.0, 0.0), Easing::Ease(EaseFunction::CubicInOut)),
            Keyframe::vec3(10, Vec3::new(4.0, 1.0, 0.0), Easing::Linear),
            Keyframe::vec3(20, Vec3::new(4.0, 1.0, 4.0), Easing::Ease(EaseFunction::BackOut)),
            Keyframe::vec3(30, Vec3::new(0.0, 2.0, 4.0), Easing::Linear),
        ]
    }

    #[test]
    fn catmull_rom_passes_through_keys() {
        let t = Track::new("p", TrackKind::CameraPosition, "camera", path())
            .with_interpolation(Interpolation::CatmullRom)
            .unwrap();
        for k in &t.keyframes {
            assert_eq!(t.sample(k.frame), k.value, "frame {}", k.frame);
        }
        // Just inside a key the spline is continuous with it.
        let a = t.sample_vec3(10).unwrap();
        let b = t.sample_vec3(11).unwrap();
        assert!(a.distance(b) < 1.0);
        // And differs from the straight line between keys.
        let lin = Track::new("l", TrackKind::CameraPosition, "camera", path());
        assert_ne!(t.sample(15), lin.sample(15));
        // Scalars refuse it.
        let s = Track::new("s", TrackKind::Scalar, "camera", vec![Keyframe::scalar(0, 1.0, Easing::Linear), Keyframe::scalar(5, 2.0, Easing::Linear)]);
        assert!(s.with_interpolation(Interpolation::CatmullRom).is_err());
    }

    /// Sampling is a pure function of the frame: any visiting order
    /// gives the same value per frame (a shard / stride / reversed
    /// render cannot see a different value).
    #[test]
    fn sampling_is_order_independent() {
        for interp in [Interpolation::Linear, Interpolation::CatmullRom] {
            let t = Track::new("p", TrackKind::CameraPosition, "camera", path())
                .with_interpolation(interp)
                .unwrap();
            let forward: Vec<TrackValue> = (0..=31).map(|f| t.sample(f)).collect();
            // A fixed pseudo-random permutation of 0..=31.
            let mut order: Vec<u32> = (0..=31).collect();
            let mut x: u32 = 12345;
            for i in (1..order.len()).rev() {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                order.swap(i, (x as usize >> 8) % (i + 1));
            }
            for f in order {
                assert_eq!(t.sample(f), forward[f as usize], "frame {f}");
            }
            // Keyframes given out of order sort to the same track.
            let mut shuffled = path();
            shuffled.reverse();
            let u = Track::new("p", TrackKind::CameraPosition, "camera", shuffled)
                .with_interpolation(interp)
                .unwrap();
            for f in 0..=31 {
                assert_eq!(u.sample(f), forward[f as usize]);
            }
        }
    }
}
