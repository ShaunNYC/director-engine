//! Loop 12 animation (team 3): skeletal clip playback, blending, IK.
//!
//! Three mechanisms, one determinism contract: **everything is a pure
//! function of `FrameTick` + declared TOML parameters.** No wall-clock
//! time (`Time`), no unseeded randomness anywhere in this module.
//!
//! * Skeletal playback — `[[animation]]` tables name a glTF clip on a
//!   model entity. Clip time is a pure function of the frame tick
//!   (plus declared `speed` and `start_frame`), via [`clip_time`].
//!   The Bevy `AnimationPlayer` is kept PAUSED and re-seeked every
//!   frame, exactly like the loop-4 `drive_gltf_animation` path — a
//!   playing player would advance on wall-clock `Time` between seeks.
//! * Blending — several `[[animation]]` entries on one target play
//!   simultaneously on one player. Weights are declared parameters;
//!   evaluation order is the file order of the entries (the graph is
//!   built from the entries in that order). Bevy folds the active
//!   clips as `interpolate(acc, v, w / (w_acc + w))`: a normalized
//!   weighted mix (WP-E1 corrected the loop-12 note that called it a
//!   sequential lerp from the bind pose).
//! * IK — Bevy has no built-in IK, and the spike verdict stands:
//!   `bevy_fabrik` 0.2.1's own compatibility table lists Bevy 0.15
//!   only (docs.rs, 2026-11-11) — NOT verified for Bevy 0.20, so it
//!   is NOT adopted. The solvers here are owned, ~100 lines, and
//!   deterministic by construction: two-bone is closed-form with
//!   transcendentals via `libm` (`acosf`/`sinf`/`cosf` — the same
//!   cross-platform-trig condition as the physics verdict); FABRIK
//!   runs a fixed `iterations` cap with a fixed `epsilon` early-exit
//!   on state only (never a wall-clock budget), fixed joint order
//!   (the declared `joints` list). IK targets come from TOML
//!   (`target = [...]` or `target_entity = "..."`, whose position may
//!   itself be driven by a timeline track) — never from live input
//!   in a pinned run.
//!
//! IK runs in `Update`, chained AFTER `apply_timeline` and after
//! both animation drivers (see `headless.rs`): a timeline track may
//! move an IK chain's ROOT joint or its target entity, and IK then
//! solves from those tick-determined positions. A track on a
//! non-root IK joint is a parse-time hard error (IK would overwrite
//! it every frame — the loop-8 silent-no-op rule).
//!
//! The solvers are pure functions on `Vec3`s ([`solve_two_bone`],
//! [`solve_fabrik`]) so they are unit-testable without a Bevy `App`;
//! see the `#[cfg(test)]` module at the end of this file.

use bevy::animation::AnimationPlayer;
use bevy::prelude::*;
use crate::gltf_spike::GltfAnims;
use crate::timeline::TimelineTarget;

/// Playback mode for one `[[animation]]` entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimMode {
    /// `t = (elapsed * speed) mod duration` — wraps forever.
    Loop,
    /// `t = min(elapsed * speed, duration)` — freezes on the last pose.
    Once,
    /// Triangle wave over `2 * duration` — plays forward, then backward.
    PingPong,
}

