//! Headless rendering machinery, adapted from Bevy's official
//! `headless_renderer` example (render camera -> GPU image target ->
//! copy to CPU buffer -> channel -> save PNG), generalized from
//! "one screenshot" to "a deterministic frame sequence".
//!
//! How determinism is achieved:
//! * No window, no winit, no wall-clock-driven state. The loop is driven by
//!   `ScheduleRunnerPlugin::run_loop(1/60s)`, but every animated value is a
//!   pure function of the frame index (`FrameTick` resource), never of time.
//! * One GPU buffer per rendered frame, delivered in order over an unbounded
//!   channel; the main world saves EVERY buffer in arrival order (the
//!   example keeps only the last — that is correct for a single screenshot
//!   and wrong for a sequence).
//! * Pre-roll frames are rendered and discarded so pipelines/shaders settle
//!   before capture starts.

use bevy::{
    app::{AppExit, ScheduleRunnerPlugin},
    camera::RenderTarget,
    core_pipeline::tonemapping::Tonemapping,
    image::TextureFormatPixelInfo,
    prelude::*,
    render::{
        render_asset::RenderAssets,
        render_resource::{
            Buffer, BufferDescriptor, BufferUsages, CommandEncoderDescriptor, Extent3d,
            MapMode, PollType, TexelCopyBufferInfo, TexelCopyBufferLayout, TextureFormat,
            TextureUsages,
        },
        renderer::{RenderContext, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue},
        Extract, Render, RenderApp, RenderSystems,
    },
    window::ExitCondition,
    winit::WinitPlugin,
};
use crossbeam_channel::{Receiver, Sender};
// Loop 12 physics: `Time<Physics>::pause` / `is_paused` live on
// Avian's `PhysicsTime` trait, not on Bevy's `Time` itself — the
// trait must be in scope wherever the paused clock is touched
// (verified against avian3d 0.8.0 `schedule/time.rs`).
#[cfg(not(target_arch = "wasm32"))]
use avian3d::schedule::PhysicsTime;
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use crate::scene;
use crate::style::FlatMaterial;
use crate::style::ToonMaterial;
use bevy::pbr::wireframe::WireframePlugin;
use bevy::pbr::MaterialPlugin;

/// Everything the CLI needs to run one render.
#[derive(Clone)]
pub struct RenderConfig {
    pub frames: u32,
    pub out_dir: PathBuf,
    pub width: u32,
    pub height: u32,
    pub pre_roll: u32,
    pub print_hash: bool,
    /// Loop 12 physics: write the state trace (one line per body per
    /// tick plus collision start/end event lines) to this file.
    /// `None` = no trace (physics still steps; only the trace is
    /// skipped). Ignored with a warning for scenes without `[physics]`.
    pub trace_path: Option<PathBuf>,
    /// Item 5 (preview): render every `stride`-th frame of the scene
    /// (frames 0, stride, 2*stride, …). `frames` stays the scene length
    /// (frames 0..frames-1 sampled); saved files keep their original
    /// frame numbers (`frame_000004.png`, …). 1 = every frame (default,
    /// unchanged behavior). Frames are a pure function of `FrameTick`,
    /// so skipped frames are never rendered — a 48-frame scene at
    /// stride 4 costs ~12 frames of lavapipe time.
    pub stride: u32,
    /// Perf (frame-range sharding): render only frames START..=END
    /// (inclusive), with their original frame numbers. Frames are a pure
    /// function of the frame index, so a long render can be split across
    /// processes (e.g. a 48-frame scene as 0-23 + 24-47) and the shard
    /// outputs are byte-identical to the same-named frames of a full
    /// render. `None` = the whole scene (unchanged behavior). The
    /// tick is jumped straight to START (see `run_unified`), so frames
    /// before START are never rendered at all — that is the whole point
    /// of sharding. Validated by the CLI: 0 <= START <= END < frames.
    pub frame_range: Option<(u32, u32)>,
    /// M5: suppress ALL stdout output (hash lines + "render complete").
    /// The MCP server speaks JSON-RPC over stdio, so a render running
    /// under it must not write anything but protocol messages to stdout.
    /// The CLI always sets this false; the MCP server sets it true.
    pub quiet: bool,
    /// Loop 11 (Team T): scene file path as given on the command line
    /// (or by the MCP caller), for the render manifest. `None` for the
    /// demo / timeline / inline-scene paths.
    pub scene_file: Option<PathBuf>,
    /// Loop 11 (Team T): SHA-256 of the scene file's bytes — or, for
    /// an inline MCP scene, of the inline TOML text. `None` when there
    /// is no scene (demo / timeline paths).
    pub scene_hash: Option<String>,
    /// Loop 11 (Team T): style name for the manifest (`None` for the
    /// demo / timeline paths, which have no single named style).
    pub style: Option<String>,
    /// Loop 11 (Team T): print the finished manifest JSON to stdout
    /// after the render (`--print-manifest`). Ignored when `quiet`.
    pub print_manifest: bool,
    /// Loop 12 (Team 1): headless `director run` — when true, the App
    /// runs the fixed-step game systems (see `run_unified`'s `game`
    /// parameter): `FrameTick` advances once per fixed step in
    /// FixedPreUpdate, and `save_captured_frames` must NOT advance it
    /// again. False = the plain `director render` path (unchanged).
    pub fixed_step: bool,
    /// Loop 12: the scene's declared seed, as a decimal string, for
    /// the manifest's `render.seed` (`None` = no seed declared).
    pub seed: Option<String>,
    /// Loop 12 (§9): include files resolved at parse time:
    /// (canonical path, SHA-256), in file order, for the manifest.
    pub includes: Vec<(String, String)>,
    /// Loop 14: image files resolved at parse time:
    /// (canonical path, SHA-256), in canonical-path order, for the manifest.
    pub images: Vec<(String, String)>,
    /// Loop 12 (§6): behaviour names in file order, for the manifest.
    pub behaviours: Vec<String>,
    /// Loop 12: `"render"` or `"run"`, for the manifest's
    /// `render.run_mode`.
    pub run_mode: String,
    /// Loop 12 (§2): the replayed input log's canonical path
    /// (`--replay` only; `None` otherwise). The manifest records it
    /// as the run's input log.
    pub input_log: Option<String>,
    /// Loop 12 (§2): SHA-256 of the replayed input log.
    pub input_log_hash: Option<String>,
    /// Loop 12 (ui-state): write a declared-state snapshot to this
    /// path the moment tick `save_at.0` is processed (see
    /// `gameplay::step_gameplay`). `None` = no save this render.
    pub save_at: Option<(u32, PathBuf)>,
    /// Loop 12 (ui-state): the scene hash recorded into the save file
    /// (and checked at restore). Carried separately because the
    /// manifest's `scene_hash` is only threaded into `RenderJob`.
    pub save_scene_hash: Option<String>,
    /// Loop 12 (ui-state): a snapshot to restore at scene setup
    /// (rebuilding the scene, then re-applying the saved state).
    /// `None` = a fresh run. A restore run starts at the snapshot
    /// tick via `frame_range`.
    pub load_snapshot: Option<crate::gameplay::GameSnapshot>,
}

/// WP-B3: hold Bevy's `FrameCount` (the shaders' `globals.frame_count`)
/// at 0. See the contact-shadow note in `run_unified`.
fn pin_frame_count(mut count: ResMut<bevy::diagnostic::FrameCount>) {
    count.0 = 0;
}

/// WP-K K1: `[output] stable_instance_order`. Bevy documents
/// `NoIndirectDrawing` as a marker to insert when the camera is
/// spawned, so it goes on in `PostUpdate` of the update that spawned
/// the camera, before that update's extraction.
fn insert_no_indirect_drawing(
    mut commands: Commands,
    cameras: Query<Entity, (With<Camera3d>, Without<bevy::render::view::NoIndirectDrawing>)>,
) {
    for e in &cameras {
        commands.entity(e).insert(bevy::render::view::NoIndirectDrawing);
    }
}

/// Frame counter. Incremented once per main-world tick; the ONLY clock the
/// scene animation reads. This is what makes output deterministic.
#[derive(Resource, Default)]
pub struct FrameTick(pub u32);

/// WP-G: drive Bevy's `FrameCount` (the shaders' `globals.frame_count`,
/// read by the motion-blur sample jitter, transmission, SSR and the
/// mesh-preprocess "changed this frame" test) from the scene frame
/// once capture is armed: `count = base + content frame`, where `base`
/// is the count Bevy reached on the update capture armed (the full
/// render's count for frame 0). In a full render the count already advances by one per frame from
/// the arming update on, so the rule is the identity there; it is
/// installed only on strided and sharded renders, where it gives frame
/// N the count the full render's frame N has (the pre-roll is the same
/// length, so the arming count is the same).
fn drive_frame_count(
    job: Res<RenderJob>,
    mut count: ResMut<bevy::diagnostic::FrameCount>,
    mut base: Local<Option<u32>>,
) {
    if !job.capturing {
        return;
    }
    // The first call is the arming update: the full render's frame 0
    // is rendered on an update with this same count.
    let b = *base.get_or_insert(count.0);
    count.0 = b.wrapping_add(job.content_tick);
}

/// Which scene a render runs. M4 unification: the three App builders
/// (`run_render`, `timeline::run_timeline_render`, `style::run_styled_render`)
/// are gone; [`run_unified`] builds the App once and this selector picks the
/// Startup / Update systems (and the extra resources) for the run.
pub enum SceneKind {
    /// M1 demo scene: spinning cube, `animate_by_frame_tick`.
    Demo,
    /// M2 timeline demo scene: `setup_timeline_scene` + `apply_timeline`.
    Timeline,
    /// M3 styled demo scene in the named pack: `setup_styled_scene` +
    /// `animate_by_frame_tick`, clear color from the pack.
    Styled(String),
    /// M4 scene file: `scene_file::setup_scene_file` + `apply_timeline`,
    /// clear color from the file's pack.
    SceneFile(crate::scene_file::ParsedScene),
}

/// Run one headless render job to completion. Returns the Bevy app's
/// exit status: `AppExit::Success` on a completed render,
/// `AppExit::Error` when the watchdog fires (see `RenderJob`). Callers
/// that own the process exit code (the CLI) must map a non-success
/// return to a non-zero exit; in-process callers (MCP) treat an error
/// return as a failed render. The single App builder for every scene kind: same plugins
/// (DefaultPlugins with no primary window + WinitPlugin disabled,
/// `MaterialPlugin<ToonMaterial>`, `ImageCopyPlugin`,
/// `CaptureFramePlugin`, fixed-rate `ScheduleRunnerPlugin` loop), same
/// `ClearColor` / `FrameTick` / `RenderJob::new` resources — so the
/// pre-roll clamp (`max(pre_roll, 4)`, at least four warm-up frames always
/// discarded) and the tick model (`FrameTick` advances only once capture
/// has started, so saved frame N shows timeline frame N) hold on every
/// path. With `--frame-range S E` the tick starts at S instead of 0
/// (frames are index-pure, so this skips rendering frames before S).
/// Only the Startup / Update systems and the style resources differ
/// per scene kind.
///
/// Loop 12 (Team 1): `game` turns the render into a headless
/// `director run` — the same fixed-step App, no window, driven by
/// `ScheduleRunnerPlugin`, consuming the TOML input timeline and
/// emitting frames + `input-log.json` + `state-trace.json` + the
/// manifest. `None` = the plain `director render` path (unchanged).
/// In game mode the fixed-step systems run instead of the Update
/// chain (`apply_timeline` moves to FixedUpdate), `FrameTick`
/// advances once per fixed step, and time is
/// `TimeUpdateStrategy::FixedTimesteps(1)` + `Time::<Fixed>` 60 Hz —
/// exactly one `FixedMain` per `app.update()`, independent of wall
/// clock. `game` is only valid with `SceneKind::SceneFile`; other
/// kinds ignore it (the CLI never passes it there).
pub fn run_unified(
    cfg: RenderConfig,
    kind: SceneKind,
    game: Option<crate::game::GameSetup>,
) -> AppExit {
    run_unified_ext(cfg, kind, game, RenderExtras::default())
}

