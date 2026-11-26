//! Loop 12 (ui-state): entity gameplay logic, HUD, and declared-state
//! save/load.
//!
//! Design contract, enforced here, not just
//! documented:
//!
//! * The ONLY clock is [`FrameTick`]. No system in this module reads
//!   wall-clock time or `Time` (virtual or real). A pulsing HUD
//!   element reads `FrameTick`, like everything else.
//! * [`step_gameplay`] is TICK-driven, not schedule-driven: on each
//!   invocation it processes ticks `last_processed + 1 ..= FrameTick`
//!   in order, each tick exactly once. That makes the same code
//!   correct in two schedules: headless `Update` (one invocation per
//!   rendered frame) and team 1's `director run` `FixedUpdate` (one
//!   tick per fixed step; a duplicate invocation with no new tick is
//!   a no-op). The system set must be added to exactly ONE schedule
//!   per `App` — team 1 wires `step_gameplay` into `FixedUpdate` and
//!   `update_hud` into `Update`; `headless::run_unified` wires both
//!   into the `Update` chain for verification. Never both in one App.
//! * Ordering inside one tick: damage → triggers → state
//!   transitions → trace line. Animation runs after gameplay (the
//!   `Update` chain puts `step_gameplay` before
//!   `drive_gltf_animation`), so the spike's "damage before state
//!   transitions before animation" order holds in both modes.
//! * Events are collected in a `Vec` in emission order and consumed
//!   in that order. There is NO `HashMap` iteration anywhere in the
//!   event path (deterministic ordering is a property of the code,
//!   not of a hasher).
//! * All randomness would come from the declared scene `seed`
//!   (`ParsedScene::seed`); nothing in this module needs randomness
//!   yet (damage / triggers / transitions are pure functions of tick
//!   + declared state), so the seed is recorded (trace, event log,
//!   save file, render manifest) and reserved for future RNG use.
//! * Triggers are AABB / sphere containment checks against the
//!   target's `Transform` — the no-physics fallback the spike orders
//!   first (§7: "land the fallback first so §7 does not block on
//!   §3"). Sensor colliders from the physics team are the later
//!   upgrade path: they would emit the same `enter:<zone>` /
//!   `exit:<zone>` events into the same log.
//! * HUD content is a pure function of game state at the current
//!   tick (health numbers, timer text via `{tick}`, state strings);
//!   layout is a pure function of declared style + resolution.
//!   Font loading is async in Bevy, so HUD text uses the
//!   `default_font` feature (Bevy's embedded FiraMono subset — the
//!   zero-asset path, no vendored font) and is spawned at scene
//!   setup, never mid-run. Interactive UI (buttons) is windowed-only
//!   by nature: it consumes live input and can never be pinned, so
//!   `director render` never spawns it — the spawn + `Interaction`
//!   handling lives in [`spawn_interactive_hud`] /
//!   [`handle_button_interactions`], which team 1 calls from the
//!   windowed `director run` path only.
//! * Save/load is declared-state snapshots ONLY. A snapshot is the
//!   tick + seed + health + state-machine states + trigger
//!   inside-flags (+ explicit delivered flags in v2) + events-emitted
//!   count + scene hash, as JSON — plus, in version 2, the typed
//!   character state, the typed physics bodies (see
//!   [`GameSnapshot`]), and the runtime `[state]` values (loop 14
//!   fix-up, acceptance B — the full `GameStateValues` map at the
//!   save tick; `None` for v1 files and render-mode saves, which
//!   restore from the scene declarations exactly as before).
//!   Restore rebuilds the scene and re-applies that state, then
//!   continues the fixed-step simulation. The gate is a TRACE
//!   comparison (`director save-load-check`), not a pixel comparison.
//!   NO full-World snapshot: a `World` contains GPU/asset handles
//!   and non-deterministic orders, and `bevy_scene` is for authored
//!   scenes, not runtime state.
//! * Physics state: version 2 snapshots (loop 14) carry one
//!   [`SnapshotBody`] per Avian body (position, rotation xyzw,
//!   linear/angular velocity, sleeping) plus the typed character
//!   state and explicit delivered flags — see [`GameSnapshot`].
//!   A snapshot that lacks physics/character state for a scene
//!   that HAS the table is a hard error at restore
//!   ([`validate_snapshot_for_scene`]), never a silent reset.
//! * Sharding limit (same honesty rule as motion blur): a gameplay
//!   scene cannot be frame-range sharded or strided — state is
//!   history-dependent (damage at tick 3 is missed if the run jumps
//!   to tick 5). `run_unified` hard-errors on gameplay +
//!   (frame-range | stride > 1) without a restore snapshot. A
//!   restore run is the exception: it starts at the snapshot tick
//!   WITH the snapshot's state.

use crate::game::{CharacterState, GameStateValues, ZoneStates};
use crate::headless::FrameTick;
use crate::scene_file::{CharacterSettings, ParsedScene, SceneFileData};
use crate::timeline::TimelineTarget;
use bevy::prelude::*;
use bevy::text::{FontSize, TextColor, TextFont};
use bevy::ui::widget::Text;
use bevy::ui_widgets::Button;
use bevy::ui::{
    BackgroundColor, IsDefaultUiCamera, Node, PositionType, Pressed, Val,
};
#[cfg(not(target_arch = "wasm32"))]
use avian3d::prelude::{AngularVelocity, LinearVelocity, Position, Rotation, Sleeping};
#[cfg(not(target_arch = "wasm32"))]
use crate::physics::PhysicsBody;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Resolved TOML data (built by `scene_file::convert`, validated there)
// ---------------------------------------------------------------------------

/// One scripted damage event: at tick `tick`, entity `target` loses
/// `amount` health. File order is emission order for same-tick damage.
#[derive(Clone, Debug)]
pub struct DamageDef {
    pub tick: u32,
    pub target: String,
    pub amount: f32,
}

/// Trigger zone shape: AABB (full extents `size`) or sphere (`radius`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerShape {
    Aabb,
    Sphere,
}

/// One trigger zone: a named region whose enter/exit is tested against
/// the `Transform` of entity `target` every tick.
#[derive(Clone, Debug)]
pub struct TriggerDef {
    pub name: String,
    pub shape: TriggerShape,
    pub center: [f32; 3],
    pub size: Option<[f32; 3]>,
    pub radius: Option<f32>,
    pub target: String,
}

/// One state-machine transition: on event `on`, from state `from`,
/// move to state `to`. `on` is one of `damaged`, `died`,
/// `enter:<zone>`, `exit:<zone>` (validated at parse time).
#[derive(Clone, Debug)]
pub struct TransitionDef {
    pub on: String,
    pub from: String,
    pub to: String,
}

/// One entity's state machine: the component holds the current state
/// (a plain string); the table is the transition vocabulary.
#[derive(Clone, Debug)]
pub struct StateMachineDef {
    pub entity: String,
    pub initial: String,
    pub transitions: Vec<TransitionDef>,
}

/// The resolved `[gameplay]` table: damage schedule, trigger zones,
/// state machines. `None` on `ParsedScene` = no `[gameplay]` table.
#[derive(Clone, Debug, Default)]
pub struct GameplayConfig {
    pub damage: Vec<DamageDef>,
    pub triggers: Vec<TriggerDef>,
    pub machines: Vec<StateMachineDef>,
}

/// One HUD text element: a template rendered every frame from game
/// state. Placeholders (validated at parse time):
/// `{health:<entity>}`, `{max_health:<entity>}`, `{state:<entity>}`,
/// `{tick}`. Anything else is a hard error naming the placeholder.
#[derive(Clone, Debug)]
pub struct HudTextDef {
    pub id: String,
    pub template: String,
    pub position: [f32; 2],
    pub font_size: f32,
    pub color: [u8; 3],
}

/// One HUD health bar: a background panel + a fill whose width is the
/// entity's health fraction. Layout is a pure function of these
/// declared numbers + the resolution.
/// `id` is declaration data (uniqueness is validated at parse
/// time); the runtime looks bars up by component, not by id.
/// (allow(dead_code) so the field does not warn.)
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct HudBarDef {
    pub id: String,
    pub entity: String,
    pub position: [f32; 2],
    pub size: [f32; 2],
    pub color: [u8; 3],
    pub background: [u8; 3],
}

/// One interactive HUD button. Windowed-only: parsed and validated,
/// but NEVER spawned by `director render` (see the module docs).
/// Team 1 spawns these from `director run` via
/// [`spawn_interactive_hud`].
/// Windowed-only (see the module docs): the fields are read by
/// `spawn_interactive_hud`, which team 1 calls from `director run`.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct HudButtonDef {
    pub id: String,
    pub label: String,
    pub position: [f32; 2],
    pub size: [f32; 2],
}

/// The resolved `[hud]` table. `None` on `ParsedScene` = no `[hud]`
/// table; `enabled = false` = present but inert (no HUD spawned).
#[derive(Clone, Debug, Default, Resource)]
pub struct HudConfig {
    pub enabled: bool,
    pub texts: Vec<HudTextDef>,
    pub bars: Vec<HudBarDef>,
    /// Windowed-only buttons (see `HudButtonDef`).
    #[allow(dead_code)]
    pub buttons: Vec<HudButtonDef>,
}

// ---------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------

/// Health of one entity. `current` starts at `max` (scene setup) and
/// only moves via [`step_gameplay`] damage. Damage clamps at 0 —
/// health never goes negative, so `current == 0.0` IS the dead test.
#[derive(Component, Clone, Copy, Debug)]
pub struct Health {
    pub current: f32,
    pub max: f32,
}

/// Current state of one entity's state machine (a plain string; the
/// transition table lives in [`GameplayConfig`]).
#[derive(Component, Clone, Debug)]
pub struct GameState {
    pub state: String,
}

/// Marker on a HUD text node: which template to re-render each frame.
/// `id` is declaration data (uniqueness is validated at parse
/// time); the runtime re-renders by template, not by id.
#[allow(dead_code)]
#[derive(Component, Clone, Debug)]
pub struct HudTextBinding {
    pub id: String,
    pub template: String,
}

/// Marker on a HUD bar's fill node: which entity's health fraction
/// sets its width, and the full (100% health) width in pixels.
#[derive(Component, Clone, Debug)]
pub struct HudBarFill {
    pub entity: String,
    pub full_width: f32,
}

/// Marker on a windowed-only HUD button node (team 1's run mode).
#[allow(dead_code)]
#[derive(Component, Clone, Debug)]
pub struct HudButton {
    pub id: String,
}

// ---------------------------------------------------------------------------
// Events: Bevy messages + the serializable log
// ---------------------------------------------------------------------------

/// One gameplay event, as a Bevy message (so other loop-12 systems —
/// audio trigger log, behaviours — can read the same stream) and as
/// the serializable log record. `kind` is one of `damaged`, `died`,
/// `enter:<zone>`, `exit:<zone>`, `state`, `button:<id>`.
#[derive(Message, Clone, Debug)]
pub struct GameEvent {
    pub tick: u32,
    pub kind: String,
    pub target: String,
    pub detail: String,
}

/// The serializable form of one event (identical fields; kept
/// separate from the message type so the log format is stable JSON).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GameEventRecord {
    pub tick: u32,
    pub kind: String,
    pub target: String,
    pub detail: String,
}

impl From<&GameEvent> for GameEventRecord {
    fn from(e: &GameEvent) -> Self {
        Self {
            tick: e.tick,
            kind: e.kind.clone(),
            target: e.target.clone(),
            detail: e.detail.clone(),
        }
    }
}

/// The headless run's event log, written to `events.json` next to the
/// frames when the scene has gameplay. `seed` is the declared scene
/// seed (`None` = undeclared). A restore run's log covers only the
/// events THIS process emitted (post-restore ticks); the full run's
/// log is the complete record.
#[derive(Clone, Debug, Default, Resource, Serialize, Deserialize)]
pub struct GameEventLog {
    pub seed: Option<u64>,
    pub events: Vec<GameEventRecord>,
}

