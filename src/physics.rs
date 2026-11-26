//! Loop 12 physics (Team 2): Avian 0.8.0 rigid-body dynamics for the
//! headless renderer.
//!
//! The one design decision that matters here is HOW physics is stepped.
//! Avian's default is `FixedPostUpdate`, and Bevy 0.20's
//! `run_fixed_main_schedule` accumulates wall-clock `Time<Virtual>` and
//! runs `FixedMain` while overstep >= timestep, with NO max-steps cap.
//! On lavapipe a frame takes far longer than 1/60 s, so the default
//! arrangement would run a variable, load-dependent number of physics
//! steps per rendered frame — frame<->tick correspondence broken by
//! construction. So the headless renderer steps physics manually:
//!
//! * `PhysicsPlugins::new(Update)` — every Avian system runs exactly
//!   once per Main frame, in `Update`.
//! * `Time<Physics>` is inserted PAUSED at App build. Avian's
//!   `run_physics_schedule` wrapper, when paused, does NOT advance the
//!   clock by the variable virtual delta; it runs the schedule iff
//!   `Time<Physics>.delta()` is non-zero, then resets the delta to
//!   zero (avian3d 0.8.0 `schedule/mod.rs`, read).
//! * [`advance_physics_clock`] (in `Update`, after `apply_timeline`,
//!   before `PhysicsSystems::StepSimulation`) advances
//!   `Time<Physics>` by exactly `stride * (1/60)` s per rendered
//!   frame — one physics step per frame, fixed dt, sim-time ==
//!   `FrameTick / 60` always.
//! * The step is gated on `RenderJob.capturing`: during pre-roll (and
//!   while the glTF gate is pending) the tick is frozen and physics
//!   does NOT step, so saved frame N shows exactly N steps (frame 0 =
//!   spawn pose).
//!
//! Real-time mode (team 1, `director run`) does NOT use the spike's
//! literal contract (physics in `FixedPostUpdate`, forces in
//! `FixedUpdate` with wall-clock accumulation) — wall-clock
//! accumulation is a NO-GO everywhere in this engine (fixed timestep,
//! seeded RNG). Loop 13 (stepping) extended the manual step to
//! headless `director run`: [`advance_physics_clock_fixed`] (in
//! `FixedUpdate`, after `apply_timeline`) advances `Time<Physics>`
//! by exactly 1/60 s per fixed tick, same `capturing` gate as the
//! render path, so run-mode frame N also shows exactly N steps and
//! the run-mode physics trace is byte-identical to the render-mode
//! trace for the same scene.
//!
//! Loop 14 (windowed run): the WINDOWED `director run` App uses the
//! HYBRID arrangement (fallback (c) — the spike REFUTED (a):
//! under (a)
//! tick 1 showed y = 1.994096, i.e. TWO solver steps, where the
//! headless A3 contract requires the spawn pose y = 2.0):
//! `PhysicsPlugins::new(FixedPostUpdate)` with the clock PAUSED
//! (inserted exactly as the headless path does) and
//! [`advance_physics_clock_fixed`] in `FixedUpdate` writing exactly
//! one fixed dt per fixed tick — the same advance-then-step order as
//! the headless path — PLUS, windowed only, a pre-advance of
//! `Time<Substeps>` by dt / `SubstepCount` (mirroring Avian's own
//! unpaused branch: without it the first paused-clock step is a
//! no-op, because `pre_process_velocity_increments` reads the
//! substep delta before the substep loop runs — see the fn doc on
//! [`advance_physics_clock_fixed`]).
//! So run-mode frame N still shows exactly N steps and the windowed
//! trace is comparable tick for tick with the headless trace. The
//! per-tick trace for windowed runs is
//! [`record_physics_trace_windowed`] (same v1 format, same
//! [`build_physics_trace_lines`] helper as the headless recorder).
//! Which clock function serves which mode:
//! `advance_physics_clock` = render,
//! `advance_physics_clock_fixed` = headless run AND windowed run,
//! Avian's own unpaused clock = nowhere in this engine (the (a)
//! arrangement was measured and rejected in loop 14).
//!
//! Verification: short horizons only (6-frame pixel pins — a
//! rigid-body solver is chaotic, so long-horizon pixel pins are
//! forbidden), with the STATE TRACE as the primary gate: per-tick
//! positions/rotations/velocities serialized as text at 6 decimal
//! places and hashed (`director render --trace <path>`). The trace
//! covers exactly the SAVED ticks (0, stride, 2*stride, …,
//! end_frame) — see `record_physics_trace`. See
//! `docs/mechanisms.md` §18.