/// Render-request feedback options (never scene keys): an auxiliary
/// pass run (`passes.rs`) and / or the geometric probe recorder
/// (`probe.rs`). `RenderExtras::default()` is the plain render, which
/// is exactly what [`run_unified`] runs: nothing below is added then.
#[derive(Default)]
pub struct RenderExtras {
    /// Auxiliary pass run: the scene renders with every mesh material
    /// swapped for the pass material and a stripped camera, and the
    /// pass images are written instead of colour frames (no manifest,
    /// no logs). A separate App run, so it cannot touch colour frames.
    pub aux: Option<crate::passes::AuxCapture>,
    /// Geometric probe recorder for the listed frames.
    pub probe: Option<crate::probe::ProbeRequest>,
    /// Render but write nothing (no frames, no manifest, no logs): the
    /// probe's geometry-only run against an existing render directory.
    pub discard_colour: bool,
    /// WP-C2: a bake capture run (`crate::bake`): the scene is held at
    /// one frame and every saved frame is one capture view.
    pub bake: Option<BakeCapture>,
}

/// WP-C2: a bake capture run. `FrameTick` stays at `scene_frame` for
/// the whole run (so the scene is the same for every view), and saved
/// frame k is rendered from `views[k]` with a 90-degree square
/// perspective projection and Bevy's default exposure. `current`
/// advances exactly where the tick would (in `save_captured_frames`),
/// so the view index lines up with the saved frame number the same way
/// a tick does in a plain render.
#[derive(Resource, Clone, Debug)]
pub struct BakeCapture {
    pub scene_frame: u32,
    pub views: Vec<Transform>,
    pub current: usize,
}

/// WP-C2: undo the frame-clock advance of `save_captured_frames` and
/// move to the next capture view instead.
fn bake_hold_tick(
    mut tick: ResMut<FrameTick>,
    mut job: ResMut<RenderJob>,
    mut bake: ResMut<BakeCapture>,
) {
    if tick.0 > bake.scene_frame {
        bake.current += (tick.0 - bake.scene_frame) as usize;
        tick.0 = bake.scene_frame;
    }
    // The post passes see the held frame, as they did before
    // `RenderJob::post_tick` existed.
    job.post_tick = tick.0;
}

/// WP-C2: pose the scene camera for the current capture view, after
/// every scene system (timeline, param tracks, scene cameras) wrote it.
#[allow(clippy::type_complexity)]
fn bake_camera_pose(
    bake: Res<BakeCapture>,
    mut cams: Query<(&mut Transform, &mut Projection, Option<&mut bevy::camera::Exposure>), With<crate::timeline::TimelineCamera>>,
) {
    let i = bake.current.min(bake.views.len().saturating_sub(1));
    let Some(view) = bake.views.get(i) else { return };
    for (mut t, mut p, e) in cams.iter_mut() {
        *t = *view;
        *p = Projection::Perspective(PerspectiveProjection {
            fov: std::f32::consts::FRAC_PI_2,
            aspect_ratio: 1.0,
            near: crate::bake::CAPTURE_NEAR,
            far: 1000.0,
            ..Default::default()
        });
        if let Some(mut e) = e {
            *e = bevy::camera::Exposure { ev100: crate::bake::CAPTURE_EV100 };
        }
    }
}