// ---------------------------------------------------------------------------
// Per-tick state trace (the save/load gate compares these, not pixels)
// ---------------------------------------------------------------------------

/// One tick's gameplay state, as one line of `trace.jsonl`. Maps are
/// `BTreeMap` (sorted order) so serialization is deterministic; the
/// `events` list is in emission order.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TraceLine {
    pub tick: u32,
    pub health: BTreeMap<String, f32>,
    pub state: BTreeMap<String, String>,
    pub inside: BTreeMap<String, bool>,
    /// Mirror of `inside` under the name state-trace.json uses
    /// (loop 14): the two files disagreed in field name, not value.
    /// `inside` is kept — the save/load gate parses it.
    /// Coverage: [[gameplay.trigger]] flags ONLY (same as `inside`).
    #[serde(default)]
    pub zones: BTreeMap<String, bool>,
    pub events: Vec<String>,
}

/// The run's trace, written to `trace.jsonl` next to the frames when
/// the scene has gameplay.
#[derive(Clone, Debug, Default, Resource)]
pub struct GameTrace {
    pub lines: Vec<TraceLine>,
}

// ---------------------------------------------------------------------------
// Runtime resources
// ---------------------------------------------------------------------------

/// Mutable gameplay runtime: the resolved config, how far the
/// tick-driven step has processed, and the per-zone inside flags
/// (parallel to `config.triggers`, file order) — plus the
/// per-trigger enter-delivered flags (loop 14, §5.2 field, parallel
/// to `inside`): the last EMITTED inside-value per trigger index.
/// `setup_gameplay` initialises it `vec![false; …]` on a fresh run
/// and version-conditionally on a restore run (§5.4).
#[derive(Resource, Debug)]
pub struct GameplayState {
    pub config: GameplayConfig,
    pub started: bool,
    pub last_processed: u32,
    pub inside: Vec<bool>,
    /// Last EMITTED inside-value per trigger index (parallel to
    /// `inside`, same file order as `config.triggers`; loop 14).
    /// An `enter` sets it true, an `exit` sets it false; at tick 0
    /// it stays false even when `inside` is true — that gap IS the
    /// tick-0 deferral. NOT a latch: overwritten on every emitted
    /// transition.
    pub enter_delivered: Vec<bool>,
}

/// A save requested for tick `at_tick`, to be written by
/// [`step_gameplay`] the moment that tick is processed. `scene_hash`
/// is the hash of the scene file being rendered (for the save file's
/// version check); `saved` guards against a double write if the
/// system is invoked twice on the same tick.
#[derive(Resource, Debug)]
pub struct SaveRequest {
    pub at_tick: u32,
    pub path: PathBuf,
    pub scene_hash: Option<String>,
    pub saved: bool,
}

/// A snapshot to restore at scene setup. `scene_hash` is the hash of
/// the scene file being rendered NOW — it must equal
/// `snapshot.scene_hash`, or setup panics (a save from a different
/// scene version is a HARD ERROR, never a silent load).
#[derive(Resource, Debug)]
pub struct PendingRestore {
    pub snapshot: GameSnapshot,
    pub scene_hash: Option<String>,
}

/// Whether the scene has a `[physics]` table (loop 14, snapshot v2).
/// Inserted by [`setup_gameplay`] from `scene.physics.is_some()`;
/// [`step_gameplay`] reads it to decide the panic-vs-`None` branch in
/// [`build_snapshot`] — an empty physics query cannot distinguish "no
/// `[physics]` table" from "bodies failed to spawn", so the flag (not
/// the query) decides. Present for every `[gameplay]`/`[hud]` scene in
/// render mode AND run mode; absent only when `setup_gameplay`
/// early-returned (no `[gameplay]`/`[hud]`), in which case no save can
/// exist anyway.
#[derive(Resource, Debug, Clone, Copy)]
pub struct HasPhysics(pub bool);

// ---------------------------------------------------------------------------
// Save/load: declared-state snapshot
// ---------------------------------------------------------------------------

/// A declared-state snapshot (JSON). Versioned; the scene hash binds
/// it to one scene version. Version 2 (loop 14) adds a typed
/// `character` field (the kinematic controller state), a typed
/// `physics` field (one [`SnapshotBody`] per Avian body), explicit
/// delivered flags (`SnapshotInside.delivered` per trigger,
/// `zones_delivered` per `[[zone]]`), and the runtime `[state]`
/// values (loop 14 fix-up, acceptance B — see below). Versions 1..=2
/// are accepted on restore, routed through
/// [`validate_snapshot_for_scene`]; a snapshot that lacks
/// character/physics state for a scene that HAS the table is a hard
/// error naming the missing fields — never a silent reset to the
/// spawn pose.
///
/// Runtime `[state]` values (loop 14 fix-up, acceptance B): the
/// design doc's §2.4 v2 field list (character + physics + delivered
/// flags) never mentioned them, and `build_snapshot` never read
/// `GameStateValues` — so any `[state]` value a behaviour mutated
/// BEFORE the save tick was silently lost on restore (the restore
/// re-initialised state values from the scene declarations;
/// reproduced: `accept14-b.toml` at tick 20, `score` 1.0 vs 0.0 at
/// tick 21). `state_values` is the FULL runtime map
/// (`BTreeMap<String, f32>`, keyed by state name) as read from the
/// `GameStateValues` resource at the save tick, in run mode. It is
/// `None` for render-mode saves (the resource does not exist on the
/// render path and behaviours never run there, so runtime values
/// always equal the declared values) and for v1 files (the field
/// did not exist); both restore exactly as before, from the scene
/// declarations. When `Some`, validation requires the key set to
/// match the scene's declared `[state.values]` exactly, both
/// directions — an unknown key, or a declared key missing from the
/// snapshot, is a hard error naming the key.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameSnapshot {
    pub version: u32,
    pub scene_hash: Option<String>,
    pub seed: Option<u64>,
    pub tick: u32,
    pub health: Vec<SnapshotHealth>,
    pub states: Vec<SnapshotState>,
    pub inside: Vec<SnapshotInside>,
    pub events_emitted: usize,
    #[serde(default)]
    pub physics: Option<Vec<SnapshotBody>>,
    #[serde(default)]
    pub character: Option<SnapshotCharacter>,
    #[serde(default)]
    pub zones_delivered: Vec<SnapshotZoneDelivered>,
    /// Loop 14 fix-up (acceptance B): the runtime `[state]` values
    /// at the snapshot tick — the full `GameStateValues` map.
    /// `#[serde(default)]` so v1 files (and render-mode v2 saves,
    /// which never fill it) parse as `None` and restore exactly as
    /// today, from the scene declarations.
    #[serde(default)]
    pub state_values: Option<BTreeMap<String, f32>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotHealth {
    pub entity: String,
    pub current: f32,
    pub max: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotState {
    pub entity: String,
    pub state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotInside {
    pub zone: String,
    pub inside: bool,
    /// Loop 14 (snapshot v2): the explicit delivered flag for this
    /// trigger — the last EMITTED inside-value. `#[serde(default)]`
    /// so v1 files parse (default false; the v1 derivation rule in
    /// §2.4 then applies by version, not by presence).
    #[serde(default)]
    pub delivered: bool,
}

/// Loop 14 (snapshot v2): the kinematic character controller state
/// at the snapshot tick — from `CharacterState` + `CharacterSettings`
/// (`entity` is the RESOLVED `CharacterSettings.player`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotCharacter {
    pub entity: String,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub grounded: bool,
}

/// Loop 14 (snapshot v2): one Avian body's state at the snapshot
/// tick. `rotation` is `[x, y, z, w]` (xyzw) — the same component
/// order as the physics-trace `rot=` field. `name` is the
/// `PhysicsBody.name` (the `[[entity]]` name).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotBody {
    pub name: String,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub sleeping: bool,
}

/// Loop 14 (snapshot v2): the explicit delivered flag for one
/// `[[zone]]` — the last EMITTED inside-value for that zone name.
/// `#[serde(default)]` on the enclosing `Vec` (see `GameSnapshot`)
/// so v1 files parse as an empty list.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotZoneDelivered {
    pub zone: String,
    pub delivered: bool,
}

pub const SNAPSHOT_VERSION: u32 = 2;

pub fn snapshot_to_json(snapshot: &GameSnapshot) -> Result<String, String> {
    serde_json::to_string_pretty(snapshot)
        .map_err(|e| format!("cannot serialize snapshot: {e}"))
}

pub fn snapshot_from_json(text: &str) -> Result<GameSnapshot, String> {
    serde_json::from_str(text).map_err(|e| format!("invalid snapshot JSON: {e}"))
}

/// v1 derivation (§2.4 rule 5): for a version-1 snapshot,
/// trigger `enter_delivered` is `inside` per trigger, in
/// trigger order. Pure function so the derivation rule has a
/// unit test (§5.4, `snapshot_v1_derived_delivered`).
fn v1_enter_delivered(snapshot: &GameSnapshot) -> Vec<bool> {
    snapshot.inside.iter().map(|z| z.inside).collect()
}

