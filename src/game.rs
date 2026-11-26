//! Loop 12 (Team 1): fixed-timestep game loop, deterministic input,
//! declarative behaviours, and the `director run` App builders.
//!
//! The tick contract: simulation advances in fixed
//! 60 Hz steps. `FrameTick` is the ONLY clock — it advances once per
//! fixed step, in `FixedPreUpdate`, so the offline `director render`
//! path and the headless `director run` path share one tick counter
//! (a timeline-only scene hashes identically on both — see the
//! `game-loop.fixed-timestep` gate). No gameplay system reads
//! wall-clock `Time`; fixed systems read `Time<Fixed>` (constant dt)
//! and `FrameTick` only.
//!
//! Headless determinism: the headless run App sets
//! `TimeUpdateStrategy::FixedTimesteps(1)` + `Time::<Fixed>::from_hz(60)`,
//! so Bevy's `run_fixed_main_schedule` runs exactly one `FixedMain`
//! per `app.update()`, independent of wall clock. The windowed run
//! leaves time automatic and caps the spiral of death with
//! `Time::<Virtual>::set_max_delta(max_steps * dt)` (default 5) —
//! Bevy 0.20 has no max-steps parameter of its own, so the cap is the
//! virtual-time max delta, and a lag counter reports capped frames.
//! A slow frame drops RENDERED frames, never simulation ticks.
//!
//! Input is one code path with two sources (§2): TOML `[input]` events
//! (and `--replay` logs) and live keyboard/mouse/gamepad are both
//! sampled once per fixed tick into a `SimulatedInput`-shaped buffer.
//! Mouse position is recorded normalized (0..1), never in pixels.

use bevy::{
    app::{AppExit, FixedPostUpdate, FixedPreUpdate, RunFixedMainLoopSystems},
    input::{
        gamepad::{Gamepad, GamepadAxis, GamepadButton},
        keyboard::KeyCode,
        mouse::{AccumulatedMouseMotion, MouseButton},
        ButtonInput,
    },
    prelude::*,
    time::{Fixed, Real, Virtual},
    window::{PrimaryWindow, Window, WindowResolution},
};
use bevy::ecs::system::SystemParam;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use crate::headless::{FrameTick, RenderJob};
// Loop 14 (c): `Time<Physics>::pause()` is Avian's `PhysicsTime`
// trait method, not on Bevy's `Time` itself (same import as
// headless.rs:42). Native only — the only use site is cfg-gated.
#[cfg(not(target_arch = "wasm32"))]
use avian3d::schedule::PhysicsTime;
use crate::scene_file::{
    AxisCurve, Behaviour, BehaviourAction, BehaviourCondition, CharacterSettings,
    ColliderShape, InputCondition, InputEventKind, InputSettings, ParsedScene, PressAction,
    RigidBodyKind, Shape, SpawnTemplate, Zone, ZoneEdge, VALID_KEY_NAMES,
};
use crate::style::{ActiveStyle, FlatMaterial, ToonMaterial};
use crate::timeline::{TimelineCamera, TrackKind, TrackOverrides};

// ---------------------------------------------------------------------------
// Key / gamepad name mapping (live input <-> TOML names)
// ---------------------------------------------------------------------------

/// Map a TOML key name (see `scene_file::VALID_KEY_NAMES`) to Bevy's
/// `KeyCode`. `None` for a name this build does not map — the unit
/// test below asserts every name in `VALID_KEY_NAMES` maps to `Some`,
/// so the TOML vocabulary and the live mapping cannot drift apart.
pub fn key_name_to_code(name: &str) -> Option<KeyCode> {
    Some(match name {
        "Backquote" => KeyCode::Backquote,
        "Backslash" => KeyCode::Backslash,
        "BracketLeft" => KeyCode::BracketLeft,
        "BracketRight" => KeyCode::BracketRight,
        "Comma" => KeyCode::Comma,
        "Digit0" => KeyCode::Digit0,
        "Digit1" => KeyCode::Digit1,
        "Digit2" => KeyCode::Digit2,
        "Digit3" => KeyCode::Digit3,
        "Digit4" => KeyCode::Digit4,
        "Digit5" => KeyCode::Digit5,
        "Digit6" => KeyCode::Digit6,
        "Digit7" => KeyCode::Digit7,
        "Digit8" => KeyCode::Digit8,
        "Digit9" => KeyCode::Digit9,
        "Equal" => KeyCode::Equal,
        "IntlBackslash" => KeyCode::IntlBackslash,
        "IntlRo" => KeyCode::IntlRo,
        "IntlYen" => KeyCode::IntlYen,
        "KeyA" => KeyCode::KeyA,
        "KeyB" => KeyCode::KeyB,
        "KeyC" => KeyCode::KeyC,
        "KeyD" => KeyCode::KeyD,
        "KeyE" => KeyCode::KeyE,
        "KeyF" => KeyCode::KeyF,
        "KeyG" => KeyCode::KeyG,
        "KeyH" => KeyCode::KeyH,
        "KeyI" => KeyCode::KeyI,
        "KeyJ" => KeyCode::KeyJ,
        "KeyK" => KeyCode::KeyK,
        "KeyL" => KeyCode::KeyL,
        "KeyM" => KeyCode::KeyM,
        "KeyN" => KeyCode::KeyN,
        "KeyO" => KeyCode::KeyO,
        "KeyP" => KeyCode::KeyP,
        "KeyQ" => KeyCode::KeyQ,
        "KeyR" => KeyCode::KeyR,
        "KeyS" => KeyCode::KeyS,
        "KeyT" => KeyCode::KeyT,
        "KeyU" => KeyCode::KeyU,
        "KeyV" => KeyCode::KeyV,
        "KeyW" => KeyCode::KeyW,
        "KeyX" => KeyCode::KeyX,
        "KeyY" => KeyCode::KeyY,
        "KeyZ" => KeyCode::KeyZ,
        "Minus" => KeyCode::Minus,
        "Period" => KeyCode::Period,
        "Quote" => KeyCode::Quote,
        "Semicolon" => KeyCode::Semicolon,
        "Slash" => KeyCode::Slash,
        "AltLeft" => KeyCode::AltLeft,
        "AltRight" => KeyCode::AltRight,
        "Backspace" => KeyCode::Backspace,
        "CapsLock" => KeyCode::CapsLock,
        "ContextMenu" => KeyCode::ContextMenu,
        "ControlLeft" => KeyCode::ControlLeft,
        "ControlRight" => KeyCode::ControlRight,
        "Enter" => KeyCode::Enter,
        "SuperLeft" => KeyCode::SuperLeft,
        "SuperRight" => KeyCode::SuperRight,
        "ShiftLeft" => KeyCode::ShiftLeft,
        "ShiftRight" => KeyCode::ShiftRight,
        "Space" => KeyCode::Space,
        "Tab" => KeyCode::Tab,
        "Convert" => KeyCode::Convert,
        "KanaMode" => KeyCode::KanaMode,
        "Lang1" => KeyCode::Lang1,
        "Lang2" => KeyCode::Lang2,
        "Lang3" => KeyCode::Lang3,
        "Lang4" => KeyCode::Lang4,
        "Lang5" => KeyCode::Lang5,
        "NonConvert" => KeyCode::NonConvert,
        "Delete" => KeyCode::Delete,
        "End" => KeyCode::End,
        "Help" => KeyCode::Help,
        "Home" => KeyCode::Home,
        "Insert" => KeyCode::Insert,
        "PageDown" => KeyCode::PageDown,
        "PageUp" => KeyCode::PageUp,
        "ArrowDown" => KeyCode::ArrowDown,
        "ArrowLeft" => KeyCode::ArrowLeft,
        "ArrowRight" => KeyCode::ArrowRight,
        "ArrowUp" => KeyCode::ArrowUp,
        "NumLock" => KeyCode::NumLock,
        "Numpad0" => KeyCode::Numpad0,
        "Numpad1" => KeyCode::Numpad1,
        "Numpad2" => KeyCode::Numpad2,
        "Numpad3" => KeyCode::Numpad3,
        "Numpad4" => KeyCode::Numpad4,
        "Numpad5" => KeyCode::Numpad5,
        "Numpad6" => KeyCode::Numpad6,
        "Numpad7" => KeyCode::Numpad7,
        "Numpad8" => KeyCode::Numpad8,
        "Numpad9" => KeyCode::Numpad9,
        "NumpadAdd" => KeyCode::NumpadAdd,
        "NumpadBackspace" => KeyCode::NumpadBackspace,
        "NumpadClear" => KeyCode::NumpadClear,
        "NumpadClearEntry" => KeyCode::NumpadClearEntry,
        "NumpadComma" => KeyCode::NumpadComma,
        "NumpadDecimal" => KeyCode::NumpadDecimal,
        "NumpadDivide" => KeyCode::NumpadDivide,
        "NumpadEnter" => KeyCode::NumpadEnter,
        "NumpadEqual" => KeyCode::NumpadEqual,
        "NumpadHash" => KeyCode::NumpadHash,
        "NumpadMemoryAdd" => KeyCode::NumpadMemoryAdd,
        "NumpadMemoryClear" => KeyCode::NumpadMemoryClear,
        "NumpadMemoryRecall" => KeyCode::NumpadMemoryRecall,
        "NumpadMemoryStore" => KeyCode::NumpadMemoryStore,
        "NumpadMemorySubtract" => KeyCode::NumpadMemorySubtract,
        "NumpadMultiply" => KeyCode::NumpadMultiply,
        "NumpadParenLeft" => KeyCode::NumpadParenLeft,
        "NumpadParenRight" => KeyCode::NumpadParenRight,
        "NumpadStar" => KeyCode::NumpadStar,
        "NumpadSubtract" => KeyCode::NumpadSubtract,
        "Escape" => KeyCode::Escape,
        "Fn" => KeyCode::Fn,
        "FnLock" => KeyCode::FnLock,
        _ => return None,
    })
}

/// Gamepad buttons, in `VALID_GAMEPAD_BUTTONS` order, for live sampling.
const GAMEPAD_BUTTONS: [(GamepadButton, &str); 19] = [
    (GamepadButton::South, "South"),
    (GamepadButton::East, "East"),
    (GamepadButton::North, "North"),
    (GamepadButton::West, "West"),
    (GamepadButton::C, "C"),
    (GamepadButton::Z, "Z"),
    (GamepadButton::LeftTrigger, "LeftTrigger"),
    (GamepadButton::LeftTrigger2, "LeftTrigger2"),
    (GamepadButton::RightTrigger, "RightTrigger"),
    (GamepadButton::RightTrigger2, "RightTrigger2"),
    (GamepadButton::Select, "Select"),
    (GamepadButton::Start, "Start"),
    (GamepadButton::Mode, "Mode"),
    (GamepadButton::LeftThumb, "LeftThumb"),
    (GamepadButton::RightThumb, "RightThumb"),
    (GamepadButton::DPadUp, "DPadUp"),
    (GamepadButton::DPadDown, "DPadDown"),
    (GamepadButton::DPadLeft, "DPadLeft"),
    (GamepadButton::DPadRight, "DPadRight"),
];

/// Gamepad axes, in `VALID_GAMEPAD_AXES` order, for live sampling.
const GAMEPAD_AXES: [(GamepadAxis, &str); 6] = [
    (GamepadAxis::LeftStickX, "LeftStickX"),
    (GamepadAxis::LeftStickY, "LeftStickY"),
    (GamepadAxis::LeftZ, "LeftZ"),
    (GamepadAxis::RightStickX, "RightStickX"),
    (GamepadAxis::RightStickY, "RightStickY"),
    (GamepadAxis::RightZ, "RightZ"),
];