/// [`run_unified`] with feedback extras (see [`RenderExtras`]).
pub fn run_unified_ext(
    cfg: RenderConfig,
    kind: SceneKind,
    game: Option<crate::game::GameSetup>,
    extras: RenderExtras,
) -> AppExit {
    let mut kind = kind;
    // WP-C2: fill the scene's baked probes (cache hit, or a bake: more
    // renders of the same scene, run to completion here, before this
    // render's App exists). A capture run never bakes.
    let mut bake_record = None;
    if extras.bake.is_none() {
        if let SceneKind::SceneFile(parsed) = &mut kind {
            match crate::bake::ensure_bakes(parsed, &crate::bake::BakeInputs::from_config(&cfg), false) {
                Ok(Some(o)) => {
                    if o.cache_hit {
                        eprintln!("bake: cache hit {} ({})", o.record.key, o.cache_path.display());
                    } else {
                        eprintln!(
                            "bake: baked {} probe(s), {} capture views in {:.2} s -> {}",
                            o.record.probes.len(),
                            o.views,
                            o.seconds,
                            o.cache_path.display()
                        );
                    }
                    bake_record = Some(o.record);
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("error: {e}");
                    return AppExit::Error(std::num::NonZeroU8::new(1).unwrap());
                }
            }
        }
    }
    // Loop 11 (shader-patch): clear any patch state left by a previous
    // render in this process (the MCP server reuses one process across
    // renders, so state must never leak), then arm this render's patch
    // (scene-file renders only). A prepare failure — bad hook, bad
    // WGSL, undeclared uniform — is a hard error here, never a silent
    // unpatched render: the process exits 1 before the App is built.
    crate::shader_patch::reset_patch_state();
    // WP9: arm the toon / flat light loop for this render (scene files
    // that select it only; every other render clears it).
    crate::style::set_light_loop(matches!(
        &kind,
        SceneKind::SceneFile(parsed) if parsed.style_params.light_loop
    ));
    if let SceneKind::SceneFile(parsed) = &kind {
        if let Err(e) = crate::shader_patch::prepare_patch(parsed) {
            eprintln!("error: {e}");
            return AppExit::Error(std::num::NonZeroU8::new(1).unwrap());
        }
    }

    std::fs::create_dir_all(&cfg.out_dir).expect("create output dir");

    // Loop 12 (ui-state): sharding guard. Gameplay state is
    // history-dependent — damage at tick 3 is missed if the run jumps
    // to tick 5, or skips tick 3 with stride 4 — so a gameplay scene
    // cannot be frame-range sharded or strided. A restore run is the
    // exception: it starts at the snapshot tick WITH the snapshot's
    // state. This is a hard error, never a silently wrong render
    // (the motion-blur sharding limit, same honesty rule).
    if let SceneKind::SceneFile(parsed) = &kind {
        if parsed.gameplay.is_some()
            && cfg.load_snapshot.is_none()
            && (cfg.frame_range.is_some() || cfg.stride > 1)
        {
            eprintln!(
                "error: scene {:?} has a [gameplay] table, so it cannot be rendered with --frame-range or --stride > 1: gameplay state is history-dependent (damage/triggers at skipped ticks would be missed). Render the full scene, or restore from a save at the start tick.",
                parsed.name
            );
            return AppExit::Error(std::num::NonZeroU8::new(1).unwrap());
        }
    }

    // Loop 12 (ui-state): save / restore / seed travel on the config
    // into resources below (RenderJob::new consumes cfg, so these are
    // pulled out first).
    let save_at = cfg.save_at.clone();
    let save_scene_hash = cfg.save_scene_hash.clone();
    let load_snapshot = cfg.load_snapshot.clone();
    let restore_scene_hash = cfg.scene_hash.clone();

    // Resolve the clear color and (for the styled / scene-file paths) the
    // pack name before building the App. Style names are validated by the
    // CLI / scene-file loader before this point; the expect/panic here is
    // a programming-error guard, not a user-input path.
    let (clear, active_style): (Color, Option<&'static str>) = match &kind {
        SceneKind::Demo | SceneKind::Timeline => (Color::srgb_u8(24, 24, 32), None),
        SceneKind::Styled(name) => {
            let pack = crate::style::style_by_name(name).unwrap_or_else(|| {
                panic!(
                    "unknown style {name:?}; available styles: {}",
                    crate::style::available_styles().join(", ")
                )
            });
            (pack.clear_color(), Some(pack.name()))
        }
        SceneKind::SceneFile(parsed) => {
            let pack = crate::style::style_by_name(&parsed.style_name)
                .expect("scene file style validated before render");
            // `[output] transparent_background`: clear to (0, 0, 0, 0)
            // — RGB 0 under alpha 0, so MSAA-resolved edges come out
            // premultiplied (colour * coverage) and the frame saver
            // can un-premultiply them exactly (see `save_captured_frames`).
            let clear = if parsed.output.transparent_background {
                Color::NONE
            } else {
                pack.clear_color()
            };
            (clear, Some(pack.name()))
        }
    };

    let mut app = App::new();
    // Loop 12: values the game-mode branch needs after `cfg` is moved
    // into `RenderJob::new` below. `game_end_tick` is the last tick
    // the run covers (the trace/log cap — see `game::TraceCap`).
    let game_out_dir = cfg.out_dir.clone();
    let game_end_tick = cfg
        .frame_range
        .map(|(_, e)| e)
        .unwrap_or_else(|| cfg.frames.saturating_sub(1));
    // Loop 12: headless run mode — exactly one FixedMain per update,
    // independent of wall clock (see the doc comment on `run_unified`).
    if game.is_some() {
        app.insert_resource(bevy::time::TimeUpdateStrategy::FixedTimesteps(1));
        app.insert_resource(bevy::time::Time::<bevy::time::Fixed>::from_hz(60.0));
    }
    // Loop 12 (ui-state): `step_gameplay` (Update, unconditional)
    // takes a `MessageWriter<GameEvent>` — Bevy 0.20 requires the
    // message type to be registered or the system fails validation
    // ("Message not initialized") on EVERY render, gameplay scene
    // or not. ead65cc never registered it and no render ever ran
    // (the release build was killed before the binary existed), so
    // this is the first-render blocker, fixed here.
    app.add_message::<crate::gameplay::GameEvent>();
    // Perf (frame-range sharding): the tick starts at the range start
    // (0 without a range), so the first captured buffer already holds
    // frame START's content — frames before START are never rendered.
    // Frame content is a pure function of the tick, so jumping it is
    // exactly equivalent to rendering through from 0 and discarding.
    // WP-C2: a bake capture run holds the tick at the baked frame.
    let start_frame = match &extras.bake {
        Some(b) => b.scene_frame,
        None => cfg.frame_range.map(|(s, _)| s).unwrap_or(0),
    };
    // WP-I2 / WP-G: physics state at tick S depends on the steps
    // 0..S, so a shard or a strided render of a physics scene cannot
    // jump the tick. It renders every frame from 0 instead, saving only
    // the sampled ones (the render plan below), so the solver has taken
    // exactly the full render's 1/60 s steps when each frame is saved.
    // (A restore run starts from its snapshot's state and a bake holds
    // its own tick; neither catches up.)
    let physics_history = matches!(&kind, SceneKind::SceneFile(parsed) if parsed.physics.is_some())
        && extras.bake.is_none()
        && cfg.load_snapshot.is_none();
    // Loop 12 physics: the trace path is needed by the SceneFile arm
    // below, after `cfg` is moved into `RenderJob::new` — capture it
    // now (a clone; `RenderConfig` is not `Clone`). Native only: the
    // arm that reads it is `#[cfg(not(wasm32))]`, so an ungated clone
    // would warn as unused on wasm.
    #[cfg(not(target_arch = "wasm32"))]
    let trace_path = cfg.trace_path.clone();
    // Loop 12 (Team 4, audio): the trigger log for the saved frame
    // set, computed once here (pure function of the scene + the
    // range/stride — see `audio::trigger_log_for_render`). Scene-file
    // renders only; the demo / timeline / styled paths have no
    // `[audio]` table, so they never write a log. The log is stored
    // on the job and written next to the manifest when the render
    // completes — the App itself never sees it.
    let (log_start, log_end) = match cfg.frame_range {
        Some((s, e)) => (s, e),
        None => (0, cfg.frames.saturating_sub(1)),
    };
    let audio_trigger_log = match &kind {
        SceneKind::SceneFile(parsed) => crate::audio::trigger_log_for_render(
            parsed,
            log_start,
            log_end,
            cfg.stride.max(1),
        ),
        _ => None,
    };
    let mut job = RenderJob::new(cfg);
    job.audio_trigger_log = audio_trigger_log;
    job.manifest_bake = bake_record;
    if let SceneKind::SceneFile(parsed) = &kind {
        job.manifest_fps = Some(parsed.fps);
        job.manifest_output = Some(parsed.output.record());
        // Feedback pass runs keep raw pass values (no alpha fix-up).
        job.straight_alpha = parsed.output.transparent_background && extras.aux.is_none();
        // WP-A2: the colour frame format (aux runs pick their own
        // target below and never write colour frames).
        if extras.aux.is_none() {
            job.frame_format = parsed.output.format;
        }
    }
    job.aux_target = extras.aux.as_ref().map(|a| a.target_format());
    job.write_colour = extras.aux.is_none() && !extras.discard_colour;
    // WP-G: the render plan of a strided or sharded render. Frames the
    // full render has and the saved ones depend on are rendered but not
    // saved: a motion-blur scene renders each saved frame's predecessor
    // (the blur reads the previous frame), a physics scene every frame
    // from 0 (the solver state is its step history). Never on a full
    // stride-1 render (nothing is missing there), a bake capture or a
    // headless run.
    let sampled_render = job.stride > 1 || job.manifest_frame_range.is_some();
    if let SceneKind::SceneFile(parsed) = &kind {
        if sampled_render && extras.bake.is_none() && !job.tick_advance_fixed {
            let prelude = parsed.motion_blur.enabled;
            let catch_up = physics_history;
            if prelude || catch_up {
                job.set_plan(prelude, catch_up);
            }
        }
    }
    let start_frame = if extras.bake.is_none() && !job.tick_advance_fixed {
        job.first_planned_frame().unwrap_or(start_frame)
    } else {
        start_frame
    };
    // WP-G: on strided and sharded renders, give every frame the
    // `FrameCount` the full render's frame has (see `drive_frame_count`).
    // Not with the contact-shadow pin (it holds the count at 0, which
    // is already a pure function of the frame) and not on bake or run
    // paths. Full renders do not get the system at all.
    let contact_pin = matches!(&kind, SceneKind::SceneFile(p) if p.shadows.contact.is_some());
    if sampled_render && !contact_pin && extras.bake.is_none() && !job.tick_advance_fixed {
        app.add_systems(
            Last,
            drive_frame_count.after(bevy::diagnostic::update_frame_count),
        );
    }
    app.insert_resource(ClearColor(clear))
        .insert_resource(FrameTick(start_frame))
        .insert_resource(job)
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    // Don't exit for having no windows; we exit explicitly.
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                // WinitPlugin panics without a display server.
                .disable::<WinitPlugin>()
                // Loop 12 (Team 4, audio): `DefaultPlugins` includes
                // `AudioPlugin` when the `bevy_audio` feature is on —
                // and the headless render must NEVER initialise it.
                // Live audio is wall-clock-driven and windowed-run
                // only; the headless path's only audio output is the
                // trigger log (computed above, no device involved).
                // Gating, not faking: no sink is stubbed, the plugin
                // simply is not in this App. Team 1's windowed
                // `director run` adds it back via
                // `audio::DirectorAudioPlugin`.
                .disable::<bevy::audio::AudioPlugin>()
                // Loop 13 (B3): `DefaultPlugins` also includes
                // `LogPlugin`, whose build installs the global
                // tracing subscriber and logs a bevy_log ERROR
                // ("already set") on the SECOND App in one process
                // — `save-load-check` builds three, so runs 2–3
                // printed it. The logger is installed once in
                // `main()` instead (see `install_global_logger`);
                // this App must not re-install it.
                .disable::<bevy::log::LogPlugin>(),
        )
        // Registered unconditionally: the toon and flat packs need them,
        // and they are inert on the PBR / timeline paths. The wireframe
        // pack needs `WireframePlugin` the same way (its lines draw in a
        // separate render phase; inert without a `Wireframe` component).
        .add_plugins(MaterialPlugin::<ToonMaterial>::default())
        .add_plugins(MaterialPlugin::<FlatMaterial>::default())
        // WP8: prepare the engine's own materials in creation order, not
        // in a build-dependent hash order (see `asset_order`).
        .add_plugins(crate::asset_order::CanonicalMaterialOrderPlugin::<ToonMaterial>::default())
        .add_plugins(crate::asset_order::CanonicalMaterialOrderPlugin::<FlatMaterial>::default())
        .add_plugins(WireframePlugin::default())
        .add_plugins(ImageCopyPlugin)
        .add_plugins(CaptureFramePlugin)
        // Loop 9 post cheap wins (vignette / chromatic aberration are
        // Bevy components spawned per scene; film grain + auto-exposure
        // are the custom passes in `post.rs`). Inert without the
        // components — no scene without them changes.
        .add_plugins(crate::post::DirectorPostPlugin)
        // Fixed-rate loop; wall-clock only paces the loop, never the content.
        .add_plugins(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(
            1.0 / 60.0,
        )));

    // Feedback extras (off by default; see `RenderExtras`).
    let aux_run = extras.aux.is_some();
    if let Some(aux) = extras.aux {
        crate::passes::install_aux(&mut app, aux);
    }
    if let Some(bake) = extras.bake {
        app.insert_resource(bake);
        app.add_systems(
            PostUpdate,
            (
                bake_camera_pose
                    .before(bevy::transform::TransformSystems::Propagate)
                    .before(bevy::camera::CameraUpdateSystems)
                    .before(save_captured_frames),
                bake_hold_tick.after(save_captured_frames),
            ),
        );
    }
    if let Some(probe) = extras.probe {
        app.insert_resource(probe);
        app.add_systems(
            PostUpdate,
            crate::probe::record_probe
                .after(bevy::transform::TransformSystems::Propagate)
                .after(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
                .after(bevy::camera::CameraUpdateSystems)
                .before(save_captured_frames),
        );
    }

    match kind {
        SceneKind::Demo => {
            app.add_systems(Startup, scene::setup_demo_scene)
                .add_systems(Update, scene::animate_by_frame_tick);
        }
        SceneKind::Timeline => {
            app.add_systems(Startup, scene::setup_timeline_scene)
                .add_systems(Update, crate::timeline::apply_timeline);
        }
        SceneKind::Styled(_) => {
            app.insert_resource(crate::style::ActiveStyle(
                active_style.expect("styled scene resolves a pack"),
            ));
            app.add_systems(Startup, scene::setup_styled_scene)
                .add_systems(Update, scene::animate_by_frame_tick);
        }
        SceneKind::SceneFile(parsed) => {
            // WP8 soft particles: the material plugin is registered
            // only for scenes that use it. Registering it in every App
            // was measured to change an equal-depth draw-order tie in
            // an unrelated scene (level-two-file frame 5), so other
            // scenes must not see it at all.
            if crate::particle_sim::scene_uses_soft_particles(&parsed.sim_emitters) {
                app.add_plugins(crate::particle_sim::SoftParticlePlugin);
            }
            // WP-D1 planar reflection: the material plugin, the mirrored
            // cameras and their systems exist only in scenes with an
            // `[entity.reflector]` table (same reason as above). An
            // auxiliary pass run (depth / normal / object_id) never gets
            // them: the pass shows the reflector as the plain plane it
            // is, never the mirrored world.
            if crate::reflector::scene_uses_reflectors(&parsed.reflectors) && !aux_run {
                crate::reflector::install(&mut app, &parsed);
            }
            // WP-B3 contact shadows: Bevy jitters the contact-shadow ray
            // march with `interleaved_gradient_noise(frag_coord,
            // globals.frame_count)` (`pbr_functions.wesl`; this build has
            // no `bluenoise_texture`), and `FrameCount` counts App
            // updates, pre-roll included — so a `--frame-range` shard
            // would see a different count than the same frame of a full
            // render. Pinning it to 0 after Bevy's own update makes the
            // jitter a constant: every frame is a pure function of its
            // index. Added only for scenes that use contact shadows, so
            // no other scene's schedule changes.
            if parsed.shadows.contact.is_some() {
                app.add_systems(
                    Last,
                    pin_frame_count.after(bevy::diagnostic::update_frame_count),
                );
            }
            // WP-K K1: `[output] stable_instance_order` builds the
            // instance data on the CPU (no GPU atomics deciding the
            // instance order), for every 3D camera including the ones
            // spawned later (planar reflectors). Added only when the key
            // is set, so no other scene's schedule changes.
            if parsed.output.stable_instance_order {
                app.add_systems(PostUpdate, insert_no_indirect_drawing);
            }
            // WP-E: rig systems (pose tracks, rest-pose reset, node
            // attachments) only for scenes that use them, so no other
            // scene's schedule changes.
            if !parsed.rig.is_empty() {
                crate::rig::install(&mut app);
            }
            // WP-J1: spring chains (catch-up + step systems and the pose
            // evaluation schedule) only for scenes with `[[spring]]`.
            // WP-J2: the per-channel grade pass only for scenes with
            // `[color-grading.channels]`.
            if parsed.post.channel_grade.is_some() {
                app.add_plugins(crate::channel_grade::ChannelGradePlugin);
            }
            if !parsed.rig.springs.is_empty() {
                crate::spring::install(&mut app, parsed.rig.springs.clone());
            }
            // WP-H2: lights carried by glTF models are parented once the
            // load gate has spawned the model roots (after the gate's
            // commands are applied). Only for scenes with such a light.
            if parsed.entity_lights.iter().any(|l| l.on_model) {
                app.add_systems(
                    Update,
                    crate::scene_file::entity_light::attach_model_lights
                        .after(crate::gltf_spike::poll_gltf_gate),
                );
            }
            app.insert_resource(crate::style::ActiveStyle(
                active_style.expect("scene file resolves a pack"),
            ));
            // SSR (loop 10) requires deferred rendering, but Bevy's
            // `DefaultOpaqueRendererMethod` defaults to Forward: with it,
            // every StandardMaterial mesh is drawn forward in the main
            // opaque pass AFTER the SSR pass, painting over the SSR
            // output on every geometry pixel (and the G-buffer the SSR
            // shader reads is never written, so its fade is 0 too).
            // Flip the resource to Deferred for SSR scenes only, so
            // their meshes go to `Opaque3dDeferred` (G-buffer + deferred
            // lighting) and are skipped by the main opaque pass — the
            // SSR output then survives. Scoped per scene-file render
            // (one scene per process), so all other scenes keep the
            // forward default and their pins are untouched. Also covers
            // glTF-loaded StandardMaterials, which the director does not
            // construct itself.
            if parsed.reflections.ssr {
                app.insert_resource(bevy::pbr::DefaultOpaqueRendererMethod::deferred());
            }
            // Loop 12 (Team 1): headless run mode — the game resources
            // borrow `parsed`, so they go in BEFORE it moves into
            // `SceneFileData` below. The fixed-step systems then
            // replace the Update chain: `apply_timeline` runs in
            // FixedUpdate (see `game::add_game_systems`), and the
            // render-only systems run in Update without it.
            let game_mode = game.is_some();
            if let Some(game_setup) = game {
                crate::game::insert_game_resources(
                    &mut app,
                    &parsed,
                    &game_setup,
                    game_out_dir,
                    Some(game_end_tick),
                );
            }
            // Loop 12 physics (Team 2): when the scene has a `[physics]`
            // table, insert the solver resources and the plugin BEFORE
            // the trace file / scene data (plugin `init_resource` calls
            // are no-ops for resources already present, so the TOML
            // values win over Avian defaults). The physics clock is
            // inserted PAUSED: `advance_physics_clock` unpauses the
            // step by writing exactly one fixed dt per rendered frame
            // (see `src/physics.rs` — the headless path never lets wall
            // clock accumulate physics steps). Native only: the web
            // build has no physics plugin and `crate::physics` does
            // not exist on wasm32 (see `src/lib.rs`).
            // (`has_physics` is captured here because `parsed` is moved
            // into `SceneFileData` below, and the systems block at the
            // end of this arm still needs to know.)
            #[cfg(not(target_arch = "wasm32"))]
            let has_physics = parsed.physics.is_some();
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(phys) = &parsed.physics {
                let mut phys_time = Time::<avian3d::prelude::Physics>::default();
                phys_time.pause();
                app.insert_resource(phys_time);
                app.insert_resource(avian3d::prelude::Gravity(Vec3::from_array(
                    phys.gravity,
                )));
                app.insert_resource(avian3d::prelude::SubstepCount(phys.substeps));
                // `SolverConfig` is NOT in `avian3d::prelude` (verified
                // against avian3d 0.8.0: it lives in
                // `dynamics::solver`, re-exported from `plugin.rs`).
                app.insert_resource(avian3d::dynamics::solver::SolverConfig {
                    restitution_iterations: phys.restitution_iterations as usize,
                    ..Default::default()
                });
                app.insert_resource(avian3d::prelude::TimeToSleep(phys.time_to_sleep));
                app.add_plugins(avian3d::prelude::PhysicsPlugins::new(Update));
                // State trace (the primary determinism gate): truncate
                // the file now and write the version line; per-tick
                // lines are appended by `record_physics_trace` / the
                // initial record. A missing parent directory is created
                // (same convenience as the frame output directory).
                if let Some(path) = &trace_path {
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
                            return AppExit::Error(
                                std::num::NonZeroU8::new(1).unwrap(),
                            );
                        }
                    }
                }
            } else if let Some(path) = &trace_path {
                eprintln!(
                    "warning: --trace {} given but this scene has no [physics] table — no trace will be written",
                    path.display()
                );
            }
            app.insert_resource(crate::scene_file::SceneFileData(parsed));
            // Loop 12 (ui-state): save / restore resources for the
            // gameplay systems (inserted before Startup runs).
            if let Some((at_tick, path)) = save_at {
                app.insert_resource(crate::gameplay::SaveRequest {
                    at_tick,
                    path,
                    scene_hash: save_scene_hash,
                    saved: false,
                });
            }
            if let Some(snapshot) = load_snapshot {
                app.insert_resource(crate::gameplay::PendingRestore {
                    snapshot,
                    scene_hash: restore_scene_hash,
                });
            }
            // glTF spike (§4 load gate): the gate starts ready; a scene
            // with models flips it pending in setup_scene_file (Startup)
            // and poll_gltf_gate flips it back once everything is loaded.
            // Scenes without models never touch it.
            app.insert_resource(crate::gltf_spike::GltfLoadGate {
                ready: true,
                ..Default::default()
            });
            app.insert_resource(crate::gltf_spike::GltfAnims::default());
            app.add_systems(
                Startup,
                (
                    crate::scene_file::setup_scene_file,
                    // Loop 12 (ui-state): attaches Health / GameState,
                    // inserts the gameplay runtime, applies a pending
                    // restore, spawns the HUD. Chained AFTER scene
                    // setup so the named entities + camera exist.
                    crate::gameplay::setup_gameplay,
                )
                    .chain(),
            );
            if game_mode {
                crate::game::add_game_systems(&mut app);
                crate::game::add_game_update_systems(&mut app);
                // Loop 13 (stepping): physics in run mode. On loop-12
                // code this block did not exist — the render-mode
                // clock advance below was wired only in the `else`
                // branch, so the Avian plugin was added but the
                // physics clock stayed paused forever in run mode and
                // a dynamic ball never fell (nor was any trace
                // recorded). The step itself still runs in `Update`
                // (PhysicsPlugins::new(Update) above); only the clock
                // advance moves to `FixedUpdate`, one fixed dt per
                // fixed tick, before the solver steps — the same
                // advance-then-step order as the render path, so
                // frame N still shows exactly N steps. The trace
                // record stays in `Update`, after
                // `PhysicsSystems::StepSimulation`, so it sees the
                // post-step state at the current tick (same guard as
                // the render path: capturing + saved ticks only).
                #[cfg(not(target_arch = "wasm32"))]
                if has_physics {
                    app.add_systems(PostStartup, crate::physics::record_initial_physics_trace);
                    app.add_systems(
                        FixedUpdate,
                        crate::physics::advance_physics_clock_fixed
                            .after(crate::timeline::apply_timeline),
                    );
                    app.add_systems(
                        Update,
                        (
                            crate::physics::record_physics_trace.after(
                                avian3d::prelude::PhysicsSystems::StepSimulation,
                            ),
                            // Loop 14 (snapshot v2, §5.4 deferred capture,
                            // Round 7): the snapshot is built + written
                            // here, after the solver step — NOT in
                            // `step_gameplay` (FixedUpdate, pre-step).
                            // Unordered relative to
                            // `record_physics_trace`: both read
                            // post-step state, neither mutates physics
                            // components, and the capture reads no
                            // collision messages.
                            crate::gameplay::capture_snapshot.after(
                                avian3d::prelude::PhysicsSystems::StepSimulation,
                            ),
                        ),
                    );
                }
                // No `[physics]` table: no solver exists, so no
                // ordering is needed — the capture runs unordered in
                // `Update` (§5.4).
                #[cfg(not(target_arch = "wasm32"))]
                if !has_physics {
                    app.add_systems(Update, crate::gameplay::capture_snapshot);
                }
                // On wasm there is no physics at all (`crate::physics`
                // does not exist); the capture runs unordered in
                // `Update` and `build_snapshot` fills `physics: None`
                // (§5.4 M3).
                #[cfg(target_arch = "wasm32")]
                app.add_systems(Update, crate::gameplay::capture_snapshot);
            } else {
                app.add_systems(
                    Update,
                    (
                        crate::gltf_spike::poll_gltf_gate,
                        crate::gltf_spike::rematerialize_gltf,
                        crate::gltf_spike::apply_gltf_material_overrides,
                        crate::gltf_spike::attach_gltf_animations,
                        crate::timeline::apply_timeline,
                        // `kind = "param"` tracks (no-op without them).
                        crate::scene_file::apply_param_tracks,
                        // `[[camera]]`: pose, projection, roll (no-op
                        // without a SceneCameras resource).
                        crate::scene_camera::apply_scene_cameras,
                        // Loop 12 (ui-state): damage → triggers → state
                        // transitions, in the declared order (damage
                        // before state transitions before animation —
                        // drive_gltf_animation runs after this).
                        crate::gameplay::step_gameplay,
                        crate::gltf_spike::drive_gltf_animation,
                        // Loop 12 animation: directed [[animation]]
                        // clips (mode/speed/weight/start per entry)
                        // seek after the legacy driver, which skips
                        // directed models; IK solves last, from the
                        // tick-determined joint + target positions.
                        crate::animation::drive_directed_animations,
                        crate::animation::solve_ik,
                        // Loop 10 water: per-frame Gerstner displacement
                        // of the water mesh (a no-op when the scene has
                        // no [water] table — no WaterState resource).
                        crate::water::update_water,
                        // Loop 10 particles: runs AFTER apply_timeline
                        // (the chain order) — the particle system owns
                        // its transforms, so any timeline write to a
                        // particle would be overwritten here anyway
                        // (and `convert` already hard-errors such
                        // tracks). A no-op when the scene has no
                        // `Particles` resource.
                        crate::particles::animate_particles,
                        // Simulated emitters (`[entity.emitter]`):
                        // after the timeline (camera pose for the
                        // billboards) and after `step_gameplay` (event
                        // bursts read this tick's events). A no-op
                        // without a `SimParticles` resource.
                        crate::particle_sim::simulate_particles,
                        crate::fog_noise::scroll_density,
                        // Loop 11 shader-patch: writes the frame index
                        // + uniform values into every toon/flat
                        // material asset once per frame. A no-op when
                        // the scene has no material-hook patch (no
                        // `ShaderPatchState` resource).
                        crate::shader_patch::apply_patch_frame,
                        // Loop 12 (ui-state): HUD refresh, last in the
                        // chain — after every state change this tick,
                        // so the HUD in frame N shows the state at
                        // tick N. A no-op when the scene has no HUD.
                        crate::gameplay::update_hud,
                    )
                        .chain(),
                );
            // Loop 12 physics (Team 2): the step systems, in their own
            // chain (the main chain above already ran, so these are
            // ordered against it by edges, not by position).
            // `advance_physics_clock` writes exactly one fixed dt into
            // the paused physics clock, AFTER the timeline has moved
            // the camera and BEFORE the solver steps — so frame N shows
            // exactly N steps. `record_physics_trace` runs AFTER the
            // solver's writeback, so the trace sees the post-step
            // state. The initial (tick 0, spawn pose) record is in
            // PostStartup, below.
            #[cfg(not(target_arch = "wasm32"))]
            if has_physics {
                app.add_systems(PostStartup, crate::physics::record_initial_physics_trace);
                app.add_systems(
                    Update,
                    (
                        crate::physics::advance_physics_clock
                            .after(crate::timeline::apply_timeline)
                            .before(avian3d::prelude::PhysicsSystems::StepSimulation),
                        crate::physics::record_physics_trace.after(
                            avian3d::prelude::PhysicsSystems::StepSimulation,
                        ),
                    )
                        .chain(),
                );
            }
            }
        }
    }

    app.run()
}