/// Validate a parsed snapshot against the scene being restored into.
/// Versions 1..=2 are accepted; anything else is a hard error naming
/// the version. A snapshot that lacks character/physics state for a
/// scene that HAS the table is a hard error naming the missing fields
/// — never a silent reset to the spawn pose (loop 14). v1 derivation:
/// trigger delivered = inside; [[zone]] delivered stays false (§2.2).
/// This function DEFINES the derivation (rule 5) but does NOT apply
/// it — it takes the snapshot by shared reference; the restore
/// branch applies it via `v1_enter_delivered` (see the
/// restore-application step below). Zone names (rule 6, §2.4): a
/// snapshot zone name missing from the scene is a hard error; a
/// scene zone missing from the snapshot is a hard error for v2,
/// default false for v1. Runtime `[state]` values (rule 7, loop 14
/// fix-up, acceptance B): when `snapshot.state_values` is `Some`,
/// its key set must match the scene's declared `[state.values]`
/// exactly, both directions — an unknown key, or a declared key
/// missing from the snapshot, is a hard error naming the key. When
/// it is `None` (v1 files, render-mode saves) there is nothing to
/// check: the restore uses the scene declarations, exactly as
/// before.
pub fn validate_snapshot_for_scene(
    snapshot: &GameSnapshot,
    scene: &ParsedScene,
) -> Result<(), String> {
    // (1) Version in 1..=2, else a hard error naming the version.
    if !(1..=2).contains(&snapshot.version) {
        return Err(format!(
            "snapshot version {} is not supported (this engine accepts versions 1..=2)",
            snapshot.version
        ));
    }
    let has_character = scene.character.is_some();
    let has_physics = scene.physics.is_some();
    // (2) Character presence must match the scene's [character] table.
    match (has_character, &snapshot.character) {
        (true, None) => {
            return Err(format!(
                "snapshot is missing character state for a scene with a [character] table (player {:?}) — a save without character state cannot restore into this scene",
                scene.character.as_ref().map(|c| c.player.clone())
            ));
        }
        (false, Some(c)) => {
            return Err(format!(
                "snapshot carries character state for entity {:?} but the scene has no [character] table — refusing to restore state the scene cannot hold",
                c.entity
            ));
        }
        _ => {}
    }
    // (3) Physics presence must match the scene's [physics] table.
    match (has_physics, &snapshot.physics) {
        (true, None) => {
            return Err(
                "snapshot is missing physics state for a scene with a [physics] table — a save without physics state cannot restore into this scene"
                    .to_string(),
            );
        }
        (false, Some(_)) => {
            return Err(
                "snapshot carries physics state but the scene has no [physics] table — refusing to restore state the scene cannot hold"
                    .to_string(),
            );
        }
        _ => {}
    }
    // (4) Physics body name sets must match exactly, both directions.
    // The scene's physics bodies are the entities with a collider +
    // rigid body — the same pairing `setup_scene_file` spawns a
    // `PhysicsBundle` for. A partial restore is a silent reset and is
    // forbidden.
    if let Some(bodies) = &snapshot.physics {
        let scene_bodies: Vec<&str> = scene
            .entities
            .iter()
            .filter(|e| e.collider.is_some() && e.rigid_body.is_some())
            .map(|e| e.name.as_str())
            .collect();
        for b in bodies {
            if !scene_bodies.contains(&b.name.as_str()) {
                return Err(format!(
                    "snapshot physics body {:?} is not in the scene's physics bodies — refusing a partial restore",
                    b.name
                ));
            }
        }
        for name in &scene_bodies {
            if !bodies.iter().any(|b| b.name == *name) {
                return Err(format!(
                    "scene physics body {:?} is missing from the snapshot — refusing a partial restore",
                    name
                ));
            }
        }
    }
    // (5) v1 derivation — DEFINITION, not a validation check: when
    // `snapshot.version == 1`, trigger `delivered` is taken as
    // `inside` and `[[zone]]` delivered stays false (§2.2). This
    // function applies nothing; the restore branch applies the
    // derivation via `v1_enter_delivered` after this returns `Ok`.
    // (6) Zone names: a snapshot `zones_delivered` name missing from
    // the scene's `[[zone]]` names is a hard error naming the zone;
    // a scene zone missing from the snapshot is a hard error when
    // `version == 2`, and defaults to `delivered = false` when
    // `version == 1` (the documented v1 limitation, §2.2).
    let scene_zones: Vec<&str> = scene.zones.iter().map(|z| z.name.as_str()).collect();
    for zd in &snapshot.zones_delivered {
        if !scene_zones.contains(&zd.zone.as_str()) {
            return Err(format!(
                "snapshot zone {:?} is not in the scene's [[zone]] tables — refusing a partial restore",
                zd.zone
            ));
        }
    }
    if snapshot.version == 2 {
        for name in &scene_zones {
            if !snapshot.zones_delivered.iter().any(|zd| zd.zone == *name) {
                return Err(format!(
                    "scene zone {:?} is missing from the snapshot's zones_delivered — refusing a partial restore",
                    name
                ));
            }
        }
    }
    // (7) Runtime `[state]` values (loop 14 fix-up, acceptance B):
    // when present, the key set must match the scene's declared
    // `[state.values]` exactly, both directions — a partial map is
    // a silent reset and is forbidden, exactly as for physics
    // bodies (rule 4) and zones (rule 6). `None` (v1 files,
    // render-mode saves) skips this rule: the restore uses the
    // scene declarations.
    if let Some(values) = &snapshot.state_values {
        for key in values.keys() {
            if !scene.state_values.contains_key(key) {
                return Err(format!(
                    "snapshot state value {:?} is not declared in the scene's [state] values — refusing a partial restore",
                    key
                ));
            }
        }
        for key in scene.state_values.keys() {
            if !values.contains_key(key) {
                return Err(format!(
                    "scene state value {:?} is missing from the snapshot's state_values — refusing a partial restore",
                    key
                ));
            }
        }
    }
    Ok(())
}

/// The ticks of `lines` in `from_tick..=to_tick`, in order.
fn in_range(lines: &[TraceLine], from_tick: u32, to_tick: u32) -> Vec<&TraceLine> {
    lines
        .iter()
        .filter(|l| l.tick >= from_tick && l.tick <= to_tick)
        .collect()
}

/// Load a `trace.jsonl` file (one JSON object per line) for the
/// save/load gate.
pub fn load_trace(path: &Path) -> Result<Vec<TraceLine>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read trace {}: {e}", path.display()))?;
    let mut lines = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        lines.push(
            serde_json::from_str::<TraceLine>(line)
                .map_err(|e| format!("{} line {}: invalid trace JSON: {e}", path.display(), i + 1))?,
        );
    }
    Ok(lines)
}

/// Compare two traces over ticks `from_tick..=to_tick` (inclusive):
/// same ticks, same JSON per tick, in order. Returns the first
/// mismatch as a human-readable string, or `None` on equality.
pub fn compare_traces(
    a: &[TraceLine],
    b: &[TraceLine],
    from_tick: u32,
    to_tick: u32,
) -> Option<String> {
    let sa = in_range(a, from_tick, to_tick);
    let sb = in_range(b, from_tick, to_tick);
    if sa.len() != sb.len() {
        return Some(format!(
            "trace length differs over ticks {from_tick}..={to_tick}: {} vs {} lines",
            sa.len(),
            sb.len()
        ));
    }
    for (la, lb) in sa.iter().zip(sb.iter()) {
        if la.tick != lb.tick {
            return Some(format!("tick mismatch: {} vs {}", la.tick, lb.tick));
        }
        let (ja, jb) = (
            serde_json::to_string(la).unwrap_or_default(),
            serde_json::to_string(lb).unwrap_or_default(),
        );
        if ja != jb {
            return Some(format!("tick {} differs:\n  A: {ja}\n  B: {jb}", la.tick));
        }
    }
    None
}

/// Load a `state-trace.json` file (the `StateTraceFile` JSON written
/// by headless run mode) and return its per-tick entries as
/// (tick, JSON value) pairs, in file order. Parsed as
/// `serde_json::Value` (not `TraceEntry` — that struct is
/// `Serialize`-only), so key order cannot affect the comparison.
pub fn load_state_trace(path: &Path) -> Result<Vec<(u32, serde_json::Value)>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read state trace {}: {e}", path.display()))?;
    let file: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("{}: invalid state-trace JSON: {e}", path.display()))?;
    let ticks = file
        .get("ticks")
        .and_then(|t| t.as_array())
        .ok_or_else(|| format!("{}: state-trace JSON has no \"ticks\" array", path.display()))?;
    let mut out = Vec::new();
    for entry in ticks {
        let tick = entry
            .get("tick")
            .and_then(|t| t.as_u64())
            .ok_or_else(|| format!("{}: state-trace entry has no numeric \"tick\"", path.display()))?;
        out.push((tick as u32, entry.clone()));
    }
    Ok(out)
}

/// Compare two state traces over ticks `from_tick..=to_tick`
/// (inclusive): same ticks, same JSON per tick, in order. Same shape
/// as [`compare_traces`]; the caller names the files in the mismatch.
pub fn compare_state_traces(
    a: &[(u32, serde_json::Value)],
    b: &[(u32, serde_json::Value)],
    from_tick: u32,
    to_tick: u32,
) -> Option<String> {
    let sa: Vec<&(u32, serde_json::Value)> = a
        .iter()
        .filter(|(t, _)| *t >= from_tick && *t <= to_tick)
        .collect();
    let sb: Vec<&(u32, serde_json::Value)> = b
        .iter()
        .filter(|(t, _)| *t >= from_tick && *t <= to_tick)
        .collect();
    if sa.len() != sb.len() {
        return Some(format!(
            "state-trace length differs over ticks {from_tick}..={to_tick}: {} vs {} entries",
            sa.len(),
            sb.len()
        ));
    }
    for ((ta, ea), (tb, eb)) in sa.iter().zip(sb.iter()) {
        if ta != tb {
            return Some(format!("state-trace tick mismatch: {ta} vs {tb}"));
        }
        if ea != eb {
            return Some(format!(
                "state-trace tick {ta} differs:\n  A: {}\n  B: {}",
                serde_json::to_string(ea).unwrap_or_default(),
                serde_json::to_string(eb).unwrap_or_default()
            ));
        }
    }
    None
}

/// Load a physics trace (`trace.txt`) and group its per-tick lines by
/// tick. The first line is the version header
/// (`TRACE_VERSION_LINE`); every other non-empty line starts with
/// `tick N `. Returns the header plus the per-tick line sets
/// (each tick's lines SORTED, so the comparison is a line-SET
/// comparison — the trace format is deterministic text, but event
/// lines within a tick carry no order guarantee).
pub fn load_physics_trace(path: &Path) -> Result<(String, BTreeMap<u32, Vec<String>>), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read physics trace {}: {e}", path.display()))?;
    let mut header = String::new();
    let mut header_seen = false;
    let mut ticks: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if !header_seen {
            header = line.to_string();
            header_seen = true;
            continue;
        }
        let rest = line
            .strip_prefix("tick ")
            .ok_or_else(|| format!("{} line {}: physics trace line does not start with \"tick \": {line:?}", path.display(), i + 1))?;
        let (num, _) = rest.split_once(' ').ok_or_else(|| {
            format!(
                "{} line {}: physics trace line has no tick number: {line:?}",
                path.display(),
                i + 1
            )
        })?;
        let tick: u32 = num.parse().map_err(|_| {
            format!(
                "{} line {}: physics trace line has an invalid tick number: {line:?}",
                path.display(),
                i + 1
            )
        })?;
        ticks.entry(tick).or_default().push(line.to_string());
    }
    for lines in ticks.values_mut() {
        lines.sort();
    }
    Ok((header, ticks))
}

