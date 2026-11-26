//! Audio (loop 12, Team 4).
//!
//! Two halves with opposite determinism contracts, kept strictly apart:
//!
//! 1. **Live playback** — Bevy's `AudioPlugin` (`bevy_audio` 0.20.1,
//!    rodio 0.22.2 / cpal 0.17.3), windowed `director run` ONLY.
//!    Playback is wall-clock-driven (rodio mixes on the audio device's
//!    clock), so it is **non-deterministic by construction**: it is
//!    excluded from every pinned gate, every manifest hash, and every
//!    `director verify` comparison (video frames only). The plugin is
//!    GATED: `headless.rs` disables it on the headless render App, so
//!    `director render` never opens an audio device at all (a no-device
//!    spike showed that on a host with no audio device bevy_audio would
//!    only warn + no-op).
//!    [`DirectorAudioPlugin`] is the windowed-run contract: team 1
//!    (`director run`) adds it to the windowed App; it is never added
//!    to the headless App.
//!
//! 2. **The audio trigger log** — the pinnable piece. Which sound, at
//!    which tick, at which volume/pan, as a **pure function of
//!    simulation state**: the trigger tick is declared in TOML, and
//!    volume/pan/positions are computed from the scene's timeline state
//!    at that tick (camera pose for the listener, entity timeline
//!    tracks for moving sources) with the same samplers
//!    `apply_timeline` uses (`Track::sample_vec3`,
//!    `Timeline::active_camera_track_name`, `look_at_track_for`).
//!    Headless renders emit `audio-triggers.json` next to the frames
//!    and the manifest; windowed runs play the same triggers. If a
//!    trigger fires at a different tick in two runs, that is a
//!    simulation nondeterminism bug, not an audio bug — the log is the
//!    test (`render-twice` gate).
//!
//! Decoders: `wav` + `vorbis` ONLY (Bevy features on the pinned
//! Bevy 0.20 — `wav` = rodio/hound, `vorbis` = rodio/lewton). A clip
//! file with any other extension is a parse-time hard error.
//!
//! Explicitly OUT of scope: deterministic offline
//! audio render / offline mixer — `bevy_audio`/rodio has no offline
//! sample path; do not build one. The film's audio (ffmpeg lavfi bed
//! muxed by `finish.rs`) is untouched by this module.

use bevy::prelude::*;
use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::headless::FrameTick;
use crate::scene_file::ParsedScene;
use crate::timeline::TrackKind;

/// File name of the trigger log inside a render output directory
/// (next to `frame_*.png` and `manifest.json`).
pub const TRIGGER_LOG_FILE: &str = "audio-triggers.json";
/// Trigger-log schema version, recorded in the file so a future
/// format change is detectable instead of silently misread.
pub const TRIGGER_LOG_FORMAT: &str = "director-audio-trigger-log/1";

/// Default `SpatialListener` ear gap in metres (Bevy's own
/// `SpatialListener::default()` — `SpatialListener::new(4.0)`).
pub const DEFAULT_LISTENER_GAP: f32 = 4.0;
/// Default global volume (linear scale, 1.0 = the clip's own level).
pub const DEFAULT_GLOBAL_VOLUME: f32 = 1.0;

/// The camera pose the trigger log assumes when the scene has no
/// camera tracks at all — the exact starting pose `setup_scene_file`
/// spawns (`Transform::from_xyz(-2.5, 4.5, 9.0).looking_at(ZERO, Y)`).
/// Kept as a named constant so the log computation and the spawn site
/// cannot drift apart silently.
pub const DEFAULT_CAMERA_POSITION: [f32; 3] = [-2.5, 4.5, 9.0];

/// Playback mode of one clip, from TOML `mode = "once" | "loop"`.
/// Only these two exist: Bevy's `Despawn` / `Remove` modes are
/// entity-lifecycle modes, not scene-authoring modes, so the engine
/// does not expose them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipMode {
    Once,
    Loop,
}

impl ClipMode {
    pub fn name(&self) -> &'static str {
        match self {
            ClipMode::Once => "once",
            ClipMode::Loop => "loop",
        }
    }
}