/// Process exit code for a render's `AppExit`: 0 on success, the
/// error code (2 = watchdog) otherwise. The CLI maps this to its own
/// exit code; in-process callers (MCP) turn a non-zero code into a
/// failed tool call instead.
pub fn app_exit_code(exit: AppExit) -> i32 {
    match exit {
        AppExit::Success => 0,
        AppExit::Error(code) => code.get() as i32,
    }
}

/// Default watchdog limit: a render that saves no frame within this many
/// seconds is declared hung (see `save_captured_frames`). Overridable for
/// testing only via `DIRECTOR_WATCHDOG_SECS` (e.g. `=5` makes a stall
/// test finish in seconds instead of a minute); an unparsable value
/// falls back to the default.
fn watchdog_secs() -> u64 {
    std::env::var("DIRECTOR_WATCHDOG_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(60)
}

/// Test-only stall simulation, enabled by `DIRECTOR_TEST_STALL=1`:
/// `save_captured_frames` drops every buffer without saving a frame —
/// the exact profile of the known `--pre-roll 0` flaky hang (rendering,
/// no frames saved) — so the watchdog code path can be fired on a real
/// run. Never set in normal use; normal renders are unaffected.
fn test_stall_enabled() -> bool {
    std::env::var("DIRECTOR_TEST_STALL").is_ok_and(|v| v == "1")
}

/// State of one render job.
#[derive(Resource)]
pub struct RenderJob {
    /// Sampled count of frames this job will save: without a range,
    /// `(frames - 1) / stride + 1`; with `--frame-range S E`,
    /// `(E - S) / stride + 1`. (Was the scene length before sharding;
    /// the exit test now pairs it with `end_frame`, see below.)
    pub frames_wanted: u32,
    pub frames_saved: u32,
    pub pre_roll_left: u32,
    pub out_dir: PathBuf,
    pub width: u32,
    pub height: u32,
    pub print_hash: bool,
    /// M5: set from `RenderConfig::quiet`; see that field.
    pub quiet: bool,
    /// Set once the pre-roll is done; frames are only saved after this.
    pub capturing: bool,
    /// Item 5 (preview): render every `stride`-th frame; see
    /// `RenderConfig::stride`.
    pub stride: u32,
    /// Item 5 (preview): frame index of the next frame to save. Starts
    /// at 0, or at the `--frame-range` start, and advances by `stride`
    /// per saved frame, so saved files keep their original scene frame
    /// numbers. (A separate counter from `FrameTick` so a drain that
    /// delivers two buffers in one tick can never name two files the
    /// same.)
    pub next_frame: u32,
    /// Item 5 (watchdog): when the last frame was saved (job start if
    /// none yet). If no frame is saved for `watchdog_secs`, the render
    /// is declared hung.
    pub last_frame_saved_at: std::time::Instant,
    /// Perf (frame-range sharding): frame number of the last frame to
    /// save (inclusive). Without a range this is `frames - 1`; with
    /// `--frame-range S E` it is `E`.
    pub end_frame: u32,
    /// Item 5 (watchdog): seconds without a saved frame before the
    /// render is declared hung (default 60; see `watchdog_secs`).
    pub watchdog_secs: u64,
    /// Loop 11 (Team T): (frame number, raw-pixel SHA-256) for every
    /// saved frame, in save order — the manifest's `frames` list. The
    /// hash is computed for every frame whether or not `--hash` was
    /// passed (it is ~1 MB of hashing per frame; the PNG encode next
    /// to it costs more).
    pub frame_hashes: Vec<(u32, String)>,
    /// Loop 11 (Team T): manifest inputs, carried from the config
    /// (see `RenderConfig::scene_file` / `scene_hash` / `style`).
    pub manifest_scene_file: Option<String>,
    pub manifest_scene_hash: Option<String>,
    pub manifest_style: Option<String>,
    /// Loop 11 (Team T): `--print-manifest` (see `RenderConfig`).
    pub print_manifest: bool,
    /// Loop 11 (Team T): the scene length as requested (not the
    /// sampled count), for the manifest's `render.frames`.
    pub manifest_frames: u32,
    /// Loop 11 (Team T): pre-roll as requested, for the manifest.
    pub manifest_pre_roll: u32,
    /// Loop 11 (Team T): frame range as requested, for the manifest.
    pub manifest_frame_range: Option<(u32, u32)>,
    /// Loop 12 (Team 1): headless run mode — the tick advances in
    /// FixedPreUpdate (`advance_fixed_tick`), so `save_captured_frames`
    /// must not advance it again (see the tick comment there).
    pub tick_advance_fixed: bool,
    /// Loop 12: manifest extras, carried from the config (see
    /// `RenderConfig` for the meaning of each field).
    pub manifest_seed: Option<String>,
    pub manifest_includes: Vec<(String, String)>,
    pub manifest_images: Vec<(String, String)>,
    pub manifest_behaviours: Vec<String>,
    pub manifest_run_mode: String,
    pub manifest_input_log: Option<String>,
    pub manifest_input_log_hash: Option<String>,
    /// Loop 12 (Team 4, audio): the trigger log for this render, or
    /// `None` when the scene has no `[audio]` table. Computed once in
    /// `run_unified` (pure function of the scene + the saved frame
    /// set) and written as `audio-triggers.json` next to the frames
    /// when the render completes — never recomputed per frame, and
    /// never part of the manifest (schema v1 untouched on purpose).
    pub audio_trigger_log: Option<crate::audio::AudioTriggerLog>,
    /// The scene's frame rate for the manifest (`None` = demo /
    /// timeline renders: the default 24 / 1 is recorded).
    pub manifest_fps: Option<crate::scene_file::Fps>,
    /// The scene's resolved `[output]` record for the manifest
    /// (`None` = defaults recorded).
    pub manifest_output: Option<crate::manifest::OutputRecord>,
    /// `[output] transparent_background`: frames are cleared to alpha
    /// 0 and saved with straight (un-premultiplied) alpha.
    pub straight_alpha: bool,
    /// Feedback passes: the aux run's render target (`Rgba8Unorm`, no
    /// sRGB encode, or `Rgba32Float`), so pass values reach the CPU
    /// bit-exact. `None` on every colour render.
    pub aux_target: Option<TextureFormat>,
    /// WP-A2: the colour frame format (`[output] format`). png8 (the
    /// default) is the original `Rgba8UnormSrgb` path, untouched.
    pub frame_format: crate::frame_format::FrameFormat,
    /// False = write no colour frames, manifest or logs (aux pass runs
    /// and probe geometry runs). True on every plain render.
    pub write_colour: bool,
    /// WP-C2: the bake this render used (`inputs.bake` in the manifest).
    pub manifest_bake: Option<crate::bake::BakeRecord>,
    /// WP-G: the render plan, i.e. the scene frames rendered once
    /// capture is armed, in order, each with "save it" or "render it
    /// only". Entry 0 is the frame the pre-roll holds. Without a
    /// prelude (see [`RenderJob::set_plan`]) this is exactly the saved
    /// frame set (`start, start + stride, ...`), so the clock advances
    /// as it always did. With motion blur on a strided or sharded
    /// render, every saved frame `N > 0` whose predecessor is not
    /// already in the plan is preceded by an unsaved render of `N - 1`:
    /// the blur reads the previous RENDERED frame's transforms, so the
    /// full render's previous frame has to be rendered first. A physics
    /// scene's strided or sharded render plans every frame from 0 (the
    /// sampled ones saved): the solver state is its step history.
    pub plan: Vec<(u32, bool)>,
    /// WP-G: index into `plan` of the next captured buffer to drain.
    pub plan_drained: usize,
    /// WP-G: index into `plan` of the frame the clock holds now.
    pub plan_ticked: usize,
    /// WP-G: size of the last clock advance in `save_captured_frames`
    /// (0 = no advance this update). The physics clock steps by it.
    pub last_advance: u32,
    /// WP-G: the frame the scene content of the current update was
    /// built from (`FrameTick` before this update's advance).
    pub content_tick: u32,
    /// WP-G: true once [`RenderJob::set_plan`] added motion-blur
    /// preludes. Only then does the clock follow the plan; otherwise it
    /// keeps the old `+= stride` (a bake holds and rewinds the clock
    /// itself, so a plan-driven advance would skip its capture views).
    pub plan_drives_clock: bool,
    /// WP-G: the frame index the render-world post passes (film grain,
    /// the post shader patch) key their pattern on, written by
    /// `save_captured_frames` once per update: the frame the content of
    /// this update was built from, + 1 (the offset every render had
    /// before this field existed, kept so full renders stay
    /// byte-identical). Before capture arms it is `FrameTick`. Extracted
    /// to the render world as `post::RenderFrameTick`; the web runner has
    /// no `RenderJob` and extracts `FrameTick` directly. A field, not a
    /// resource of its own: in Bevy 0.20 every resource is an entity, so
    /// a new resource shifts entity ids and with them the draw order at
    /// exact depth ties (it moved one edge pixel in particle-lights).
    pub post_tick: u32,
}

/// Convert one premultiplied RGBA8 sRGB frame (what the GPU produces
/// over a `(0, 0, 0, 0)` clear: MSAA resolve and alpha blending
/// accumulate colour * coverage in linear light) to straight alpha,
/// the PNG convention: for 0 < a < 255 each channel is decoded to
/// linear, divided by a / 255, clamped to 1 and re-encoded; a = 0
/// pixels become (0, 0, 0, 0); a = 255 pixels are untouched (so fully
/// covered pixels are byte-identical to the opaque render's).
pub fn unpremultiply_srgb8(raw: &mut [u8]) {
    for px in raw.chunks_exact_mut(4) {
        let a = px[3];
        if a == 255 {
            continue;
        }
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
            continue;
        }
        let af = a as f32 / 255.0;
        for c in px.iter_mut().take(3) {
            let lin = crate::texture::srgb_to_linear(*c as f32 / 255.0) / af;
            *c = (crate::texture::linear_to_srgb(lin) * 255.0).round() as u8;
        }
    }
}