// ---------------------------------------------------------------------------
// Seeded RNG (SplitMix64 — the same generator `scene_file` uses for kit
// placement; the engine's ONLY randomness, seeded from the scene seed)
// ---------------------------------------------------------------------------

/// Deterministic RNG. The state advances only when a behaviour action
/// draws from it (`set_state_random`); the draw order is the behaviour
/// evaluation order, so a run is a pure function of (scene, seed,
/// input log).
#[derive(Resource, Debug)]
pub struct SeededRng(pub u64);

impl SeededRng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform draw in [0, 1).
    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }

    /// Uniform draw in [min, max].
    pub fn range(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.next_f32()
    }
}

// ---------------------------------------------------------------------------
// Runtime resources
// ---------------------------------------------------------------------------

/// The current tick's sampled input, in `SimulatedInput` shape: the
/// same buffer TOML events, replayed logs and live sampling all feed.
/// `events` is this tick's events in order (the input log records
/// exactly this list per tick); held sets and `axes` are the persistent
/// state those events build up (axis values persist until changed).
#[derive(Resource, Debug, Default)]
pub struct SimulatedInput {
    pub tick: u32,
    pub events: Vec<InputEventKind>,
    pub held_keys: BTreeSet<String>,
    pub held_buttons: BTreeSet<String>,
    pub held_gamepad_buttons: BTreeSet<String>,
    /// Current axis values AFTER dead-zone + curve shaping, keyed by
    /// declared axis name — or `gamepad:<Axis>` for live gamepad axes.
    pub axes: BTreeMap<String, f32>,
    /// Last normalized mouse position (0..1, 0..1), if any was seen.
    pub mouse: Option<(f32, f32)>,
    /// This tick's normalized mouse-motion delta (0, 0 when none).
    pub mouse_delta: (f32, f32),
}

/// Declared gameplay state values (the `[state]` table's initial
/// values, mutated by behaviours at runtime).
#[derive(Resource, Debug, Clone)]
pub struct GameStateValues(pub BTreeMap<String, f32>);

/// Zones, in file order (the `[[zone]]` tables).
#[derive(Resource, Debug, Clone)]
pub struct GameZones(pub Vec<Zone>);

/// Behaviours, in file (evaluation) order.
#[derive(Resource, Debug, Clone)]
pub struct GameBehaviours(pub Vec<Behaviour>);

/// Shape templates a `spawn` action may instantiate, by name.
#[derive(Resource, Debug, Clone)]
pub struct GameSpawnTemplates(pub BTreeMap<String, SpawnTemplate>);

/// Zone inside/outside state, by zone name.
#[derive(Resource, Debug, Default)]
pub struct ZoneStates {
    pub inside: BTreeMap<String, bool>,
    /// Loop 14 (§5.2): the last EMITTED inside-value for this zone:
    /// an `enter` sets it true, an `exit` sets it false; at tick 0
    /// it stays false even when `inside` is true — that gap IS the
    /// deferral (tick 0 is the setup tick, no transition is emitted).
    /// NOT a latch: it is overwritten on every emitted transition.
    /// Initialised false for every zone alongside `inside` in
    /// `insert_game_resources`; read by `build_snapshot` (snapshot
    /// v2 `zones_delivered`) and restored by `setup_gameplay`'s
    /// restore branch.
    pub delivered: BTreeMap<String, bool>,
}

/// Zone transitions that fired on the CURRENT tick (cleared at the
/// start of every fixed step in `sample_input`, filled by
/// `update_zones`, read by `evaluate_behaviours`).
#[derive(Resource, Debug, Default)]
pub struct ZoneTransitions {
    pub transitions: Vec<(String, ZoneEdge)>,
}

/// Behaviour names that fired on the CURRENT tick (same lifecycle as
/// `ZoneTransitions`; recorded into the state trace).
#[derive(Resource, Debug, Default)]
pub struct BehaviourFired(pub Vec<String>);

/// One deterministic audio trigger: which sound, at which tick, at
/// which volume/pan. This LOG is the pinned artefact — playback is
/// team 4's windowed work and never runs in headless mode.
/// Renamed in loop 14 (was `AudioTrigger`): `src/audio.rs` declares
/// a different `AudioTrigger` (the scene-declared trigger), and the
/// two shapes collided by name.
#[derive(Debug, Clone, Serialize)]
pub struct StateTraceAudioTrigger {
    pub tick: u32,
    pub clip: String,
    pub volume: f32,
    pub pan: f32,
}

/// The audio trigger log (whole run).
#[derive(Resource, Debug, Default)]
pub struct AudioTriggerLog(pub Vec<StateTraceAudioTrigger>);

/// One emitted gameplay event.
#[derive(Debug, Clone, Serialize)]
pub struct LoggedEvent {
    pub tick: u32,
    pub event: String,
}

/// The emitted-event log (whole run).
#[derive(Resource, Debug, Default)]
pub struct EventLog(pub Vec<LoggedEvent>);

/// One tick of the input log: the tick plus the exact events
/// `SimulatedInput` held for it (raw TOML/live values, before axis
/// shaping — shaping is a pure function of the event + settings, so
/// replaying the raw events reproduces the run exactly).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogTick {
    pub tick: u32,
    pub events: Vec<InputEventKind>,
}

/// The input log (whole run): tick → events. First-class headless-run
/// output; replaying it must reproduce the run exactly.
#[derive(Resource, Debug, Default)]
pub struct InputLog {
    pub entries: Vec<LogTick>,
    pub last_tick: Option<u32>,
}

/// One tick of the state trace.
#[derive(Debug, Clone, Serialize)]
pub struct TraceEntry {
    pub tick: u32,
    /// Player position after simulation for this tick (`None` when
    /// the scene has no input player, or it was despawned).
    pub player_position: Option<[f32; 3]>,
    /// Gameplay state values after simulation for this tick.
    pub state: BTreeMap<String, f32>,
    /// Zone inside/outside state after simulation for this tick.
    pub zones: BTreeMap<String, bool>,
    /// This tick's input events (same list as the input log).
    pub input: Vec<InputEventKind>,
    /// Behaviours that fired on this tick.
    pub behaviours_fired: Vec<String>,
    /// Audio triggers fired on this tick.
    pub audio_triggers: Vec<StateTraceAudioTrigger>,
    /// Gameplay events emitted on this tick.
    pub events: Vec<String>,
    /// Gameplay health after simulation for this tick (`None` when the
    /// scene has no [gameplay] table — field skipped in JSON when empty).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub health: BTreeMap<String, f32>,
    /// Gameplay state-machine states after simulation for this tick
    /// (same skip rule as `health`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub machine_state: BTreeMap<String, String>,
    /// Loop 13 (wave): controller velocity after simulation for this
    /// tick (`None` when the scene has no `[character]` table).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character_velocity: Option<[f32; 3]>,
    /// Loop 13 (wave): controller grounded flag after simulation
    /// for this tick (`None` when the scene has no `[character]`
    /// table).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character_grounded: Option<bool>,
    /// Loop 13 (wave): mouse-look yaw/pitch in degrees after
    /// simulation for this tick (`None` when `[input] mouse_look`
    /// is false).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mouse_look: Option<[f32; 2]>,
}

/// The per-tick state trace (whole run): positions, state, zones,
/// input, firings, triggers, events. The primary determinism gate
/// for simulation (hashed and compared across runs).
#[derive(Resource, Debug, Default)]
pub struct StateTrace {
    pub entries: Vec<TraceEntry>,
    pub last_tick: Option<u32>,
}

/// Accumulated player displacement from axis motion (x/z). The
/// timeline writes the player's base position every tick; the offset
/// is ADDED to it, never stored in the transform, so the two never
/// fight (the offset is the only state axis motion keeps).
#[derive(Resource, Debug, Default)]
pub struct PlayerOffset(pub Vec3);

/// Jump state: whether a jump is in flight and the tick it started
/// on. The jump height is a parabola over `jump_ticks`, computed from
/// the tick — never from wall-clock time.
#[derive(Resource, Debug, Default)]
pub struct JumpState {
    pub active: bool,
    pub start_tick: u32,
}

/// The player's authored (setup) position, for scenes with no
/// translation track for the player.
#[derive(Resource, Debug)]
pub struct PlayerHome(pub Vec3);

// ---------------------------------------------------------------------------
// Loop 13 (wave): kinematic character controller + mouse-look
// ---------------------------------------------------------------------------

/// The controller's runtime state: the player AABB centre, its
/// velocity (x/z are re-derived from the axes every tick; y persists
/// across ticks under gravity), and whether the last step landed on
/// something. Pure gameplay logic — no Avian component, no physics
/// clock — so it steps identically in `director run` whether or not
/// the scene has a `[physics]` table.
#[derive(Resource, Debug)]
pub struct CharacterState {
    pub position: Vec3,
    pub velocity: Vec3,
    pub grounded: bool,
}

/// One static collider for the kinematic controller: the world-space
/// AABB (cuboid / capsule / cylinder-as-bounding-AABB) or sphere
/// (ball), in scene-file order. Built once at setup from the
/// resolved scene — plain data, no Avian query at runtime.
#[derive(Resource, Debug, Clone)]
pub struct StaticColliders(pub Vec<StaticCollider>);

/// One static collider, in the controller's collision set.
#[derive(Clone, Debug)]
pub struct StaticCollider {
    pub shape: StaticColliderShape,
}

/// The shape the controller resolves against: an axis-aligned box,
/// or a sphere (ball colliders only).
#[derive(Clone, Debug)]
pub enum StaticColliderShape {
    Aabb { min: Vec3, max: Vec3 },
    Ball { center: Vec3, radius: f32 },
}

/// Build the controller's collision set from the resolved scene:
/// static, non-sensor colliders only, in file order, excluding the
/// controller player itself (the controller owns that transform).
/// Cuboid: exact AABB. Capsule: bounding AABB (radius on x/z, half
/// length + radius on y). Cylinder: bounding AABB. Ball: sphere
/// (uniform scale is enforced in `resolve_character`).
pub fn build_static_colliders(parsed: &ParsedScene) -> Vec<StaticCollider> {
    let player = parsed
        .character
        .as_ref()
        .map(|c| c.player.as_str());
    let mut out = Vec::new();
    for e in &parsed.entities {
        let Some(collider) = &e.collider else {
            continue;
        };
        let Some(body) = &e.rigid_body else {
            continue;
        };
        if body.kind != RigidBodyKind::Static || collider.sensor {
            continue;
        }
        if Some(e.name.as_str()) == player {
            continue;
        }
        let center = Vec3::from_array(e.position);
        let s = e.scale;
        let shape = match collider.shape {
            ColliderShape::Cuboid => {
                let half = Vec3::new(
                    collider.size[0] / 2.0 * s[0],
                    collider.size[1] / 2.0 * s[1],
                    collider.size[2] / 2.0 * s[2],
                );
                StaticColliderShape::Aabb {
                    min: center - half,
                    max: center + half,
                }
            }
            ColliderShape::Capsule => {
                let r = collider.size[0];
                let half = Vec3::new(
                    r * s[0],
                    (collider.size[1] / 2.0 + r) * s[1],
                    r * s[2],
                );
                StaticColliderShape::Aabb {
                    min: center - half,
                    max: center + half,
                }
            }
            ColliderShape::Cylinder => {
                let r = collider.size[0];
                let half = Vec3::new(
                    r * s[0],
                    collider.size[1] / 2.0 * s[1],
                    r * s[2],
                );
                StaticColliderShape::Aabb {
                    min: center - half,
                    max: center + half,
                }
            }
            ColliderShape::Ball => StaticColliderShape::Ball {
                center,
                radius: collider.size[0] * s[0],
            },
        };
        out.push(StaticCollider { shape });
    }
    out
}