/// Compare two physics traces over ticks `from_tick..=to_tick`
/// (inclusive): the version headers must match, and every tick in
/// range must carry the same line SET (byte-identical lines, order
/// within a tick ignored). Ticks outside the range are ignored — the
/// restore run's PostStartup line is stamped `tick 0` with the
/// restored state, which is outside the restore comparison range by
/// construction (§0).
pub fn compare_physics_traces(
    a: &(String, BTreeMap<u32, Vec<String>>),
    b: &(String, BTreeMap<u32, Vec<String>>),
    from_tick: u32,
    to_tick: u32,
) -> Option<String> {
    if a.0 != b.0 {
        return Some(format!(
            "physics trace version header differs: {:?} vs {:?}",
            a.0, b.0
        ));
    }
    for tick in from_tick..=to_tick {
        let la = a.1.get(&tick);
        let lb = b.1.get(&tick);
        match (la, lb) {
            (None, None) => {}
            (Some(_), None) | (None, Some(_)) => {
                return Some(format!(
                    "physics trace tick {tick} present in one run only"
                ));
            }
            (Some(la), Some(lb)) => {
                if la != lb {
                    return Some(format!(
                        "physics trace tick {tick} differs:\n  A: {}\n  B: {}",
                        la.join(" | "),
                        lb.join(" | ")
                    ));
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// HUD templates
// ---------------------------------------------------------------------------

/// Validate a HUD text template at parse time. Placeholders are
/// `{health:<entity>}`, `{max_health:<entity>}`, `{state:<entity>}`,
/// `{tick}`. Returns `Err` naming the bad placeholder (loop-8 lesson:
/// validation errors name the value). `entities` is the set of
/// declared entity names (expanded names, after kit expansion).
pub fn validate_hud_template(template: &str, entities: &HashSet<String>) -> Result<(), String> {
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            return Err(format!(
                "HUD template {template:?} has an unclosed '{{' placeholder"
            ));
        };
        let ph = &after[..close];
        if ph == "tick" {
            // Valid.
        } else if let Some(entity) = ph.strip_prefix("health:") {
            if !entities.contains(entity) {
                return Err(format!(
                    "HUD template {template:?} references unknown entity {entity:?} in placeholder {{{ph}}}"
                ));
            }
        } else if let Some(entity) = ph.strip_prefix("max_health:") {
            if !entities.contains(entity) {
                return Err(format!(
                    "HUD template {template:?} references unknown entity {entity:?} in placeholder {{{ph}}}"
                ));
            }
        } else if let Some(entity) = ph.strip_prefix("state:") {
            if !entities.contains(entity) {
                return Err(format!(
                    "HUD template {template:?} references unknown entity {entity:?} in placeholder {{{ph}}}"
                ));
            }
        } else {
            return Err(format!(
                "HUD template {template:?} has unknown placeholder {{{ph}}}; valid placeholders are {{health:<entity>}}, {{max_health:<entity>}}, {{state:<entity>}}, {{tick}}"
            ));
        }
        rest = &after[close + 1..];
    }
    Ok(())
}

/// Render a HUD text template from current state. Health values print
/// without a decimal when whole (`100`, not `100.0`) so the HUD reads
/// like a game HUD, not a float dump. Unknown entities / missing
/// components render as `?` — this cannot happen for a validated
/// scene (parse time proves the entity exists and has the component),
/// so `?` is a loud marker, never a silent blank.
pub fn render_hud_template(
    template: &str,
    tick: u32,
    health: &BTreeMap<String, (f32, f32)>,
    state: &BTreeMap<String, String>,
) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let ph = &after[..close];
                if ph == "tick" {
                    out.push_str(&tick.to_string());
                } else if let Some(entity) = ph.strip_prefix("health:") {
                    match health.get(entity) {
                        Some((current, _)) => out.push_str(&fmt_health(*current)),
                        None => out.push('?'),
                    }
                } else if let Some(entity) = ph.strip_prefix("max_health:") {
                    match health.get(entity) {
                        Some((_, max)) => out.push_str(&fmt_health(*max)),
                        None => out.push('?'),
                    }
                } else if let Some(entity) = ph.strip_prefix("state:") {
                    match state.get(entity) {
                        Some(s) => out.push_str(s),
                        None => out.push('?'),
                    }
                } else {
                    // Unvalidated template: keep the placeholder visible.
                    out.push('{');
                    out.push_str(ph);
                    out.push('}');
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn fmt_health(v: f32) -> String {
    if v == v.trunc() && v.abs() < 1_000_000.0 {
        format!("{}", v as i64)
    } else {
        format!("{v:.1}")
    }
}

// ---------------------------------------------------------------------------
// Scene setup (Startup, chained after `setup_scene_file`)
// ---------------------------------------------------------------------------

/// Attach gameplay components, insert the runtime resources, apply a
/// pending restore, and spawn the HUD. Runs once per scene-file
/// render, chained after `setup_scene_file` (so the named entities and
/// the camera already exist — chained Startup systems flush commands
/// between them).
pub fn setup_gameplay(
    mut commands: Commands,
    scene_data: Res<SceneFileData>,
    targets: Query<(Entity, &TimelineTarget)>,
    cameras: Query<Entity, With<Camera3d>>,
    pending: Option<Res<PendingRestore>>,
    save: Option<Res<SaveRequest>>,
    // Loop 14 (snapshot v2): the restore branch mutates the
    // character controller state (run mode only — the resource does
    // not exist in render mode) and sets the player entity's
    // Transform; the existing `targets` query carries no Transform,
    // so a second query is required.
    character_state: Option<ResMut<CharacterState>>,
    mut transforms: Query<(&mut Transform, &TimelineTarget)>,
    // Loop 14 (snapshot v2): the restore branch overwrites Avian
    // body components by name. Non-wasm only — `crate::physics`
    // does not exist on wasm32, so the query type does not exist
    // there either; a physics restore on wasm panics naming the
    // limitation (see the restore branch).
    #[cfg(not(target_arch = "wasm32"))]
    mut physics_restore_q: Query<(
        Entity,
        &PhysicsBody,
        &mut Position,
        &mut Rotation,
        &mut LinearVelocity,
        &mut AngularVelocity,
    )>,
    // Loop 14 (snapshot v2, §2.4 rule 6): the restore branch
    // overwrites `ZoneStates.delivered` from the snapshot. Present
    // in run mode only (`insert_game_resources` runs in game mode);
    // `None` in render mode, where the restore skips it.
    zone_states: Option<ResMut<ZoneStates>>,
    // Loop 14 fix-up (acceptance B): the restore branch overwrites
    // the runtime `[state]` values from the snapshot. Present in
    // run mode only (`insert_game_resources` runs in game mode);
    // `None` in render mode, where a snapshot carrying state
    // values is a hard error (see the restore branch — the values
    // would otherwise be silently dropped).
    state_values: Option<ResMut<GameStateValues>>,
) {
    let scene: &ParsedScene = &scene_data.0;
    let has_gameplay = scene.gameplay.is_some();
    let hud = scene.hud.as_ref().filter(|h| h.enabled);
    let restore = pending.as_deref();
    if !has_gameplay && hud.is_none() {
        if restore.is_some() {
            panic!("cannot restore a save: this scene has no [gameplay] table, so there is no declared state to restore into");
        }
        return;
    }
    // The save request only makes sense with gameplay to snapshot.
    if save.is_some() && !has_gameplay {
        panic!("--save requested but this scene has no [gameplay] table, so there is no declared state to snapshot");
    }
    // Loop 14 (snapshot v2): whether the scene has a `[physics]`
    // table, for `step_gameplay`'s panic-vs-`None` branch in
    // `build_snapshot`. Inserted after the early return above, so it
    // is present for every `[gameplay]`/`[hud]` scene in render mode
    // AND run mode (`setup_gameplay` runs in both — `run_unified`
    // chains it unconditionally in Startup).
    commands.insert_resource(HasPhysics(scene.physics.is_some()));
    let is_restore = restore.is_some();

    if let Some(cfg) = &scene.gameplay {
        // Attach Health + GameState to the named entities.
        for entity in &scene.entities {
            if let Some(hp) = entity.gameplay_health() {
                let Some((ent, _)) = targets.iter().find(|(_, t)| t.0 == entity.name) else {
                    panic!(
                        "gameplay setup: entity {:?} (with [entity.gameplay]) was not spawned",
                        entity.name
                    );
                };
                commands.entity(ent).insert(Health {
                    current: hp,
                    max: hp,
                });
            }
        }
        for machine in &cfg.machines {
            let Some((ent, _)) = targets.iter().find(|(_, t)| t.0 == machine.entity) else {
                panic!(
                    "gameplay setup: state-machine entity {:?} was not spawned",
                    machine.entity
                );
            };
            commands.entity(ent).insert(GameState {
                state: machine.initial.clone(),
            });
        }
        // Fresh run: the runtime starts unprocessed (tick 0 is
        // processed by the first step_gameplay invocation, during
        // pre-roll — deterministic, and the event log gets tick-0
        // events exactly once). A restore run overwrites all three
        // resources below instead.
        if !is_restore {
            commands.insert_resource(GameplayState {
                config: cfg.clone(),
                started: false,
                last_processed: 0,
                inside: vec![false; cfg.triggers.len()],
                enter_delivered: vec![false; cfg.triggers.len()],
            });
            commands.insert_resource(GameEventLog {
                seed: scene.seed,
                events: Vec::new(),
            });
            commands.insert_resource(GameTrace::default());
        }
    }

    // Restore: rebuild-then-reapply. The scene hash must match the
    // save's, or this is a hard error (see PendingRestore docs).
    // The Health / GameState inserts above already attached the
    // components; these inserts overwrite them with the saved values.
    if let Some(restore) = restore {
        let snap = &restore.snapshot;
        // Loop 14 (snapshot v2): versions 1..=2 are accepted; the
        // snapshot is validated against the scene BEFORE anything is
        // applied (replacing the old version-equality panic).
        // `validate_snapshot_for_scene` applies nothing — it returns
        // `Ok`/`Err` only; the derivation (rule 5) is applied by the
        // `enter_delivered` initialisation below.
        if let Err(e) = validate_snapshot_for_scene(snap, scene) {
            panic!("cannot restore save: {e}");
        }
        if snap.scene_hash != restore.scene_hash {
            panic!(
                "cannot restore save: it was recorded for scene hash {:?} but this scene's hash is {:?} — a save from a different scene version is a hard error, not a silent load",
                snap.scene_hash, restore.scene_hash
            );
        }
        // Health / states / inside-flags, by name. A name missing from
        // the rebuilt scene is a hard error — the scene changed under
        // the save (the hash check above should have caught it, but a
        // renamed entity with an identical file hash is impossible, so
        // this is a belt-and-braces programming-error guard).
        for h in &snap.health {
            let Some((ent, _)) = targets.iter().find(|(_, t)| t.0 == h.entity) else {
                panic!("cannot restore save: entity {:?} is not in the rebuilt scene", h.entity);
            };
            commands.entity(ent).insert(Health {
                current: h.current,
                max: h.max,
            });
        }
        for s in &snap.states {
            let Some((ent, _)) = targets.iter().find(|(_, t)| t.0 == s.entity) else {
                panic!("cannot restore save: entity {:?} is not in the rebuilt scene", s.entity);
            };
            commands.entity(ent).insert(GameState {
                state: s.state.clone(),
            });
        }
        let mut state = GameplayState {
            config: scene
                .gameplay
                .clone()
                .expect("restore requires a [gameplay] table"),
            started: true,
            last_processed: snap.tick,
            inside: vec![false; snap.inside.len()],
            // §2.4 rule (5): version-conditional delivered initialisation.
            // v2: explicit flags from the snapshot. v1: derived —
            // delivered = inside (v1 files carry no delivered flags;
            // #[serde(default)] would give false, which is WRONG for a
            // spawn-inside trigger — it would suppress the tick-1 enter).
            enter_delivered: if snap.version == 1 {
                v1_enter_delivered(snap)
            } else {
                snap.inside.iter().map(|z| z.delivered).collect()
            },
        };
        for (i, zone) in snap.inside.iter().enumerate() {
            if i < state.inside.len() {
                state.inside[i] = zone.inside;
            }
        }
        commands.insert_resource(state);
        // The event log of a restore run starts empty (see GameEventLog
        // docs); the snapshot only records how many events the
        // pre-save run emitted, so the count stays auditable.
        commands.insert_resource(GameEventLog {
            seed: scene.seed,
            events: Vec::new(),
        });
        commands.insert_resource(GameTrace::default());
        // The restored tick is written into the trace as a seam marker
        // by step_gameplay on its first run (see RestoredTick).
        commands.insert_resource(RestoredTick(snap.tick));
        // Loop 14 (snapshot v2): restore the character controller
        // state. The `CharacterState` resource is inserted by
        // `insert_game_resources` BEFORE Startup (run mode only); the
        // player entity's `Transform` is set to the snapshotted
        // position — the controller derives `Transform` from
        // `CharacterState` each tick, so they agree post-step.
        if let Some(c) = &snap.character {
            let Some(mut cs) = character_state else {
                panic!("cannot restore character state in render mode: no CharacterState resource — restore character saves in run mode");
            };
            cs.position = Vec3::from_array(c.position);
            cs.velocity = Vec3::from_array(c.velocity);
            cs.grounded = c.grounded;
            let Some((mut tr, _)) = transforms.iter_mut().find(|(_, t)| t.0 == c.entity)
            else {
                panic!(
                    "cannot restore save: character entity {:?} is not in the rebuilt scene",
                    c.entity
                );
            };
            tr.translation = Vec3::from_array(c.position);
        }
        // Loop 14 (snapshot v2): restore Avian body state by name.
        // Validate rule (4) already enforced name-set equality
        // before any state was applied, so every row matches exactly
        // one snapshot body and vice versa; a name with no match is
        // unreachable after validation, and if observed is a panic
        // naming the body. `Sleeping` is toggled via `commands` (a
        // `Query` cannot insert/remove components).
        // DESIGN GAP FOUND BY THE GATE (loop 14, Team 4 — see the
        // loop report): overwriting the Avian components is NOT
        // sufficient on its own. Avian's `transform_to_position`
        // (Update/Prepare, first run) sees the newly-added
        // `GlobalTransform` (spawn pose) as changed and `Position`
        // as newly-added (=> "not changed") and copies
        // `GlobalTransform` -> `Position`, silently reverting the
        // restored position to the spawn pose (measured: restore
        // wrote y=1.9984105, the first pre-roll Update read y=2.0;
        // velocity survived because it is not synced from
        // `Transform`). The restore MUST therefore also set the
        // entity's `Transform` (translation + rotation) from the
        // snapshot, exactly as the character restore above sets the
        // player `Transform`: with `Transform == Position`,
        // `transform_to_position`'s copy is a no-op (Avian
        // propagates `Transform` -> `GlobalTransform` in the same
        // Prepare chain, before `transform_to_position` runs).
        // Without this the physics restore is a silent reset — the
        // thing §2.4 forbids. §5.4's restore step lists only the
        // Avian components; the `Transform` set is the minimal
        // completion that step needs, using the `transforms` query
        // §5.4 already mandates for the character restore.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(bodies) = &snap.physics {
            for (entity, marker, mut pos, mut rot, mut lin_vel, mut ang_vel) in
                physics_restore_q.iter_mut()
            {
                let Some(b) = bodies.iter().find(|b| b.name == marker.name) else {
                    panic!(
                        "cannot restore save: physics body {:?} has no snapshot entry (validation should have rejected this save)",
                        marker.name
                    );
                };
                pos.0 = Vec3::from_array(b.position);
                rot.0 = Quat::from_array(b.rotation);
                lin_vel.0 = Vec3::from_array(b.linear_velocity);
                ang_vel.0 = Vec3::from_array(b.angular_velocity);
                // See the DESIGN GAP note above: the entity's
                // `Transform` must agree with the restored `Position`
                // / `Rotation`, or Avian's `transform_to_position`
                // reverts them to the spawn pose on the first Update.
                let Some((mut tr, _)) = transforms.iter_mut().find(|(_, t)| t.0 == marker.name)
                else {
                    panic!(
                        "cannot restore save: physics body {:?} has no Transform (setup should have spawned one)",
                        marker.name
                    );
                };
                tr.translation = Vec3::from_array(b.position);
                tr.rotation = Quat::from_array(b.rotation);
                if b.sleeping {
                    commands.entity(entity).insert(Sleeping);
                } else {
                    commands.entity(entity).remove::<Sleeping>();
                }
            }
        }
        // On wasm this half is compiled out — the parameter does not
        // exist and a restore of a physics snapshot panics naming the
        // limitation.
        #[cfg(target_arch = "wasm32")]
        if snap.physics.is_some() {
            panic!("cannot restore save: physics snapshots cannot be restored on wasm (crate::physics does not exist there)");
        }
        // Loop 14 (snapshot v2, §2.4 rule 6): restore `[[zone]]`
        // delivered flags from the snapshot (run mode only —
        // `ZoneStates` exists only when `insert_game_resources`
        // ran). For v2, validate rule (6) already required every
        // scene zone to be present; for v1 `zones_delivered` is
        // empty, so every zone keeps its initialised `false` — the
        // documented v1 limitation (§2.2).
        if let Some(mut zs) = zone_states {
            for zd in &snap.zones_delivered {
                zs.delivered.insert(zd.zone.clone(), zd.delivered);
            }
        }
        // Loop 14 fix-up (acceptance B): restore the runtime
        // `[state]` values from the snapshot, overriding the
        // scene-declared values `insert_game_resources` wrote into
        // the resource. `None` (v1 files, render-mode saves) means
        // "no runtime values captured" — the declared values stand,
        // exactly as before. `Some` with no resource (render mode)
        // is a hard error, mirroring the character restore above:
        // the values would otherwise be silently dropped.
        if let Some(values) = &snap.state_values {
            let Some(mut sv) = state_values else {
                panic!("cannot restore state values in render mode: no GameStateValues resource — restore state-value saves in run mode");
            };
            sv.0 = values.clone();
        }
    }

    // HUD: text + bars bound to game state. The camera gets the
    // IsDefaultUiCamera marker so the UI renders into this camera's
    // offscreen target (headless) — without it, root nodes fall back
    // to the primary-window camera, which does not exist headless and
    // the HUD would render nowhere. Spawned at setup, never mid-run
    // (font loading is async; the pre-roll frames settle the atlas).
    if let Some(hud) = hud {
        // update_hud reads this resource every frame.
        commands.insert_resource(hud.clone());
        let Some(cam) = cameras.iter().next() else {
            panic!("HUD setup: no camera found to mark as the default UI camera");
        };
        commands.entity(cam).insert(IsDefaultUiCamera);
        // Initial render values: tick 0 state (full health, initial
        // states) — update_hud refreshes from tick 1 on.
        let mut health0: BTreeMap<String, (f32, f32)> = BTreeMap::new();
        let mut state0: BTreeMap<String, String> = BTreeMap::new();
        if let Some(cfg) = &scene.gameplay {
            for entity in &scene.entities {
                if let Some(hp) = entity.gameplay_health() {
                    health0.insert(entity.name.clone(), (hp, hp));
                }
            }
            for machine in &cfg.machines {
                state0.insert(machine.entity.clone(), machine.initial.clone());
            }
        }
        if let Some(restore) = restore {
            for h in &restore.snapshot.health {
                health0.insert(h.entity.clone(), (h.current, h.max));
            }
            for s in &restore.snapshot.states {
                state0.insert(s.entity.clone(), s.state.clone());
            }
        }
        let tick0 = restore.map(|r| r.snapshot.tick).unwrap_or(0);
        for text in &hud.texts {
            let rendered = render_hud_template(&text.template, tick0, &health0, &state0);
            commands.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(text.position[0]),
                    top: Val::Px(text.position[1]),
                    ..default()
                },
                Text::new(rendered),
                TextFont {
                    font_size: FontSize::Px(text.font_size),
                    ..default()
                },
                TextColor(Color::srgb_u8(text.color[0], text.color[1], text.color[2])),
                HudTextBinding {
                    id: text.id.clone(),
                    template: text.template.clone(),
                },
            ));
        }
        for bar in &hud.bars {
            commands
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(bar.position[0]),
                        top: Val::Px(bar.position[1]),
                        width: Val::Px(bar.size[0]),
                        height: Val::Px(bar.size[1]),
                        ..default()
                    },
                    BackgroundColor(Color::srgb_u8(
                        bar.background[0],
                        bar.background[1],
                        bar.background[2],
                    )),
                ))
                .with_children(|parent| {
                    parent.spawn((
                        Node {
                            width: Val::Px(bar.size[0]),
                            height: Val::Px(bar.size[1]),
                            ..default()
                        },
                        BackgroundColor(Color::srgb_u8(bar.color[0], bar.color[1], bar.color[2])),
                        HudBarFill {
                            entity: bar.entity.clone(),
                            full_width: bar.size[0],
                        },
                    ));
                });
        }
        // Buttons are windowed-only: parsed + validated, never spawned
        // headless. Team 1 calls spawn_interactive_hud from `director
        // run`. Spawning one here would read live input that does not
        // exist headless — and could never be pinned.
    }
}