impl RenderJob {
    fn new(cfg: RenderConfig) -> Self {
        // Always discard at least four warm-up frames. The first frames the
        // pipeline produces can be incomplete (that is what pre-roll is
        // for), and starting capture before any buffer exists correlated
        // with a flaky hang: `--pre-roll 0` spun forever 3x (45s timeout,
        // 2m39s spin at ~63% CPU, 0 files) under concurrent load, then
        // passed 7x in a row. Root cause, isolated loop 3:
        // `capturing` is set true at exactly
        // one site, inside the `pre_roll_left > 0` decrement branch of
        // `save_captured_frames`, so with `pre_roll = 0` capture could
        // never arm — every buffer was dropped, the tick never advanced,
        // and the exit was unreachable. The clamp closes that state;
        // the 60 s watchdog is the net for every other no-buffer stall.
        // Floor is 4, not 1 (loop 3 measurement): the first frames the
        // pipeline produces are unsettled, and the transient is
        // scene-dependent. With 1 warm-up frame the first captured
        // frame is BLANK — orbit frame 0 is solid clear color
        // (24,24,32), 22.98% of pixels differ from the settled frame,
        // mean abs diff 5.0081. With 2 warm-up frames orbit is exact
        // but forest/village still differ in frames 0–1 (mean abs
        // diff 0.0064 / 0.0029, ~2.5% / ~1% of pixels — systematic,
        // not flicker: default-vs-default is 6/6 identical); with 3,
        // forest frame 0 still differs; with 4, all 9 shipped scenes
        // plus the 4 demo modes match their default-pre-roll frames
        // byte-for-byte. So the floor is the max measured settling
        // threshold over the shipped corpus (orbit 2, forest/village
        // 4). A user scene could in principle need more — the default
        // pre-roll 10 keeps the full margin — but 4 makes the clamp
        // pixel-invisible on every shipped scene, not just
        // alignment-invisible.
        let pre_roll = cfg.pre_roll.max(4);
        // Perf (frame-range sharding): `frames_wanted` is the SAMPLED
        // count this job will save, and `next_frame` / `end_frame` bound
        // the range. Without a range: start 0, end `frames - 1`, count
        // `(frames - 1) / stride + 1` — the same frames the old code
        // saved (it judged the exit on `next_frame >= frames`, i.e. the
        // scene length; the count form exits at the same save). With
        // `--frame-range S E`: start S, end E, count `(E - S) / stride
        // + 1`. The tick itself is jumped to S in `run_unified`, so
        // frames before S are never rendered.
        let stride = cfg.stride.max(1);
        let (start_frame, end_frame, frames_wanted) = match cfg.frame_range {
            Some((s, e)) => (s, e, (e - s) / stride + 1),
            None => (
                0,
                cfg.frames.saturating_sub(1),
                if cfg.frames == 0 { 0 } else { (cfg.frames - 1) / stride + 1 },
            ),
        };
        Self {
            frames_wanted,
            end_frame,
            frames_saved: 0,
            pre_roll_left: pre_roll,
            out_dir: cfg.out_dir,
            width: cfg.width,
            height: cfg.height,
            print_hash: cfg.print_hash,
            quiet: cfg.quiet,
            // pre_roll >= 4, so the pre-roll branch in
            // save_captured_frames arms capture after the warm-up frames.
            capturing: false,
            stride,
            next_frame: start_frame,
            last_frame_saved_at: std::time::Instant::now(),
            watchdog_secs: watchdog_secs(),
            frame_hashes: Vec::new(),
            manifest_scene_file: cfg
                .scene_file
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            manifest_scene_hash: cfg.scene_hash,
            manifest_style: cfg.style,
            print_manifest: cfg.print_manifest,
            manifest_frames: cfg.frames,
            manifest_pre_roll: cfg.pre_roll,
            manifest_frame_range: cfg.frame_range,
            tick_advance_fixed: cfg.fixed_step,
            manifest_seed: cfg.seed,
            manifest_includes: cfg.includes,
            manifest_images: cfg.images,
            manifest_behaviours: cfg.behaviours,
            manifest_run_mode: cfg.run_mode,
            manifest_input_log: cfg.input_log,
            manifest_input_log_hash: cfg.input_log_hash,
            // Loop 12 (Team 4, audio): filled in by `run_unified`
            // after construction (it needs the parsed scene, which
            // `RenderConfig` does not carry).
            audio_trigger_log: None,
            // Filled in by `run_unified` from the parsed scene too.
            manifest_fps: None,
            manifest_output: None,
            straight_alpha: false,
            aux_target: None,
            frame_format: crate::frame_format::FrameFormat::Png8,
            write_colour: true,
            manifest_bake: None,
            plan: sampled_frames(start_frame, end_frame, stride, frames_wanted)
                .into_iter()
                .map(|f| (f, true))
                .collect(),
            plan_drained: 0,
            plan_ticked: 0,
            last_advance: 0,
            content_tick: start_frame,
            plan_drives_clock: false,
            post_tick: 0,
        }
    }

