//! WP-J1: secondary motion on glTF bone chains (spring bones).
//!
//! Bevy 0.20.1 has no spring bones, cloth or secondary motion
//! (`bevy_animation-0.20.1/src`, checked by search). The model here is
//! the VRM 1.0 spring bone (`VRMC_springBone`, as implemented in
//! three-vrm's `VRMSpringBoneJoint.update`): each joint of a chain has a
//! tail (the next joint); every step the tail keeps part of its last
//! displacement (inertia, `1 - dragForce`), is pushed toward the
//! animated rest direction (`stiffness`) and along `gravityDir`
//! (`gravityPower`), is put back at bone length from the head, pushed out
//! of sphere / capsule colliders (`hitRadius` + collider radius), and the
//! joint's local rotation becomes `animated local rotation *
//! fromTo(bone axis, new tail direction)`.
//!
//! Two changes make it deterministic and frame-rate independent:
//!
//! * **Fixed sub-step.** VRM steps once per rendered frame with the
//!   frame's delta, so the result depends on the frame rate. Here every
//!   frame interval `1/fps` is split into `ceil(240 / fps)` equal
//!   sub-steps (exactly 1/240 s at 24, 30, 60 and 120 fps), the
//!   animated pose is interpolated across the interval, and VRM's
//!   per-step terms are rescaled so that a 1/60 s step is exactly VRM's
//!   rule: inertia keeps `(1 - damping)^(60 h)` per step of `h` seconds,
//!   and the stiffness / gravity / wind push is an acceleration of
//!   `60 * (stiffness * rest_dir + gravity * gravity_dir + wind)` applied
//!   as `a h^2` (VRM adds `F * delta` per step, which at `delta = 1/60`
//!   is the same displacement). The result is a Verlet integration of a
//!   damped, length-constrained chain whose motion is the same at every
//!   frame rate that divides 240.
//! * **Pure function of the frame index.** The state after frame N is
//!   a function of the animated poses of frames 0..=N only. A render
//!   that starts later than frame 0 or skips frames (`--frame-range`,
//!   `--stride`, `--preview`, a bake capture) re-simulates every
//!   skipped frame on the CPU first ([`spring_catch_up`]): it runs the
//!   frame-pure drivers of the pose (the timeline, param tracks, the
//!   clip seeks, the rest-pose reset, Bevy's `animate_targets` and the
//!   bone tracks) for each skipped frame in the [`SpringPoseEval`]
//!   schedule, without rendering, reads the pose and steps the chain.
//!   The regular Update / PostUpdate pass then evaluates the current
//!   frame as usual. Frame 0 starts at rest in the animated pose (tails
//!   at their animated positions, no velocity).
//!
//! Space: world space, with world transforms composed from the local
//! `Transform`s up the `ChildOf` chain (the same products Bevy's
//! propagation computes), so moving a model with a translation track
//! swings its chains.
//!
//! Order: the step ([`spring_step`]) runs in PostUpdate after
//! `rig::apply_pose_tracks` (clips and bone tracks are final) and
//! before `TransformSystems::Propagate`, so skins, attached objects,
//! reflections and probe captures see the simulated pose of the same
//! frame.

use bevy::ecs::schedule::ScheduleLabel;
use bevy::math::Affine3A;
use bevy::prelude::*;

/// Sub-step length upper bound: 1/240 s (an exact divisor of the
/// frame interval at 24, 30, 48, 60, 120 and 240 fps).
pub const SUBSTEP_HZ: u32 = 240;
/// The reference step at which the per-step terms equal VRM's rule.
const VRM_HZ: f32 = 60.0;

/// One collider (VRM sphere or capsule) on a model node.
#[derive(Clone, Debug, PartialEq)]
pub struct SpringCollider {
    /// Model entity the node belongs to.
    pub model: String,
    pub node: String,
    /// Centre (sphere) or first end (capsule), in the node's local
    /// space (node units, scaled by the node's world transform).
    pub offset: Vec3,
    /// Radius in metres (world units, not scaled by the node).
    pub radius: f32,
    /// Capsule: the second end, node-local. `None` = sphere.
    pub tail: Option<Vec3>,
}