use crate::gameplay::RestoredTick;
use crate::headless::{FrameTick, RenderJob};
use crate::scene_file::{ColliderShape, EntityCollider, EntityRigidBody};
use avian3d::prelude::*;
use bevy::prelude::*;
use std::fs::File;
use std::io::Write;
use std::sync::Mutex;

/// Fixed physics step: 60 Hz, matching the renderer's 1/60 s
/// `ScheduleRunnerPlugin` rate and the `FrameTick` clock.
pub const PHYSICS_DT_SECS: f64 = 1.0 / 60.0;

/// Trace format version (first line of every trace file).
pub const TRACE_VERSION_LINE: &str = "# director-physics-trace v1";

/// Marker on every physics entity: its scene-file name, whether its
/// collider is a sensor, and its spawn order (scene-file order).
/// The trace systems sort by `order` — Bevy query iteration order is
/// NOT spawn order, so the order must be recorded explicitly.
#[derive(Component, Clone, Debug)]
pub struct PhysicsBody {
    pub name: String,
    pub sensor: bool,
    pub order: u32,
}

/// The open state-trace file, if `--trace` was passed. The `Mutex` is
/// what makes `File` (Send but not Sync) usable as a Bevy resource;
/// the Main schedule is single-threaded, so the lock is uncontended.
#[derive(Resource)]
pub struct PhysicsTrace {
    pub file: Mutex<Option<File>>,
}

/// All Avian components for one scene entity with a collider +
/// rigid body, built from the resolved TOML structs. Only the
/// always-present components live here: Bevy 0.20's
/// `#[derive(Bundle)]` does NOT accept `Option<C>` fields
/// (`Option<C>` is not a `Component`, so the derive fails with
/// E0277) — the sometimes-present ones (mass, density, sleeping
/// disabled, sensor) are inserted separately by
/// [`insert_optional_components`] at spawn.
#[derive(Bundle)]
pub struct PhysicsBundle {
    pub body: RigidBody,
    pub collider: Collider,
    pub position: Position,
    pub rotation: Rotation,
    pub friction: Friction,
    pub restitution: Restitution,
    pub gravity_scale: GravityScale,
    pub linear_velocity: LinearVelocity,
    pub angular_velocity: AngularVelocity,
    pub linear_damping: LinearDamping,
    pub angular_damping: AngularDamping,
    pub sleep_threshold: SleepThreshold,
    pub events: CollisionEventsEnabled,
    pub marker: PhysicsBody,
}

/// Insert the components that are only present for some bodies (see
/// [`PhysicsBundle`]: they cannot be bundle fields in Bevy 0.20).
/// `mass` and `density` are mutually exclusive in TOML (enforced at
/// resolve time); `SleepingDisabled` is inserted only when the body
/// opts out of sleeping; `Sensor` only for sensor colliders.
pub fn insert_optional_components(
    entity: &mut EntityCommands,
    collider: &EntityCollider,
    body: &EntityRigidBody,
) {
    if let Some(mass) = body.mass {
        entity.insert(Mass(mass));
    }
    if let Some(density) = body.density {
        entity.insert(ColliderDensity(density));
    }
    if !body.sleeping {
        entity.insert(SleepingDisabled);
    }
    if collider.sensor {
        entity.insert(Sensor);
    }
}