/// One named clip: `[[audio.clip]]` in the scene file. The file is an
/// asset-relative path (`"audio/chime.wav"` = `assets/audio/chime.wav`),
/// validated at parse time (extension + existence, like the glTF
/// `.glb` check in `scene_file::validate_gltf_model`).
#[derive(Clone, Debug)]
pub struct AudioClip {
    pub name: String,
    pub file: String,
    pub mode: ClipMode,
    /// Linear volume 0..=1 (default 1.0). A trigger may override it.
    pub volume: f32,
}

/// Where a trigger's sound comes from. `None` on the trigger = the
/// clip plays non-spatially at its declared volume/pan.
#[derive(Clone, Debug)]
pub enum TriggerSource {
    /// Fixed world position, metres.
    Fixed([f32; 3]),
    /// Follow the named `[[entity]]` / model entity: its position at
    /// the trigger tick (base position, or its `translation` track
    /// sample — the same rule `apply_timeline` applies).
    Entity(String),
}

/// One trigger: `[[audio.trigger]]` in the scene file. Fires once, at
/// exactly `tick` (0 <= tick < duration_frames — validated at parse
/// time, so a trigger can never silently fall outside the render).
#[derive(Clone, Debug)]
pub struct AudioTrigger {
    /// Name of a declared `[[audio.clip]]` (parse-time hard error
    /// when unknown — the loop-8 lesson: never validate silently).
    pub clip: String,
    pub tick: u32,
    /// Volume override (linear 0..=1); `None` = the clip's volume.
    /// The effective volume is clip volume × override.
    pub volume: Option<f32>,
    /// Declared stereo pan, -1 (left) ..= +1 (right); `None` =
    /// 0.0 (centre) for a non-spatial trigger, or the geometry-computed
    /// pan for a spatial one. A trigger with BOTH a declared pan and
    /// a spatial source is a parse error: the pan would be ambiguous
    /// (declared vs computed), so the author must pick one.
    pub pan: Option<f32>,
    pub source: Option<TriggerSource>,
}

/// The resolved `[audio]` table. `None` on `ParsedScene` = no table:
/// no clips, no triggers, no log file, bit-identical to before.
#[derive(Clone, Debug)]
pub struct AudioSettings {
    pub clips: Vec<AudioClip>,
    pub triggers: Vec<AudioTrigger>,
    /// Global volume, linear 0..=1 (default 1.0). Windowed playback
    /// only — the headless log records per-trigger volumes, never a
    /// global mix (there is no mix headless).
    pub global_volume: f32,
    /// `SpatialListener` ear gap in metres (default 4.0, Bevy's own).
    pub listener_gap: f32,
}

impl AudioSettings {
    pub fn clip(&self, name: &str) -> Option<&AudioClip> {
        self.clips.iter().find(|c| c.name == name)
    }
}

/// One fired trigger, as recorded in the log. All geometry is in
/// world units (metres) at the trigger tick; floats are rounded to 6
/// decimals on output (the physics state-trace precedent) so the file
/// is human-stable — the underlying computation is exact f32 and
/// identical across runs of the same binary on the same host.
#[derive(Clone, Debug, Serialize)]
pub struct AudioTriggerEvent {
    pub tick: u32,
    pub clip: String,
    /// `"once"` | `"loop"` — the clip's mode.
    pub mode: String,
    /// Effective linear volume: clip volume × trigger override.
    pub volume: f32,
    /// Stereo pan, -1 (left) ..= +1 (right). Declared for a
    /// non-spatial trigger, geometry-computed for a spatial one.
    pub pan: f32,
    /// Distance listener → source in metres; `None` for a
    /// non-spatial trigger (no source position exists).
    pub distance: Option<f32>,
    /// Source world position at the trigger tick; `None` for a
    /// non-spatial trigger.
    pub source: Option<[f32; 3]>,
    /// Listener (camera) world position at the trigger tick.
    pub listener: [f32; 3],
}

/// The whole trigger log for one render: one file per render output
/// directory, written next to the frames and the manifest.
#[derive(Clone, Debug, Serialize)]
pub struct AudioTriggerLog {
    pub format: String,
    pub scene: String,
    pub frames: LogFrames,
    /// The listener is always the scene camera (`"camera"`).
    pub listener: String,
    pub events: Vec<AudioTriggerEvent>,
}