/// One resolved `[[spring]]` table.
#[derive(Clone, Debug, PartialEq)]
pub struct SpringSpec {
    pub model: String,
    /// The chain, root first. Every joint but the last is simulated;
    /// the last is the tip (its position is the last bone's tail).
    pub joints: Vec<String>,
    pub stiffness: f32,
    pub damping: f32,
    pub gravity: f32,
    /// Unit vector, world axes.
    pub gravity_dir: Vec3,
    /// The joints' hit radius in metres (VRM `hitRadius`).
    pub radius: f32,
    pub colliders: Vec<SpringCollider>,
    /// Constant wind, world axes, same units as `gravity * gravity_dir`.
    pub wind: Vec3,
    /// 0..=1: gust strength of the deterministic wind noise.
    pub wind_turbulence: f32,
    /// Gust frequency in Hz (scene time).
    pub wind_frequency: f32,
    pub wind_seed: u32,
}

impl SpringSpec {
    /// The simulated joints (all but the tip).
    pub fn simulated(&self) -> &[String] {
        &self.joints[..self.joints.len() - 1]
    }
}

// ---------------------------------------------------------------------------
// Pure solver
// ---------------------------------------------------------------------------

/// A decomposed transform, interpolated between two frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Xf {
    pub scale: Vec3,
    pub rotation: Quat,
    pub translation: Vec3,
}

impl Xf {
    pub fn from_affine(a: &Affine3A) -> Self {
        let (scale, rotation, translation) = a.to_scale_rotation_translation();
        Xf { scale, rotation, translation }
    }
    pub fn from_transform(t: &Transform) -> Self {
        Xf { scale: t.scale, rotation: t.rotation, translation: t.translation }
    }
    pub fn affine(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
    /// Linear interpolation of scale / translation, normalized linear
    /// interpolation of the rotation (shortest arc). No transcendental
    /// functions, so the result is the same on every platform.
    pub fn lerp(&self, b: &Xf, s: f32) -> Xf {
        if s == 1.0 {
            return *b;
        }
        if s == 0.0 {
            return *self;
        }
        let rb = if self.rotation.dot(b.rotation) < 0.0 { -b.rotation } else { b.rotation };
        Xf {
            scale: self.scale.lerp(b.scale, s),
            rotation: (self.rotation * (1.0 - s) + rb * s).normalize(),
            translation: self.translation.lerp(b.translation, s),
        }
    }
}

/// The animated (kinematic) pose a chain sees in one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct SpringPose {
    /// World transform of the chain root's parent node.
    pub parent: Xf,
    /// Animated local transforms of every chain joint (tip included).
    pub locals: Vec<Xf>,
    /// World transform of every collider node.
    pub colliders: Vec<Xf>,
}

/// The state of one chain after a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainState {
    pub tails: Vec<Vec3>,
    pub prev_tails: Vec<Vec3>,
    pub pose: SpringPose,
    /// Local rotation of every simulated joint (what the frame shows).
    pub out: Vec<Quat>,
}