impl PhysicsBundle {
    /// Build the bundle from the resolved TOML structs. `transform`
    /// is the entity's spawn transform (already includes the shape's
    /// base rotation and the entity scale); `Position`/`Rotation` are
    /// inserted explicitly from it, so the initial state never depends
    /// on Avian's placeholder-sync timing.
    pub fn from_resolved(
        name: &str,
        order: u32,
        transform: Transform,
        collider: &EntityCollider,
        body: &EntityRigidBody,
    ) -> Self {
        // Collider shapes are resolved by `collider_shape` from the
        // TOML collider table (full extents / radius conventions are
        // Avian's — see that function). The entity's own shape only
        // matters for the mesh, never for the collider.
        Self {
            body: match body.kind {
                crate::scene_file::RigidBodyKind::Dynamic => RigidBody::Dynamic,
                crate::scene_file::RigidBodyKind::Static => RigidBody::Static,
                crate::scene_file::RigidBodyKind::Kinematic => RigidBody::Kinematic,
            },
            collider: collider_shape(collider),
            position: Position(transform.translation),
            rotation: Rotation(transform.rotation),
            friction: Friction::new(collider.friction),
            restitution: Restitution::new(collider.restitution),
            gravity_scale: GravityScale(body.gravity_scale),
            linear_velocity: LinearVelocity(Vec3::from_array(body.velocity)),
            angular_velocity: AngularVelocity(Vec3::from_array(body.angular_velocity)),
            linear_damping: LinearDamping(body.linear_damping),
            angular_damping: AngularDamping(body.angular_damping),
            sleep_threshold: SleepThreshold {
                linear: body.sleep_threshold_linear,
                angular: body.sleep_threshold_angular,
            },
            events: CollisionEventsEnabled,
            marker: PhysicsBody {
                name: name.to_string(),
                sensor: collider.sensor,
                order,
            },
        }
    }
}

/// Resolve the Avian collider from the resolved TOML collider.
/// Sizes are full extents (cuboid), radius (ball), radius +
/// cylinder-section length (capsule, hemispheres excluded), radius +
/// height (cylinder) — Avian's own constructor conventions
/// (`collider/parry/mod.rs`, read). Note the one name difference:
/// the TOML shape is `ball`, but Avian 0.8.0's constructor is
/// `Collider::sphere` (there is no `Collider::ball`).
fn collider_shape(collider: &EntityCollider) -> Collider {
    match collider.shape {
        ColliderShape::Cuboid => {
            Collider::cuboid(collider.size[0], collider.size[1], collider.size[2])
        }
        ColliderShape::Ball => Collider::sphere(collider.size[0]),
        ColliderShape::Capsule => Collider::capsule(collider.size[0], collider.size[1]),
        ColliderShape::Cylinder => Collider::cylinder(collider.size[0], collider.size[1]),
    }
}

/// Advance the paused physics clock by exactly one fixed step per
/// rendered frame. Runs in `Update`, after `apply_timeline` and
/// before `PhysicsSystems::StepSimulation` (wired in `headless.rs`).
/// Gated on `RenderJob.capturing`: no steps during pre-roll or while
/// the glTF gate is pending, so saved frame N shows exactly N steps.
/// dt = (clock advance)/60 s, so sim-time is always `FrameTick / 60`.
/// WP-G: a strided or sharded render of a physics scene renders every
/// frame from 0 (unsaved where not sampled, see `RenderJob::plan`), so
/// the advance is 1 and the steps are the full render's; only a run
/// without a plan (a restore run from a snapshot) still steps by the
/// stride (approximate, never used for pins).
pub fn advance_physics_clock(
    job: Option<Res<RenderJob>>,
    mut physics_time: ResMut<Time<Physics>>,
) {
    let Some(job) = job else { return };
    if !job.capturing {
        return;
    }
    // Self-healing: the whole design depends on the clock being
    // paused (otherwise the wrapper would add the variable virtual
    // delta on top of this advance). Nothing unpauses it; if it ever
    // is unpaused, re-pause rather than silently desyncing.
    if !physics_time.is_paused() {
        physics_time.pause();
    }
    physics_time.advance_by(std::time::Duration::from_secs_f64(
        // WP-G: the size of the clock advance that led to this frame:
        // 1 on a physics scene's planned render (every frame from 0 is
        // rendered, see `RenderJob::plan`), the stride otherwise.
        PHYSICS_DT_SECS * job.last_advance.max(1) as f64,
    ));
}