/// Which ticks this log covers: the saved frame set
/// (`start..=end` step `stride`), so a frame-range shard's log covers
/// exactly its shard — never the whole scene.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct LogFrames {
    pub start: u32,
    pub end: u32,
    pub stride: u32,
}

fn round6(v: f32) -> f32 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

fn round6_vec3(v: Vec3) -> [f32; 3] {
    [round6(v.x), round6(v.y), round6(v.z)]
}

/// The listener (camera) pose at `tick`: position + forward direction,
/// from the timeline exactly as the runtime sees it — the camera
/// position track active at `tick` (first track by default, latest
/// cut at-or-before `tick` once one fires), and its look-at track
/// (paired by name, else the lone look-at track). With no camera
/// tracks at all, the pose is the spawn-site default
/// ([`DEFAULT_CAMERA_POSITION`], looking at the origin).
/// With `[[camera]]` the pose is the camera system's (named cameras,
/// static position / look_at, roll does not move the listener).
fn listener_pose(parsed: &ParsedScene, tick: u32) -> (Vec3, Vec3) {
    let timeline = &parsed.timeline;
    if !parsed.cameras.is_empty() {
        let spec = crate::scene_camera::active_camera(&parsed.cameras, timeline, tick);
        let (pos, target) = crate::scene_camera::camera_pose(spec, timeline, tick, None);
        let forward = match target {
            Some(t) => (t - pos).normalize_or_zero(),
            None => {
                let sc = crate::scene_camera::SceneCameras::build(parsed.cameras.clone(), timeline, 0.0);
                sc.transform_at(timeline, tick, None).1.forward().as_vec3()
            }
        };
        return (pos, forward);
    }
    let active = timeline.active_camera_track_name(tick);
    let mut pos = Vec3::from_array(DEFAULT_CAMERA_POSITION);
    if let Some(name) = &active {
        if let Some(track) = timeline.position_track_for(name) {
            if let Some(p) = track.sample_vec3(tick) {
                pos = p;
            }
        }
    }
    let mut target = Vec3::ZERO;
    if let Some(name) = &active {
        if let Some(track) = timeline.look_at_track_for(name) {
            if let Some(t) = track.sample_vec3(tick) {
                target = t;
            }
        }
    }
    // Forward = look direction. `normalize_or_zero` when the camera
    // sits exactly on its target (degenerate, but must not NaN).
    let forward = (target - pos).normalize_or_zero();
    (pos, forward)
}

/// A named entity's / model's world position at `tick`: its
/// `translation` track sample when a track targets the name, else its
/// base position — the same rule `apply_timeline` applies (a track
/// REPLACES the base translation, it does not add to it). `None`
/// when no `[[entity]]` / model carries the name (parse validation
/// already rejects that case — this is the belt-and-braces path).
fn entity_position(parsed: &ParsedScene, name: &str, tick: u32) -> Option<Vec3> {
    let base = parsed
        .entities
        .iter()
        .find(|e| e.name == name)
        .map(|e| Vec3::from_array(e.position))
        .or_else(|| {
            parsed
                .models
                .iter()
                .find(|m| m.name == name)
                .map(|m| Vec3::from_array(m.position))
        })?;
    let tracked = parsed
        .timeline
        .tracks
        .iter()
        // Last matching track wins: `apply_timeline` writes every
        // matching track in file order, so a second translation track
        // targeting the same entity overwrites the first — the log
        // must read the same winner, not the first.
        .rev()
        .find(|t| t.kind == TrackKind::Translation && t.target == name)
        .and_then(|t| t.sample_vec3(tick));
    Some(tracked.unwrap_or(base))
}