/// Whether two AABBs (min/max, world space) overlap. Strict
/// inequalities: touching faces do not count (a player standing
/// exactly on a surface must not be pushed).
fn aabb_overlaps(min_a: [f32; 3], max_a: [f32; 3], min_b: [f32; 3], max_b: [f32; 3]) -> bool {
    min_a[0] < max_b[0]
        && min_b[0] < max_a[0]
        && min_a[1] < max_b[1]
        && min_b[1] < max_a[1]
        && min_a[2] < max_b[2]
        && min_b[2] < max_a[2]
}

/// Push of the player AABB (centre `pos`, half extents `half`) out
/// of one collider along `axis`, opposite to the move `delta`.
/// `None` when the AABB does not overlap the collider.
fn push_out_of(
    pos: [f32; 3],
    half: [f32; 3],
    c: &StaticCollider,
    axis: usize,
    delta: f32,
) -> Option<f32> {
    let pmin = [pos[0] - half[0], pos[1] - half[1], pos[2] - half[2]];
    let pmax = [pos[0] + half[0], pos[1] + half[1], pos[2] + half[2]];
    match &c.shape {
        StaticColliderShape::Aabb { min, max } => {
            let (bmin, bmax) = (min.to_array(), max.to_array());
            if !aabb_overlaps(pmin, pmax, bmin, bmax) {
                return None;
            }
            // Push out along the moved axis, opposite to the delta:
            // moving +axis exits through the collider's min face,
            // moving -axis through its max face.
            Some(if delta > 0.0 {
                bmin[axis] - half[axis] - pos[axis]
            } else {
                bmax[axis] + half[axis] - pos[axis]
            })
        }
        StaticColliderShape::Ball { center, radius } => {
            let center = center.to_array();
            // Closest point on the player AABB to the sphere centre.
            let closest = [
                center[0].clamp(pmin[0], pmax[0]),
                center[1].clamp(pmin[1], pmax[1]),
                center[2].clamp(pmin[2], pmax[2]),
            ];
            let d = [
                center[0] - closest[0],
                center[1] - closest[1],
                center[2] - closest[2],
            ];
            let dist2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if dist2 >= radius * radius {
                return None;
            }
            let dist = dist2.sqrt();
            if dist > 1e-6 {
                // Push the player away from the sphere, axis
                // component only.
                Some(-(radius - dist) * d[axis] / dist)
            } else {
                // Sphere centre inside the player AABB: separate
                // along this axis toward the nearer face.
                let to_min = center[axis] - pmin[axis];
                let to_max = pmax[axis] - center[axis];
                Some(if to_min <= to_max {
                    radius + to_min
                } else {
                    -(radius + to_max)
                })
            }
        }
    }
}

/// Resolve the player AABB (centre `pos`, half extents `half`)
/// against the static colliders after a move along `axis` by
/// `delta`. Returns the resolved centre and the total push along
/// the axis (0.0 when nothing overlapped). Colliders are tested in
/// scene-file order; after a push the test restarts from the first
/// collider — a push out of one collider can push into another.
/// The restart loop is bounded (8) so a pathological scene
/// terminates; the residual overlap, if any, is re-resolved next
/// tick. Deterministic: fixed bound, fixed order.
fn resolve_axis(
    pos: [f32; 3],
    half: [f32; 3],
    colliders: &[StaticCollider],
    axis: usize,
    delta: f32,
) -> ([f32; 3], f32) {
    let mut pos = pos;
    let mut total_push = 0.0f32;
    for _ in 0..8 {
        let mut any = false;
        for c in colliders {
            if let Some(push) = push_out_of(pos, half, c, axis, delta) {
                pos[axis] += push;
                total_push += push;
                any = true;
                break;
            }
        }
        if !any {
            break;
        }
    }
    (pos, total_push)
}

/// Accumulated mouse-look state: the last mouse position seen (the
/// baseline for per-tick deltas) and the accumulated yaw/pitch in
/// degrees. A pure function of the mouse-position event sequence.
#[derive(Resource, Debug, Default)]
pub struct MouseLookState {
    pub last: Option<(f32, f32)>,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
}

/// Fixed-step configuration: the spiral-of-death cap (windowed only)
/// and the lag counter. Headless runs step exactly once per update
/// and can never lag (their `Time` is `FixedTimesteps(1)`).
#[derive(Resource, Debug)]
pub struct FixedStepConfig {
    pub max_steps_per_frame: u32,
    pub lag_frames: u32,
}

/// Replayed input (`--replay`): per-tick events from an input log,
/// replacing the scene's own `[input]` events. `None` = no replay.
#[derive(Resource, Debug, Default)]
pub struct ReplayInput(pub Option<BTreeMap<u32, Vec<InputEventKind>>>);

/// Live input queued by `capture_live_input` (PreUpdate, windowed
/// only) for `sample_input` (FixedPreUpdate) to drain once per fixed
/// tick — so a live event is attributed to exactly one tick even when
/// a frame runs zero or several fixed steps.
#[derive(Resource, Debug, Default)]
pub struct LiveInputQueue {
    pub events: Vec<InputEventKind>,
    pub last_mouse: Option<(f32, f32)>,
    pub last_gamepad_axes: BTreeMap<String, f32>,
}

/// Live mouse-motion delta accumulated since the last fixed tick
/// (normalized by window size; drained once per fixed tick).
#[derive(Resource, Debug, Default)]
pub struct LiveMouseDelta(pub Vec2);

/// Spawn requests queued by `evaluate_behaviours` for
/// `execute_spawns` (same fixed step, after evaluation).
#[derive(Resource, Debug, Default)]
pub struct SpawnRequests(pub Vec<SpawnRequest>);

/// One pending spawn: template + instance name + position.
#[derive(Debug, Clone)]
pub struct SpawnRequest {
    pub template: String,
    pub name: String,
    pub position: [f32; 3],
}

/// Exit after this many fixed ticks (windowed `--frames`; `None` =
/// run until the window closes).
#[derive(Resource, Debug)]
pub struct RunExitAfter(pub Option<u32>);

/// Where a run writes its files (windowed exit log; headless uses
/// `RenderJob.out_dir` for the same purpose).
#[derive(Resource, Debug)]
pub struct RunFiles {
    pub out_dir: PathBuf,
    pub scene_name: String,
}

/// A replayed input log, as loaded by the CLI (`--replay`).
pub struct ReplayLog {
    /// Canonical path (recorded in the manifest).
    pub path: String,
    /// SHA-256 of the log file's bytes (recorded in the manifest).
    pub hash: String,
    /// Per-tick events, in tick order.
    pub ticks: Vec<(u32, Vec<InputEventKind>)>,
}

/// Setup for a `director run` (headless or windowed). Passed to
/// `run_unified` for headless runs; the windowed builder takes the
/// same struct.
pub struct GameSetup {
    /// Replay log, when `--replay` was given.
    pub replay: Option<ReplayLog>,
    /// Spiral-of-death cap, windowed only (default 5).
    pub max_steps_per_frame: u32,
    /// Windowed only: exit after this many fixed ticks.
    pub windowed_frames: Option<u32>,
    /// Windowed physics trace destination; `None` = no windowed
    /// physics trace. Headless runs keep passing `None` here (their
    /// trace travels via `RenderConfig.trace_path`).
    pub trace_path: Option<PathBuf>,
    /// Scene label for the input-log / state-trace headers: the
    /// scene file path as given on the command line.
    pub scene_label: String,
}

// ---------------------------------------------------------------------------
// Input-log / state-trace file formats
// ---------------------------------------------------------------------------

/// `input-log.json`: the format string is the version. `scene` is the
/// scene file path as given; `seed` is the scene's declared seed.
#[derive(Serialize, Deserialize)]
pub struct InputLogFile {
    pub format: String,
    pub scene: String,
    pub seed: Option<u64>,
    pub ticks: Vec<LogTick>,
}

/// `state-trace.json`: the format string is the version.
#[derive(Serialize)]
pub struct StateTraceFile {
    pub format: String,
    pub scene: String,
    pub seed: Option<u64>,
    pub ticks: Vec<TraceEntry>,
}

/// Round to 6 decimal places (the spike's stated rounding rule for
/// state traces) and normalize -0.0 to 0.0, so the trace is stable.
fn round6(v: f32) -> f32 {
    let r = (v * 1e6).round() / 1e6;
    if r == 0.0 {
        0.0
    } else {
        r
    }
}

fn round6_vec3(v: Vec3) -> [f32; 3] {
    [round6(v.x), round6(v.y), round6(v.z)]
}

/// Serialize the input log to pretty JSON (deterministic: entries are
/// in tick order, events in tick order).
pub fn serialize_input_log(scene: &str, seed: Option<u64>, entries: &[LogTick]) -> String {
    serde_json::to_string_pretty(&InputLogFile {
        format: "director-input-log-v1".to_string(),
        scene: scene.to_string(),
        seed,
        ticks: entries.to_vec(),
    })
    .expect("input log serializes")
}

/// Serialize the state trace to pretty JSON.
pub fn serialize_state_trace(
    scene: &str,
    seed: Option<u64>,
    entries: &[TraceEntry],
) -> String {
    serde_json::to_string_pretty(&StateTraceFile {
        format: "director-state-trace-v1".to_string(),
        scene: scene.to_string(),
        seed,
        ticks: entries.to_vec(),
    })
    .expect("state trace serializes")
}

/// Parse an input-log file back into per-tick events (the `--replay`
/// path). Errors name the problem; the CLI exits non-zero on them.
pub fn parse_input_log(text: &str, source: &str) -> Result<Vec<(u32, Vec<InputEventKind>)>, String> {
    let file: InputLogFile = serde_json::from_str(text)
        .map_err(|e| format!("{source}: invalid input log JSON: {e}"))?;
    if file.format != "director-input-log-v1" {
        return Err(format!(
            "{source}: unsupported input log format {:?} (want \"director-input-log-v1\")",
            file.format
        ));
    }
    let mut ticks: Vec<(u32, Vec<InputEventKind>)> = file
        .ticks
        .into_iter()
        .map(|t| (t.tick, t.events))
        .collect();
    ticks.sort_by_key(|(t, _)| *t);
    Ok(ticks)
}

use crate::material::{EntityMaterial, MaterialTextures};
use crate::scene_file::{setup_scene_file, SceneFileData};
use crate::style::style_by_name;
use bevy::app::Last;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_all_map() {
        // The TOML vocabulary and the live mapping must stay in sync:
        // every name `scene_file` accepts must map to a `KeyCode`.
        for name in VALID_KEY_NAMES.iter().copied() {
            assert!(
                key_name_to_code(name).is_some(),
                "key {name:?} is in VALID_KEY_NAMES but has no KeyCode mapping"
            );
        }
    }

    #[test]
    fn splitmix_is_deterministic() {
        let mut a = SeededRng(42);
        let mut b = SeededRng(42);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let mut c = SeededRng(43);
        assert_ne!(a.next_u64(), c.next_u64());
    }
}

// ---------------------------------------------------------------------------
// Axis shaping (dead zone + curve — declared TOML parameters)
// ---------------------------------------------------------------------------