/// Marker resource: the tick a restore resumed from (so the trace
/// shows the seam). Inserted by `setup_gameplay` on restore runs only.
#[derive(Resource, Debug)]
pub struct RestoredTick(pub u32);

// ---------------------------------------------------------------------------
// The tick-driven gameplay step
// ---------------------------------------------------------------------------

/// Process every unprocessed tick up to `FrameTick`, in tick order.
/// Damage → triggers → state transitions → trace line, per tick.
/// A no-op when the scene has no gameplay (no `GameplayState`
/// resource) and a no-op on duplicate invocations with no new tick.
#[allow(clippy::too_many_arguments)]
pub fn step_gameplay(
    tick: Res<FrameTick>,
    mut state: Option<ResMut<GameplayState>>,
    mut health_q: Query<(&mut Health, &TimelineTarget)>,
    mut states_q: Query<(&mut GameState, &TimelineTarget)>,
    transforms: Query<(&Transform, &TimelineTarget)>,
    mut log: Option<ResMut<GameEventLog>>,
    mut trace: Option<ResMut<GameTrace>>,
    mut events: MessageWriter<GameEvent>,
    mut save: Option<ResMut<SaveRequest>>,
    restored: Option<Res<RestoredTick>>,
    mut restored_noted: Local<bool>,
    // Loop 14 (snapshot v2): the character state + settings (both
    // `Option<Res<…>>` — absent in render mode, present in run mode),
    // the game-mode marker, and the `[physics]` flag resource.
    character_state: Option<Res<CharacterState>>,
    character_settings: Option<Res<CharacterSettings>>,
    zones: Option<Res<ZoneStates>>,
    has_physics: Option<Res<HasPhysics>>,
    // Loop 14 (snapshot v2): the physics body query — MANDATORY
    // (empty when the scene has no `[physics]`), non-wasm only.
    #[cfg(not(target_arch = "wasm32"))]
    physics_q: Query<(
        &PhysicsBody,
        &Position,
        &Rotation,
        &LinearVelocity,
        &AngularVelocity,
        Option<&Sleeping>,
    )>,
) {
    let Some(mut st) = state.as_mut() else {
        return;
    };
    let Some(log) = log.as_mut() else {
        return;
    };
    let Some(trace) = trace.as_mut() else {
        return;
    };
    // Restore seam marker: the first invocation on a restore run
    // writes a trace line for the snapshot tick itself (state as
    // restored, no events) so the continuation trace names its seam
    // instead of starting silently mid-run.
    if let Some(r) = restored {
        if !*restored_noted {
            *restored_noted = true;
            let mut health_map: BTreeMap<String, f32> = BTreeMap::new();
            for (h, t) in health_q.iter() {
                health_map.insert(t.0.clone(), h.current);
            }
            let mut state_map: BTreeMap<String, String> = BTreeMap::new();
            for (s, t) in states_q.iter() {
                state_map.insert(t.0.clone(), s.state.clone());
            }
            let mut inside_map: BTreeMap<String, bool> = BTreeMap::new();
            for (zone, inside) in st.config.triggers.iter().zip(st.inside.iter()) {
                inside_map.insert(zone.name.clone(), *inside);
            }
            trace.lines.push(TraceLine {
                tick: r.0,
                health: health_map,
                state: state_map,
                inside: inside_map.clone(),
                zones: inside_map,
                events: vec!["restored".to_string()],
            });
        }
    }

    let start = if st.started {
        st.last_processed.saturating_add(1)
    } else {
        0
    };
    if tick.0 < start {
        return; // Duplicate invocation with no new tick (FixedUpdate
        // under team 1 can invoke twice per rendered frame).
    }
    for t in start..=tick.0 {
        step_tick(
            t,
            &mut st,
            &mut health_q,
            &mut states_q,
            &transforms,
            log,
            trace,
            &mut events,
        );
        st.last_processed = t;
        // Save at the tick boundary: the snapshot is the state AFTER
        // tick t is fully processed (damage, triggers, transitions,
        // trace line all applied).
        if let Some(save) = save.as_mut() {
            if !save.saved && save.at_tick == t {
                // Loop 14 (snapshot v2, §5.4 deferred capture,
                // Round 7): in run mode (`zones` is `Some`) do NOT
                // build the snapshot or write the file here.
                // `step_gameplay` runs in `FixedUpdate`; the solver
                // step for this tick runs in `Update` AFTER it, so a
                // build here would read PRE-step physics — at T = 3
                // the snapshot would hold y = 1.9984105,
                // v = −0.1635 (the trace's tick-2 state, one solver
                // step behind the tick it claims). The `SaveRequest`
                // resource IS the arming — no new resource, no new
                // flag — and the NEW `capture_snapshot` system (in
                // `Update`, after `StepSimulation`) builds the
                // snapshot and writes the file. Render mode (`zones`
                // is `None`) builds and writes immediately exactly
                // as before: render-mode saves carry `physics: null`
                // by design, so solver timing cannot change their
                // values.
                if zones.is_none() {
                    let seed = log.seed;
                    // Loop 14 (snapshot v2): the `HasPhysics` flag
                    // decides the panic-vs-`None` branch in
                    // `build_snapshot`. Render mode only here — this
                    // block runs only when `zones` is `None` (in run
                    // mode the `zones.is_none()` gate above skips
                    // it): the value is ignored when the resource is
                    // absent (`build_snapshot` fills nulls by
                    // design), so a missing resource is not an error
                    // there. The run-mode `HasPhysics`-missing panic
                    // lives in `capture_snapshot` (§5.4).
                    let has_physics_flag = match &has_physics {
                        Some(h) => h.0,
                        None => false,
                    };
                    // Loop 14 fix-up (acceptance B): this branch
                    // runs ONLY in render mode (`zones.is_none()` —
                    // run-mode saves go through the deferred
                    // `capture_snapshot` instead), and the render
                    // path has no `GameStateValues` resource
                    // (`insert_game_resources` never runs there) and
                    // no behaviour system, so there are no runtime
                    // state values to capture — the snapshot carries
                    // `state_values: None` and the restore uses the
                    // scene declarations, exactly as before. This is
                    // not a skipped capture: Bevy caps a system at
                    // 16 parameters and `step_gameplay` already has
                    // 16, so a 17th (`Option<Res<GameStateValues>>`)
                    // does not compile — and it would always read
                    // `None` here anyway.
                    #[cfg(not(target_arch = "wasm32"))]
                    let snap = build_snapshot(
                        &st,
                        &health_q,
                        &states_q,
                        log.events.len(),
                        seed,
                        save,
                        character_state.as_ref(),
                        character_settings.as_ref(),
                        zones.as_ref(),
                        has_physics_flag,
                        None,
                        &physics_q,
                    );
                    #[cfg(target_arch = "wasm32")]
                    let snap = build_snapshot(
                        &st,
                        &health_q,
                        &states_q,
                        log.events.len(),
                        seed,
                        save,
                        character_state.as_ref(),
                        character_settings.as_ref(),
                        zones.as_ref(),
                        has_physics_flag,
                        None,
                    );
                    match snapshot_to_json(&snap) {
                        Ok(text) => {
                            if let Err(e) = std::fs::write(&save.path, text) {
                                panic!(
                                    "cannot write save file {}: {e}",
                                    save.path.display()
                                );
                            }
                            save.saved = true;
                        }
                        Err(e) => panic!("cannot serialize snapshot: {e}"),
                    }
                }
            }
        }
    }
    st.started = true;
}