/// Compute one trigger's log event at its tick, from the scene's
/// timeline state at that tick. Pure: same scene + same tick = same
/// event, on every run. Pan for a spatial source is the geometry pan:
/// the source direction's component along the listener's right vector
/// (the camera's world +X after `looking_at` — right =
/// normalize(cross(forward, +Y)); a source dead ahead pans 0, a
/// source due right pans +1). Distance is the listener→source
/// distance; volume is clip volume × trigger override.
fn event_for_trigger(
    parsed: &ParsedScene,
    settings: &AudioSettings,
    trigger: &AudioTrigger,
) -> AudioTriggerEvent {
    let clip = settings
        .clip(&trigger.clip)
        .expect("trigger clip validated at parse time");
    let tick = trigger.tick;
    let (listener_pos, forward) = listener_pose(parsed, tick);
    let volume = clip.volume * trigger.volume.unwrap_or(1.0);
    let (pan, distance, source) = match &trigger.source {
        None => (trigger.pan.unwrap_or(0.0), None, None),
        Some(source) => {
            let src_pos = match source {
                TriggerSource::Fixed(p) => Vec3::from_array(*p),
                TriggerSource::Entity(name) => entity_position(parsed, name, tick)
                    .expect("trigger entity validated at parse time"),
            };
            // Right = normalize(cross(forward, up)); when the camera
            // looks straight down (forward ∥ up) the cross is zero
            // and the fallback is world +X — pan stays defined.
            let right = forward
                .cross(Vec3::Y)
                .normalize_or_zero();
            let right = if right == Vec3::ZERO {
                Vec3::X
            } else {
                right
            };
            let delta = src_pos - listener_pos;
            let distance = delta.length();
            let pan = if distance < 1e-6 {
                0.0
            } else {
                (delta / distance).dot(right).clamp(-1.0, 1.0)
            };
            (round6(pan), Some(round6(distance)), Some(round6_vec3(src_pos)))
        }
    };
    AudioTriggerEvent {
        tick,
        clip: trigger.clip.clone(),
        mode: clip.mode.name().to_string(),
        volume,
        pan,
        distance,
        source,
        listener: round6_vec3(listener_pos),
    }
}

/// Compute the trigger log for one render: every trigger whose tick is
/// in the saved frame set (`start..=end` step `stride`), in
/// (tick, file-order) order. `None` when the scene has no `[audio]`
/// table — no log file is written at all. Pure function of the scene
/// + the rendered frame set: two renders of the same scene with the
/// same range/stride produce byte-identical logs.
pub fn trigger_log_for_render(
    parsed: &ParsedScene,
    start_frame: u32,
    end_frame: u32,
    stride: u32,
) -> Option<AudioTriggerLog> {
    let settings = parsed.audio.as_ref()?;
    let stride = stride.max(1);
    let mut events = Vec::new();
    let mut tick = start_frame;
    while tick <= end_frame {
        for trigger in &settings.triggers {
            if trigger.tick == tick {
                events.push(event_for_trigger(parsed, settings, trigger));
            }
        }
        // `end_frame` is u32::MAX-safe: break before the increment
        // wraps (scenes are tens of frames; this is belt-and-braces).
        if tick == end_frame {
            break;
        }
        tick = tick.saturating_add(stride);
        if tick > end_frame {
            break;
        }
    }
    Some(AudioTriggerLog {
        format: TRIGGER_LOG_FORMAT.to_string(),
        scene: parsed.name.clone(),
        frames: LogFrames {
            start: start_frame,
            end: end_frame,
            stride,
        },
        listener: "camera".to_string(),
        events,
    })
}