    /// WP-G: rebuild the plan with the unsaved frames the saved ones
    /// depend on (see `plan` and [`build_plan`]). A full stride-1
    /// render never gets an unsaved frame.
    pub fn set_plan(&mut self, prelude: bool, catch_up: bool) {
        let saved: Vec<u32> = self.plan.iter().filter(|(_, s)| *s).map(|(f, _)| *f).collect();
        self.plan = build_plan(&saved, prelude, catch_up);
        self.plan_drives_clock = self.plan.iter().any(|(_, s)| !*s);
        self.plan_drained = 0;
        self.plan_ticked = 0;
    }

    /// WP-G: the frame the clock starts at (and the pre-roll holds).
    pub fn first_planned_frame(&self) -> Option<u32> {
        self.plan.first().map(|(f, _)| *f)
    }

    /// WP-G: true when `frame` is one of the frames this render saves
    /// (not an unsaved prelude or catch-up frame). The plan is sorted.
    pub fn is_saved_frame(&self, frame: u32) -> bool {
        self.plan
            .binary_search_by_key(&frame, |(f, _)| *f)
            .is_ok_and(|i| self.plan[i].1)
    }
}

/// WP-G: the saved frame set `start, start + stride, ... <= end`
/// (`count` entries).
fn sampled_frames(start: u32, end: u32, stride: u32, count: u32) -> Vec<u32> {
    let mut out = Vec::with_capacity(count as usize);
    let mut f = start;
    while out.len() < count as usize && f <= end {
        out.push(f);
        match f.checked_add(stride.max(1)) {
            Some(n) => f = n,
            None => break,
        }
    }
    out
}

/// WP-G: the render plan for a saved frame set (see `RenderJob::plan`).
pub fn build_plan(saved: &[u32], prelude: bool, catch_up: bool) -> Vec<(u32, bool)> {
    if catch_up {
        // Every frame from 0 to the last saved one, in order: the
        // physics solver takes the full render's steps.
        let last = saved.last().copied().unwrap_or(0);
        let mut it = saved.iter().peekable();
        return (0..=last)
            .map(|f| {
                let s = it.peek().is_some_and(|&&n| n == f);
                if s {
                    it.next();
                }
                (f, s)
            })
            .collect();
    }
    let mut plan: Vec<(u32, bool)> = Vec::with_capacity(saved.len() * 2);
    for &f in saved {
        if prelude && f > 0 && plan.last().map(|(p, _)| *p) != Some(f - 1) {
            plan.push((f - 1, false));
        }
        plan.push((f, true));
    }
    plan
}

// ---------------------------------------------------------------------------
// Channel plumbing (main world <-> render world), from the official example.
// The render world sends one Vec<u8> per rendered frame; the main world
// receives them in order.
// ---------------------------------------------------------------------------

#[derive(Resource, Deref)]
pub(crate) struct MainWorldReceiver(Receiver<Vec<u8>>);

#[derive(Resource, Deref)]
struct RenderWorldSender(Sender<Vec<u8>>);

pub struct ImageCopyPlugin;

impl Plugin for ImageCopyPlugin {
    fn build(&self, app: &mut App) {
        let (s, r) = crossbeam_channel::unbounded();
        let render_app = app
            .insert_resource(MainWorldReceiver(r))
            .sub_app_mut(RenderApp);
        render_app
            .insert_resource(RenderWorldSender(s))
            .add_systems(ExtractSchedule, image_copy_extract)
            .add_systems(
                Render,
                receive_image_from_buffer.after(RenderSystems::Render),
            )
            .add_systems(
                RenderGraph,
                image_copy_driver.after(RenderGraphSystems::Submit),
            );
    }
}

pub struct CaptureFramePlugin;

impl Plugin for CaptureFramePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, save_captured_frames);
    }
}

/// One render-target image + its CPU staging buffer.
#[derive(Clone, Component)]
struct ImageCopier {
    buffer: Buffer,
    enabled: Arc<AtomicBool>,
    src_image: Handle<Image>,
}

impl ImageCopier {
    fn new(
        src_image: Handle<Image>,
        size: Extent3d,
        bytes_per_pixel: usize,
        render_device: &RenderDevice,
    ) -> Self {
        let padded_bytes_per_row =
            RenderDevice::align_copy_bytes_per_row(size.width as usize * bytes_per_pixel);
        let cpu_buffer = render_device.create_buffer(&BufferDescriptor {
            label: None,
            size: padded_bytes_per_row as u64 * size.height as u64,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer: cpu_buffer,
            src_image,
            enabled: Arc::new(AtomicBool::new(true)),
        }
    }

    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Default, Resource, Deref, DerefMut)]
struct ImageCopiers(Vec<ImageCopier>);

fn image_copy_extract(mut commands: Commands, image_copiers: Extract<Query<&ImageCopier>>) {
    commands.insert_resource(ImageCopiers(
        image_copiers.iter().cloned().collect::<Vec<_>>(),
    ));
}

fn image_copy_driver(
    render_context: RenderContext,
    image_copiers: Res<ImageCopiers>,
    render_queue: Res<RenderQueue>,
    gpu_images: Res<RenderAssets<bevy::render::texture::GpuImage>>,
) {
    for image_copier in image_copiers.iter() {
        if !image_copier.enabled() {
            continue;
        }
        let src_image = gpu_images.get(&image_copier.src_image).unwrap();
        let mut encoder = render_context
            .render_device()
            .create_command_encoder(&CommandEncoderDescriptor::default());
        let block_dimensions = src_image.texture_descriptor.format.block_dimensions();
        let block_size = src_image
            .texture_descriptor
            .format
            .block_copy_size(None)
            .unwrap();
        let padded_bytes_per_row = RenderDevice::align_copy_bytes_per_row(
            (src_image.texture_descriptor.size.width as usize
                / block_dimensions.0 as usize)
                * block_size as usize,
        );
        encoder.copy_texture_to_buffer(
            src_image.texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &image_copier.buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(
                        std::num::NonZero::<u32>::new(padded_bytes_per_row as u32)
                            .unwrap()
                            .into(),
                    ),
                    rows_per_image: None,
                },
            },
            src_image.texture_descriptor.size,
        );
        render_queue.submit(std::iter::once(encoder.finish()));
    }
}

fn receive_image_from_buffer(
    image_copiers: Res<ImageCopiers>,
    render_device: Res<RenderDevice>,
    sender: Res<RenderWorldSender>,
) {
    for image_copier in image_copiers.0.iter() {
        if !image_copier.enabled() {
            continue;
        }
        let buffer_slice = image_copier.buffer.slice(..);
        let (s, r) = crossbeam_channel::bounded(1);
        buffer_slice.map_async(MapMode::Read, move |r| match r {
            Ok(r) => s.send(r).expect("send map update"),
            Err(err) => panic!("failed to map buffer {err}"),
        });
        render_device
            .poll(PollType::wait_indefinitely())
            .expect("poll device for map async");
        r.recv().expect("receive map_async message");
        let _ = sender.send(buffer_slice.get_mapped_range().unwrap().to_vec());
        image_copier.buffer.unmap();
    }
}

// ---------------------------------------------------------------------------
// Main-world side: drain the channel in order, de-pad rows, save PNGs.
// ---------------------------------------------------------------------------

/// CPU-side handle of the image being filled (kept for row-stride math).
#[derive(Component, Deref, DerefMut)]
pub(crate) struct ImageToSave(Handle<Image>);

/// Create the render target + staging image, spawn the copier, arm capture.
pub fn setup_render_target(
    commands: &mut Commands,
    images: &mut ResMut<Assets<Image>>,
    render_device: &RenderDevice,
    job: &RenderJob,
) -> RenderTarget {
    let size = Extent3d {
        width: job.width,
        height: job.height,
        ..Default::default()
    };
    // png8 colour: `Rgba8UnormSrgb` (the original target); aux runs:
    // their own; png16 / exr colour: `Rgba16Unorm` / `Rgba16Float`
    // (see `colour_target_format`).
    let target_format = match job.aux_target {
        Some(f) => f,
        None => colour_target_format(job.frame_format),
    };
    // png16's `Rgba16Unorm` needs wgpu's TEXTURE_FORMAT_16BIT_NORM
    // (Bevy requests every adapter feature; lavapipe, Vulkan desktop
    // drivers and Metal have it). Refuse clearly instead of a wgpu
    // validation panic on an adapter without it.
    if target_format == TextureFormat::Rgba16Unorm
        && !render_device
            .features()
            .contains(bevy::render::render_resource::WgpuFeatures::TEXTURE_FORMAT_16BIT_NORM)
    {
        eprintln!(
            "error: [output] format = \"png16\" needs a GPU adapter with 16-bit normalized textures (wgpu TEXTURE_FORMAT_16BIT_NORM), which this adapter does not offer; render png8 or exr here"
        );
        std::process::exit(1);
    }
    let mut render_target_image =
        Image::new_target_texture(size.width, size.height, target_format, None);
    render_target_image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let render_target_image_handle = images.add(render_target_image);

    // The CPU-side image only carries the row-stride math; 4-byte
    // targets keep the original `Rgba8UnormSrgb` staging image.
    let cpu_format = match target_format {
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => TextureFormat::Rgba8UnormSrgb,
        other => other,
    };
    let cpu_image = Image::new_target_texture(size.width, size.height, cpu_format, None);
    let cpu_image_handle = images.add(cpu_image);
    let bytes_per_pixel = cpu_format.pixel_size().expect("uncompressed target format");

    commands.spawn(ImageCopier::new(
        render_target_image_handle.clone(),
        size,
        bytes_per_pixel,
        render_device,
    ));
    commands.spawn(ImageToSave(cpu_image_handle));
    RenderTarget::Image(render_target_image_handle.into())
}

/// WP-A2: the colour render target per frame format.
///
/// * png8: the original `Rgba8UnormSrgb` (the GPU sRGB-encodes and
///   quantizes to 8 bits).
/// * png16: `Rgba16Unorm`, linear 16 bits per channel. A unorm target
///   clamps each stored sample to [0, 1] like `Rgba8UnormSrgb`, so
///   MSAA resolve and blending see the same clamped values as png8
///   and only the precision changes (measured: a float target instead
///   resolved unclamped HDR edge samples and differed from png8 by up
///   to 110 codes at the edge of an over-exposed surface).
/// * exr: `Rgba16Float`, Bevy's own HDR main texture format
///   (`ViewTarget::TEXTURE_FORMAT_HDR`): unclamped, renderable,
///   blendable and multisampled on every wgpu backend. `Rgba32Float`
///   is not used: it is not blendable or multisampled without optional
///   wgpu features.
///
/// In Bevy 0.20 a non-HDR camera's main texture takes the target's
/// format (`bevy_render/src/camera.rs`, `target_format`), so an LDR
/// camera renders straight into the 16-bit texture; an HDR camera's
/// main texture is `Rgba16Float` anyway and the upscaling blit copies
/// it into the target.
pub fn colour_target_format(format: crate::frame_format::FrameFormat) -> TextureFormat {
    match format {
        crate::frame_format::FrameFormat::Png8 => TextureFormat::Rgba8UnormSrgb,
        crate::frame_format::FrameFormat::Png16 => TextureFormat::Rgba16Unorm,
        crate::frame_format::FrameFormat::Exr => TextureFormat::Rgba16Float,
    }
}

/// Loop 11 (web): the render target a scene camera should use, or `None`
/// when the camera should render to the primary window.
///
/// Native (`run_unified`) always inserts a `RenderJob`, so this is exactly
/// the old `setup_render_target` call — same offscreen image, same copier,
/// byte-identical behaviour. The web runner inserts no `RenderJob`, so
/// this returns `None` and the camera renders to the `<canvas>` window
/// instead; no copier is spawned (the headless readback plugin is not
/// added on web, so a copier would be inert dead weight). Callers spawn
/// the camera without a target and insert the `Some` value afterwards.
pub fn camera_render_target(
    commands: &mut Commands,
    images: &mut ResMut<Assets<Image>>,
    render_device: &RenderDevice,
    job: Option<&RenderJob>,
) -> Option<RenderTarget> {
    job.map(|j| setup_render_target(commands, images, render_device, j))
}