fn hash32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Smooth value noise in [-1, 1] of `x >= 0` (cubic-eased lattice
/// values hashed from seed, axis and cell). Integer hash + polynomial:
/// identical on every platform.
fn value_noise(seed: u32, axis: u32, x: f32) -> f32 {
    let cell = x.floor();
    let f = x - cell;
    let i = cell as i64 as u32;
    let v = |c: u32| {
        let h = hash32(seed ^ hash32(axis.wrapping_mul(0x9e37_79b9) ^ hash32(c)));
        (h >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
    };
    let a = v(i);
    let b = v(i.wrapping_add(1));
    let u = f * f * (3.0 - 2.0 * f);
    a + (b - a) * u
}

/// The wind vector at scene time `t` seconds.
pub fn wind_at(spec: &SpringSpec, t: f32) -> Vec3 {
    if spec.wind == Vec3::ZERO {
        return Vec3::ZERO;
    }
    if spec.wind_turbulence == 0.0 {
        return spec.wind;
    }
    let x = t * spec.wind_frequency;
    let k = spec.wind_turbulence;
    let gust = 1.0 + k * value_noise(spec.wind_seed, 0, x);
    let wobble = Vec3::new(
        value_noise(spec.wind_seed, 1, x),
        value_noise(spec.wind_seed, 2, x),
        value_noise(spec.wind_seed, 3, x),
    );
    spec.wind * gust + wobble * (spec.wind.length() * k * 0.5)
}

/// World transform of each joint for a pose and a set of local
/// rotations (`None` = the animated ones), plus each bone's world tail.
fn kinematic_tails(pose: &SpringPose) -> Vec<Vec3> {
    let mut world = pose.parent.affine();
    let mut tails = Vec::with_capacity(pose.locals.len() - 1);
    for i in 0..pose.locals.len() - 1 {
        world *= pose.locals[i].affine();
        tails.push(world.transform_point3(pose.locals[i + 1].translation));
    }
    tails
}

/// Frame 0: the chain at rest in its animated pose.
pub fn init_chain(pose: SpringPose) -> ChainState {
    let tails = kinematic_tails(&pose);
    let out = pose.locals[..pose.locals.len() - 1].iter().map(|l| l.rotation).collect();
    ChainState { prev_tails: tails.clone(), tails, pose, out }
}

/// Push `p` out of every collider, then back to bone length.
fn collide(
    spec: &SpringSpec,
    colliders: &[Affine3A],
    head: Vec3,
    len: f32,
    fallback: Vec3,
    mut p: Vec3,
) -> Vec3 {
    for (c, a) in spec.colliders.iter().zip(colliders) {
        let r = c.radius + spec.radius;
        let a0 = a.transform_point3(c.offset);
        let centre = match c.tail {
            None => a0,
            Some(t) => {
                let a1 = a.transform_point3(t);
                let seg = a1 - a0;
                let l2 = seg.length_squared();
                if l2 > 0.0 {
                    a0 + seg * ((p - a0).dot(seg) / l2).clamp(0.0, 1.0)
                } else {
                    a0
                }
            }
        };
        let d = p - centre;
        let dist = d.length();
        if dist < r {
            let n = if dist > 1e-9 { d / dist } else { fallback };
            p = centre + n * r;
            p = head + (p - head).normalize_or(fallback) * len;
        }
    }
    p
}

/// Advance one chain over one frame interval of `dt` seconds, from the
/// state after the previous frame to the pose of this frame. `t0` is
/// the scene time at the previous frame. Pure.
pub fn step_chain(spec: &SpringSpec, state: &ChainState, pose: SpringPose, t0: f32, dt: f32) -> ChainState {
    let n = ((dt * SUBSTEP_HZ as f32) - 1e-4).ceil().max(1.0) as u32;
    let h = dt / n as f32;
    let retain = libm::powf(1.0 - spec.damping, VRM_HZ * h);
    let push = VRM_HZ * h * h;
    let bones = pose.locals.len() - 1;
    let mut tails = state.tails.clone();
    let mut prev = state.prev_tails.clone();
    let mut out = vec![Quat::IDENTITY; bones];
    let mut colliders: Vec<Affine3A> = Vec::with_capacity(spec.colliders.len());
    for k in 1..=n {
        let s = k as f32 / n as f32;
        let t = t0 + k as f32 * h;
        let wind = wind_at(spec, t);
        let parent = state.pose.parent.lerp(&pose.parent, s);
        colliders.clear();
        colliders.extend(
            state.pose.colliders.iter().zip(&pose.colliders).map(|(a, b)| a.lerp(b, s).affine()),
        );
        let mut world = parent.affine();
        for i in 0..bones {
            let local = state.pose.locals[i].lerp(&pose.locals[i], s);
            let child = state.pose.locals[i + 1].lerp(&pose.locals[i + 1], s);
            let joint = world * local.affine();
            let head: Vec3 = joint.translation.into();
            let axis_world = joint.transform_vector3(child.translation);
            let len = axis_world.length();
            let rest_dir = axis_world.normalize_or(Vec3::NEG_Y);
            let force = rest_dir * spec.stiffness + spec.gravity_dir * spec.gravity + wind;
            let cur = tails[i];
            let mut next = cur + (cur - prev[i]) * retain + force * push;
            next = head + (next - head).normalize_or(rest_dir) * len;
            if !spec.colliders.is_empty() {
                next = collide(spec, &colliders, head, len, rest_dir, next);
            }
            prev[i] = cur;
            tails[i] = next;
            // Rotate the bone axis onto the new tail direction, in the
            // joint's animated frame (VRM: initialLocalRotation *
            // fromTo(boneAxis, to)).
            let to = joint.matrix3.inverse() * bevy::math::Vec3A::from(next - head);
            let from = child.translation.normalize_or(Vec3::Y);
            let to = Vec3::from(to).normalize_or(from);
            let rot = local.rotation * Quat::from_rotation_arc(from, to);
            out[i] = rot;
            let sim = Xf { rotation: rot, ..local };
            world *= sim.affine();
        }
    }
    ChainState { tails, prev_tails: prev, pose, out }
}

// ---------------------------------------------------------------------------
// Run time
// ---------------------------------------------------------------------------

/// The schedule that re-evaluates the animated pose of one skipped
/// frame (see the module docs). Holds only frame-pure systems.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpringPoseEval;

/// Entities of one chain.
#[derive(Clone, Debug)]
struct Resolved {
    joints: Vec<Entity>,
    parent: Entity,
    colliders: Vec<Entity>,
}

/// Run-time state of every chain (inserted only for scenes with
/// `[[spring]]` tables).
#[derive(Resource, Debug)]
pub struct SpringRig {
    specs: Vec<SpringSpec>,
    resolved: Option<Vec<Resolved>>,
    /// The frame `states` describe (`None` = nothing simulated yet).
    frame: Option<u32>,
    states: Vec<ChainState>,
    /// The tick the last catch-up pass saw. A tick seen twice (pre-roll,
    /// the load gate) is recomputed from frame 0: the first passes can
    /// run before Bevy's animation graphs are live, and their poses must
    /// not survive into the saved frame.
    last_tick: Option<u32>,
}

impl SpringRig {
    pub fn new(specs: Vec<SpringSpec>) -> Self {
        SpringRig { specs, resolved: None, frame: None, states: Vec::new(), last_tick: None }
    }
}

/// World transform of `e`: the local transforms up the `ChildOf` chain,
/// composed root first (the products Bevy's propagation computes).
fn world_of(e: Entity, get: &impl Fn(Entity) -> Option<(Transform, Option<Entity>)>) -> Affine3A {
    let mut chain = Vec::new();
    let mut cur = Some(e);
    while let Some(c) = cur {
        let Some((t, p)) = get(c) else {
            break;
        };
        chain.push(t);
        cur = p;
    }
    let mut a = Affine3A::IDENTITY;
    for t in chain.iter().rev() {
        a *= t.compute_affine();
    }
    a
}

fn capture(
    resolved: &[Resolved],
    get: &impl Fn(Entity) -> Option<(Transform, Option<Entity>)>,
) -> Vec<SpringPose> {
    resolved
        .iter()
        .map(|r| SpringPose {
            parent: Xf::from_affine(&world_of(r.parent, get)),
            locals: r
                .joints
                .iter()
                .map(|j| Xf::from_transform(&get(*j).expect("spring joint has a Transform").0))
                .collect(),
            colliders: r.colliders.iter().map(|c| Xf::from_affine(&world_of(*c, get))).collect(),
        })
        .collect()
}

/// Advance every chain to `frame` with these poses (init at frame 0).
fn advance(rig: &mut SpringRig, frame: u32, poses: Vec<SpringPose>, dt: f32) {
    if frame == 0 || rig.frame.is_none() {
        assert!(frame == 0, "spring: no state before frame {frame} (catch-up did not run)");
        rig.states = poses.into_iter().map(init_chain).collect();
    } else {
        assert_eq!(rig.frame, Some(frame - 1), "spring: state is not the previous frame's");
        let t0 = dt * (frame - 1) as f32;
        let states: Vec<ChainState> = rig
            .specs
            .iter()
            .zip(&rig.states)
            .zip(poses)
            .map(|((spec, st), pose)| step_chain(spec, st, pose, t0, dt))
            .collect();
        rig.states = states;
    }
    rig.frame = Some(frame);
    if std::env::var_os("DIRECTOR_SPRING_DEBUG").is_some() {
        for (i, st) in rig.states.iter().enumerate() {
            eprintln!("spring debug: frame {frame} chain {i} parent {:?} tails {:?} out {:?}", st.pose.parent, st.tails, st.out);
        }
    }
}

fn frame_dt(world_fps: Option<&crate::scene_file::SceneFps>) -> f32 {
    crate::scene_file::fps_of(world_fps).secs_f32(1.0)
}

/// Find the chain entities once the rig has resolved every model.
fn resolve(rig: &SpringRig, char_rig: &crate::rig::CharacterRig, parents: &impl Fn(Entity) -> Option<Entity>) -> Option<Vec<Resolved>> {
    let mut out = Vec::new();
    for s in &rig.specs {
        let mut joints = Vec::new();
        for j in &s.joints {
            joints.push(char_rig.node(&s.model, j)?);
        }
        let parent = parents(joints[0])?;
        let mut colliders = Vec::new();
        for c in &s.colliders {
            colliders.push(char_rig.node(&c.model, &c.node)?);
        }
        out.push(Resolved { joints, parent, colliders });
    }
    Some(out)
}

/// Update, after `rig::resolve_rigs` and before the timeline: bring the
/// chain state to the frame before the current tick, re-simulating any
/// frame the render skipped (see the module docs). Exclusive: it runs
/// the [`SpringPoseEval`] schedule once per skipped frame.
pub fn spring_catch_up(world: &mut World) {
    if !world.resource::<crate::gltf_spike::GltfLoadGate>().ready {
        return;
    }
    let tick = world.resource::<crate::headless::FrameTick>().0;
    let dt = frame_dt(world.get_resource::<crate::scene_file::SceneFps>());
    world.resource_scope(|world, mut rig: Mut<SpringRig>| {
        if rig.resolved.is_none() {
            let char_rig = world.resource::<crate::rig::CharacterRig>();
            let parents = |e: Entity| world.get::<ChildOf>(e).map(|c| c.parent());
            let r = resolve(&rig, char_rig, &parents);
            let Some(r) = r else {
                panic!("spring: chain nodes not found after the rig resolved (convert validates them)");
            };
            rig.resolved = Some(r);
        }
        let repeat = rig.last_tick == Some(tick);
        if repeat || tick == 0 {
            rig.frame = None;
        }
        rig.last_tick = Some(tick);
        if tick == 0 {
            return;
        }
        let first = match rig.frame {
            Some(f) if f == tick - 1 => return,
            Some(f) if f < tick => f + 1,
            _ => {
                rig.frame = None;
                0
            }
        };
        let skipped = tick - first;
        if skipped > 1 && !repeat {
            eprintln!("spring: re-simulating frames {first}..{} without rendering", tick - 1);
        }
        for f in first..tick {
            world.resource_mut::<crate::headless::FrameTick>().0 = f;
            world.run_schedule(SpringPoseEval);
            let resolved = rig.resolved.clone().expect("resolved above");
            let get = |e: Entity| world.get::<Transform>(e).map(|t| (*t, world.get::<ChildOf>(e).map(|c| c.parent())));
            let poses = capture(&resolved, &get);
            advance(&mut rig, f, poses, dt);
        }
        world.resource_mut::<crate::headless::FrameTick>().0 = tick;
    });
}

/// PostUpdate, after the bone tracks, before transform propagation:
/// step every chain to the current tick and write the joints' local
/// rotations.
pub fn spring_step(
    tick: Res<crate::headless::FrameTick>,
    fps: Option<Res<crate::scene_file::SceneFps>>,
    gate: Res<crate::gltf_spike::GltfLoadGate>,
    mut rig: ResMut<SpringRig>,
    mut transforms: Query<&mut Transform>,
    parents: Query<&ChildOf>,
) {
    if !gate.ready || rig.resolved.is_none() {
        return;
    }
    let frame = tick.0;
    if rig.frame != Some(frame) {
        let resolved = rig.resolved.clone().expect("checked");
        let get = |e: Entity| transforms.get(e).ok().map(|t| (*t, parents.get(e).ok().map(|c| c.parent())));
        let poses = capture(&resolved, &get);
        advance(&mut rig, frame, poses, frame_dt(fps.as_deref()));
    }
    let resolved = rig.resolved.as_ref().expect("checked");
    for (r, st) in resolved.iter().zip(&rig.states) {
        for (j, q) in r.joints.iter().zip(&st.out) {
            if let Ok(mut t) = transforms.get_mut(*j) {
                t.rotation = *q;
            }
        }
    }
}

/// Register the systems and the evaluation schedule (only for scenes
/// with `[[spring]]` tables, so no other scene's schedule changes).
pub fn install(app: &mut App, specs: Vec<SpringSpec>) {
    app.insert_resource(SpringRig::new(specs));
    app.init_schedule(SpringPoseEval);
    app.edit_schedule(SpringPoseEval, |s| {
        s.set_executor(bevy::ecs::schedule::SingleThreadedExecutor::new());
    });
    app.add_systems(
        SpringPoseEval,
        (
            crate::timeline::apply_timeline,
            crate::scene_file::apply_param_tracks,
            crate::gltf_spike::drive_gltf_animation,
            crate::animation::drive_directed_animations,
            crate::rig::reset_rest_pose,
            bevy::animation::animate_targets,
            crate::rig::apply_pose_tracks,
        )
            .chain(),
    );
    app.add_systems(
        Update,
        spring_catch_up
            .after(crate::rig::resolve_rigs)
            .before(crate::timeline::apply_timeline),
    );
    app.add_systems(
        PostUpdate,
        spring_step
            .after(crate::rig::apply_pose_tracks)
            .before(bevy::transform::TransformSystems::Propagate)
            .before(crate::headless::save_captured_frames),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> SpringSpec {
        SpringSpec {
            model: "m".into(),
            joints: vec!["a".into(), "b".into(), "c".into()],
            stiffness: 1.0,
            damping: 0.4,
            gravity: 0.0,
            gravity_dir: Vec3::NEG_Y,
            radius: 0.0,
            colliders: vec![],
            wind: Vec3::ZERO,
            wind_turbulence: 0.0,
            wind_frequency: 0.5,
            wind_seed: 0,
        }
    }

    /// A vertical two-bone chain hanging from a parent at `x`.
    fn pose(x: f32) -> SpringPose {
        let l = |y: f32| Xf { scale: Vec3::ONE, rotation: Quat::IDENTITY, translation: Vec3::new(0.0, y, 0.0) };
        SpringPose {
            parent: Xf { scale: Vec3::ONE, rotation: Quat::IDENTITY, translation: Vec3::new(x, 1.0, 0.0) },
            locals: vec![l(0.0), l(-0.3), l(-0.3)],
            colliders: vec![],
        }
    }

    fn tip_x(st: &ChainState) -> f32 {
        st.tails[1].x
    }

    /// Simulate `secs` seconds at `fps` with the parent at `x(t)`;
    /// returns the tip's x offset from the parent every 1/6 s (a time
    /// every tested rate hits).
    fn run(spec: &SpringSpec, fps: u32, secs: f32, x: impl Fn(f32) -> f32) -> Vec<f32> {
        let dt = 1.0 / fps as f32;
        let frames = (secs * fps as f32).round() as u32;
        let x_at = |f: u32| x(f as f32 / fps as f32);
        let mut st = init_chain(pose(x_at(0)));
        let mut out = vec![tip_x(&st) - x_at(0)];
        for f in 1..=frames {
            st = step_chain(spec, &st, pose(x_at(f)), dt * (f - 1) as f32, dt);
            assert!(st.tails.iter().all(|t| t.is_finite()), "non-finite tail");
            if (f * 6) % fps == 0 {
                out.push(tip_x(&st) - x_at(f));
            }
        }
        out
    }

    fn jump(t: f32) -> f32 {
        if t >= 1.0 / 3.0 { 0.5 } else { 0.0 }
    }

    fn smooth(t: f32) -> f32 {
        let u = ((t - 0.2) / 0.4).clamp(0.0, 1.0);
        0.5 * u * u * (3.0 - 2.0 * u)
    }

    #[test]
    fn rest_pose_stays_at_rest() {
        let s = spec();
        let mut st = init_chain(pose(0.0));
        for f in 1..48 {
            st = step_chain(&s, &st, pose(0.0), f as f32 / 24.0, 1.0 / 24.0);
        }
        for (t, want) in st.tails.iter().zip(kinematic_tails(&pose(0.0))) {
            assert!((*t - want).length() < 1e-5, "{t} vs {want}");
        }
    }

    #[test]
    fn step_lags_then_settles() {
        let s = spec();
        let xs = run(&s, 24, 4.0, jump);
        // Lags right after the jump (the tip is left behind) ...
        let lag = xs[3].abs();
        assert!(lag > 0.05, "no lag after the step: {xs:?}");
        // ... and settles back under the parent.
        assert!(xs.last().unwrap().abs() < 0.01, "not settled: {xs:?}");
    }

    #[test]
    fn frame_rates_agree() {
        let s = spec();
        let a = run(&s, 24, 2.0, smooth);
        let b = run(&s, 30, 2.0, smooth);
        let c = run(&s, 60, 2.0, smooth);
        assert_eq!(a.len(), b.len());
        assert!(a.iter().any(|x| x.abs() > 0.02), "no motion: {a:?}");
        for (x, (y, z)) in a.iter().zip(b.iter().zip(&c)) {
            assert!((x - y).abs() < 0.005 && (x - z).abs() < 0.005, "{x} {y} {z}");
        }
    }

    #[test]
    fn extremes_are_bounded_and_damped() {
        for (k, d, g) in [(32.0, 0.01, 0.0), (0.0, 0.01, 32.0), (32.0, 1.0, 32.0), (0.0, 1.0, 0.0), (32.0, 0.01, 32.0)] {
            let mut s = spec();
            s.stiffness = k;
            s.damping = d;
            s.gravity = g;
            s.wind = Vec3::new(8.0, 0.0, 8.0);
            s.wind_turbulence = 1.0;
            s.wind_frequency = 10.0;
            let xs = run(&s, 24, 12.0, jump);
            assert!(xs.iter().all(|x| x.abs() <= 0.6 + 1e-4), "unbounded at {k} {d} {g}: {xs:?}");
        }
        // Without wind the motion decays at the smallest damping.
        let mut s = spec();
        s.damping = 0.01;
        s.stiffness = 32.0;
        let xs = run(&s, 24, 12.0, jump);
        let early = xs[2..12].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let late = xs[xs.len() - 12..].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(late < early * 0.5, "not damped: early {early} late {late}");
    }

    #[test]
    fn sphere_collider_pushes_out() {
        let mut s = spec();
        s.gravity = 4.0;
        s.gravity_dir = Vec3::X;
        s.stiffness = 0.0;
        s.colliders = vec![SpringCollider { model: "m".into(), node: "n".into(), offset: Vec3::new(0.3, 0.6, 0.0), radius: 0.2, tail: None }];
        let mut p = pose(0.0);
        p.colliders = vec![Xf { scale: Vec3::ONE, rotation: Quat::IDENTITY, translation: Vec3::ZERO }];
        let mut st = init_chain(p.clone());
        for f in 1..96 {
            st = step_chain(&s, &st, p.clone(), f as f32 / 24.0, 1.0 / 24.0);
        }
        for t in &st.tails {
            assert!((*t - Vec3::new(0.3, 0.6, 0.0)).length() >= 0.2 - 1e-3, "tail {t} inside the sphere");
        }
    }

    #[test]
    fn wind_noise_is_deterministic_and_bounded() {
        let mut s = spec();
        s.wind = Vec3::new(2.0, 0.0, 0.0);
        s.wind_turbulence = 1.0;
        s.wind_frequency = 1.0;
        for i in 0..1000 {
            let t = i as f32 * 0.013;
            let w = wind_at(&s, t);
            assert_eq!(w, wind_at(&s, t));
            assert!(w.length() <= 2.0 * 2.0 + 2.0 * 0.5 * 3f32.sqrt() + 1e-4);
        }
    }
}