/// Deferred snapshot capture (loop 14, snapshot v2, §5.4 deferred
/// capture, Round 7). Runs in `Update` in the game-mode branch of
/// `run_unified`, ordered after
/// `avian3d::prelude::PhysicsSystems::StepSimulation` when the scene
/// has `[physics]` (unordered otherwise) — so the snapshot's physics
/// is the state AFTER the tick-`T` solver step, exactly the values on
/// the physics trace's tick-`T` line (§0: gameplay/character after
/// tick `T` in `FixedUpdate`, physics after the tick-`T` solver step
/// in `Update`).
///
/// `step_gameplay` (in `FixedUpdate`) only ARMS the save in run mode
/// — the `SaveRequest` resource IS the arming — and this system fires
/// exactly when `!save.saved && save.at_tick == tick.0`, calls
/// `build_snapshot` with the same inputs `step_gameplay` would have
/// used, writes the file via `snapshot_to_json`, and sets
/// `save.saved = true`. The missed-window guard panics if the tick
/// has moved past `at_tick` with no write: the capture window is
/// exactly the `Update` of tick `T`, and a late capture would
/// silently write tick-(`T+1`) physics under a tick-`T` label.
/// Tick-0 saves: during pre-roll `step_gameplay` processes tick 0 in
/// the first `FixedUpdate` and the capture fires in the following
/// `Update`; the solver has not stepped yet in pre-roll, so the
/// captured physics is the spawn pose — which IS tick 0's physics.
/// Render mode never wires this system (`zones` is `None` there and
/// `step_gameplay` builds + writes immediately).
#[allow(clippy::too_many_arguments)]
pub fn capture_snapshot(
    tick: Res<FrameTick>,
    state: Option<Res<GameplayState>>,
    health_q: Query<(&mut Health, &TimelineTarget)>,
    states_q: Query<(&mut GameState, &TimelineTarget)>,
    log: Option<Res<GameEventLog>>,
    save: Option<ResMut<SaveRequest>>,
    character_state: Option<Res<CharacterState>>,
    character_settings: Option<Res<CharacterSettings>>,
    zones: Option<Res<ZoneStates>>,
    has_physics: Option<Res<HasPhysics>>,
    // Loop 14 fix-up (acceptance B): the runtime `[state]` values.
    // Present in run mode by construction (`insert_game_resources`
    // inserts it); missing here is a setup failure, panicking like
    // the `ZoneStates` check below.
    state_values: Option<Res<GameStateValues>>,
    // Loop 14 (snapshot v2): the physics body query — MANDATORY
    // (empty when the scene has no `[physics]`), non-wasm only; same
    // `#[cfg(not(target_arch = "wasm32"))]` split as `step_gameplay`.
    #[cfg(not(target_arch = "wasm32"))]
    physics_q: Query<(
        &PhysicsBody,
        &Position,
        &Rotation,
        &LinearVelocity,
        &AngularVelocity,
        Option<&Sleeping>,
    )>,
) {
    let Some(st) = state.as_ref() else {
        return;
    };
    let Some(log) = log.as_ref() else {
        return;
    };
    let Some(mut save) = save else {
        return;
    };
    // Missed-window guard (§5.4 (iii)): the capture window is
    // exactly the `Update` of tick `T`.
    if tick.0 > save.at_tick && !save.saved {
        panic!(
            "capture_snapshot: missed the capture window for save tick {} (now at tick {}) — the snapshot was never written",
            save.at_tick, tick.0
        );
    }
    if save.saved || save.at_tick != tick.0 {
        return;
    }
    // Run-mode marker (§5.4 (ii)): `zones` is `Some` in the
    // game-mode branch by construction; `None` means setup failed to
    // insert it.
    let Some(zones) = zones.as_ref() else {
        panic!("capture_snapshot: ZoneStates resource is missing in run mode — setup failed to insert it");
    };
    // Loop 14 fix-up (acceptance B): the runtime `[state]` values
    // are read by `build_snapshot` from this resource — it must
    // exist in run mode, exactly like `ZoneStates` above.
    let Some(state_values) = state_values.as_ref() else {
        panic!("capture_snapshot: GameStateValues resource is missing in run mode — setup failed to insert it");
    };
    // The `HasPhysics` flag-vs-query-empty panic branch (§5.4
    // SAVE-TIME RULE) is evaluated HERE, not in `step_gameplay`:
    // in run mode the resource must exist.
    let has_physics_flag = match &has_physics {
        Some(h) => h.0,
        None => panic!(
            "capture_snapshot: HasPhysics resource is missing in run mode — setup_gameplay failed to insert it"
        ),
    };
    let seed = log.seed;
    #[cfg(not(target_arch = "wasm32"))]
    let snap = build_snapshot(
        st,
        &health_q,
        &states_q,
        log.events.len(),
        seed,
        &save,
        character_state.as_ref(),
        character_settings.as_ref(),
        Some(zones),
        has_physics_flag,
        Some(state_values),
        &physics_q,
    );
    #[cfg(target_arch = "wasm32")]
    let snap = build_snapshot(
        st,
        &health_q,
        &states_q,
        log.events.len(),
        seed,
        &save,
        character_state.as_ref(),
        character_settings.as_ref(),
        Some(zones),
        has_physics_flag,
        Some(state_values),
    );
    match snapshot_to_json(&snap) {
        Ok(text) => {
            if let Err(e) = std::fs::write(&save.path, text) {
                panic!("cannot write save file {}: {e}", save.path.display());
            }
            save.saved = true;
        }
        Err(e) => panic!("cannot serialize snapshot: {e}"),
    }
}

/// One tick of gameplay, in the declared order. `events_out` collects
/// this tick's events in emission order (damage, then triggers, then
/// the state changes they cause); the trace line records them in that
/// same order.
#[allow(clippy::too_many_arguments)]
fn step_tick(
    t: u32,
    st: &mut GameplayState,
    health_q: &mut Query<(&mut Health, &TimelineTarget)>,
    states_q: &mut Query<(&mut GameState, &TimelineTarget)>,
    transforms: &Query<(&Transform, &TimelineTarget)>,
    log: &mut GameEventLog,
    trace: &mut GameTrace,
    events: &mut MessageWriter<GameEvent>,
) {
    let mut tick_events: Vec<GameEvent> = Vec::new();

    // 1. Damage (file order for same-tick entries).
    for dmg in st.config.damage.iter().filter(|d| d.tick == t) {
        let Some((mut hp, _)) = health_q
            .iter_mut()
            .find(|(_, target)| target.0 == dmg.target)
        else {
            panic!(
                "gameplay tick {t}: damage target {:?} has no Health component (parse-time validation should have rejected this scene)",
                dmg.target
            );
        };
        let before = hp.current;
        hp.current = (hp.current - dmg.amount).max(0.0);
        let ev = GameEvent {
            tick: t,
            kind: "damaged".to_string(),
            target: dmg.target.clone(),
            detail: format!("amount={} health={before}->{}", dmg.amount, hp.current),
        };
        tick_events.push(ev);
        if before > 0.0 && hp.current == 0.0 {
            tick_events.push(GameEvent {
                tick: t,
                kind: "died".to_string(),
                target: dmg.target.clone(),
                detail: "health reached 0".to_string(),
            });
        }
    }

    // 2. Triggers (file order): containment of the target's current
    // Transform (already advanced to tick t by apply_timeline, which
    // runs before this system in both schedules).
    for (i, zone) in st.config.triggers.iter().enumerate() {
        let Some((tr, _)) = transforms
            .iter()
            .find(|(_, target)| target.0 == zone.target)
        else {
            panic!(
                "gameplay tick {t}: trigger target {:?} (zone {:?}) has no Transform (parse-time validation should have rejected this scene)",
                zone.target, zone.name
            );
        };
        let p = tr.translation;
        let inside = match zone.shape {
            TriggerShape::Aabb => {
                let half = zone.size.expect("AABB trigger without size (parse-time error)");
                (p.x - zone.center[0]).abs() <= half[0] / 2.0
                    && (p.y - zone.center[1]).abs() <= half[1] / 2.0
                    && (p.z - zone.center[2]).abs() <= half[2] / 2.0
            }
            TriggerShape::Sphere => {
                let r = zone
                    .radius
                    .expect("sphere trigger without radius (parse-time error)");
                p.distance(Vec3::from_array(zone.center)) <= r
            }
        };
        if inside != st.inside[i] {
            st.inside[i] = inside;
        }
        // Tick 0 is the setup tick: record containment, emit nothing.
        // From tick 1: emit only against enter_delivered, so a spawn-inside
        // zone fires enter at tick 1 iff still inside (loop 14, same rule
        // as game::update_zones).
        // continue = next trigger in this `for (i, zone)` loop (the
        // assignment above already ran, so the per-tick trace line built
        // AFTER this loop still records inside=true at tick 0 — the
        // trace-line construction is NOT skipped; only this trigger's
        // event emission is).
        if t == 0 {
            continue;
        }
        if inside != st.enter_delivered[i] {
            st.enter_delivered[i] = inside;
            let kind = if inside {
                format!("enter:{}", zone.name)
            } else {
                format!("exit:{}", zone.name)
            };
            tick_events.push(GameEvent {
                tick: t,
                kind,
                target: zone.target.clone(),
                detail: format!("zone {} at {:?}", zone.name, p),
            });
        }
    }

    // 3. State transitions: one pass over THIS tick's causal events,
    // in emission order. A transition's own `state` event does NOT
    // feed back into this pass (no chaining within a tick).
    let causal: Vec<GameEvent> = tick_events.clone();
    for ev in &causal {
        for machine in &st.config.machines {
            if machine.entity != ev.target {
                continue;
            }
            let Some((mut gs, _)) = states_q
                .iter_mut()
                .find(|(_, target)| target.0 == machine.entity)
            else {
                panic!(
                    "gameplay tick {t}: state-machine entity {:?} has no GameState component (parse-time validation should have rejected this scene)",
                    machine.entity
                );
            };
            for tr in &machine.transitions {
                if tr.on == ev.kind && tr.from == gs.state {
                    let from = gs.state.clone();
                    gs.state = tr.to.clone();
                    tick_events.push(GameEvent {
                        tick: t,
                        kind: "state".to_string(),
                        target: machine.entity.clone(),
                        detail: format!("{from}->{} on {}", tr.to, ev.kind),
                    });
                    break; // One transition per event per machine.
                }
            }
        }
    }

    // Emit (Bevy messages, for other systems) + log (the JSON record),
    // in emission order.
    for ev in &tick_events {
        events.write(ev.clone());
        log.events.push(GameEventRecord::from(ev));
    }

    // 4. Trace line for this tick.
    let mut health_map: BTreeMap<String, f32> = BTreeMap::new();
    for (h, target) in health_q.iter() {
        health_map.insert(target.0.clone(), h.current);
    }
    let mut state_map: BTreeMap<String, String> = BTreeMap::new();
    for (s, target) in states_q.iter() {
        state_map.insert(target.0.clone(), s.state.clone());
    }
    let mut inside_map: BTreeMap<String, bool> = BTreeMap::new();
    for (zone, inside) in st.config.triggers.iter().zip(st.inside.iter()) {
        inside_map.insert(zone.name.clone(), *inside);
    }
    trace.lines.push(TraceLine {
        tick: t,
        health: health_map,
        state: state_map,
        inside: inside_map.clone(),
        zones: inside_map,
        events: tick_events
            .iter()
            .map(|e| format!("{}:{}:{}", e.kind, e.target, e.detail))
            .collect(),
    });
}