/// Advance the paused physics clock by exactly one fixed step per
/// fixed tick, for headless `director run` game mode. Runs in
/// `FixedUpdate`, after `apply_timeline` (wired in `headless.rs`) —
/// so the delta is written before the solver steps in `Update`, the
/// same relative order as the render path (`advance_physics_clock`
/// above), and frame N still shows exactly N steps.
///
/// Loop 14 (windowed run, fallback (c)): the windowed App wires
/// this same function in `FixedUpdate` (see `run_windowed_game`).
/// The windowed App has no `RenderJob`, so a missing job means
/// "always step" (the `apply_character_controller` treatment) instead
/// of the old early return — and the FIRST fixed step is skipped
/// (`tick.0 == 0 && job.is_none()`): the windowed recorder runs
/// BEFORE the solver step, so skipping the first advance makes tick 1
/// record 0 steps (the A3 rule). The skip ALONE does not make tick 2
/// record 1 step — measured 2026-11-12:
/// without the substep pre-advance below, the tick-1 step is a no-op
/// and tick 2 records 0 steps. Root cause, Avian 0.8.0:
/// `pre_process_velocity_increments` runs in the `PhysicsSchedule`
/// `PreSubstep` set, BEFORE the substep loop, and multiplies the
/// gravity increment by `Time<Substeps>.delta_secs()` — but under a
/// paused clock Avian never advances `Time<Substeps>` before the
/// schedule (its unpaused branch does, with the comment "Advance the
/// substep clock already so that systems running before the
/// substepping loop have the right delta"), so on the first
/// paused-clock step the substep delta is still its initial zero.
/// `run_substep_schedule` advances it only afterwards, too late.
/// Hence this function ALSO pre-advances `Time<Substeps>` by
/// dt / `SubstepCount` for the windowed App — the same pre-advance
/// Avian performs in its unpaused branch. With skip + pre-advance,
/// tick N records max(0, N−1) steps, the A3 rule. The
/// `job.is_none()` conjunct scopes BOTH the skip and the pre-advance
/// to the windowed App: render and headless runs always pass `Some`
/// job, so their first step stays the no-op their A3 reference trace
/// pins (tick 1 = spawn pose) and no render pin moves.
///
/// Loop 13 (stepping): on loop-12 code this system did not exist —
/// the render-mode clock advance was wired only in the render-mode
/// branch of `run_unified`, so in run mode the Avian plugin was
/// added but the clock stayed paused forever and a dynamic ball
/// never fell. Deliberately NOT stride-scaled: in game mode
/// `FrameTick` advances by exactly 1 per fixed step whatever the
/// stride (stride only selects which ticks are saved/traced), so
/// one step per tick means dt is always exactly 1/60 s and
/// sim-time stays `FrameTick / 60`. Same `capturing` gate as the
/// render path: no steps during pre-roll, so saved frame 0 is the
/// spawn pose.
///
/// Loop 14 (snapshot v2, §5.1 clause (ii), Round 7): restore-only
/// substep priming. A restore run is a FRESH `App`, so its first
/// solver step is a first step under a paused clock —
/// `pre_process_velocity_increments` reads
/// `Time<Substeps>.delta_secs() == 0` and gravity contributes 0 in
/// that frame (same mechanism as Team 1's windowed first-step
/// no-op, §5.1). So, once, on the first capturing fixed step of a
/// restore run (`restored.is_some() && !*primed`), pre-advance
/// `Time<Substeps>` by one sub-delta (`PHYSICS_DT_SECS /
/// substeps.0`) after the `Time<Physics>` advance — mirroring
/// Avian's own unpaused branch in `run_physics_schedule`, which
/// advances the substep clock already so systems running before the
/// substepping loop have the right delta. After the first step
/// `run_substep_schedule` advances `Time<Substeps>` by the sub-delta
/// itself, so once-only is sufficient. `RestoredTick` exists only on
/// restore runs (inserted by `setup_gameplay`'s restore branch), so
/// full and part runs are untouched and no loop-13 pin moves. The
/// skip predicate is NOT extended: a restore run resumes mid-flight
/// at tick `T+1` and MUST step on its first frame.
///
/// `tick` is the skip predicate's parameter (§5.1 clause (i)):
/// the merged function keys off it for the windowed first-step
/// skip (`tick.0 == 0 && job.is_none()`); the restore priming
/// clause (ii) below does not key off it.
pub fn advance_physics_clock_fixed(
    job: Option<Res<RenderJob>>,
    tick: Res<FrameTick>,
    substeps: Res<SubstepCount>,
    mut physics_time: ResMut<Time<Physics>>,
    mut substep_time: ResMut<Time<Substeps>>,
    restored: Option<Res<RestoredTick>>,
    mut primed: Local<bool>,
) {
    // Loop 14 (c): no RenderJob (windowed App) means "always step" —
    // only a present, non-capturing job suppresses the step.
    if let Some(job) = &job {
        if !job.capturing {
            return;
        }
    }
    // Loop 14 (c): skip the clock advance on the FIRST fixed step of
    // a windowed run. `FrameTick` is 0 during the first fixed step —
    // `advance_fixed_tick` advances the tick at the START of each
    // subsequent `FixedMain` iteration, and the first step simulates
    // tick 0 without advancing — so `tick.0 == 0` IS the first fixed
    // step, with no counter or `Local<bool>` needed. The
    // `job.is_none()` conjunct scopes the skip to the windowed App.
    if tick.0 == 0 && job.is_none() {
        return;
    }
    // Self-healing, same as the render path: the design depends on
    // the clock being paused; re-pause rather than silently desync.
    if !physics_time.is_paused() {
        physics_time.pause();
    }
    physics_time.advance_by(std::time::Duration::from_secs_f64(PHYSICS_DT_SECS));
    // Loop 14 (c), windowed only: pre-advance the substep clock by
    // the sub-delta, mirroring Avian's unpaused branch in
    // `run_physics_schedule` (see the fn doc above). Without this,
    // the first windowed step is a no-op and the windowed trace lags
    // the headless A3 reference by one tick; with it, the tick-1
    // step is real and tick 2 records 1 step. Headless is untouched
    // (`job.is_none()` is false there) so its pinned trace stands.
    if job.is_none() {
        substep_time.advance_by(std::time::Duration::from_secs_f64(
            PHYSICS_DT_SECS / substeps.0 as f64,
        ));
    }
    // Loop 14 (§5.1 clause (ii), Round 7): restore-only priming —
    // ONCE, first capturing fixed step. Windowed runs never carry
    // `RestoredTick`, so this never fires on the same step as the
    // windowed pre-advance above.
    if restored.is_some() && !*primed {
        *primed = true;
        substep_time.advance_by(std::time::Duration::from_secs_f64(
            PHYSICS_DT_SECS / substeps.0 as f64,
        ));
    }
}