pub(crate) fn save_captured_frames(
    images_to_save: Query<&ImageToSave>,
    receiver: Res<MainWorldReceiver>,
    mut images: ResMut<Assets<Image>>,
    mut job: ResMut<RenderJob>,
    mut app_exit_writer: MessageWriter<AppExit>,
    mut tick: ResMut<FrameTick>,
    // glTF load gate (§4): None on every path except SceneFile; Some on
    // SceneFile renders, ready unless models are still loading.
    gate: Option<Res<crate::gltf_spike::GltfLoadGate>>,
    // Loop 12 (Team 1): the game resources, present only in headless
    // run mode (`Option<Res<…>>` is None on the plain render path).
    input_log: Option<Res<crate::game::InputLog>>,
    state_trace: Option<Res<crate::game::StateTrace>>,
    // Loop 12 (ui-state): present only on scene-file renders with
    // gameplay — the trace + event log written next to the frames.
    trace: Option<Res<crate::gameplay::GameTrace>>,
    event_log: Option<Res<crate::gameplay::GameEventLog>>,
    // Feedback passes: present only on an aux pass run.
    aux: Option<Res<crate::passes::AuxCapture>>,
) {
    // Drain every buffer that arrived, in order. Pre-roll buffers are dropped.
    while let Ok(data) = receiver.try_recv() {
        // Load gate: while glTF models are still loading, discard buffers
        // WITHOUT touching pre_roll_left — the tick stays frozen at its
        // start frame and capture cannot arm on a half-loaded scene (the
        // same freeze pattern as pre-roll; see gltf_spike.rs).
        if gate.as_ref().is_some_and(|g| !g.ready) {
            continue;
        }
        if job.pre_roll_left > 0 {
            job.pre_roll_left -= 1;
            if job.pre_roll_left == 0 {
                job.capturing = true;
            }
            continue;
        }
        // Item 5 test hook: drop every buffer without saving, so the
        // watchdog path can be fired on a real run (see
        // `test_stall_enabled`). Never set in normal use.
        if test_stall_enabled() {
            continue;
        }
        if !job.capturing || job.frames_saved >= job.frames_wanted {
            continue;
        }
        // WP-G: which planned frame this buffer holds. An unsaved
        // planned frame (a motion-blur prelude, or a physics catch-up
        // frame before a shard's first frame or between strided frames)
        // was rendered only so the next saved frame equals the full
        // render's; it is dropped here.
        let planned = job.plan.get(job.plan_drained).copied();
        job.plan_drained += 1;
        if let Some((_, false)) = planned {
            job.last_frame_saved_at = std::time::Instant::now();
            continue;
        }
        for image in images_to_save.iter() {
            let mut img_bytes = images.get_mut(image.id()).unwrap();
            let row_bytes =
                img_bytes.width() as usize * img_bytes.texture_descriptor.format.pixel_size().unwrap();
            let aligned_row_bytes = RenderDevice::align_copy_bytes_per_row(row_bytes);
            if row_bytes == aligned_row_bytes {
                img_bytes.data.as_mut().unwrap().clone_from(&data);
            } else {
                img_bytes.data = Some(
                    data.chunks(aligned_row_bytes)
                        .take(img_bytes.height() as usize)
                        .flat_map(|row| &row[..row_bytes.min(row.len())])
                        .cloned()
                        .collect(),
                );
            }
            let mut raw = img_bytes.data.clone().unwrap();
            let w = img_bytes.width();
            let h = img_bytes.height();
            let path = job
                .out_dir
                .join(job.frame_format.colour_file(job.next_frame));
            let raw_hash = if let Some(aux) = &aux {
                aux.save_frame_raw(job.next_frame, w, h, &raw);
                crate::frame_format::sha_hex(&raw)
            } else {
                match job.frame_format {
                    crate::frame_format::FrameFormat::Png8 => {
                        if job.straight_alpha {
                            unpremultiply_srgb8(&mut raw);
                        }
                        let buf = image::RgbaImage::from_raw(w, h, raw)
                            .expect("frame buffer has the expected size");
                        if job.write_colour {
                            buf.save(&path)
                                .unwrap_or_else(|e| panic!("failed to save {path:?}: {e}"));
                        }
                        // Loop 11 (Team T): the raw-pixel hash is
                        // computed for every frame (manifest's
                        // `frames` list), whether or not `--hash`
                        // asked for it on stdout.
                        let mut hasher = Sha256::new();
                        hasher.update(buf.as_raw());
                        format!("{:x}", hasher.finalize())
                    }
                    crate::frame_format::FrameFormat::Png16 => {
                        let buf = crate::frame_format::png16_from_unorm16(w, h, &raw, job.straight_alpha);
                        if job.write_colour {
                            buf.save(&path)
                                .unwrap_or_else(|e| panic!("failed to save {path:?}: {e}"));
                        }
                        crate::frame_format::rgba16_raw_hash(&buf)
                    }
                    crate::frame_format::FrameFormat::Exr => {
                        // Premultiplied alpha (the EXR convention): no
                        // un-premultiply, the GPU's values as stored.
                        let (bytes, hash) = crate::frame_format::exr_colour_from_f16(w, h, &raw)
                            .unwrap_or_else(|e| panic!("failed to encode {path:?}: {e}"));
                        if job.write_colour {
                            std::fs::write(&path, &bytes)
                                .unwrap_or_else(|e| panic!("failed to save {path:?}: {e}"));
                        }
                        hash
                    }
                }
            };
            // Loop 11 (Team T): the raw-pixel hash is computed for
            // every frame (manifest's `frames` list), whether or not
            // `--hash` asked for it on stdout.
            if job.print_hash && !job.quiet {
                println!("{}  {raw_hash}", path.display());
            }
            let frame_no = job.next_frame;
            job.frame_hashes.push((frame_no, raw_hash));
            job.frames_saved += 1;
            // WP-G: the next saved frame of the plan (identical to
            // `+= stride` without preludes, the only case before).
            job.next_frame = if job.plan_drives_clock {
                job.plan[job.plan_drained.min(job.plan.len())..]
                    .iter()
                    .find(|(_, s)| *s)
                    .map(|(f, _)| *f)
                    .unwrap_or(job.next_frame.saturating_add(job.stride))
            } else {
                job.next_frame + job.stride
            };
            job.last_frame_saved_at = std::time::Instant::now();
            // Loop 12 (gaps) — post-patch pipeline readiness watchdog,
            // half 2 (half 1 is the `Err` panic in
            // `post::director_shader_patch`): if this render has an
            // active post patch and the pass did not draw for the frame
            // just saved, the frame is unpatched and the render must
            // fail loudly instead of completing silently. `Queued` /
            // `Creating` on a pre-roll frame is normal and never
            // reaches this check (pre-roll buffers are dropped above
            // without saving); a `Queued`-forever pipeline is caught
            // here, on the first captured frame. The flag is reset
            // after every check, so each saved frame is judged on its
            // own render. (Stderr only, so MCP quiet mode is
            // unaffected; the exit code is 2, the same watchdog code
            // as the hang watchdog above.)
            if crate::shader_patch::post_patch_shader().is_some()
                && aux.is_none()
                && !crate::shader_patch::post_patch_drew()
            {
                eprintln!(
                    "error: render watchdog: shader-patch post-pipeline was not ready for saved frame {} ({} of {} frames in {}); the post pass never drew, so the frame is unpatched — the render is refused rather than completed silently. Aborting.",
                    frame_no, job.frames_saved, job.frames_wanted, job.out_dir.display()
                );
                app_exit_writer.write(AppExit::from_code(2));
                return;
            }
            crate::shader_patch::reset_post_patch_drew();
        }
    }

    // Advance the frame clock ONLY once capture has started. During pre-roll
    // the animation stays frozen at tick 0, so saved frame N always shows
    // timeline frame N (no pre-roll offset), and the first captured frame is
    // fully rendered rather than black. With stride > 1 the clock jumps by
    // the stride, so the next rendered frame is the next sampled frame
    // (frames are a pure function of the tick, so skipped frames are
    // never rendered at all).
    //
    // Why the SAME increment on the arming tick (not 1): the content a
    // PostUpdate drains was rendered from the tick at the PREVIOUS
    // iteration's Update — content lags the tick increment by one
    // iteration. So save #1 holds tick-0 content, save #2 holds the
    // tick after the arming increment, save #3 the tick after one more
    // stride increment, and so on. Advancing by `stride` on the arming
    // tick makes save #2 hold tick-`stride` content, i.e. exactly the
    // full render's frame `stride` — labels line up with a full render
    // (verified: all 12 preview frames byte-identical to the same-named
    // full-render frames). Advancing by 1 there instead shifts every
    // preview frame after the first by one stride (measured: frame 4
    // then equals full frame 1, frame 8 equals full frame 5, …).
    // With stride 1 this is byte-identical to the old tick model, so
    // the pinned frame-0 hash is untouched.
    // Loop 12: in headless run mode the tick advances once per fixed
    // step in FixedPreUpdate (`advance_fixed_tick`); advancing it
    // here too would double-step the timeline (saved frame N would
    // hold tick-2N content) and break render-vs-run equivalence.
    // (The stride-advance reasoning in the comment above applies to
    // the plain render path, where this is the only increment.)
    //
    // WP-G: with motion-blur preludes the clock follows the render
    // plan (`RenderJob::plan`); otherwise (and past the end of the
    // plan) it keeps the old `+= stride`. The plan must not drive the
    // clock otherwise: a probe bake holds the clock back every update
    // (`bake_hold_tick`) and counts the advance as capture views.
    //
    // The post passes (film grain, the post shader patch) key their
    // pattern on the frame index. They used to read `FrameTick` at
    // extraction, i.e. AFTER this advance: content N carried index
    // N + stride, so a strided preview (index N + 4) never matched
    // the full render (index N + 1), even at frame 0. `RenderJob::post_tick`
    // is now the content frame + 1 on every captured update, whatever
    // the advance: byte-identical to before for stride 1 (full renders
    // and shards), and the same per frame for any stride or plan.
    let content = tick.0;
    job.last_advance = 0;
    if job.capturing && !job.tick_advance_fixed {
        let next = if job.plan_drives_clock {
            job.plan.get(job.plan_ticked + 1).map(|(f, _)| *f)
        } else {
            None
        };
        let new_tick = match next {
            Some(f) if f > tick.0 => f,
            _ => tick.0 + job.stride,
        };
        job.last_advance = new_tick - tick.0;
        tick.0 = new_tick;
        job.plan_ticked += 1;
    }
    job.post_tick = if job.last_advance > 0 { content + 1 } else { tick.0 };
    job.content_tick = content;

    // Item 5 (watchdog): if no frame has been saved for `watchdog_secs`,
    // the render is hung — the known --pre-roll 0 profile (rendering at
    // ~60% CPU, zero files saved). Exit non-zero with a diagnostic
    // instead of spinning forever. The timer resets on every saved
    // frame, so a long-but-progressing render (e.g. 600 frames) never
    // trips it. (Stderr only, so MCP quiet mode is unaffected.)
    if job.last_frame_saved_at.elapsed() > Duration::from_secs(job.watchdog_secs) {
        eprintln!(
            "error: render watchdog: no frame saved in {} s (saved {} of {} frames in {}; \
             pre_roll_left={} capturing={}); the render appears hung — this matches the \
             known flaky --pre-roll 0 hang (with no warm-up frame, capture never \
             armed; pre-roll is now clamped to max(pre_roll, 4)). Aborting.",
            job.watchdog_secs,
            job.frames_saved,
            job.frames_wanted,
            job.out_dir.display(),
            job.pre_roll_left,
            job.capturing
        );
        app_exit_writer.write(AppExit::from_code(2));
        return;
    }

    // Done when every sampled frame is saved. `next_frame` advances only
    // on a save, so this cannot fire early the way a tick-based test can:
    // the tick runs one ahead of the save count (the arming increment
    // above), so `tick >= frames_wanted` would end a 6-frame render
    // after 5 saves. `frames_saved >= frames_wanted` is kept as a
    // belt-and-braces second clause (it is the old condition, and it
    // still covers the frames_wanted == 0 edge the same way).
    // Perf (frame-range sharding): the first clause is now
    // `next_frame > end_frame` instead of `next_frame >= frames_wanted`,
    // because `frames_wanted` is the sampled count while `next_frame`
    // is an absolute frame number — with a range starting at 24 the old
    // form would fire before the first save. Equivalent without a range
    // (end_frame = frames - 1, so `> end_frame` is `>= frames`).
    if job.capturing && (job.next_frame > job.end_frame || job.frames_saved >= job.frames_wanted) {
        // Feedback runs (aux passes, probe geometry) write no manifest
        // or logs: the colour render's outputs stay the only ones.
        if !job.write_colour {
            app_exit_writer.write(AppExit::Success);
            return;
        }
        // Loop 12 (Team 1): in headless run mode, write the input log
        // + state trace next to the frames (first-class run outputs),
        // then record the run's input log in the manifest: the replay
        // log when `--replay` was given (it is the run's input), else
        // the produced log (the faithful record of the scene's own
        // events). A failed write is a stderr diagnostic, like the
        // manifest write below — the frames are the deliverable.
        let mut run_input_log = job.manifest_input_log.clone();
        let mut run_input_log_hash = job.manifest_input_log_hash.clone();
        if job.tick_advance_fixed {
            let scene_label = job
                .manifest_scene_file
                .clone()
                .unwrap_or_else(|| "scene".to_string());
            let seed = job
                .manifest_seed
                .as_ref()
                .and_then(|s| s.parse::<u64>().ok());
            if let Some(log) = &input_log {
                let text = crate::game::serialize_input_log(&scene_label, seed, &log.entries);
                let path = job.out_dir.join("input-log.json");
                match std::fs::write(&path, &text) {
                    Ok(()) => {
                        if run_input_log.is_none() {
                            let mut hasher = Sha256::new();
                            hasher.update(text.as_bytes());
                            run_input_log_hash = Some(format!("{:x}", hasher.finalize()));
                            run_input_log = std::fs::canonicalize(&path)
                                .map(|p| p.to_string_lossy().into_owned())
                                .ok()
                                .or_else(|| Some(path.to_string_lossy().into_owned()));
                        }
                    }
                    Err(e) => eprintln!("warning: failed to write {}: {e}", path.display()),
                }
            }
            if let Some(trace) = &state_trace {
                let text =
                    crate::game::serialize_state_trace(&scene_label, seed, &trace.entries);
                let path = job.out_dir.join("state-trace.json");
                if let Err(e) = std::fs::write(&path, text) {
                    eprintln!("warning: failed to write {}: {e}", path.display());
                }
            }
        }
        // Loop 11 (Team T): write the render manifest next to the
        // frames before announcing completion. A failed write is a
        // stderr diagnostic, not a failed render — the frames are the
        // deliverable and they are already on disk.
        let manifest = crate::manifest::build_manifest(
            job.manifest_scene_file.clone(),
            job.manifest_scene_hash.clone(),
            job.manifest_style.clone(),
            job.manifest_frames,
            job.width,
            job.height,
            job.stride,
            job.manifest_frame_range,
            job.manifest_pre_roll,
            &job.frame_hashes,
            crate::manifest::ManifestExtra {
                seed: job.manifest_seed.clone(),
                run_mode: job.manifest_run_mode.clone(),
                behaviours: job.manifest_behaviours.clone(),
                includes: job.manifest_includes.iter().cloned().collect(),
                images: job.manifest_images.iter().cloned().collect(),
                input_log: run_input_log,
                input_log_hash: run_input_log_hash,
                fps: job.manifest_fps,
                output: job.manifest_output.clone(),
                bake: job.manifest_bake.clone(),
            },
        );
        // Multi-call renders: a directory filled by several calls
        // (frame ranges / resume) keeps ONE manifest covering every
        // frame in it — see `manifest::merge_with_existing` for the
        // rule. A plain re-render of the same frames is unchanged.
        // Feedback passes: a `passes` block already in the directory is
        // carried over when the merge keeps its frames (None otherwise,
        // and always for directories without passes).
        let carried_passes = crate::passes::carried_block(&job.out_dir, &manifest);
        let (manifest, merge_notes) =
            crate::manifest::merge_with_existing(&job.out_dir, manifest);
        for note in merge_notes {
            eprintln!("{note}");
        }
        // Loop 12 (ui-state): the per-tick state trace + event log,
        // next to the frames (only when the scene has gameplay).
        // Loop 13 (B2): capped at `job.end_frame` — the last covered
        // tick — so the phantom final step never leaks a line into
        // `trace.jsonl` (same rule as the state trace and the physics
        // trace).
        if let (Some(trace), Some(log)) = (trace.as_deref(), event_log.as_deref()) {
            if let Err(e) =
                crate::gameplay::write_trace_and_events(&job.out_dir, trace, log, job.end_frame)
            {
                eprintln!("warning: {e}");
            }
        }
        let written = match carried_passes {
            Some(block) => crate::passes::write_manifest_with_passes(&job.out_dir, &manifest, block),
            None => crate::manifest::write_manifest(&job.out_dir, &manifest),
        };
        match written {
            Ok(path) => {
                if job.print_manifest && !job.quiet {
                    match serde_json::to_string_pretty(&manifest) {
                        Ok(text) => println!("{text}"),
                        Err(e) => eprintln!("warning: cannot serialize manifest: {e}"),
                    }
                }
                if !job.quiet {
                    println!("manifest: {}", path.display());
                }
            }
            Err(e) => eprintln!("warning: {e}"),
        }
        // Loop 12 (Team 4, audio): write the trigger log next to the
        // frames and the manifest. Same policy as the manifest write
        // above: a failed write is a stderr diagnostic, not a failed
        // render — the frames are the deliverable and they are
        // already on disk. No log file at all when the scene has no
        // `[audio]` table.
        if let Some(log) = &job.audio_trigger_log {
            match crate::audio::write_trigger_log(&job.out_dir, log) {
                Ok(path) => {
                    if !job.quiet {
                        println!("audio-triggers: {}", path.display());
                    }
                }
                Err(e) => eprintln!("warning: {e}"),
            }
        }
        if !job.quiet {
            println!(
                "render complete: {} frames in {:?}",
                job.frames_saved, job.out_dir
            );
        }
        app_exit_writer.write(AppExit::Success);
    }
}