/// Write the trigger log as pretty JSON next to the frames. A failed
/// write is a stderr diagnostic, never a failed render — the frames
/// are the deliverable (same policy as the manifest write in
/// `headless.rs`).
pub fn write_trigger_log(out_dir: &Path, log: &AudioTriggerLog) -> Result<PathBuf, String> {
    let path = out_dir.join(TRIGGER_LOG_FILE);
    let text = serde_json::to_string_pretty(log)
        .map_err(|e| format!("cannot serialize audio trigger log: {e}"))?;
    std::fs::write(&path, format!("{text}\n"))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

// ---------------------------------------------------------------------------
// Windowed playback (team 1's `director run` contract)
// ---------------------------------------------------------------------------

use bevy::audio::{
    AudioPlayer, AudioPlugin, GlobalVolume, PlaybackSettings, SpatialListener, Volume,
};

/// Runtime state for windowed playback: the scene's audio settings
/// plus the tick watermark. The watermark is what makes the trigger
/// system idempotent across rendered frames: it fires every trigger
/// with tick in `(fired_through, current]` — so a slow frame that
/// advances the fixed simulation several ticks fires each missed
/// trigger once (late, never skipped), and a trigger never fires
/// twice. Live playback is wall-clock-driven and unpinnable; the
/// watermark only guarantees at-most-once / at-least-once per tick.
#[derive(Resource)]
pub struct AudioPlaybackState {
    pub settings: AudioSettings,
    /// Highest tick whose triggers have fired (`None` = nothing fired
    /// yet — the first run fires ticks `0..=current`).
    pub fired_through: Option<u32>,
    /// Loop clips already started (a second trigger for the same loop
    /// clip is a playback no-op — one loop player per clip — while
    /// the log still records both triggers).
    pub started_loops: Vec<String>,
    /// Whether the `SpatialListener` has been attached to the camera
    /// (done on the first trigger-system run, when the camera entity
    /// exists — Startup ordering against the scene setup is not
    /// guaranteed, so the attach happens here, not in Startup).
    pub listener_attached: bool,
}

/// Windowed-run audio: adds Bevy's `AudioPlugin` (with the scene's
/// global volume) and the tick-driven trigger system. **Windowed
/// `director run` ONLY** — team 1 adds this plugin to the windowed
/// App; it is never added to the headless render App (whose
/// `DefaultPlugins` disables `AudioPlugin` outright).
///
/// Wiring contract for team 1:
/// ```ignore
/// // in the windowed `director run` App builder, after the scene
/// // file is parsed and the scene setup is registered:
/// if let Some(audio) = parsed.audio.clone() {
///     app.add_plugins(DirectorAudioPlugin::new(audio));
/// }
/// ```
/// The trigger system reads [`FrameTick`] (advanced once per fixed
/// step by the run loop), so it fires on the same tick grid the
/// headless log is computed on. It may run in `Update` (default
/// here) or in `FixedUpdate` — the watermark makes both correct; the
/// difference is only latency, never which triggers fire.
pub struct DirectorAudioPlugin {
    settings: AudioSettings,
}

impl DirectorAudioPlugin {
    pub fn new(settings: AudioSettings) -> Self {
        Self { settings }
    }
}

impl Plugin for DirectorAudioPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(AudioPlugin {
            global_volume: GlobalVolume::new(Volume::Linear(self.settings.global_volume)),
            ..Default::default()
        })
        .insert_resource(AudioPlaybackState {
            settings: self.settings.clone(),
            fired_through: None,
            started_loops: Vec::new(),
            listener_attached: false,
        })
        .add_systems(Update, play_audio_triggers);
    }
}