/// Format one f32 at 6 decimal places for the state trace, with
/// `-0.0` normalized to `0.0` (`{:.6}` prints `-0.000000` for a
/// negative zero, which would make the trace hash depend on a sign
/// bit no reader can see).
fn f6(v: f32) -> String {
    format!("{:.6}", v + 0.0)
}

fn fmt_vec3(v: Vec3) -> String {
    format!("{},{},{}", f6(v.x), f6(v.y), f6(v.z))
}

fn fmt_quat(q: Quat) -> String {
    format!("{},{},{},{}", f6(q.x), f6(q.y), f6(q.z), f6(q.w))
}

/// One state-trace line for one body at one tick.
fn state_line(
    tick: u32,
    name: &str,
    pos: &Position,
    rot: &Rotation,
    lin_vel: &LinearVelocity,
    ang_vel: &AngularVelocity,
    sleeping: bool,
) -> String {
    format!(
        "tick {} {} pos={} rot={} vel={} ang={} sleep={}",
        tick,
        name,
        fmt_vec3(pos.0),
        fmt_quat(rot.0),
        fmt_vec3(lin_vel.0),
        fmt_vec3(ang_vel.0),
        sleeping as u8,
    )
}

/// Write the tick-0 (spawn pose) trace lines. Runs in `PostStartup`,
/// after `setup_scene_file`'s commands have flushed and Avian's
/// placeholder sync has run — so `Position`/`Rotation` already hold
/// the spawn transform (and they were inserted explicitly from it
/// anyway; see `PhysicsBundle::from_resolved`).
pub fn record_initial_physics_trace(
    job: Option<Res<RenderJob>>,
    trace: Option<Res<PhysicsTrace>>,
    bodies: Query<(
        &PhysicsBody,
        &Position,
        &Rotation,
        &LinearVelocity,
        &AngularVelocity,
        Option<&Sleeping>,
    )>,
) {
    let Some(trace) = trace else { return };
    // WP-I2: a shard or strided render that catches up records only
    // its own frames (here: tick 0 is planned but not saved).
    if job.is_some_and(|j| j.plan.first() == Some(&(0, false))) {
        return;
    }
    let mut rows: Vec<(u32, String)> = bodies
        .iter()
        .map(|(marker, pos, rot, lin_vel, ang_vel, sleeping)| {
            (
                marker.order,
                state_line(0, &marker.name, pos, rot, lin_vel, ang_vel, sleeping.is_some()),
            )
        })
        .collect();
    rows.sort_by_key(|(order, _)| *order);
    write_trace_lines(&trace, rows.into_iter().map(|(_, line)| line));
}