/// Build the snapshot for the state after tick `st.last_processed`.
/// Called by [`step_gameplay`] at the save tick boundary. The seed
/// comes from the run's event log (inserted at setup with
/// `seed = scene.seed` — the declared scene seed, `None` when the
/// scene declares none).
fn build_snapshot(
    st: &GameplayState,
    health_q: &Query<(&mut Health, &TimelineTarget)>,
    states_q: &Query<(&mut GameState, &TimelineTarget)>,
    events_emitted: usize,
    seed: Option<u64>,
    save: &SaveRequest,
    // Loop 14 (snapshot v2): borrowed — `step_gameplay` calls this
    // inside the per-tick loop, so owned `Option<Res<…>>` params
    // would move on the first save tick and break the second
    // iteration (E0382). The values are read-only here.
    character_state: Option<&Res<CharacterState>>,
    character_settings: Option<&Res<CharacterSettings>>,
    zones: Option<&Res<ZoneStates>>,
    has_physics: bool,
    // Loop 14 fix-up (acceptance B): the runtime `[state]` values.
    // Borrowed like `character_state` (see the E0382 note above).
    // `Some` in run mode; `None` in render mode, where the field
    // stays `None` — render-mode saves carry no runtime state
    // values by construction (no `GameStateValues` resource, no
    // behaviours), and restore from the scene declarations.
    state_values: Option<&Res<GameStateValues>>,
    #[cfg(not(target_arch = "wasm32"))]
    physics_q: &Query<(
        &PhysicsBody,
        &Position,
        &Rotation,
        &LinearVelocity,
        &AngularVelocity,
        Option<&Sleeping>,
    )>,
) -> GameSnapshot {
    // Health / states are collected in entity-name order (the query
    // order is spawn order, which is file order — deterministic).
    let mut health = Vec::new();
    for (h, target) in health_q.iter() {
        health.push(SnapshotHealth {
            entity: target.0.clone(),
            current: h.current,
            max: h.max,
        });
    }
    let mut states = Vec::new();
    for (s, target) in states_q.iter() {
        states.push(SnapshotState {
            entity: target.0.clone(),
            state: s.state.clone(),
        });
    }
    let inside = st
        .config
        .triggers
        .iter()
        .zip(st.inside.iter())
        .enumerate()
        .map(|(i, (zone, inside))| SnapshotInside {
            zone: zone.name.clone(),
            inside: *inside,
            // Loop 14 (snapshot v2): the explicit delivered flag for
            // this trigger, from `GameplayState.enter_delivered`
            // (parallel to `inside` — a length mismatch is a
            // programming error and panics loudly here).
            delivered: st.enter_delivered[i],
        })
        .collect();
    // Loop 14 (snapshot v2): character / physics / zones_delivered
    // are filled ONLY when the game-mode marker is present (`zones`
    // is `Some` — `ZoneStates` is inserted by `insert_game_resources`
    // in game mode only, never on the render path). In render mode
    // they are `None` / empty regardless of query contents — the
    // mandatory physics query is non-empty in render mode (bodies
    // exist as components there), so the mode gate MUST be the
    // `zones` marker, not query emptiness (§2.4).
    let in_run_mode = zones.is_some();
    let character = if in_run_mode {
        match (&character_state, &character_settings) {
            (Some(state), Some(settings)) => Some(SnapshotCharacter {
                entity: settings.player.clone(),
                position: state.position.to_array(),
                velocity: state.velocity.to_array(),
                grounded: state.grounded,
            }),
            // Save-time rule (§5.4): in run mode, if
            // `character_settings` is `Some` (the scene has
            // `[character]`) then `character_state` MUST be `Some`
            // (both are inserted together by
            // `insert_game_resources`) — if not, PANIC naming the
            // table.
            (None, Some(settings)) => panic!(
                "cannot save snapshot: scene has a [character] table (player {:?}) but no CharacterState resource — the controller state is missing",
                settings.player
            ),
            _ => None,
        }
    } else {
        None
    };
    // Save-time rule (§5.4): the branch is decided by the
    // `has_physics` FLAG, not by query emptiness. `has_physics ==
    // true` + empty query → PANIC (bodies failed to spawn);
    // `has_physics == false` + empty query → fill `None` (the table
    // is absent — the empty query is the expected shape).
    let physics = if in_run_mode && has_physics {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if physics_q.is_empty() {
                panic!("cannot save snapshot: scene has a [physics] table but the physics query is empty — no physics bodies were spawned");
            }
            Some(
                physics_q
                    .iter()
                    .map(
                        |(marker, pos, rot, lin_vel, ang_vel, sleeping)| SnapshotBody {
                            name: marker.name.clone(),
                            position: pos.0.to_array(),
                            rotation: rot.0.to_array(),
                            linear_velocity: lin_vel.0.to_array(),
                            angular_velocity: ang_vel.0.to_array(),
                            sleeping: sleeping.is_some(),
                        },
                    )
                    .collect(),
            )
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    } else {
        None
    };
    // `zones_delivered` from the `ZoneStates.delivered` map when in
    // run mode, empty in render mode (render-mode saves carry no
    // `[[zone]]` delivered state). `BTreeMap` iteration is in zone
    // name order — deterministic.
    let zones_delivered = match &zones {
        Some(zs) => zs
            .delivered
            .iter()
            .map(|(zone, delivered)| SnapshotZoneDelivered {
                zone: zone.clone(),
                delivered: *delivered,
            })
            .collect(),
        None => Vec::new(),
    };
    // Loop 14 fix-up (acceptance B): the runtime `[state]` values
    // from the `GameStateValues` resource when present (run mode) —
    // the FULL map, as mutated by behaviours up to this tick.
    // `None` in render mode (no such resource there): render-mode
    // saves carry no runtime state values, and restore from the
    // scene declarations exactly as before.
    let state_values = state_values.map(|sv| sv.0.clone());
    GameSnapshot {
        version: SNAPSHOT_VERSION,
        seed,
        tick: st.last_processed,
        scene_hash: save.scene_hash.clone(),
        health,
        states,
        inside,
        events_emitted,
        physics,
        character,
        zones_delivered,
        state_values,
    }
}

// ---------------------------------------------------------------------------
// HUD refresh (Update, after step_gameplay)
// ---------------------------------------------------------------------------

/// Refresh HUD text + bar fills from current game state. A no-op when
/// the scene has no HUD. Runs in `Update` (render-facing), after
/// `step_gameplay` has advanced the state for this tick — so the HUD
/// in frame N shows the state at tick N.
pub fn update_hud(
    tick: Res<FrameTick>,
    hud: Option<Res<HudConfig>>,
    mut texts: Query<(&mut Text, &HudTextBinding)>,
    mut bars: Query<(&mut Node, &HudBarFill)>,
    health_q: Query<(&Health, &TimelineTarget)>,
    states_q: Query<(&GameState, &TimelineTarget)>,
) {
    let Some(_hud) = hud.as_ref() else {
        return;
    };
    let mut health: BTreeMap<String, (f32, f32)> = BTreeMap::new();
    for (h, target) in health_q.iter() {
        health.insert(target.0.clone(), (h.current, h.max));
    }
    let mut state: BTreeMap<String, String> = BTreeMap::new();
    for (s, target) in states_q.iter() {
        state.insert(target.0.clone(), s.state.clone());
    }
    for (mut text, binding) in texts.iter_mut() {
        let rendered = render_hud_template(&binding.template, tick.0, &health, &state);
        if text.0 != rendered {
            text.0 = rendered;
        }
    }
    for (mut node, fill) in bars.iter_mut() {
        let frac = match health.get(&fill.entity) {
            Some((current, max)) if *max > 0.0 => (*current / *max).clamp(0.0, 1.0),
            _ => 0.0,
        };
        let width = Val::Px(fill.full_width * frac);
        if node.width != width {
            node.width = width;
        }
    }
}

// ---------------------------------------------------------------------------
// Interactive UI (windowed-only; team 1's `director run`)
// ---------------------------------------------------------------------------

/// Spawn the `[hud]` buttons as real Bevy `Button` nodes. WINDOWED
/// RUN ONLY — never call this from `director render`: buttons consume
/// live input and can never be pinned. Team 1 calls this from the
/// windowed `director run` setup, after the camera exists.
#[allow(dead_code)] // Windowed-only: called by team 1 from `director run`.
pub fn spawn_interactive_hud(commands: &mut Commands, hud: &HudConfig) {
    for button in &hud.buttons {
        commands.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(button.position[0]),
                top: Val::Px(button.position[1]),
                width: Val::Px(button.size[0]),
                height: Val::Px(button.size[1]),
                ..default()
            },
            Button,
            BackgroundColor(Color::srgb_u8(60, 60, 70)),
            HudButton {
                id: button.id.clone(),
            },
        ));
        // The label is a child text node (same font path as the HUD).
        // (Spawned as a sibling root here for simplicity — a real
        // layout would parent it; the label text is what matters for
        // the windowed smoke test, and positioning is declared data.)
        commands.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(button.position[0] + 8.0),
                top: Val::Px(button.position[1] + 8.0),
                ..default()
            },
            Text::new(button.label.clone()),
            TextFont {
                font_size: FontSize::Px(20.0),
                ..default()
            },
            TextColor(Color::WHITE),
        ));
    }
}