/// Fire every trigger whose tick has been reached and not yet fired.
/// Spawns one `AudioPlayer` entity per firing: `Once` clips play
/// once (the entity is left to Bevy's sink lifecycle), `Loop` clips
/// play forever from their trigger tick. Spatial triggers spawn the
/// player at the source position with `spatial: true` so rodio pans
/// from the live source/listener transforms; non-spatial triggers use
/// the declared pan — which rodio cannot take directly (there is no
/// pan knob on `PlaybackSettings`), so a declared pan is realised as
/// a spatial player at a fixed offset position left/right of the
/// listener (see `pan_offset_position`): the log's pan is the
/// authoritative record, the playback position is its realisation.
fn play_audio_triggers(
    tick: Res<FrameTick>,
    mut state: ResMut<AudioPlaybackState>,
    asset_server: Res<AssetServer>,
    mut commands: Commands,
    cameras: Query<(Entity, &Transform), With<Camera>>,
    named: Query<(&Transform, &crate::timeline::TimelineTarget)>,
) {
    // Attach the listener once: the camera entity exists by the first
    // Update tick (scene setup is Startup). Ear gap from the scene.
    if !state.listener_attached {
        if let Ok((cam, _)) = cameras.single() {
            commands
                .entity(cam)
                .insert(SpatialListener::new(state.settings.listener_gap));
            state.listener_attached = true;
        }
    }
    let current = tick.0;
    let from = state.fired_through.map(|t| t + 1).unwrap_or(0);
    if from > current {
        return;
    }
    // The listener transform for declared-pan realisation (below).
    // When the camera is missing (cannot happen in a run-mode App —
    // the scene always spawns one — but the query is fallible by
    // type), declared-pan triggers play non-spatially instead of
    // panicking.
    let listener_transform = cameras.single().ok().map(|(_, t)| *t);
    // Clone the trigger list once: the loop below mutates `state`
    // (started_loops / fired_through) while iterating triggers.
    let triggers = state.settings.triggers.clone();
    for fire_tick in from..=current {
        for trigger in &triggers {
            if trigger.tick != fire_tick {
                continue;
            }
            let Some(clip) = state.settings.clip(&trigger.clip).cloned() else {
                continue;
            };
            if clip.mode == ClipMode::Loop && state.started_loops.contains(&clip.name) {
                continue;
            }
            // Loop 14 (windowed audio): one stderr line per firing,
            // emitted after the `started_loops` dedup check so a loop
            // clip logs once. The gate asserts this line (§6.5 item 7);
            // the headless log path (`trigger_log_for_render`) is
            // untouched — this line exists only in the windowed
            // playback system.
            eprintln!(
                "director run: audio trigger {} at tick {}",
                trigger.clip, fire_tick
            );
            let volume = clip.volume * trigger.volume.unwrap_or(1.0);
            let handle = asset_server.load::<bevy::audio::AudioSource>(&clip.file);
            let base = match clip.mode {
                ClipMode::Once => PlaybackSettings::ONCE,
                ClipMode::Loop => PlaybackSettings::LOOP,
            };
            // Spatial only when the player will actually HAVE a
            // position: a spatial player spawned without a Transform
            // has no emitter position for rodio to pan from. A
            // declared pan of exactly 0.0, or a pan with no camera
            // to offset from, plays non-spatially (centre is centre).
            let spatial = match &trigger.source {
                Some(TriggerSource::Fixed(_)) => true,
                Some(TriggerSource::Entity(name)) => named
                    .iter()
                    .any(|(_, target)| target.0 == *name),
                None => {
                    trigger.pan.is_some_and(|p| p != 0.0)
                        && listener_transform.is_some()
                }
            };
            let settings = PlaybackSettings {
                volume: Volume::Linear(volume),
                spatial,
                ..base
            };
            match &trigger.source {
                Some(TriggerSource::Fixed(p)) => {
                    commands.spawn((
                        AudioPlayer::new(handle),
                        settings,
                        Transform::from_translation(Vec3::from_array(*p)),
                    ));
                }
                Some(TriggerSource::Entity(name)) => {
                    // Live position: the entity's current transform
                    // (the simulated state at this tick, not the
                    // log's computed position — the two agree by
                    // construction, and the log is the check).
                    let pos = named
                        .iter()
                        .find(|(_, target)| target.0 == *name)
                        .map(|(t, _)| t.translation);
                    match pos {
                        Some(p) => {
                            commands.spawn((
                                AudioPlayer::new(handle),
                                settings,
                                Transform::from_translation(p),
                            ));
                        }
                        None => {
                            // Parse validation guarantees the entity
                            // exists; a missing transform here means
                            // the scene setup did not spawn it — play
                            // it non-spatially rather than dropping a
                            // declared trigger silently.
                            commands.spawn((AudioPlayer::new(handle), settings));
                        }
                    }
                }
                None => {
                    // No source: a declared pan is realised as a
                    // spatial player at a fixed offset from the
                    // listener (left/right on the listener's right
                    // axis); no pan = plain non-spatial playback.
                    match (trigger.pan, listener_transform) {
                        (Some(pan), Some(lt)) if pan != 0.0 => {
                            let pos = pan_offset_position(&lt, pan);
                            commands.spawn((
                                AudioPlayer::new(handle),
                                settings,
                                Transform::from_translation(pos),
                            ));
                        }
                        _ => {
                            commands.spawn((AudioPlayer::new(handle), settings));
                        }
                    }
                }
            }
            if clip.mode == ClipMode::Loop {
                state.started_loops.push(clip.name.clone());
            }
        }
    }
    state.fired_through = Some(current);
}

/// Realise a declared pan (-1..=1, 0 = centre) as a world position
/// for rodio's spatial player: 2 metres to the listener's left/right
/// along its right axis (rodio pans by ear distance; 2 m at the
/// default spatial scale puts the source firmly on one side without
/// leaving the scene). The log's `pan` value — not this position —
/// is the authoritative record; this is only how live playback hears
/// it. `pan == 0.0` is never realised here (callers play it
/// non-spatially).
fn pan_offset_position(listener: &Transform, pan: f32) -> Vec3 {
    listener.translation + listener.right() * (pan.clamp(-1.0, 1.0) * 2.0)
}