/// Record one tick of state + collision events. Runs in `Update`,
/// after `PhysicsSystems::StepSimulation` (wired in `headless.rs`),
/// so the lines describe the state AFTER the step for this tick.
/// Gated on `RenderJob.capturing` for the same reason as the step
/// itself: pre-roll ticks are not ticks of the captured sequence.
/// Also gated on the tick being a SAVED tick (`tick <= end_frame`
/// and a multiple of `stride`): the render exits in `PostUpdate`
/// after the final `Update` has already stepped once past the last
/// saved frame, so without this guard the trace would carry one extra
/// tick (and one extra step's events) that no saved frame shows — the
/// trace would then pin the render loop's exit timing instead of the
/// physics. With the guard the trace is exactly the saved frames'
/// states: ticks 0, stride, 2*stride, …, end_frame.
pub fn record_physics_trace(
    tick: Res<FrameTick>,
    job: Option<Res<RenderJob>>,
    trace: Option<Res<PhysicsTrace>>,
    bodies: Query<(
        Entity,
        &PhysicsBody,
        &Position,
        &Rotation,
        &LinearVelocity,
        &AngularVelocity,
        Option<&Sleeping>,
    )>,
    mut starts: MessageReader<CollisionStart>,
    mut ends: MessageReader<CollisionEnd>,
) {
    let Some(job) = job else { return };
    if !job.capturing {
        return;
    }
    let Some(trace) = trace else { return };
    // Drain the event queues on EVERY tick, even unsaved ones: an
    // event from an unsaved step is dropped, never stamped with the
    // next saved tick's number. (Pins are stride-1, where every tick
    // is saved, so this only matters for stride previews.)
    let start_events: Vec<CollisionStart> = starts.read().copied().collect();
    let end_events: Vec<CollisionEnd> = ends.read().copied().collect();
    // WP-G: with a render plan (physics catch-up), exactly the saved
    // frames; otherwise the stride rule as before.
    let skip = if job.plan_drives_clock {
        !job.is_saved_frame(tick.0)
    } else {
        tick.0 % job.stride != 0
    };
    if tick.0 > job.end_frame || skip {
        return;
    }
    // Name lookup for event endpoints. Every collider in the scene
    // is a physics entity (colliders only spawn via `PhysicsBundle`),
    // so both endpoints resolve; an unknown endpoint falls back to
    // its entity debug form rather than dropping the event (a dropped
    // event would be a silent no-op). The lookup lives inside
    // `build_physics_trace_lines` (it resolves against the row set);
    // the callers only build rows from their query.
    let rows: Vec<PhysicsTraceRow<'_>> = bodies
        .iter()
        .map(
            |(entity, marker, pos, rot, lin_vel, ang_vel, sleeping)| PhysicsTraceRow {
                entity,
                order: marker.order,
                name: &marker.name,
                sensor: marker.sensor,
                pos,
                rot,
                lin_vel,
                ang_vel,
                sleeping: sleeping.is_some(),
            },
        )
        .collect();
    let lines = build_physics_trace_lines(tick.0, &rows, &start_events, &end_events);
    write_trace_lines(&trace, lines.into_iter());
}