/// Windowed-only button handling: a press emits
/// `button:<id>` as a [`GameEvent`] (message + log, in tick order).
/// Team 1 wires this into `Update` in `director run`. Never wired
/// into `director render` — there is no live input headless.
/// (`Pressed` is the Bevy 0.20 interaction-state component the
/// picking backend adds on press-down; `Added<Pressed>` fires once
/// per press. The old `Interaction` component is deprecated in 0.20.)
#[allow(dead_code)] // Windowed-only: wired by team 1 into `director run`.
pub fn handle_button_interactions(
    tick: Res<FrameTick>,
    pressed: Query<&HudButton, Added<Pressed>>,
    mut events: MessageWriter<GameEvent>,
    mut log: Option<ResMut<GameEventLog>>,
) {
    for button in pressed.iter() {
        let ev = GameEvent {
            tick: tick.0,
            kind: format!("button:{}", button.id),
            target: button.id.clone(),
            detail: "pressed".to_string(),
        };
        events.write(ev.clone());
        if let Some(log) = log.as_mut() {
            log.events.push(GameEventRecord::from(&ev));
        }
    }
}

// ---------------------------------------------------------------------------
// Headless output: trace + event log files (written at render end)
// ---------------------------------------------------------------------------

/// Write `trace.jsonl` + `events.json` next to the frames. Called by
/// `save_captured_frames` when the render completes (and only when the
/// scene has gameplay — the resources exist only then). `last_tick` is
/// the last covered tick (the last saved frame): trace lines and events
/// past it belong to the final fixed step, which simulates one tick
/// past the last saved frame, and are dropped here — the phantom tick
/// never leaks into an output file. Same rule as the team-1 state
/// trace's `TraceCap` and the physics trace's `job.end_frame` skip
/// (loop 13, B2); before this fix `trace.jsonl` carried a tick-8 line
/// for an 8-frame run, contradicting §17.
pub fn write_trace_and_events(
    out_dir: &Path,
    trace: &GameTrace,
    log: &GameEventLog,
    last_tick: u32,
) -> Result<(), String> {
    let mut trace_text = String::new();
    for line in trace.lines.iter().filter(|l| l.tick <= last_tick) {
        let json = serde_json::to_string(line)
            .map_err(|e| format!("cannot serialize trace line: {e}"))?;
        trace_text.push_str(&json);
        trace_text.push('\n');
    }
    std::fs::write(out_dir.join("trace.jsonl"), trace_text)
        .map_err(|e| format!("cannot write trace.jsonl: {e}"))?;
    // Events are event-driven (no per-tick lines), but an event fired
    // on the phantom tick would leak the same way, so the log is
    // capped at the same tick.
    let capped_log = GameEventLog {
        seed: log.seed,
        events: log
            .events
            .iter()
            .filter(|e| e.tick <= last_tick)
            .cloned()
            .collect(),
    };
    let events_text = serde_json::to_string_pretty(&capped_log)
        .map_err(|e| format!("cannot serialize event log: {e}"))?;
    std::fs::write(out_dir.join("events.json"), events_text)
        .map_err(|e| format!("cannot write events.json: {e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Unit tests (loop 14, snapshot v2 — §5.4)
// ---------------------------------------------------------------------------

/// Snapshot v1/v2 validation cases + the v1-derivation helper case.
/// Scenes are loaded from the REAL scene files via
/// `crate::scene_file::load_scene_file` — no invented TOML.
/// `cargo test --lib` runs with cwd = the crate root, so the relative
/// `scenes/…` paths resolve. The fifth test covers the derivation
/// RULE (the pure helper); it does not execute the restore branch
/// itself — no unit test does, because the branch needs a Bevy App.
/// The branch wiring (the `if snap.version == 1` expression in the
/// restore-application step) is covered by code review against that
/// step, and the end-to-end behaviour by the v2 tick-0 leg of
/// `check_save_load_v2` — but only the EXPLICIT-flag arm: the tick-0
/// leg saves a v2 snapshot, so it exercises the `version == 2` path.
/// No gate or unit test executes the restore branch's
/// v1-derivation arm — that arm is covered only by the
/// `snapshot_v1_derived_delivered` helper test below plus the named
/// code review.
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Build a snapshot struct-literal fixture. `version` is set from
    /// the helper's `version` parameter; `scene_hash: None`,
    /// `seed: Some(42)`, `tick: 3`, `health: []`, `states: []`,
    /// `events_emitted: 0` unless a test needs otherwise
    /// (`validate_snapshot_for_scene` does not check the hash, so
    /// `None` is fine here).
    fn snap(
        version: u32,
        character: Option<SnapshotCharacter>,
        physics: Option<Vec<SnapshotBody>>,
        inside: Vec<SnapshotInside>,
        zones_delivered: Vec<SnapshotZoneDelivered>,
    ) -> GameSnapshot {
        GameSnapshot {
            version,
            scene_hash: None,
            seed: Some(42),
            tick: 3,
            health: Vec::new(),
            states: Vec::new(),
            inside,
            events_emitted: 0,
            physics,
            character,
            zones_delivered,
            // Loop 14 fix-up (acceptance B): no runtime `[state]`
            // values in the fixture — tests that need them set the
            // field on the returned snapshot.
            state_values: None,
        }
    }

    fn load_scene(name: &str) -> ParsedScene {
        crate::scene_file::load_scene_file(Path::new(&format!("scenes/{name}.toml")))
            .unwrap_or_else(|e| panic!("test scene scenes/{name}.toml failed to load: {e}"))
    }

    #[test]
    fn snapshot_v1_validates_for_plain_scene() {
        // v1-shaped snapshot + damage scene ([gameplay] only) → Ok:
        // the back-compat case — a v1 file restores into a plain
        // scene.
        let scene = load_scene("gameplay-damage");
        let s = snap(1, None, None, Vec::new(), Vec::new());
        assert!(validate_snapshot_for_scene(&s, &scene).is_ok());
    }

    #[test]
    fn snapshot_v1_rejected_for_character_scene() {
        // v1-shaped snapshot + [gameplay]+[character] scene → Err
        // naming "character": the save is genuinely incomplete and
        // the restore must refuse it, never silently reset to the
        // spawn pose.
        let scene = load_scene("save-load-character");
        let s = snap(1, None, None, Vec::new(), Vec::new());
        let err = validate_snapshot_for_scene(&s, &scene)
            .expect_err("v1 snapshot must be rejected for a character scene");
        assert!(
            err.contains("character"),
            "error must name \"character\", got: {err}"
        );
    }

    #[test]
    fn snapshot_v2_null_rejected_for_physics_scene() {
        // v2 snapshot with `physics: None` + [gameplay]+[physics]
        // scene → Err naming "physics".
        let scene = load_scene("save-load-physics");
        let s = snap(2, None, None, Vec::new(), Vec::new());
        let err = validate_snapshot_for_scene(&s, &scene)
            .expect_err("v2 snapshot with null physics must be rejected for a physics scene");
        assert!(
            err.contains("physics"),
            "error must name \"physics\", got: {err}"
        );
    }

    #[test]
    fn snapshot_v2_complete_validates() {
        // Complete v2 snapshot + character scene → Ok.
        let scene = load_scene("save-load-character");
        let character = Some(SnapshotCharacter {
            entity: "player".to_string(),
            position: [0.0, 0.75, 0.0],
            velocity: [0.0, -2.0, 0.0],
            grounded: false,
        });
        let s = snap(2, character, None, Vec::new(), Vec::new());
        assert!(validate_snapshot_for_scene(&s, &scene).is_ok());
    }

    #[test]
    fn snapshot_v1_derived_delivered() {
        // The v1-derivation restore-path case: a v1-shaped snapshot
        // with `inside = [{zone: "goal", inside: true, delivered:
        // false}]` gives `v1_enter_delivered(&snap) == [true]`, and
        // the same snapshot read through the v2 explicit path gives
        // `[false]` — so the derivation, not the `#[serde(default)]`
        // false, is what the restore branch applies.
        let s = snap(
            1,
            None,
            None,
            vec![SnapshotInside {
                zone: "goal".to_string(),
                inside: true,
                delivered: false,
            }],
            Vec::new(),
        );
        assert_eq!(v1_enter_delivered(&s), vec![true]);
        let explicit: Vec<bool> = s.inside.iter().map(|z| z.delivered).collect();
        assert_eq!(explicit, vec![false]);
    }

    #[test]
    fn snapshot_v1_json_parses_without_state_values() {
        // Loop 14 fix-up (acceptance B): a v1 JSON file has no
        // `state_values` field at all — `#[serde(default)]` must
        // parse it as `None` (restore from the scene declarations,
        // exactly as today), not reject it.
        let text = r#"{
            "version": 1, "scene_hash": null, "seed": 42, "tick": 3,
            "health": [], "states": [], "inside": [],
            "events_emitted": 0
        }"#;
        let s = snapshot_from_json(text).expect("v1 JSON must parse");
        assert_eq!(s.version, 1);
        assert_eq!(s.state_values, None);
        // And a v2 JSON file WITH the field round-trips the values.
        let text2 = r#"{
            "version": 2, "scene_hash": null, "seed": 42, "tick": 20,
            "health": [], "states": [], "inside": [],
            "events_emitted": 0, "physics": null, "character": null,
            "zones_delivered": [], "state_values": {"score": 1.0}
        }"#;
        let s2 = snapshot_from_json(text2).expect("v2 JSON must parse");
        assert_eq!(
            s2.state_values,
            Some(BTreeMap::from([("score".to_string(), 1.0)]))
        );
    }

    #[test]
    fn snapshot_v2_state_values_validates() {
        // Loop 14 fix-up (acceptance B), rule (7): a v2 snapshot
        // whose `state_values` match the scene's declared
        // `[state.values]` exactly validates Ok
        // (`zone-only-coverage.toml` declares `score = 0.0` and has
        // no [character]/[physics] table). The fixture must also
        // satisfy rule (6): the scene's one [[zone]] ("goal") must
        // appear in `zones_delivered`, or the snapshot fails
        // validation for that reason instead.
        let scene = load_scene("zone-only-coverage");
        let mut s = snap(
            2,
            None,
            None,
            Vec::new(),
            vec![SnapshotZoneDelivered {
                zone: "goal".to_string(),
                delivered: false,
            }],
        );
        s.state_values = Some(BTreeMap::from([("score".to_string(), 1.0)]));
        assert!(validate_snapshot_for_scene(&s, &scene).is_ok());
    }

    #[test]
    fn snapshot_state_values_unknown_key_rejected() {
        // Rule (7), unknown-key direction: a snapshot state value
        // naming a key the scene never declared is a hard error
        // naming the key.
        let scene = load_scene("zone-only-coverage");
        let mut s = snap(
            2,
            None,
            None,
            Vec::new(),
            vec![SnapshotZoneDelivered {
                zone: "goal".to_string(),
                delivered: false,
            }],
        );
        s.state_values = Some(BTreeMap::from([("nope".to_string(), 1.0)]));
        let err = validate_snapshot_for_scene(&s, &scene).expect_err(
            "snapshot state value for an undeclared key must be rejected",
        );
        assert!(
            err.contains("nope"),
            "error must name \"nope\", got: {err}"
        );
    }

    #[test]
    fn snapshot_state_values_missing_declared_key_rejected() {
        // Rule (7), missing-key direction: a snapshot whose
        // `state_values` omits a declared key is a hard error
        // naming the key — a partial map is a silent reset.
        let scene = load_scene("zone-only-coverage");
        let mut s = snap(
            2,
            None,
            None,
            Vec::new(),
            vec![SnapshotZoneDelivered {
                zone: "goal".to_string(),
                delivered: false,
            }],
        );
        s.state_values = Some(BTreeMap::new());
        let err = validate_snapshot_for_scene(&s, &scene).expect_err(
            "snapshot state_values missing a declared key must be rejected",
        );
        assert!(
            err.contains("score"),
            "error must name \"score\", got: {err}"
        );
    }
}