/// One resolved `[[animation]]` entry: a named glTF clip played on a
/// model entity with declared playback parameters. `clip_index` is
/// resolved at parse time (unknown clip names are a hard error naming
/// the available clips — the loop-8 lesson).
#[derive(Clone, Debug)]
pub struct AnimSpec {
    /// Model entity name (a `[[entity]]` with `model = "..."`).
    pub target: String,
    /// Clip name as written in the scene file (e.g. `"Walk"`).
    pub clip_name: String,
    /// Clip index in the .glb, resolved at parse time.
    pub clip_index: usize,
    pub mode: AnimMode,
    /// Playback speed multiplier; finite and > 0 (default 1.0).
    pub speed: f32,
    /// Blend weight; in [0, 1] (default 1.0). 0 = the clip plays but
    /// contributes nothing (still validated, still loaded).
    pub weight: f32,
    /// First frame the clip starts at (default 0). Frames before it
    /// show clip time 0 (the bind/first pose).
    pub start_frame: u32,
    /// WP-E1: clip time in seconds added to the clock before the mode
    /// wraps it (`time_offset`, default 0: the clip starts at its
    /// first pose).
    pub time_offset: f32,
    /// WP-E1: the weight envelope (`fade_in`, `stop_frame`,
    /// `fade_out`). `None` = the legacy behaviour: the clip carries its
    /// weight on every frame (before `start_frame` it holds its first
    /// pose at full weight).
    pub window: Option<ClipWindow>,
    /// WP-E1: bone mask. Node names whose subtrees this clip animates
    /// (`bones`, empty = the whole model) and node names whose subtrees
    /// it never animates (`exclude_bones`).
    pub bones: Vec<String>,
    pub exclude_bones: Vec<String>,
    /// WP-E1: a `param` track on `entity.<model>.clip.<clip>.weight`
    /// (replaces the static `weight`).
    pub weight_track: Option<crate::timeline::Track>,
    /// WP-E1: a `param` track on `.speed`, integrated at parse time
    /// into the clip clock: entry `f` is the elapsed clip seconds at
    /// frame `f` (sum of `speed(g) / fps` for `start_frame <= g < f`).
    pub speed_clock: Option<std::sync::Arc<Vec<f32>>>,
    /// WP-E1: a `param` track on `.time` (scrub): the clip time in
    /// seconds is the track's value; the clock keys do not apply.
    pub time_track: Option<crate::timeline::Track>,
}

/// WP-E1: when a clip carries weight. Weight 0 before `start` and
/// from `stop + fade_out` on; linear ramps over `fade_in` frames from
/// `start` and over `fade_out` frames from `stop`. Two entries with
/// `stop_frame = F, fade_out = N` and `start_frame = F, fade_in = N`
/// cross-fade over N frames: their weights sum to 1 on every frame,
/// and Bevy's blend (a weighted mix normalized by the weight sum) shows
/// the old pose at frame F and the new pose from frame F + N.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipWindow {
    pub start: u32,
    pub fade_in: u32,
    pub stop: Option<u32>,
    pub fade_out: u32,
}

impl ClipWindow {
    /// The envelope factor in [0, 1] at `frame`. Pure.
    pub fn factor(&self, frame: u32) -> f32 {
        if frame < self.start {
            return 0.0;
        }
        let rise = if self.fade_in == 0 {
            1.0
        } else {
            ((frame - self.start) as f32 / self.fade_in as f32).min(1.0)
        };
        let fall = match self.stop {
            Some(stop) if frame >= stop => {
                if self.fade_out == 0 {
                    0.0
                } else {
                    (1.0 - (frame - stop) as f32 / self.fade_out as f32).max(0.0)
                }
            }
            _ => 1.0,
        };
        rise * fall
    }
}

impl AnimSpec {
    /// WP-E1: the spec uses a key that the loop-12 driver does not
    /// know (envelope, offset, mask or a track). `false` = the legacy
    /// path, byte-identical to loop 12.
    pub fn is_extended(&self) -> bool {
        self.window.is_some()
            || self.time_offset != 0.0
            || !self.bones.is_empty()
            || !self.exclude_bones.is_empty()
            || self.weight_track.is_some()
            || self.speed_clock.is_some()
            || self.time_track.is_some()
    }

    /// WP-E1: the weight varies over the shot (an envelope or a track).
    pub fn weight_varies(&self) -> bool {
        self.window.is_some() || self.weight_track.is_some()
    }

    /// WP-E1: the blend weight at `tick` (static or track, times the
    /// envelope). Pure function of the frame index.
    pub fn weight_at(&self, tick: u32) -> f32 {
        let base = match &self.weight_track {
            Some(t) => t.sample_scalar(tick).unwrap_or(self.weight),
            None => self.weight,
        };
        match &self.window {
            Some(w) => base * w.factor(tick),
            None => base,
        }
    }