/// Re-exported so scene setup can attach the camera's render target.
pub fn tonemapping_linear() -> Tonemapping {
    Tonemapping::Linear
}

/// Map a scene-file `[post] tonemapping` name to Bevy's `Tonemapping`
/// enum (loop 7). Names are the kebab-case variant names; `None` =
/// unknown — the scene-file loader rejects it with the valid list
/// (see `scene_file::VALID_TONEMAPPINGS`). The reverse map is
/// [`tonemapping_name`]; keep the two in sync.
pub fn tonemapping_from_name(name: &str) -> Option<Tonemapping> {
    Some(match name {
        "none" => Tonemapping::None,
        "linear" => Tonemapping::Linear,
        "reinhard" => Tonemapping::Reinhard,
        "reinhard-luminance" => Tonemapping::ReinhardLuminance,
        "aces-fitted" => Tonemapping::AcesFitted,
        "agx" => Tonemapping::AgX,
        "somewhat-boring-display-transform" => {
            Tonemapping::SomewhatBoringDisplayTransform
        }
        "tony-mc-mapface" => Tonemapping::TonyMcMapface,
        "blender-filmic" => Tonemapping::BlenderFilmic,
        "khronos-pbr-neutral" => Tonemapping::KhronosPbrNeutral,
        _ => return None,
    })
}

/// Reverse of [`tonemapping_from_name`]: the scene-file name for a
/// `Tonemapping` value (MCP `describe_scene` reporting).
pub fn tonemapping_name(mode: Tonemapping) -> &'static str {
    match mode {
        Tonemapping::None => "none",
        Tonemapping::Linear => "linear",
        Tonemapping::Reinhard => "reinhard",
        Tonemapping::ReinhardLuminance => "reinhard-luminance",
        Tonemapping::AcesFitted => "aces-fitted",
        Tonemapping::AgX => "agx",
        Tonemapping::SomewhatBoringDisplayTransform => {
            "somewhat-boring-display-transform"
        }
        Tonemapping::TonyMcMapface => "tony-mc-mapface",
        Tonemapping::BlenderFilmic => "blender-filmic",
        Tonemapping::KhronosPbrNeutral => "khronos-pbr-neutral",
    }
}

/// Whether a tonemapping mode needs the HDR camera path (loop 7).
/// Bevy 0.20 applies tonemapping in exactly two places, and NEITHER
/// runs a curve on an LDR camera uniformly: the fullscreen tonemapping
/// node early-returns when the camera is not HDR
/// (`bevy_core_pipeline/.../tonemapping/node.rs`: `if !camera.hdr
/// return`), and the in-shader path (`MeshPipelineKey::
/// TONEMAP_IN_SHADER`, set in `bevy_pbr/.../render/mesh.rs` only when
/// `!hdr`) only affects materials whose fragment shader actually calls
/// `tone_mapping()` — PBR does (`pbr_functions.wesl`), the custom
/// toon/flat shaders never do. Measured on meadow + ACES: PBR moved
/// whole-frame (mean 9.37, 55.9% of pixels), toon moved only via its
/// `StandardMaterial` outline shells (mean 0.15, 1.7%), flat did not
/// move at all (0 pixels). A non-linear mode therefore implies `Hdr`:
/// the fullscreen node then applies the curve once, uniformly, to
/// every style (and the in-shader path switches off, so there is no
/// double application). `None` (bypass) and `Linear` (identity) stay
/// LDR — the pre-loop-7 pipeline, bit-identical.
pub fn tonemapping_needs_hdr(mode: Tonemapping) -> bool {
    mode.is_enabled() && mode != Tonemapping::Linear
}


#[cfg(test)]
mod plan_tests {
    use super::{build_plan, sampled_frames};

    #[test]
    fn plan_without_prelude_is_the_sampled_set() {
        let s = sampled_frames(0, 12, 4, 4);
        assert_eq!(s, vec![0, 4, 8, 12]);
        assert_eq!(build_plan(&s, false, false), vec![(0, true), (4, true), (8, true), (12, true)]);
    }

    #[test]
    fn prelude_renders_each_missing_predecessor_once() {
        // Stride 4 from 0: frame 0 has no predecessor.
        assert_eq!(
            build_plan(&[0, 4, 8], true, false),
            vec![(0, true), (3, false), (4, true), (7, false), (8, true)]
        );
        // A shard 5..=8: only the first frame needs one.
        assert_eq!(
            build_plan(&[5, 6, 7, 8], true, false),
            vec![(4, false), (5, true), (6, true), (7, true), (8, true)]
        );
        // Stride 2: the predecessor is rendered between saved frames.
        assert_eq!(
            build_plan(&[0, 2], true, false),
            vec![(0, true), (1, false), (2, true)]
        );
        // A full stride-1 render never gets one.
        assert_eq!(build_plan(&[0, 1, 2], true, false), build_plan(&[0, 1, 2], false, false));
    }

    #[test]
    fn catch_up_renders_every_frame_from_zero() {
        assert_eq!(
            build_plan(&[3, 5], false, true),
            vec![(0, false), (1, false), (2, false), (3, true), (4, false), (5, true)]
        );
        // Motion blur adds nothing: every predecessor is already planned.
        assert_eq!(build_plan(&[3, 5], true, true), build_plan(&[3, 5], false, true));
        assert_eq!(build_plan(&[0, 1], false, true), vec![(0, true), (1, true)]);
    }
}