/// One body row for the shared trace-line builder: the sorted
/// (order, name, sensor) identity plus borrowed components.
/// Both record_physics_trace and record_physics_trace_windowed
/// build `&[PhysicsTraceRow]` from their query rows and call
/// `build_physics_trace_lines`; the RenderJob/stride/cap gating
/// stays OUTSIDE the helper, in each caller.
///
/// Loop 14 note (doc gap, recorded): the design doc's struct lists
/// no `entity` field, but the helper cannot canonicalise event
/// lines without resolving each event endpoint (an `Entity`) to its
/// (name, sensor) — the rows are the only identity the helper sees.
/// So the row carries the `Entity` too; the helper's signature is
/// exactly as specified and the output is byte-identical to the
/// pre-refactor recorder (proven by the unchanged
/// `example_trace_hash` pin).
pub struct PhysicsTraceRow<'a> {
    pub entity: Entity,
    pub order: u32,
    pub name: &'a str,
    pub sensor: bool,
    pub pos: &'a Position,
    pub rot: &'a Rotation,
    pub lin_vel: &'a LinearVelocity,
    pub ang_vel: &'a AngularVelocity,
    pub sleeping: bool,
}

/// Build the sorted state lines + canonicalised event lines for
/// one tick. `starts`/`ends` are the ALREADY-DRAINED collision
/// events for this tick (the caller drains every tick).
pub fn build_physics_trace_lines(
    tick: u32,
    rows: &[PhysicsTraceRow<'_>],
    starts: &[CollisionStart],
    ends: &[CollisionEnd],
) -> Vec<String> {
    let mut sorted: Vec<&PhysicsTraceRow<'_>> = rows.iter().collect();
    sorted.sort_by_key(|r| r.order);
    let mut lines: Vec<String> = Vec::new();
    for row in sorted {
        lines.push(state_line(
            tick,
            row.name,
            row.pos,
            row.rot,
            row.lin_vel,
            row.ang_vel,
            row.sleeping,
        ));
    }
    // Collision events, canonicalized: the two names sorted, so the
    // line does not depend on which endpoint Avian lists first, and a
    // `sensor` flag so trigger (sensor) events are identifiable.
    // `CollisionStart`/`CollisionEnd` fire only for entities with
    // `CollisionEventsEnabled` — the bundle adds it to every body.
    let lookup = |e: Entity| -> (String, bool) {
        for row in rows {
            if row.entity == e {
                return (row.name.to_string(), row.sensor);
            }
        }
        (format!("{e:?}"), false)
    };
    let event_line = |kind: &str, a: Entity, b: Entity| -> String {
        let (name_a, sensor_a) = lookup(a);
        let (name_b, sensor_b) = lookup(b);
        let (first, second) = if name_a <= name_b {
            (name_a, name_b)
        } else {
            (name_b, name_a)
        };
        format!(
            "tick {} event {} a={} b={} sensor={}",
            tick,
            kind,
            first,
            second,
            (sensor_a || sensor_b) as u8,
        )
    };
    for event in starts {
        lines.push(event_line("start", event.collider1, event.collider2));
    }
    for event in ends {
        lines.push(event_line("end", event.collider1, event.collider2));
    }
    lines
}

/// Record one fixed tick of physics state + collision events for a
/// WINDOWED run. Runs in `FixedPostUpdate`, BEFORE
/// `PhysicsSystems::StepSimulation` (fallback (c) ordering — the
/// spike refuted (a), so the recorder must see the PRE-step
/// state at the current tick: tick 1 records 0 steps, tick 2 records
/// 1 step, in general tick N records max(0, N−1) steps, the headless
/// A3 rule). Unlike `record_physics_trace` (headless), there
/// is no `RenderJob`: the tick cap comes from `TraceCap` (windowed
/// `--frames N` covers ticks 0..=N-1; `None` = unbounded, no cap) and
/// every fixed tick is recorded (windowed runs have no stride).
/// One line set per fixed tick, same `state_line` / event-line format
/// as the headless trace (shared helper `build_physics_trace_lines`
/// above — do NOT duplicate the formatting code).
/// NOTE (loop 14, (c) ordering): because the recorder runs BEFORE the
/// step, collision events from a tick's step are drained by the NEXT
/// tick's record and stamped with that tick — event lines lag one
/// tick behind the state lines under (c). State lines (the gate's
/// assertions) are exact; the gate asserts no event lines.
/// DEDUP: the PostStartup initial record already wrote
/// the tick-0 line set, so this recorder RETURNS EARLY when tick.0 == 0.
/// Without the skip, a windowed run would write tick 0 twice (initial
/// record + first FixedPostUpdate record) and the gate's tick-keyed
/// parser (`_physics_trace_ball_y`, a dict keyed by tick) would silently
/// overwrite instead of failing. The gate asserts exactly one line set
/// per tick (§6.3) so a future double-write fails loudly, not silently.
pub fn record_physics_trace_windowed(
    tick: Res<FrameTick>,
    cap: Res<crate::game::TraceCap>,
    trace: Option<Res<PhysicsTrace>>,
    bodies: Query<(
        Entity,
        &PhysicsBody,
        &Position,
        &Rotation,
        &LinearVelocity,
        &AngularVelocity,
        Option<&Sleeping>,
    )>,
    mut starts: MessageReader<CollisionStart>,
    mut ends: MessageReader<CollisionEnd>,
) {
    // Drain the event queues on EVERY fixed tick, even unrecorded
    // ones: events from an unrecorded tick are dropped, never
    // re-stamped.
    let start_events: Vec<CollisionStart> = starts.read().copied().collect();
    let end_events: Vec<CollisionEnd> = ends.read().copied().collect();
    let Some(trace) = trace else { return };
    // Dedup with the PostStartup initial record (tick 0 = spawn pose).
    if tick.0 == 0 {
        return;
    }
    if cap.0.is_some_and(|c| tick.0 > c) {
        return;
    }
    let rows: Vec<PhysicsTraceRow<'_>> = bodies
        .iter()
        .map(
            |(entity, marker, pos, rot, lin_vel, ang_vel, sleeping)| PhysicsTraceRow {
                entity,
                order: marker.order,
                name: &marker.name,
                sensor: marker.sensor,
                pos,
                rot,
                lin_vel,
                ang_vel,
                sleeping: sleeping.is_some(),
            },
        )
        .collect();
    let lines = build_physics_trace_lines(tick.0, &rows, &start_events, &end_events);
    write_trace_lines(&trace, lines.into_iter());
}

/// Append lines to the trace file (no-op when there is no file).
fn write_trace_lines(trace: &PhysicsTrace, lines: impl Iterator<Item = String>) {
    // Bind the guard first: `lock().unwrap().as_mut()` would drop the
    // temporary guard while the borrow is still live (E0716).
    let mut guard = trace.file.lock().unwrap();
    let Some(file) = guard.as_mut() else {
        return;
    };
    for line in lines {
        let _ = writeln!(file, "{line}");
    }
    let _ = file.flush();
}