    /// WP-E1: the seek time at `tick` for an extended spec (the legacy
    /// path keeps [`clip_time_at`]). `duration` is the loaded clip's.
    pub fn seek_at(&self, tick: u32, duration: f32, fps: crate::scene_file::Fps) -> f32 {
        if duration <= 0.0 {
            return 0.0;
        }
        if let Some(t) = &self.time_track {
            return t.sample_scalar(tick).unwrap_or(0.0).clamp(0.0, duration);
        }
        let elapsed = match &self.speed_clock {
            Some(table) => table
                .get(tick as usize)
                .or(table.last())
                .copied()
                .unwrap_or(0.0),
            None => fps.secs_f32(tick.saturating_sub(self.start_frame) as f32) * self.speed,
        } + self.time_offset;
        wrap_clip_time(self.mode, elapsed, duration)
    }
}

/// The mode wrap shared by both clocks.
fn wrap_clip_time(mode: AnimMode, elapsed: f32, duration: f32) -> f32 {
    match mode {
        AnimMode::Loop => elapsed % duration,
        AnimMode::Once => elapsed.min(duration),
        AnimMode::PingPong => {
            let period = 2.0 * duration;
            let p = elapsed % period;
            if p > duration {
                period - p
            } else {
                p
            }
        }
    }
}

/// WP-E1: integrate a speed track into a clip clock: entry `f` is the
/// elapsed clip seconds at frame `f`, the sum of `speed(g) / fps` over
/// `start <= g < f` (accumulated in f64). Pure.
pub fn integrate_speed(
    track: &crate::timeline::Track,
    start: u32,
    frames: u32,
    fps: crate::scene_file::Fps,
) -> Vec<f32> {
    let dt = fps.secs_f64(1.0);
    let mut acc = 0.0f64;
    let mut out = Vec::with_capacity(frames as usize);
    for f in 0..frames {
        out.push(acc as f32);
        if f >= start {
            acc += track.sample_scalar(f).unwrap_or(1.0) as f64 * dt;
        }
    }
    out
}

/// Pure function: clip time in seconds for frame `tick` at the
/// default 24 fps (see [`clip_time_at`]). Test helper.
#[cfg(test)]
pub fn clip_time(tick: u32, spec: &AnimSpec, duration: f32) -> f32 {
    clip_time_at(tick, spec, duration, crate::scene_file::Fps::default())
}

/// Pure function: clip time in seconds for frame `tick`.
///
/// `elapsed = (tick - start_frame) / fps * speed` seconds of clip
/// time, `fps` the scene's frame rate (default 24, the film rate the
/// loop-4 animation clock uses; bit-identical to the old `/ 24.0`).
/// Before `start_frame` the elapsed time is 0, never negative.
pub fn clip_time_at(tick: u32, spec: &AnimSpec, duration: f32, fps: crate::scene_file::Fps) -> f32 {
    if duration <= 0.0 {
        return 0.0;
    }
    let elapsed = fps.secs_f32(tick.saturating_sub(spec.start_frame) as f32) * spec.speed;
    match spec.mode {
        AnimMode::Loop => elapsed % duration,
        AnimMode::Once => elapsed.min(duration),
        AnimMode::PingPong => {
            let period = 2.0 * duration;
            let p = elapsed % period;
            if p > duration {
                period - p
            } else {
                p
            }
        }
    }
}