/// Shape a raw axis value: values inside the dead zone read as 0,
/// values outside are rescaled to [0, 1] (linear) or smoothed
/// (smoothstep) before rescaling. A pure function of (value, settings)
/// — replaying the raw event reproduces the shaped value exactly.
fn shape_axis(raw: f32, dead_zone: f32, curve: AxisCurve) -> f32 {
    let sign = raw.signum();
    let mag = raw.abs();
    if mag <= dead_zone {
        return 0.0;
    }
    let t = (mag - dead_zone) / (1.0 - dead_zone);
    let shaped = match curve {
        AxisCurve::Linear => t,
        AxisCurve::Smoothstep => t * t * (3.0 - 2.0 * t),
    };
    sign * shaped
}

/// Apply one input event to the persistent held state.
fn apply_input_event(input: &mut SimulatedInput, event: &InputEventKind, settings: &InputSettings) {
    match event {
        InputEventKind::Key { key, action } => match action {
            PressAction::Press => {
                input.held_keys.insert(key.clone());
            }
            PressAction::Release => {
                input.held_keys.remove(key);
            }
        },
        InputEventKind::Button { button, action } => match action {
            PressAction::Press => {
                input.held_buttons.insert(button.clone());
            }
            PressAction::Release => {
                input.held_buttons.remove(button);
            }
        },
        InputEventKind::Axis { axis, value } => {
            input
                .axes
                .insert(axis.clone(), shape_axis(*value, settings.dead_zone, settings.axis_curve));
        }
        InputEventKind::Mouse { x, y } => {
            input.mouse = Some((*x, *y));
        }
        InputEventKind::GamepadButton { button, action } => match action {
            PressAction::Press => {
                input.held_gamepad_buttons.insert(button.clone());
            }
            PressAction::Release => {
                input.held_gamepad_buttons.remove(button);
            }
        },
        InputEventKind::GamepadAxis { axis, value } => {
            // Live gamepad axes are keyed `gamepad:<Axis>` — they are
            // visible in the input log and held state, and a behaviour
            // axis condition may reference them by that name (loop 13)
            // as well as a declared `[input]` axis.
            let name = format!("gamepad:{axis}");
            input.axes.insert(
                name,
                shape_axis(*value, settings.dead_zone, settings.axis_curve),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Systems
// ---------------------------------------------------------------------------

/// Whether the first fixed step has run (windowed only — see
/// `advance_fixed_tick`): the first step must simulate tick 0, not
/// advance past it.
#[derive(Resource, Debug, Default)]
pub struct TickStarted(pub bool);

/// Advance `FrameTick` once per fixed step. Headless: only once
/// capture has started (`RenderJob.capturing`) — during pre-roll the
/// tick stays frozen at the range start, exactly like `director
/// render`, so the saved frame for tick N holds tick-N content on
/// both paths. Windowed (no `RenderJob`): always advance — EXCEPT
/// the very first fixed step, which simulates tick 0: without the
/// `TickStarted` guard the first step would advance 0 -> 1 before
/// anything records tick 0, and the windowed input log would start
/// at tick 1 (the headless path gets tick 0 free from pre-roll,
/// where the tick stays frozen while the trace records it).
pub fn advance_fixed_tick(
    mut tick: ResMut<FrameTick>,
    job: Option<Res<RenderJob>>,
    mut started: ResMut<TickStarted>,
) {
    match job {
        Some(job) => {
            if job.capturing {
                tick.0 += 1;
            }
        }
        None => {
            if started.0 {
                tick.0 += 1;
            } else {
                started.0 = true;
            }
        }
    }
}

/// Sample this tick's input into `SimulatedInput` (FixedPreUpdate).
/// Sources, in order: the replay log (`--replay` replaces the
/// scene's own events), the scene's TOML events for this tick, and
/// the live queue drained from `capture_live_input` (windowed only).
/// Also clears the per-tick transient resources (`ZoneTransitions`,
/// `BehaviourFired`) that `update_zones` / `evaluate_behaviours`
/// fill during this step, and re-emits a press for each still-held
/// key when `key_repeat` is declared.
pub fn sample_input(
    tick: Res<FrameTick>,
    settings: Res<InputSettings>,
    replay: Res<ReplayInput>,
    mut live_queue: ResMut<LiveInputQueue>,
    mut live_delta: ResMut<LiveMouseDelta>,
    mut input: ResMut<SimulatedInput>,
    mut transitions: ResMut<ZoneTransitions>,
    mut fired: ResMut<BehaviourFired>,
) {
    transitions.transitions.clear();
    fired.0.clear();
    let tick = tick.0;
    input.tick = tick;
    input.mouse_delta = (0.0, 0.0);
    let mut events: Vec<InputEventKind> = Vec::new();
    match &replay.0 {
        Some(map) => {
            if let Some(evs) = map.get(&tick) {
                events.extend(evs.iter().cloned());
            }
        }
        None => {
            for e in settings.events.iter().filter(|e| e.tick == tick) {
                events.push(e.kind.clone());
            }
        }
    }
    events.extend(live_queue.events.drain(..));
    let delta = live_delta.0;
    live_delta.0 = Vec2::ZERO;
    if delta != Vec2::ZERO {
        input.mouse_delta = (delta.x, delta.y);
    }
    // Keys held BEFORE this tick's events: the repeat source (a key
    // pressed or released this tick does not repeat yet).
    let held_before: Vec<String> = input.held_keys.iter().cloned().collect();
    for ev in &events {
        apply_input_event(&mut input, ev, &settings);
    }
    if settings.key_repeat {
        for key in held_before {
            if input.held_keys.contains(&key) {
                events.push(InputEventKind::Key {
                    key,
                    action: PressAction::Press,
                });
            }
        }
    }
    input.events = events;
}

/// Capture live input (PreUpdate, windowed only). `ButtonInput`
/// just_pressed/just_released state is per Main frame, so it is
/// captured here — before `run_fixed_main_schedule` — and queued;
/// `sample_input` drains the queue once per fixed tick, so a live
/// event is attributed to exactly one tick even when a frame runs
/// zero or several fixed steps. Mouse position is normalized by
/// window size (never pixels); motion is normalized the same way.
/// Live gamepad axes pass through Bevy's default `GamepadSettings`
/// dead zone first, then the declared TOML dead zone — both are
/// fixed thresholds, so the mapping stays deterministic.
pub fn capture_live_input(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    gamepads: Query<&Gamepad>,
    mouse_motion: Res<AccumulatedMouseMotion>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut queue: ResMut<LiveInputQueue>,
    mut live_delta: ResMut<LiveMouseDelta>,
) {
    for name in VALID_KEY_NAMES.iter().copied() {
        let Some(code) = key_name_to_code(name) else {
            continue;
        };
        if keys.just_pressed(code) {
            queue.events.push(InputEventKind::Key {
                key: name.to_string(),
                action: PressAction::Press,
            });
        }
        if keys.just_released(code) {
            queue.events.push(InputEventKind::Key {
                key: name.to_string(),
                action: PressAction::Release,
            });
        }
    }
    for (button, name) in [
        (MouseButton::Left, "Left"),
        (MouseButton::Right, "Right"),
        (MouseButton::Middle, "Middle"),
    ] {
        if mouse_buttons.just_pressed(button) {
            queue.events.push(InputEventKind::Button {
                button: name.to_string(),
                action: PressAction::Press,
            });
        }
        if mouse_buttons.just_released(button) {
            queue.events.push(InputEventKind::Button {
                button: name.to_string(),
                action: PressAction::Release,
            });
        }
    }
    if let Ok(window) = windows.single() {
        if let Some(pos) = window.cursor_position() {
            let (w, h) = (window.width(), window.height());
            if w > 0.0 && h > 0.0 {
                let norm = (pos.x / w, pos.y / h);
                if queue.last_mouse != Some(norm) {
                    queue.last_mouse = Some(norm);
                    queue.events.push(InputEventKind::Mouse { x: norm.0, y: norm.1 });
                }
            }
        }
        let d = mouse_motion.delta;
        if d != Vec2::ZERO && window.width() > 0.0 && window.height() > 0.0 {
            live_delta.0 += Vec2::new(d.x / window.width(), d.y / window.height());
        }
    }
    // Bevy 0.20 has no global gamepad input resources: each connected
    // pad is a `Gamepad` component (queried here), with per-pad
    // `just_pressed` / `just_released` / `get(axis)`. With no hardware
    // the query is empty and this is a no-op — never a missing-resource
    // panic (the old code read `Res<ButtonInput<GamepadButton>>` /
    // `Res<Axis<GamepadAxis>>`, which do not exist in 0.20 at all).
    for pad in &gamepads {
        for (button, name) in GAMEPAD_BUTTONS {
            if pad.just_pressed(button) {
                queue.events.push(InputEventKind::GamepadButton {
                    button: name.to_string(),
                    action: PressAction::Press,
                });
            }
            if pad.just_released(button) {
                queue.events.push(InputEventKind::GamepadButton {
                    button: name.to_string(),
                    action: PressAction::Release,
                });
            }
        }
        for (axis, name) in GAMEPAD_AXES {
            if let Some(v) = pad.get(axis) {
                let prev = queue.last_gamepad_axes.get(name).copied().unwrap_or(0.0);
                if (v - prev).abs() > 0.001 {
                    queue.last_gamepad_axes.insert(name.to_string(), v);
                    queue.events.push(InputEventKind::GamepadAxis {
                        axis: name.to_string(),
                        value: v,
                    });
                }
            }
        }
    }
}

/// Apply input motion to the player (FixedUpdate, after
/// `apply_timeline`). The timeline writes the player's base position
/// every tick; axis motion ACCUMULATES into `PlayerOffset` (x/z) and
/// the jump is a parabola over `jump_ticks` computed from the tick —
/// never from wall-clock time. `Time<Fixed>` supplies the constant
/// dt (1/60 s headless; the fixed timestep value windowed).
pub fn apply_input_motion(
    tick: Res<FrameTick>,
    fixed: Res<Time<Fixed>>,
    settings: Res<InputSettings>,
    input: Res<SimulatedInput>,
    player: Res<crate::timeline::TimelinePlayer>,
    home: Res<PlayerHome>,
    mut offset: ResMut<PlayerOffset>,
    mut jump: ResMut<JumpState>,
    character: Option<Res<CharacterSettings>>,
    mut targets: Query<(&mut Transform, &crate::timeline::TimelineTarget)>,
) {
    let Some(player_name) = &settings.player else {
        return;
    };
    // Loop 13 (wave): a [character] table owns the player — the
    // parabola jump + axis-offset motion never run alongside the
    // controller (see `apply_character_controller`).
    if character.is_some() {
        return;
    }
    let dt = fixed.delta().as_secs_f32();
    if let Some(ax) = &settings.move_x_axis {
        if let Some(v) = input.axes.get(ax) {
            offset.0.x += v * settings.move_speed * dt;
        }
    }
    if let Some(az) = &settings.move_z_axis {
        if let Some(v) = input.axes.get(az) {
            offset.0.z += v * settings.move_speed * dt;
        }
    }
    let jump_pressed = jump_pressed_this_tick(&input, &settings);
    if jump_pressed && !jump.active {
        jump.active = true;
        jump.start_tick = tick.0;
    }
    let mut jump_y = 0.0;
    if jump.active {
        let u = (tick.0 - jump.start_tick) as f32 / settings.jump_ticks as f32;
        if u >= 1.0 {
            jump.active = false;
        } else {
            jump_y = settings.jump_height * 4.0 * u * (1.0 - u);
        }
    }
    // Base = the player's timeline translation track for this tick,
    // else the authored position.
    let base = player
        .timeline
        .tracks
        .iter()
        .find(|t| t.kind == TrackKind::Translation && t.target == *player_name)
        .and_then(|t| t.sample_vec3(tick.0))
        .unwrap_or(home.0);
    for (mut transform, name) in targets.iter_mut() {
        if name.0 == *player_name {
            transform.translation =
                base + Vec3::new(offset.0.x, jump_y, offset.0.z);
        }
    }
}

/// Whether a jump was pressed on THIS tick: the `[input] jump_key`
/// (a keyboard press event) or the `[input] jump_button` (a gamepad
/// button press event). Press-this-tick, not held — holding Space
/// does not re-jump. Shared by the parabola jump and the controller.
fn jump_pressed_this_tick(input: &SimulatedInput, settings: &InputSettings) -> bool {
    input.events.iter().any(|e| match e {
        InputEventKind::Key {
            key,
            action: PressAction::Press,
        } => key == &settings.jump_key,
        InputEventKind::GamepadButton {
            button,
            action: PressAction::Press,
        } => Some(button) == settings.jump_button.as_ref(),
        _ => false,
    })
}

/// The kinematic character controller (loop 13, wave): one fixed
/// step of gravity + axis motion + AABB collision, in the
/// `FixedUpdate` chain after `apply_input_motion` (which returns
/// early when a controller exists).
///
/// Per tick: horizontal velocity comes from the shaped input axes
/// (the axes are re-read every tick, so releasing a stick stops the
/// player); gravity integrates `vy -= g * dt`; a jump pressed while
/// grounded sets `vy = sqrt(2 * g * jump_height)` (the exact
/// velocity that reaches `jump_height` against this gravity).
/// Motion integrates per axis (X, Z, then Y) and each axis resolves
/// against the static colliders before the next runs — sliding falls
/// out of per-axis resolution (a blocked X still moves Z), and
/// `grounded` is set when the Y step pushes the player up out of a
/// collider (landing). There is no step-up: a wall shorter than the
/// player blocks, documented in the spike verdict.
///
/// Pre-roll gate (spike verdict build finding 1): fixed systems run
/// during pre-roll with the tick frozen at 0, and a
/// gravity-integrating controller would fall ~10 ticks before
/// capture starts. The controller steps only once `RenderJob`
/// reports capturing; in windowed mode there is no `RenderJob` and
/// it always steps. With the gate, the tick-0 trace entry is the
/// spawn state and frame 0 is the spawn pose.
pub fn apply_character_controller(
    fixed: Res<Time<Fixed>>,
    job: Option<Res<RenderJob>>,
    settings: Res<InputSettings>,
    input: Res<SimulatedInput>,
    character: Option<Res<CharacterSettings>>,
    colliders: Res<StaticColliders>,
    mut state: ResMut<CharacterState>,
    mut targets: Query<(&mut Transform, &crate::timeline::TimelineTarget)>,
) {
    let Some(cfg) = character else {
        return;
    };
    if let Some(job) = &job {
        if !job.capturing {
            return;
        }
    }
    let dt = fixed.delta().as_secs_f32();
    let mut vx = 0.0f32;
    let mut vz = 0.0f32;
    if let Some(ax) = &settings.move_x_axis {
        if let Some(v) = input.axes.get(ax) {
            vx = *v * settings.move_speed;
        }
    }
    if let Some(az) = &settings.move_z_axis {
        if let Some(v) = input.axes.get(az) {
            vz = *v * settings.move_speed;
        }
    }
    let mut vel = Vec3::new(vx, state.velocity.y, vz);
    vel.y -= cfg.gravity * dt;
    if settings.jump_height > 0.0 && jump_pressed_this_tick(&input, &settings) && state.grounded {
        vel.y = (2.0 * cfg.gravity * settings.jump_height).sqrt();
    }
    let half = cfg.half_extents;
    let mut p = state.position.to_array();
    let dx = vel.x * dt;
    if dx != 0.0 {
        p[0] += dx;
        let (np, push) = resolve_axis(p, half, &colliders.0, 0, dx);
        p = np;
        if push != 0.0 {
            vel.x = 0.0;
        }
    }
    let dz = vel.z * dt;
    if dz != 0.0 {
        p[2] += dz;
        let (np, push) = resolve_axis(p, half, &colliders.0, 2, dz);
        p = np;
        if push != 0.0 {
            vel.z = 0.0;
        }
    }
    let dy = vel.y * dt;
    let mut grounded = false;
    if dy != 0.0 {
        p[1] += dy;
        let (np, push) = resolve_axis(p, half, &colliders.0, 1, dy);
        p = np;
        if push != 0.0 {
            vel.y = 0.0;
            if dy < 0.0 && push > 0.0 {
                grounded = true;
            }
        }
    }
    state.position = Vec3::from_array(p);
    state.velocity = vel;
    state.grounded = grounded;
    for (mut transform, name) in targets.iter_mut() {
        if name.0 == cfg.player {
            transform.translation = state.position;
        }
    }
}

/// Mouse-look (loop 13, wave): per-tick mouse-position deltas
/// accumulate into camera yaw/pitch. The first mouse position seen
/// is the baseline (no delta); later positions add
/// `(x - last_x) * sensitivity` to yaw and `-(y - last_y) *
/// sensitivity` to pitch (moving the mouse up pitches up). Pitch
/// clamps to ±89°; yaw is unbounded. The rotation composes as
/// `Ry(-yaw) * base * Rx(pitch)` — yaw about the world Y axis, pitch
/// about the camera's local X after its base orientation — so a
/// scene with no mouse events keeps its base camera exactly (the
/// system returns early while yaw and pitch are both 0, which also
/// keeps no-event renders bit-identical).
///
/// Same pre-roll gate as the controller: deltas accumulate per
/// fixed step, and pre-roll steps would replay tick 0's delta.
pub fn apply_mouse_look(
    job: Option<Res<RenderJob>>,
    settings: Res<InputSettings>,
    input: Res<SimulatedInput>,
    mut look: ResMut<MouseLookState>,
    mut cameras: Query<&mut Transform, With<TimelineCamera>>,
) {
    if !settings.mouse_look {
        return;
    }
    if let Some(job) = &job {
        if !job.capturing {
            return;
        }
    }
    if let Some((x, y)) = input.mouse {
        if let Some((lx, ly)) = look.last {
            look.yaw_deg += (x - lx) * settings.mouse_look_sensitivity;
            look.pitch_deg += -(y - ly) * settings.mouse_look_sensitivity;
            look.pitch_deg = look.pitch_deg.clamp(-89.0, 89.0);
        }
        look.last = Some((x, y));
    }
    if look.yaw_deg == 0.0 && look.pitch_deg == 0.0 {
        return;
    }
    let yaw = Quat::from_rotation_y((-look.yaw_deg).to_radians());
    let pitch = Quat::from_rotation_x(look.pitch_deg.to_radians());
    for mut transform in cameras.iter_mut() {
        transform.rotation = yaw * transform.rotation * pitch;
    }
}

/// Test every zone against its entity's current position
/// (FixedUpdate, after motion). A transition (enter/exit) is
/// recorded into `ZoneTransitions` for `evaluate_behaviours`; the
/// persistent inside/outside state lives in `ZoneStates`.
pub fn update_zones(
    tick: Res<FrameTick>,
    zones: Res<GameZones>,
    mut states: ResMut<ZoneStates>,
    mut transitions: ResMut<ZoneTransitions>,
    targets: Query<(&Transform, &crate::timeline::TimelineTarget)>,
) {
    for zone in &zones.0 {
        // Missing target: skip THIS zone only (continue = next zone
        // in this for loop). The zone's `inside` keeps its previous
        // value and no transition is emitted for it. (Unchanged
        // behaviour — the asymmetry with step_tick's panic is
        // documented in §2.3, not fixed here.)
        let Some(pos) = targets
            .iter()
            .find(|(_, n)| n.0 == zone.entity)
            .map(|(t, _)| t.translation)
        else {
            continue;
        };
        let inside = match (zone.size, zone.radius) {
            (Some(size), _) => {
                (pos.x - zone.center[0]).abs() <= size[0] / 2.0
                    && (pos.y - zone.center[1]).abs() <= size[1] / 2.0
                    && (pos.z - zone.center[2]).abs() <= size[2] / 2.0
            }
            (None, Some(r)) => pos.distance(Vec3::from_array(zone.center)) <= r,
            // Unreachable: parse time requires exactly one of size/radius.
            (None, None) => false,
        };
        // Tick 0 is the setup tick: record containment in
        // states.inside (the trace truth) but emit NO transition —
        // a transition needs a baseline, and tick 0 IS the baseline.
        states.inside.insert(zone.name.clone(), inside);
        // continue = next zone in this for loop (the insert above
        // already ran, so the trace still records tick-0 containment).
        if tick.0 == 0 {
            continue;
        }
        // From tick 1: emit only against `delivered`, so a
        // spawn-inside zone fires `enter` at tick 1 iff still
        // inside, and an entity that leaves during tick 1 fires
        // neither enter nor exit.
        let delivered = states
            .delivered
            .get(&zone.name)
            .copied()
            .unwrap_or(false);
        if inside != delivered {
            states.delivered.insert(zone.name.clone(), inside);
            transitions.transitions.push((
                zone.name.clone(),
                if inside { ZoneEdge::Enter } else { ZoneEdge::Exit },
            ));
        }
    }
}

/// Does one behaviour condition hold on this tick? Tick 0 is the
/// setup tick — behaviours never evaluate at tick 0 (the guard is in
/// `evaluate_behaviours`).
fn condition_holds(
    cond: &BehaviourCondition,
    tick: u32,
    state: &GameStateValues,
    transitions: &ZoneTransitions,
    input: &SimulatedInput,
) -> bool {
    match cond {
        BehaviourCondition::StateValue {
            state: name,
            op,
            value,
        } => state
            .0
            .get(name)
            .map(|v| op.apply(*v, *value))
            .unwrap_or(false),
        BehaviourCondition::Zone { zone, on } => transitions
            .transitions
            .iter()
            .any(|(z, e)| z == zone && e == on),
        BehaviourCondition::Timer { at, every } => match (at, every) {
            (Some(at), _) => tick == *at,
            (_, Some(every)) => tick % every == 0,
            // Unreachable: parse time requires exactly one of at/every.
            (None, None) => false,
        },
        BehaviourCondition::InputEvent(condition) => match condition {
            InputCondition::Key { key, action } => input.events.iter().any(|e| {
                matches!(e, InputEventKind::Key { key: k, action: a } if k == key && a == action)
            }),
            InputCondition::Button { button, action } => input.events.iter().any(|e| {
                matches!(e, InputEventKind::Button { button: b, action: a } if b == button && a == action)
            }),
            InputCondition::Axis { axis } => input
                .axes
                .get(axis)
                .map(|v| *v != 0.0)
                .unwrap_or(false),
            // Loop 13 (wave): a gamepad button event — the same
            // press/release match as a mouse button, against the
            // gamepad button events in this tick's input.
            InputCondition::GamepadButton { button, action } => input.events.iter().any(|e| {
                matches!(e, InputEventKind::GamepadButton { button: b, action: a } if b == button && a == action)
            }),
            // Loop 13 (wave): a gamepad axis held outside the dead
            // zone. The axis is named `gamepad:<Axis>`, exactly as
            // the gamepad axis events are keyed in the input log.
            InputCondition::GamepadAxis { axis } => input
                .axes
                .get(axis)
                .map(|v| *v != 0.0)
                .unwrap_or(false),
        },
    }
}

/// Evaluate behaviours in file order (FixedUpdate). The behaviour's
/// single condition must hold for its actions to run. Tick 0 never evaluates. Actions
/// run in the order listed: `set_state` / `set_state_random` mutate
/// state, `set_track_value` writes a timeline override (visible to
/// the NEXT tick's `apply_timeline` — the current tick already
/// sampled), `spawn` queues a request for `execute_spawns` (same
/// fixed step, visible in the same frame — loop 13, A2),
/// `despawn` removes the entity via `Commands` (visible in the same
/// frame, not the next — the flush lands before the capture),
/// `fire_audio` and `emit_event` only
/// append to their logs (headless never plays audio).
pub fn evaluate_behaviours(
    tick: Res<FrameTick>,
    behaviours: Res<GameBehaviours>,
    mut state: ResMut<GameStateValues>,
    transitions: Res<ZoneTransitions>,
    input: Res<SimulatedInput>,
    mut overrides: ResMut<TrackOverrides>,
    mut rng: ResMut<SeededRng>,
    mut audio: ResMut<AudioTriggerLog>,
    mut events: ResMut<EventLog>,
    mut fired: ResMut<BehaviourFired>,
    mut spawns: ResMut<SpawnRequests>,
    mut commands: Commands,
    targets: Query<(Entity, &crate::timeline::TimelineTarget)>,
) {
    let tick = tick.0;
    if tick == 0 {
        return;
    }
    for behaviour in &behaviours.0 {
        if !condition_holds(&behaviour.condition, tick, &state, &transitions, &input) {
            continue;
        }
        fired.0.push(behaviour.name.clone());
        for action in &behaviour.actions {
            match action {
                BehaviourAction::SetState { state: name, value } => {
                    state.0.insert(name.clone(), *value);
                }
                BehaviourAction::SetStateRandom {
                    state: name,
                    min,
                    max,
                } => {
                    let v = rng.range(*min, *max);
                    state.0.insert(name.clone(), v);
                }
                BehaviourAction::SetTrackValue { track, value } => {
                    overrides.0.insert(track.clone(), value.clone());
                }
                BehaviourAction::Spawn {
                    template,
                    name,
                    position,
                } => {
                    spawns.0.push(SpawnRequest {
                        template: template.clone(),
                        name: name.clone(),
                        position: *position,
                    });
                }
                BehaviourAction::Despawn { entity } => {
                    for (ent, name) in targets.iter() {
                        if name.0 == *entity {
                            commands.entity(ent).despawn();
                        }
                    }
                }
                BehaviourAction::FireAudio { clip, volume, pan } => {
                    audio.0.push(StateTraceAudioTrigger {
                        tick,
                        clip: clip.clone(),
                        volume: *volume,
                        pan: *pan,
                    });
                }
                BehaviourAction::EmitEvent { event } => {
                    events.0.push(LoggedEvent {
                        tick,
                        event: event.clone(),
                    });
                }
            }
        }
    }
}

/// Execute queued spawns (FixedUpdate, after `evaluate_behaviours`).
/// The mesh construction mirrors `setup_scene_file` exactly — same
/// primitives, same disc rotation (`user_rot * -PI/2` about X), same
/// plane half-extents — so a spawned entity renders identically to
/// an authored one. A spawned entity carries a `TimelineTarget(name)`
/// so zones and behaviours can see it, but no timeline track can
/// target it (tracks are validated against parse-time entities).
/// The `Commands` flush lands after `FixedMain`, before the frame
/// capture in `Update`, so a spawn fired on tick T renders in frame
/// T — the SAME tick, not T+1 (loop 13, A2: measured against a
/// no-spawn control scene — frame 8 differs, frame 7 identical; the
/// loop-12 "NEXT tick" note was wrong, see `docs/mechanisms.md`
/// §17 (behaviours)).
pub fn execute_spawns(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    mut toon_materials: ResMut<Assets<ToonMaterial>>,
    active_style: Res<ActiveStyle>,
    templates: Res<GameSpawnTemplates>,
    mut requests: ResMut<SpawnRequests>,
) {
    let Some(pack) = style_by_name(&active_style.0) else {
        return;
    };
    for req in requests.0.drain(..) {
        // Validated at parse time; skip defensively rather than
        // panicking a run on a template that cannot exist.
        let Some(t) = templates.0.get(&req.template) else {
            continue;
        };
        let user_rot = Quat::from_euler(
            EulerRot::XYZ,
            t.rotation_euler_deg[0].to_radians(),
            t.rotation_euler_deg[1].to_radians(),
            t.rotation_euler_deg[2].to_radians(),
        );
        let (mesh_value, transform) = match t.shape {
            Shape::Cube => (
                Mesh::from(Cuboid::new(t.size[0], t.size[1], t.size[2])),
                Transform::from_translation(Vec3::from_array(req.position))
                    .with_rotation(user_rot)
                    .with_scale(Vec3::from_array(t.scale)),
            ),
            Shape::Sphere => (
                Mesh::from(Sphere::new(t.size[0])),
                Transform::from_translation(Vec3::from_array(req.position))
                    .with_rotation(user_rot)
                    .with_scale(Vec3::from_array(t.scale)),
            ),
            Shape::Disc => (
                Mesh::from(Circle::new(t.size[0])),
                Transform::from_translation(Vec3::from_array(req.position))
                    .with_rotation(user_rot * Quat::from_rotation_x(-std::f32::consts::PI / 2.0))
                    .with_scale(Vec3::from_array(t.scale)),
            ),
            Shape::Plane => {
                let half = if t.size.len() == 2 {
                    Vec2::new(t.size[0] / 2.0, t.size[1] / 2.0)
                } else {
                    Vec2::splat(t.size[0] / 2.0)
                };
                (
                    Mesh::from(Plane3d::new(Vec3::Y, half)),
                    Transform::from_translation(Vec3::from_array(req.position))
                        .with_rotation(user_rot)
                        .with_scale(Vec3::from_array(t.scale)),
                )
            }
            // Spawn templates are cube / sphere / disc / plane only
            // (`build_spawn_templates` skips the other shapes, and the
            // `spawn` validation refuses them by name).
            _ => continue,
        };
        let mesh = meshes.add(mesh_value);
        let material = EntityMaterial::default();
        let textures = MaterialTextures::default();
        let outline = t.outline.unwrap_or(matches!(t.shape, Shape::Cube | Shape::Sphere));
        let spawned = pack.spawn_entity_with_material(
            &mut commands,
            mesh,
            &mut std_materials,
            &mut toon_materials,
            transform,
            t.color,
            outline,
            &material,
            &textures,
        );
        commands
            .entity(spawned)
            .insert(crate::timeline::TimelineTarget(req.name.clone()));
    }
}

/// Loop 14: the gameplay read-set for `record_tick_trace`,
/// grouped so the system stays under Bevy's 16-system-param
/// limit (see the signature note below). All three fields are
/// read-only, so the group conflicts with no other parameter of
/// the function.
#[derive(SystemParam)]
pub struct TraceGameplayReads<'w, 's> {
    // MANDATORY (a query over zero entities yields zero rows;
    // it cannot panic on a scene without gameplay).
    pub health_q: Query<'w, 's, (&'static crate::gameplay::Health,
        &'static crate::timeline::TimelineTarget)>,
    // MANDATORY, same reason.
    pub states_q: Query<'w, 's, (&'static crate::gameplay::GameState,
        &'static crate::timeline::TimelineTarget)>,
    // Optional RESOURCE access (the established pattern in this
    // exact function: `character: Option<Res<CharacterSettings>>`
    // already does this). Present iff the scene has `[gameplay]`
    // and `setup_gameplay` ran; absent otherwise.
    pub gameplay: Option<Res<'w, crate::gameplay::GameplayState>>,
}

/// Record this tick's input log + state trace (FixedPostUpdate).
/// One entry per tick: during pre-roll the tick is frozen, so the
/// guard records tick 0 exactly once. Floats are rounded to 6
/// decimals (-0.0 → 0.0) so the trace is stable across runs.
pub fn record_tick_trace(
    tick: Res<FrameTick>,
    cap: Res<TraceCap>,
    settings: Res<InputSettings>,
    input: Res<SimulatedInput>,
    state: Res<GameStateValues>,
    zones: Res<ZoneStates>,
    fired: Res<BehaviourFired>,
    audio: Res<AudioTriggerLog>,
    events: Res<EventLog>,
    targets: Query<(&Transform, &crate::timeline::TimelineTarget)>,
    mut trace: ResMut<StateTrace>,
    mut log: ResMut<InputLog>,
    character_state: Res<CharacterState>,
    character: Option<Res<CharacterSettings>>,
    look: Res<MouseLookState>,
    // Loop 14 (round 6): the three gameplay reads are grouped in
    // ONE #[derive(SystemParam)] struct (TraceGameplayReads
    // above) as the 16th (last) parameter. The function already
    // has 15 parameters and Bevy 0.20.1 implements
    // SystemParamFunction for at most 16
    // (all_tuples!(impl_system_function, 0, 16, F),
    // bevy_ecs-0.20.1/src/system/function_system.rs:995), so
    // three flat parameters (18 total) do not compile (E0277 at
    // the add_systems call site). Any future parameter goes
    // INSIDE the group (or a second group) — never flat past 16.
    reads: TraceGameplayReads,
) {
    let tick = tick.0;
    if cap.0.is_some_and(|c| tick > c) {
        return;
    }
    if log.last_tick == Some(tick) {
        return;
    }
    log.last_tick = Some(tick);
    log.entries.push(LogTick {
        tick,
        events: input.events.clone(),
    });
    let player_position = settings.player.as_ref().and_then(|name| {
        targets
            .iter()
            .find(|(_, n)| n.0 == *name)
            .map(|(t, _)| round6_vec3(t.translation))
    });
    trace.last_tick = Some(tick);
    // Loop 13 (wave): the controller fields are `None` when the
    // scene has no `[character]` table, and the mouse-look field is
    // `None` when `mouse_look` is false — so non-character scenes
    // stay byte-identical to before (the fields are skipped in the
    // JSON when `None`).
    let (character_velocity, character_grounded) = match &character {
        Some(_) => (
            Some(round6_vec3(character_state.velocity)),
            Some(character_state.grounded),
        ),
        None => (None, None),
    };
    let mouse_look = if settings.mouse_look {
        Some([round6(look.yaw_deg), round6(look.pitch_deg)])
    } else {
        None
    };
    // Loop 14 (round 6, §5.2): fill `health` / `machine_state`
    // from the grouped gameplay reads (entity-name keys,
    // `round6` on health values, same as `player_position`).
    // `health` / `machine_state` carry skip_serializing_if empty,
    // so non-gameplay scenes stay byte-identical.
    let mut health: BTreeMap<String, f32> = BTreeMap::new();
    for (h, target) in reads.health_q.iter() {
        health.insert(target.0.clone(), round6(h.current));
    }
    let mut machine_state: BTreeMap<String, String> = BTreeMap::new();
    for (s, target) in reads.states_q.iter() {
        machine_state.insert(target.0.clone(), s.state.clone());
    }
    // Loop 14 (round 6, §5.2/§2.3): the union WITH AGREEMENT.
    // Start from the [[zone]] states, then insert each
    // [[gameplay.trigger]] flag by trigger name (parallel to
    // config.triggers by index). A name present in both systems
    // with a DIFFERENT value is a per-tick panic, not a setup
    // error — the two systems must agree.
    let mut union_zones = zones.inside.clone();
    if let Some(gameplay) = &reads.gameplay {
        for (i, trigger) in gameplay.config.triggers.iter().enumerate() {
            let b = gameplay.inside[i];
            if let Some(&a) = union_zones.get(&trigger.name) {
                if a != b {
                    panic!(
                        "state-trace zone {}: [[zone]] reports {} but [[gameplay.trigger]] reports {} at tick {}",
                        trigger.name, a, b, tick
                    );
                }
            }
            union_zones.insert(trigger.name.clone(), b);
        }
    }
    trace.entries.push(TraceEntry {
        tick,
        player_position,
        state: state
            .0
            .iter()
            .map(|(k, v)| (k.clone(), round6(*v)))
            .collect(),
        zones: union_zones,
        input: input.events.clone(),
        behaviours_fired: fired.0.clone(),
        audio_triggers: audio
            .0
            .iter()
            .filter(|a| a.tick == tick)
            .cloned()
            .collect(),
        events: events
            .0
            .iter()
            .filter(|e| e.tick == tick)
            .map(|e| e.event.clone())
            .collect(),
        character_velocity,
        character_grounded,
        mouse_look,
        health,
        machine_state,
    });
}

/// Spiral-of-death lag reporting (`RunFixedMainLoop`,
/// `AfterFixedMainLoop` — once per frame, after the fixed steps).
/// Headless runs step exactly once per update (1/60 s of virtual
/// time per frame), so they never exceed the cap; windowed runs
/// count every frame whose real delta exceeds `max_steps * dt` and
/// report the first and every 60th such frame.
pub fn report_lag(real: Res<Time<Real>>, mut cfg: ResMut<FixedStepConfig>) {
    let cap = Duration::from_secs_f64(cfg.max_steps_per_frame as f64 / 60.0);
    if real.delta() > cap {
        cfg.lag_frames += 1;
        if cfg.lag_frames == 1 || cfg.lag_frames % 60 == 0 {
            eprintln!(
                "director run: lag — frame took {:?} (> {:?} cap of {} fixed steps); dropped rendered frames, simulation ticks preserved (lag frames so far: {})",
                real.delta(),
                cap,
                cfg.max_steps_per_frame,
                cfg.lag_frames
            );
        }
    }
}

/// Windowed exit check (`Last`): after `--frames` fixed ticks, write
/// the input log and exit cleanly. The log is the only file the
/// windowed path writes (frames are shown on screen, never pinned).
/// Loop 14: also writes `state-trace.json` (always, when `--frames`
/// is given — the exit only fires when a target exists, even if the
/// trace is empty) and, for `[gameplay]` scenes, `trace.jsonl` /
/// `events.json` via `write_trace_and_events`. `manifest.json` stays
/// headless-only: a manifest binds scene + asset hashes + engine
/// commit + driver + host CPU to PINNED frames, and windowed frames
/// are never pinned.
pub fn check_run_exit(
    tick: Res<FrameTick>,
    target: Res<RunExitAfter>,
    files: Res<RunFiles>,
    cfg: Res<FixedStepConfig>,
    log: Res<InputLog>,
    seed: Res<RunSeed>,
    trace: Res<StateTrace>,
    cap: Res<TraceCap>,
    game_trace: Option<Res<crate::gameplay::GameTrace>>,
    game_log: Option<Res<crate::gameplay::GameEventLog>>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(n) = target.0 else {
        return;
    };
    if tick.0 >= n {
        let path = files.out_dir.join("input-log.json");
        let text = serialize_input_log(&files.scene_name, seed.0, &log.entries);
        if let Err(e) = std::fs::write(&path, text) {
            eprintln!("director run: failed to write {}: {e}", path.display());
        }
        let state_path = files.out_dir.join("state-trace.json");
        let state_text = serialize_state_trace(&files.scene_name, seed.0, &trace.entries);
        if let Err(e) = std::fs::write(&state_path, state_text) {
            eprintln!(
                "director run: failed to write {}: {e}",
                state_path.display()
            );
        }
        if let (Some(game_trace), Some(game_log)) =
            (game_trace.as_deref(), game_log.as_deref())
        {
            if let Err(e) = crate::gameplay::write_trace_and_events(
                &files.out_dir,
                game_trace,
                game_log,
                cap.0.unwrap_or(tick.0),
            ) {
                eprintln!(
                    "director run: failed to write {}: {e}",
                    files.out_dir.join("trace.jsonl").display()
                );
            }
        }
        if cfg.lag_frames > 0 {
            eprintln!(
                "director run: {} lag frames (rendered frames dropped, simulation ticks preserved)",
                cfg.lag_frames
            );
        }
        exit.write(AppExit::Success);
    }
}

/// The scene's declared seed, as a resource (windowed runs only;
/// headless runs write the log from `save_captured_frames`, which
/// has the seed in the `RenderJob`).
#[derive(Resource, Debug)]
pub struct RunSeed(pub Option<u64>);

/// The last tick the run covers (`Some` = headless run of N frames
/// covers ticks 0..=N-1, or a windowed `--frames N`; `None` = an
/// unbounded windowed run). `record_tick_trace` records nothing past
/// the cap: the final fixed step of a run simulates one tick past
/// the last saved frame (the same invisible extra step the plain
/// render path has always had — its Update runs once more before the
/// PostUpdate exit fires), and without the cap that tick would leak
/// a phantom entry into the trace and the input log. A timer at
/// cap + 1 therefore never fires within the run — the run covers
/// ticks 0..=cap, by definition.
#[derive(Resource, Debug)]
pub struct TraceCap(pub Option<u32>);

// ---------------------------------------------------------------------------
// App wiring
// ---------------------------------------------------------------------------

/// Insert all game resources for a parsed scene. `setup` carries the
/// replay log, the fixed-step cap and the scene label; `out_dir` is
/// where the windowed path writes its input log (headless writes from
/// `RenderJob.out_dir` instead); `trace_cap` is the last tick the
/// run covers (see `TraceCap`).
pub fn insert_game_resources(
    app: &mut App,
    parsed: &ParsedScene,
    setup: &GameSetup,
    out_dir: PathBuf,
    trace_cap: Option<u32>,
) {
    let input = parsed.input.clone().unwrap_or_default();
    let replay_map = setup.replay.as_ref().map(|r| {
        r.ticks
            .iter()
            .cloned()
            .collect::<BTreeMap<u32, Vec<InputEventKind>>>()
    });
    // Loop 13 (wave): the effective player is the controller player
    // when a `[character]` table exists, else the input player —
    // the home position is the controller's spawn position.
    let effective_player = parsed
        .character
        .as_ref()
        .map(|c| c.player.clone())
        .or_else(|| input.player.clone());
    let home = effective_player
        .as_ref()
        .and_then(|p| {
            parsed
                .entities
                .iter()
                .find(|e| e.name == *p)
                .map(|e| Vec3::from_array(e.position))
                .or_else(|| {
                    parsed
                        .models
                        .iter()
                        .find(|m| m.name == *p)
                        .map(|m| Vec3::from_array(m.position))
                })
                .or_else(|| {
                    parsed
                        .heightmaps
                        .iter()
                        .find(|h| h.name == *p)
                        .map(|h| Vec3::from_array(h.position))
                })
        })
        .unwrap_or(Vec3::ZERO);
    // Loop 13 (wave): the controller settings (inserted only when a
    // `[character]` table exists) and its runtime state, the static
    // collider set, and the mouse-look state — always inserted, so
    // the trace system can read them in every game-mode run.
    if let Some(character) = &parsed.character {
        app.insert_resource(character.clone());
    }
    app.insert_resource(CharacterState {
        position: home,
        velocity: Vec3::ZERO,
        grounded: false,
    })
    .insert_resource(StaticColliders(build_static_colliders(parsed)))
    .insert_resource(MouseLookState::default());
    app.insert_resource(input)
        .insert_resource(ReplayInput(replay_map))
        .insert_resource(SimulatedInput::default())
        .insert_resource(GameStateValues(parsed.state_values.clone()))
        .insert_resource(TrackOverrides::default())
        .insert_resource(ZoneStates {
            inside: parsed
                .zones
                .iter()
                .map(|z| (z.name.clone(), false))
                .collect(),
            delivered: parsed
                .zones
                .iter()
                .map(|z| (z.name.clone(), false))
                .collect(),
        })
        .insert_resource(GameZones(parsed.zones.clone()))
        .insert_resource(GameBehaviours(parsed.behaviours.clone()))
        .insert_resource(GameSpawnTemplates(parsed.spawn_templates.clone()))
        .insert_resource(ZoneTransitions::default())
        .insert_resource(BehaviourFired::default())
        .insert_resource(AudioTriggerLog::default())
        .insert_resource(EventLog::default())
        .insert_resource(InputLog::default())
        .insert_resource(StateTrace::default())
        .insert_resource(SeededRng(parsed.seed.unwrap_or(0)))
        .insert_resource(PlayerOffset::default())
        .insert_resource(JumpState::default())
        .insert_resource(PlayerHome(home))
        .insert_resource(FixedStepConfig {
            max_steps_per_frame: setup.max_steps_per_frame,
            lag_frames: 0,
        })
        .insert_resource(LiveInputQueue::default())
        .insert_resource(LiveMouseDelta::default())
        .insert_resource(TickStarted::default())
        .insert_resource(SpawnRequests::default())
        .insert_resource(RunExitAfter(setup.windowed_frames))
        .insert_resource(RunFiles {
            out_dir,
            scene_name: setup.scene_label.clone(),
        })
        .insert_resource(RunSeed(parsed.seed))
        .insert_resource(TraceCap(trace_cap));
}

/// Add the fixed-step game systems to an App (headless run and
/// windowed run share these). `apply_timeline` runs in FixedUpdate
/// here — NOT in Update — so timeline sampling and simulation share
/// the tick. Loop 13 (stepping): `step_gameplay` runs here too, last
/// in the chain — on loop-12 code it ran only in the render-mode
/// `Update` chain, so in run mode scripted damage / triggers / state
/// machines never fired. It reads the tick-t transforms (timeline +
/// input motion already applied above) and is idempotent per tick
/// (`last_processed` guard), so a windowed frame that runs several
/// fixed steps still processes each tick exactly once.
pub fn add_game_systems(app: &mut App) {
    app.add_systems(FixedPreUpdate, (advance_fixed_tick, sample_input).chain());
    app.add_systems(
        FixedUpdate,
        (
            crate::timeline::apply_timeline,
            crate::scene_file::apply_param_tracks,
            crate::scene_camera::apply_scene_cameras,
            apply_input_motion,
            // Loop 13 (wave): the kinematic controller runs after the
            // parabola motion (which returns early when a controller
            // exists) and before the zones see the new position; the
            // mouse-look runs after the controller so the camera
            // rotation applies to the same tick's frame.
            apply_character_controller,
            apply_mouse_look,
            update_zones,
            evaluate_behaviours,
            execute_spawns,
            crate::gameplay::step_gameplay,
        )
            .chain(),
    );
    app.add_systems(FixedPostUpdate, record_tick_trace);
    app.add_systems(
        bevy::app::RunFixedMainLoop,
        report_lag.in_set(RunFixedMainLoopSystems::AfterFixedMainLoop),
    );
}

/// Add the render-only Update systems (the headless `run_unified`
/// chain minus `apply_timeline`, which moved to FixedUpdate).
/// Loop 13 (stepping): `update_hud` runs here, last — on loop-12
/// code it ran only in the render-mode chain, so in run mode the HUD
/// never refreshed (damage landed in state but the text/bar stayed
/// at the tick-0 values). Update runs once per Main iteration after
/// FixedUpdate, so the HUD in frame N shows the state at tick N,
/// the same as the render path.
pub fn add_game_update_systems(app: &mut App) {
    app.add_systems(
        Update,
        (
            crate::gltf_spike::poll_gltf_gate,
            crate::gltf_spike::rematerialize_gltf,
            crate::gltf_spike::apply_gltf_material_overrides,
            crate::gltf_spike::attach_gltf_animations,
            crate::gltf_spike::drive_gltf_animation,
            crate::water::update_water,
            crate::particles::animate_particles,
            crate::particle_sim::simulate_particles,
            crate::fog_noise::scroll_density,
            crate::shader_patch::apply_patch_frame,
            crate::gameplay::update_hud,
            // Loop 14 (windowed HUD buttons): a press emits a
            // `button:<id>` GameEvent (message + log). Headless runs
            // never spawn buttons, so this is a no-op there.
            crate::gameplay::handle_button_interactions,
        )
            .chain(),
    );
}

/// Loop 14 (windowed HUD buttons): `spawn_interactive_hud` /
/// `handle_button_interactions` (gameplay.rs:1203, :1249) had no call
/// site anywhere. `spawn_interactive_hud` is a plain function
/// (commands: &mut Commands, hud: &HudConfig), so this small Startup
/// system wraps it, chained after setup_gameplay (the HudConfig
/// resource must exist first).
fn setup_windowed_hud(mut commands: Commands, hud: Option<Res<crate::gameplay::HudConfig>>) {
    if let Some(hud) = hud.as_ref() {
        crate::gameplay::spawn_interactive_hud(&mut commands, hud);
        eprintln!(
            "director run: windowed HUD spawned: text={} bars={} buttons={}",
            hud.texts.len(),
            hud.bars.len(),
            hud.buttons.len()
        );
    }
}

/// The windowed `director run` App: winit window enabled, fixed
/// 60 Hz simulation, live input captured in PreUpdate. The windowed
/// path is NEVER pinned — its frames depend on wall-clock pacing.
/// Exits after `setup.windowed_frames` fixed ticks when set (the
/// `--frames` flag), else runs until the window closes.
pub fn run_windowed_game(parsed: ParsedScene, out_dir: PathBuf, setup: GameSetup) -> AppExit {
    std::fs::create_dir_all(&out_dir).expect("director run: cannot create output dir");
    let out_dir = std::fs::canonicalize(&out_dir).unwrap_or(out_dir);
    let pack = style_by_name(&parsed.style_name).expect("scene file style validated before run");
    let clear = pack.clear_color();
    let style_name = pack.name();
    let (width, height) = (parsed.width, parsed.height);
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    resolution: WindowResolution::new(width, height),
                    title: format!("Director — {}", parsed.name),
                    ..default()
                }),
                ..default()
            })
            // Loop 13 (B3): same as the headless path — `LogPlugin`
            // installs the global subscriber and errors on the second
            // App in one process; the logger is installed once in
            // `main()` instead (see `install_global_logger`).
            .disable::<bevy::log::LogPlugin>()
            // Loop 14 (windowed audio): `DefaultPlugins` includes
            // `AudioPlugin` — and `DirectorAudioPlugin` (added below
            // for `[audio]` scenes) adds it itself, with the scene's
            // global volume, so the DefaultPlugins copy must be
            // disabled or the second add panics ("plugin was already
            // added in application", audio.rs:457). Same treatment
            // as the headless path (headless.rs:351); the design
            // doc's §5.1 wiring omits this disable — see the
            // spike-note "audio double-add" entry. Without `[audio]`
            // no audio subsystem exists in this App, exactly as
            // headless.
            .disable::<bevy::audio::AudioPlugin>(),
    )
    .add_plugins(bevy::pbr::MaterialPlugin::<ToonMaterial>::default())
    .add_plugins(bevy::pbr::MaterialPlugin::<FlatMaterial>::default())
    .add_plugins(crate::asset_order::CanonicalMaterialOrderPlugin::<ToonMaterial>::default())
    .add_plugins(crate::asset_order::CanonicalMaterialOrderPlugin::<FlatMaterial>::default())
    .add_plugins(bevy::pbr::wireframe::WireframePlugin::default())
    .add_plugins(crate::post::DirectorPostPlugin)
    .insert_resource(ClearColor(clear))
    .insert_resource(FrameTick(0))
    .insert_resource(ActiveStyle(style_name))
    .insert_resource(Time::<Fixed>::from_hz(60.0))
    // Spiral-of-death cap: at most `max_steps_per_frame` fixed steps
    // of virtual time per frame, then rendered frames drop.
    .insert_resource(Time::<Virtual>::from_max_delta(Duration::from_secs_f64(
        setup.max_steps_per_frame as f64 / 60.0,
    )));
    // Loop 14 (windowed physics, fallback (c) — the spike
    // REFUTED (a): under (a) tick 1 showed y = 1.994096, two solver
    // steps, where the headless A3 contract requires the spawn pose
    // y = 2.0).
    // When the scene has a [physics] table, insert the solver
    // resources and the plugin BEFORE Startup, mirroring the headless
    // wiring in headless.rs run_unified (same values win over Avian
    // defaults because plugin init_resource calls are no-ops for
    // resources already present). The plugin runs in FixedPostUpdate
    // with the clock PAUSED (inserted exactly as run_unified does);
    // `advance_physics_clock_fixed` in FixedUpdate writes one fixed
    // dt per fixed tick before the solver steps — the same
    // advance-then-step order as the headless path. Gameplay forces
    // in FixedUpdate run before the solver, with no explicit ordering.
    // Native only: the web build has no physics plugin and
    // `crate::physics` does not exist on wasm32 (same gate as headless.rs).
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(phys) = &parsed.physics {
        let mut phys_time = Time::<avian3d::prelude::Physics>::default();
        phys_time.pause();
        app.insert_resource(phys_time);
        app.insert_resource(avian3d::prelude::Gravity(Vec3::from_array(phys.gravity)));
        app.insert_resource(avian3d::prelude::SubstepCount(phys.substeps));
        app.insert_resource(avian3d::dynamics::solver::SolverConfig {
            restitution_iterations: phys.restitution_iterations as usize,
            ..Default::default()
        });
        app.insert_resource(avian3d::prelude::TimeToSleep(phys.time_to_sleep));
        app.add_plugins(avian3d::prelude::PhysicsPlugins::new(FixedPostUpdate));
        // Windowed physics trace: truncate/create the file now and
        // write the version line; per-tick lines are appended by
        // `record_physics_trace_windowed` / the initial record.
        if let Some(path) = &setup.trace_path {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::File::create(path) {
                Ok(mut file) => {
                    use std::io::Write;
                    let _ = writeln!(file, "{}", crate::physics::TRACE_VERSION_LINE);
                    let _ = file.flush();
                    app.insert_resource(crate::physics::PhysicsTrace {
                        file: std::sync::Mutex::new(Some(file)),
                    });
                }
                Err(e) => {
                    eprintln!(
                        "error: cannot create physics trace file {}: {e}",
                        path.display()
                    );
                    return AppExit::Error(std::num::NonZeroU8::new(1).unwrap());
                }
            }
        }
    } else if let Some(path) = &setup.trace_path {
        eprintln!(
            "warning: --trace {} given but this scene has no [physics] table — no trace will be written",
            path.display()
        );
    }
    // Loop 14 (windowed audio): live audio is windowed-run only; the
    // headless path deliberately never initialises AudioPlugin
    // (headless.rs:350). The windowed App adds it back via
    // `audio::DirectorAudioPlugin` when the scene declares [audio].
    // Constructor (verified, audio.rs:445-449):
    // `DirectorAudioPlugin::new(settings: AudioSettings) -> Self` —
    // `parsed.audio` is `Option<AudioSettings>`, so `audio.clone()`
    // is the argument. The plugin is added for `[audio]` scenes and
    // not otherwise. The gate asserts it via the audio-trigger
    // stderr line (§6.5 item 7).
    if let Some(audio) = &parsed.audio {
        app.add_plugins(crate::audio::DirectorAudioPlugin::new(audio.clone()));
    }
    // Loop 13 (stepping): `step_gameplay` (FixedUpdate, via
    // `add_game_systems`) takes a `MessageWriter<GameEvent>` — Bevy
    // 0.20 requires the message type to be registered or the system
    // fails validation ("Message not initialized") at startup. The
    // headless path registers it in `run_unified`; the windowed path
    // never had a GameEvent writer before loop 13 (step_gameplay was
    // render-mode-only), so it registers it here.
    app.add_message::<crate::gameplay::GameEvent>();
    if parsed.reflections.ssr {
        app.insert_resource(bevy::pbr::DefaultOpaqueRendererMethod::deferred());
    }
    insert_game_resources(
        &mut app,
        &parsed,
        &setup,
        out_dir,
        setup.windowed_frames.map(|n| n.saturating_sub(1)),
    );
    app.insert_resource(crate::gltf_spike::GltfLoadGate {
        ready: true,
        ..Default::default()
    });
    app.insert_resource(crate::gltf_spike::GltfAnims::default());
    // (`parsed_has_physics` is captured here because `parsed` is moved
    // into `SceneFileData` below, and the recorder wiring at the end
    // of this function still needs to know.)
    #[cfg(not(target_arch = "wasm32"))]
    let parsed_has_physics = parsed.physics.is_some();
    // WP8 soft particles: registered only when the scene uses them
    // (see headless.rs).
    if crate::particle_sim::scene_uses_soft_particles(&parsed.sim_emitters) {
        app.add_plugins(crate::particle_sim::SoftParticlePlugin);
    }
    // WP-D1 planar reflection: registered only for reflector scenes
    // (see headless.rs).
    if crate::reflector::scene_uses_reflectors(&parsed.reflectors) {
        crate::reflector::install(&mut app, &parsed);
    }
    app.insert_resource(SceneFileData(parsed));
    // Loop 14 (windowed gameplay): the headless path chains
    // `setup_gameplay` after `setup_scene_file` in Startup
    // (headless.rs:537); the windowed path never did, so GameplayState /
    // GameTrace / GameEventLog / HudConfig never existed in a window and
    // step_gameplay + update_hud early-returned on every frame. Chain it
    // here, identically.
    app.add_systems(
        Startup,
        (
            setup_scene_file,
            crate::gameplay::setup_gameplay,
            setup_windowed_hud,
        )
            .chain(),
    );
    // Live input is sampled in PreUpdate AFTER Bevy's input systems
    // (`InputSystems`) have fed this frame's events into the
    // ButtonInput resources — otherwise `just_pressed` reads a stale
    // frame. (Same ordering the headless path never needs: it has no
    // live input and no WinitPlugin.)
    app.add_systems(
        PreUpdate,
        capture_live_input.after(bevy::input::InputSystems),
    );
    add_game_systems(&mut app);
    add_game_update_systems(&mut app);
    // Loop 14 (windowed physics trace, fallback (c)): the initial
    // (tick 0, spawn pose) record is shared with headless
    // (PostStartup); the clock advance runs in FixedUpdate after the
    // timeline, exactly as headless wires it; the per-tick recorder
    // runs in FixedPostUpdate BEFORE the solver step (still before
    // `record_tick_trace`), so tick N records max(0, N−1) steps, the
    // headless A3 rule. Native only: the web build has no physics
    // plugin.
    #[cfg(not(target_arch = "wasm32"))]
    if parsed_has_physics {
        app.add_systems(PostStartup, crate::physics::record_initial_physics_trace);
        app.add_systems(
            FixedUpdate,
            crate::physics::advance_physics_clock_fixed
                .after(crate::timeline::apply_timeline),
        );
        app.add_systems(
            FixedPostUpdate,
            crate::physics::record_physics_trace_windowed
                .before(avian3d::prelude::PhysicsSystems::StepSimulation)
                .before(crate::game::record_tick_trace),
        );
    }
    app.add_systems(Last, check_run_exit);
    app.run()
}