/// Drive every `[[animation]]`-directed model: seek each of its
/// playing clips to [`clip_time`] for the current tick, paused.
/// Models without `[[animation]]` entries keep the legacy
/// `drive_gltf_animation` path (which skips directed models).
pub fn drive_directed_animations(
    tick: Res<crate::headless::FrameTick>,
    fps: Option<Res<crate::scene_file::SceneFps>>,
    anims: Res<GltfAnims>,
    mut players: Query<&mut AnimationPlayer>,
) {
    let fps = crate::scene_file::fps_of(fps.as_deref());
    for anim in anims.0.iter() {
        if anim.directed.is_empty() {
            continue;
        }
        let Some(player_entity) = anim.player else {
            continue;
        };
        let Ok(mut player) = players.get_mut(player_entity) else {
            continue;
        };
        for d in anim.directed.iter() {
            let Some(node) = d.node else {
                continue;
            };
            if d.spec.is_extended() {
                // WP-E1: envelope / offset / tracks. Weight and seek are
                // both recomputed from the tick every frame, so frame N
                // never depends on the frames rendered before it.
                let t = d.spec.seek_at(tick.0, d.duration, fps);
                let w = d.spec.weight_at(tick.0);
                if let Some(active) = player.animation_mut(node) {
                    active.pause();
                    active.set_seek_time(t);
                    active.set_weight(w);
                }
                continue;
            }
            let t = clip_time_at(tick.0, &d.spec, d.duration, fps);
            if let Some(active) = player.animation_mut(node) {
                active.pause();
                active.set_seek_time(t);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// IK
// ---------------------------------------------------------------------------

/// IK solver kind for one `[[ik]]` entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IkKind {
    /// Closed-form two-bone solve (one `acos`, one bend toward the
    /// declared pole). Exactly 3 joints.
    TwoBone,
    /// Bounded FABRIK chain (forward/backward passes, fixed
    /// iteration cap). 2+ joints.
    Fabrik,
}

/// One resolved `[[ik]]` entry.
#[derive(Clone, Debug)]
pub struct IkSpec {
    /// Entry name (unique in the scene file; used in error messages).
    pub name: String,
    pub kind: IkKind,
    /// Joint entity names in chain order, root first. Each must be a
    /// declared shape entity; duplicates are a parse-time error.
    pub joints: Vec<String>,
    /// Bone lengths in metres, `joints.len() - 1` entries, computed
    /// at parse time from the joints' authored positions. Fixed for
    /// the run: IK never stretches or shrinks a bone.
    pub bone_lengths: Vec<f32>,
    /// The joints' authored positions (`joints.len()` entries). FABRIK
    /// starts every frame from this rest chain, moved with the root
    /// (WP-K K3: it used to start from the joints' current
    /// translations, i.e. last frame's solve, so frame N depended on
    /// the frames rendered before it).
    pub rest: Vec<[f32; 3]>,
    /// Fixed target position (exactly one of `target` /
    /// `target_entity` is set).
    pub target: Option<[f32; 3]>,
    /// Target entity name: the target is that entity's current
    /// position each tick (it may be timeline-driven).
    pub target_entity: Option<String>,
    /// FABRIK iteration cap (default 10, 1..=64). Two-bone ignores
    /// it (a key on a two-bone entry is a parse-time error).
    pub iterations: u32,
    /// FABRIK convergence tolerance in metres (default 0.001):
    /// the pass loop stops early only when the end effector is
    /// within this distance of the target. State-only, never time.
    pub epsilon: f32,
    /// Two-bone pole direction (default [0, 0, 1]): the elbow bends
    /// toward this direction. Normalized at parse time.
    pub pole: [f32; 3],
}

/// All `[[ik]]` entries of the scene, in file order (the solve order).
#[derive(Resource, Clone, Debug, Default)]
pub struct IkChains(pub Vec<IkSpec>);

/// Closed-form two-bone solve. Returns `(elbow, end)`: the middle
/// joint position and the end-effector position.
///
/// * `root` — the chain root (anchor, never moved by the solve).
/// * `target` — the desired end position; unreachable targets clamp
///   to full extension (`l1 + l2` along the root→target direction),
///   and targets closer than `|l1 - l2|` clamp to the folded limit.
/// * `pole` — the elbow bends toward this direction (the bend plane
///   is spanned by root→target and the pole).
///
/// Transcendentals go through `libm` (`acosf`/`sinf`/`cosf`); the
/// rest is IEEE arithmetic on `f32`s. Pure function of its inputs.
pub fn solve_two_bone(
    root: Vec3,
    target: Vec3,
    l1: f32,
    l2: f32,
    pole: Vec3,
) -> (Vec3, Vec3) {
    let to_target = target - root;
    let dist_raw = to_target.length();
    let dir = if dist_raw > 1e-6 {
        to_target / dist_raw
    } else {
        Vec3::X
    };
    // Clamp the reach: full extension, or the folded limit when the
    // target is inside the inner circle. The 1e-6 floor keeps the
    // law-of-cosines denominator non-zero when the target sits on the
    // root (dist 0 with l1 == l2 would otherwise divide 0/0).
    let dist = dist_raw.clamp((l1 - l2).abs(), l1 + l2).max(1e-6);
    let end = root + dir * dist;
    // Angle at the root between root→target and root→elbow, by the
    // law of cosines. `dist` is clamped above, so the argument is in
    // [-1, 1] up to rounding — clamp anyway, never NaN.
    let cos_a = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist)).clamp(-1.0, 1.0);
    let angle = libm::acosf(cos_a);
    // Bend axis: perpendicular to the bend plane. If the pole is
    // (near-)parallel to the reach direction the plane is undefined;
    // fall back to any perpendicular direction (deterministic: the
    // smallest-component axis rule below).
    let mut axis = dir.cross(pole);
    if axis.length_squared() < 1e-12 {
        axis = perpendicular_fallback(dir);
    } else {
        axis = axis.normalize();
    }
    // Rodrigues rotation of `dir` around `axis` by `angle` (libm
    // trig): the elbow direction gains a component toward the pole.
    let elbow_dir = dir * libm::cosf(angle) + axis.cross(dir) * libm::sinf(angle);
    let elbow = root + elbow_dir * l1;
    (elbow, end)
}

/// Deterministic perpendicular to `v` (unit): cross with the world
/// axis least aligned with `v`, normalized.
fn perpendicular_fallback(v: Vec3) -> Vec3 {
    let axis = if v.x.abs() <= v.y.abs() && v.x.abs() <= v.z.abs() {
        Vec3::X
    } else if v.y.abs() <= v.z.abs() {
        Vec3::Y
    } else {
        Vec3::Z
    };
    v.cross(axis).normalize()
}

/// Bounded FABRIK solve, in place. `positions` holds the joint
/// positions in chain order (root first); `lengths` the bone lengths.
/// The root never moves; the end effector is pulled to `target`.
///
/// Runs at most `iterations` forward/backward passes and stops early
/// only when the end effector is within `epsilon` of the target —
/// a state-only condition, never a wall-clock budget, so the result
/// is a pure function of (positions, lengths, target, iterations,
/// epsilon). Unreachable targets stretch the chain straight toward
/// the target. A zero-length segment (two joints coincident) falls
/// back to +X (see `step_toward`) — never a NaN from normalizing zero.
pub fn solve_fabrik(
    positions: &mut [Vec3],
    lengths: &[f32],
    target: Vec3,
    iterations: u32,
    epsilon: f32,
) {
    let n = positions.len();
    debug_assert_eq!(n, lengths.len() + 1);
    if n < 2 {
        return;
    }
    let root = positions[0];
    let total: f32 = lengths.iter().sum();
    if (target - root).length() >= total {
        // Unreachable: straight line toward the target.
        let mut dir = (target - root).normalize_or_zero();
        if dir == Vec3::ZERO {
            dir = Vec3::X;
        }
        for i in 1..n {
            positions[i] = positions[i - 1] + dir * lengths[i - 1];
        }
        return;
    }
    for _ in 0..iterations {
        // Backward pass: end effector onto the target, joints pulled
        // back along the chain.
        positions[n - 1] = target;
        for i in (0..n - 1).rev() {
            positions[i] = step_toward(positions[i + 1], positions[i], lengths[i]);
        }
        // Forward pass: root back onto its anchor, joints pushed out.
        positions[0] = root;
        for i in 0..n - 1 {
            positions[i + 1] = step_toward(positions[i], positions[i + 1], lengths[i]);
        }
        if (positions[n - 1] - target).length() <= epsilon {
            break;
        }
    }
}

/// Place `from`'s neighbour at distance `len` from `from`, in the
/// direction from `from` toward `to`; if `to == from`, fall back to
/// +X (deterministic, never NaN from normalizing zero).
fn step_toward(from: Vec3, to: Vec3, len: f32) -> Vec3 {
    let d = to - from;
    if d.length_squared() < 1e-18 {
        return from + Vec3::X * len;
    }
    from + d.normalize() * len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(mode: AnimMode, speed: f32, start_frame: u32) -> AnimSpec {
        AnimSpec {
            target: "fox".to_string(),
            clip_name: "Walk".to_string(),
            clip_index: 1,
            mode,
            speed,
            weight: 1.0,
            start_frame,
            time_offset: 0.0,
            window: None,
            bones: Vec::new(),
            exclude_bones: Vec::new(),
            weight_track: None,
            speed_clock: None,
            time_track: None,
        }
    }

    #[test]
    fn clip_time_loop_wraps() {
        // duration 1.0 s: 24 frames per loop at speed 1.
        let s = spec(AnimMode::Loop, 1.0, 0);
        assert!((clip_time(0, &s, 1.0) - 0.0).abs() < 1e-6);
        assert!((clip_time(12, &s, 1.0) - 0.5).abs() < 1e-6);
        assert!((clip_time(24, &s, 1.0) - 0.0).abs() < 1e-6);
        assert!((clip_time(36, &s, 1.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn clip_time_speed_and_start() {
        let s = spec(AnimMode::Loop, 2.0, 12);
        // Before the start frame the clip sits at time 0.
        assert_eq!(clip_time(0, &s, 1.0), 0.0);
        assert_eq!(clip_time(11, &s, 1.0), 0.0);
        // 12 frames after the start at 2x speed = 1.0 s = one wrap.
        assert!((clip_time(24, &s, 1.0) - 0.0).abs() < 1e-6);
        assert!((clip_time(18, &s, 1.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn clip_time_once_clamps_and_pingpong_reverses() {
        let once = spec(AnimMode::Once, 1.0, 0);
        assert!((clip_time(48, &once, 1.0) - 1.0).abs() < 1e-6);
        let ping = spec(AnimMode::PingPong, 1.0, 0);
        assert!((clip_time(12, &ping, 1.0) - 0.5).abs() < 1e-6);
        assert!((clip_time(24, &ping, 1.0) - 1.0).abs() < 1e-6);
        // 36 frames = 1.5 s: 0.5 s into the return leg.
        assert!((clip_time(36, &ping, 1.0) - 0.5).abs() < 1e-6);
        assert!((clip_time(48, &ping, 1.0) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn two_bone_reaches_and_keeps_lengths() {
        let root = Vec3::new(0.0, 1.0, 0.0);
        let target = Vec3::new(1.5, 2.0, 0.5);
        let (elbow, end) = solve_two_bone(root, target, 1.0, 1.0, Vec3::Z);
        assert!((end - target).length() < 1e-5, "end must reach the target");
        assert!(((elbow - root).length() - 1.0).abs() < 1e-5);
        assert!(((end - elbow).length() - 1.0).abs() < 1e-5);
        // Elbow bends toward the pole (+Z): z > 0.
        assert!(elbow.z > 0.0, "elbow bends toward the pole, got {elbow:?}");
    }

    #[test]
    fn two_bone_unreachable_clamps_to_extension() {
        let root = Vec3::ZERO;
        let target = Vec3::new(5.0, 0.0, 0.0);
        let (elbow, end) = solve_two_bone(root, target, 1.0, 1.0, Vec3::Z);
        assert!((end - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5);
        assert!((elbow - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-5);
    }

    #[test]
    fn fabrik_converges_and_keeps_lengths() {
        let mut pos = vec![
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(2.0, 1.0, 0.0),
            Vec3::new(3.0, 1.0, 0.0),
        ];
        let lens = vec![1.0, 1.0, 1.0];
        let target = Vec3::new(1.5, 2.5, 0.5);
        solve_fabrik(&mut pos, &lens, target, 10, 0.001);
        assert!((pos[3] - target).length() <= 0.001, "end converges, got {:?}", pos[3]);
        assert_eq!(pos[0], Vec3::new(0.0, 1.0, 0.0), "root never moves");
        for i in 0..3 {
            assert!(((pos[i + 1] - pos[i]).length() - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn fabrik_unreachable_stretches_straight() {
        let mut pos = vec![
            Vec3::ZERO,
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
        ];
        let lens = vec![1.0, 1.0];
        solve_fabrik(&mut pos, &lens, Vec3::new(0.0, 5.0, 0.0), 10, 0.001);
        assert!((pos[1] - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-5);
        assert!((pos[2] - Vec3::new(0.0, 2.0, 0.0)).length() < 1e-5);
    }

    #[test]
    fn fabrik_is_a_pure_function_of_its_inputs() {
        // Same inputs twice (fresh positions each time) must give
        // bit-identical outputs — the determinism contract in code.
        let start = vec![
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(2.0, 1.0, 0.0),
            Vec3::new(3.0, 1.0, 0.0),
        ];
        let lens = vec![1.0, 1.0, 1.0];
        let target = Vec3::new(1.5, 2.5, 0.5);
        let mut a = start.clone();
        let mut b = start.clone();
        solve_fabrik(&mut a, &lens, target, 10, 0.001);
        solve_fabrik(&mut b, &lens, target, 10, 0.001);
        assert_eq!(a, b);
    }
}
/// Solve every `[[ik]]` chain for this tick. Runs after
/// `apply_timeline` in the `Update` chain, so a timeline track on a
/// chain root or on a `target_entity` has already moved it, and IK
/// solves from the tick-determined positions. Joint order is the
/// declared `joints` order; chains solve in file order. All chains
/// read the same tick-start snapshot of positions, so IK outputs
/// never feed another chain in the same tick; a joint in two chains
/// is a parse-time error (see `resolve_ik`). Only joint
/// *translations* are written (joints are rendered as spheres, so
/// orientation is unobservable); rotations and scales are untouched.
pub fn solve_ik(
    chains: Option<Res<IkChains>>,
    mut joints: Query<(Entity, &TimelineTarget, &mut Transform)>,
) {
    let Some(chains) = chains else {
        return;
    };
    if chains.0.is_empty() {
        return;
    }
    // Snapshot current positions by entity name (one pass; the
    // mutable borrow below is a second, separate pass).
    let mut pos_by_name: std::collections::HashMap<String, Vec3> =
        std::collections::HashMap::new();
    let mut entity_by_name: std::collections::HashMap<String, Entity> =
        std::collections::HashMap::new();
    for (entity, target, transform) in joints.iter() {
        pos_by_name.insert(target.0.clone(), transform.translation);
        entity_by_name.insert(target.0.clone(), entity);
    }
    for spec in chains.0.iter() {
        let Some(target) = spec.target.map(Vec3::from_array).or_else(|| {
            spec.target_entity
                .as_ref()
                .and_then(|name| pos_by_name.get(name).copied())
        }) else {
            continue;
        };
        let mut positions: Vec<Vec3> = spec
            .joints
            .iter()
            .filter_map(|name| pos_by_name.get(name).copied())
            .collect();
        if positions.len() != spec.joints.len() {
            // A joint name with no entity: parse-time validation
            // already rejects this; skipping is a belt-and-braces
            // guard, never a silent success path in practice.
            continue;
        }
        match spec.kind {
            IkKind::TwoBone => {
                let (elbow, end) = solve_two_bone(
                    positions[0],
                    target,
                    spec.bone_lengths[0],
                    spec.bone_lengths[1],
                    Vec3::from_array(spec.pole),
                );
                positions[1] = elbow;
                positions[2] = end;
            }
            IkKind::Fabrik => {
                // Start from the rest chain carried by the root's
                // current position, not from last frame's solve, so
                // every frame is a pure function of its index.
                let root = positions[0];
                let rest0 = Vec3::from_array(spec.rest[0]);
                for (p, r) in positions.iter_mut().zip(&spec.rest).skip(1) {
                    *p = root + (Vec3::from_array(*r) - rest0);
                }
                solve_fabrik(
                    &mut positions,
                    &spec.bone_lengths,
                    target,
                    spec.iterations,
                    spec.epsilon,
                );
            }
        }
        // Write back every joint except the root (the root is the
        // anchor and never moves). Joint order is the declared order,
        // so the write is deterministic.
        for (i, name) in spec.joints.iter().enumerate().skip(1) {
            if let Some(entity) = entity_by_name.get(name) {
                if let Ok((_, _, mut transform)) = joints.get_mut(*entity) {
                    transform.translation = positions[i];
                }
            }
        }
    }
}
