//! Director — M1: deterministic headless renderer.
//!
//! `director render` runs a Bevy app with NO window, renders a fixed sequence
//! of frames to PNG files, and exits. Frame content is a pure function of the
//! frame index (never wall-clock time), which is what makes the output
//! deterministic and therefore hash-checkable.
//!
//! Usage:
//!   director render scenes/orbit.toml [--out renders/x] [--frames N] [--hash]
//!   director render [--timeline] [--style <pbr|toon|flat|wire>] [--frames N] [--out DIR] ...
//!   director doctor   (environment self-check: toolchain, driver, build, render)
//!   director doctor --fix  (run each failing check's fix, then re-check)
//!   director finish <renders-dir> <out.mp4> [fps] [--audio-bed]
//!   director diff <dir-a> <dir-b> [--out sheet.png] [--perceptual]
//!   director verify <dir-a> <dir-b> [--ssim-min 0.99] [--mean-abs-max 1.0]
//!   director verify-manifest <renders-dir>
//!   director mcp      (MCP server over stdio)

mod animation;
mod rig;
mod spring;
mod channel_grade;
mod asset_order;
mod audio;
mod diff;
mod feedback;
mod finish;
mod game;
mod gameplay;
mod geometry;
mod gi;
mod gltf_spike;
mod headless;
mod manifest;
mod material;
mod mcp;
mod particles;
mod particle_sim;
mod passes;
mod bake;
mod probe;
mod many_lights;
mod fog_noise;
mod frame_format;

mod pattern;
mod reflector;
#[cfg(not(target_arch = "wasm32"))]
mod physics;
mod post;
mod relief;
mod cookie;
mod scene;
mod scene_camera;
mod scene_file;
mod shader_patch;
mod sky;
mod style;
mod terrain;
mod texture;
mod timeline;
mod water;

use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(name = "director", version, about = "AI-native headless 3D engine")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Render a scene to a PNG frame sequence (headless, deterministic).
    Render {
        /// Scene file (TOML) to render — the primary path. When given, the
        /// file's style, timeline, duration and dimensions are used, and
        /// --timeline / --style are ignored (the scene file wins).
        scene: Option<PathBuf>,
        /// Number of frames to capture (after pre-roll). Overrides the
        /// scene file's duration_frames; default 24 in the demo modes.
        #[arg(long)]
        frames: Option<u32>,
        /// Output directory for frame_XXXXXX.png files.
        #[arg(long, default_value = "renders/demo")]
        out: PathBuf,
        /// Frame width in pixels. Overrides the scene file's width;
        /// default 640 in the demo modes.
        #[arg(long)]
        width: Option<u32>,
        /// Frame height in pixels. Overrides the scene file's height;
        /// default 360 in the demo modes.
        #[arg(long)]
        height: Option<u32>,
        /// Frames rendered (but discarded) before capture starts, to let
        /// pipelines/shaders settle. First captured frames must not be black.
        /// At least four warm-up frames are always discarded, even with 0 here.
        #[arg(long, default_value_t = 10)]
        pre_roll: u32,
        /// Print SHA-256 of every frame after rendering.
        #[arg(long)]
        hash: bool,
        /// Write the physics state trace (one line per body per tick
        /// plus collision start/end event lines, 6 decimal places) to
        /// this file. Only meaningful for scenes with a `[physics]`
        /// table — other scenes warn and ignore it. The trace is the
        /// primary determinism gate for physics (hash it; see
        /// `docs/mechanisms.md` §18).
        #[arg(long)]
        trace: Option<PathBuf>,
        /// Write `manifest.json` next to the frames (every render does
        /// this — see `manifest.rs`) and print it to stdout after the
        /// render. The manifest binds scene + asset hashes, engine
        /// commit, driver, host CPU and render parameters.
        #[arg(long)]
        print_manifest: bool,
        /// Preview render: shorthand for `--stride 4` — renders every
        /// 4th frame (0, 4, 8, …), so a 48-frame scene costs ~12 frames
        /// of render time and finishes in seconds. Saved files keep
        /// their original frame numbers. An explicit --stride wins
        /// over --preview.
        #[arg(long)]
        preview: bool,
        /// Render every Nth frame of the scene (frames 0, N, 2N, …).
        /// --frames stays the scene length; only the sampled frames
        /// are rendered and saved, with their original frame numbers.
        /// Default 1 (every frame). --preview is shorthand for
        /// --stride 4.
        #[arg(long)]
        stride: Option<u32>,
        /// Render only frames START..=END (inclusive), with their
        /// original frame numbers — e.g. `--frame-range 0 23` renders
        /// the first half of a 48-frame scene. Frames are a pure
        /// function of the frame index, so a long render can be split
        /// across processes (0-23 + 24-47) and the shard outputs are
        /// byte-identical to the same-named frames of a full render;
        /// frames before START are never rendered. Requires
        /// 0 <= START <= END < scene length (--frames / duration).
        /// Combines with --stride / --preview (samples START,
        /// START+stride, … <= END).
        #[arg(long, num_args = 2, value_names = ["START", "END"])]
        frame_range: Option<Vec<u32>>,
        /// Render the M2 timeline scene (keyframes + camera cut) instead
        /// of the M1 demo scene. Ignored when a scene file is given.
        #[arg(long)]
        timeline: bool,
        /// Visual style pack for the demo scene: "pbr" (M1 look), "toon"
        /// (cel-shaded), "flat" (low-poly faceted), or "wire" (wireframe).
        /// Default "pbr". Ignored with --timeline and when a
        /// scene file is given (the file's own style is used).
        #[arg(long)]
        style: Option<String>,
        /// Auxiliary passes, comma-separated: depth, normal, object_id.
        /// Each writes frame_NNNNNN.<pass>.png next to every colour
        /// frame (rendered in a separate run, so colour frames are
        /// byte-identical with or without passes) and is listed in the
        /// manifest's `passes` block; object_id also writes
        /// object_id_legend.json. Scene files only.
        #[arg(long)]
        passes: Option<String>,
        /// Depth pass range in metres (linear view-space depth NEAR
        /// maps to 0, FAR to 65535). Default: the camera's near / far
        /// (0.1 / 1000 without [[camera]]; with several cameras the
        /// smallest near and largest far). Needs --passes with depth.
        #[arg(long, num_args = 2, value_names = ["NEAR", "FAR"])]
        depth_range: Option<Vec<f32>>,
        /// Frame file format, overriding the scene's `[output] format`:
        /// png8 (default; 8-bit sRGB PNG), png16 (16-bit sRGB PNG of
        /// the same pipeline read back from a 16-bit linear target), exr
        /// (frame_NNNNNN.exr: half-float RGBA OpenEXR, scene-linear,
        /// before tonemapping; with --passes, depth and normal are f32
        /// EXR). Scene files only; the scene's cross-table rules apply
        /// (exr refuses post-tonemap passes and --depth-range).
        #[arg(long, value_name = "FORMAT")]
        format: Option<String>,
    },
    /// Measure a scene: per frame, every object's world bounds, screen
    /// box (clipped / unclipped), in-frame state, frame fraction,
    /// distance and hidden flag; the camera; the lights (with screen
    /// positions); and luminance statistics of the rendered frame. With
    /// --visibility, also exact visible pixels / visible box /
    /// occluded fraction from the object_id pass. Prints JSON.
    Probe {
        /// Scene file (TOML).
        scene: PathBuf,
        /// Frames to measure: numbers or a spec (N, A-B, first, last,
        /// all, every:N; comma-separated). At most 64.
        #[arg(long)]
        frames: String,
        /// Render the measured frames here. Default renders/probe-<scene name>.
        #[arg(long, conflicts_with = "render_dir")]
        out: Option<PathBuf>,
        /// Measure the frames of this existing render instead of
        /// rendering them (the geometry is still recomputed; with
        /// --visibility the directory must hold the object_id pass).
        #[arg(long)]
        render_dir: Option<PathBuf>,
        /// Frame width (default: the scene's).
        #[arg(long)]
        width: Option<u32>,
        /// Frame height (default: the scene's).
        #[arg(long)]
        height: Option<u32>,
        /// Add visible_pixels / visible_box / coverage_pixels /
        /// occluded_fraction per object (renders the object_id pass).
        #[arg(long)]
        visibility: bool,
        /// Luminance histogram bins (1..=256).
        #[arg(long, default_value_t = feedback::DEFAULT_HISTOGRAM_BINS)]
        histogram_bins: u32,
        /// A pixel counts as clipped at black when R, G, B are all <= this.
        #[arg(long, default_value_t = 0)]
        clip_black: u8,
        /// A pixel counts as clipped at white when R, G, B are all >= this.
        #[arg(long, default_value_t = 255)]
        clip_white: u8,
    },
    /// Tile frames of a render directory into one contact sheet PNG
    /// (row-major, ceil(sqrt(n)) columns, long edge <= --max-edge) and
    /// print the frame-number grid as JSON (frame numbers are not drawn
    /// into the image). Same code as MCP get_frames contact_sheet.
    Sheet {
        /// Render directory holding frame_NNNNNN.png files.
        dir: PathBuf,
        /// Frames: numbers or a spec (N, A-B, first, last, all,
        /// every:N; comma-separated). At most 100 tiles.
        #[arg(long, default_value = "all")]
        frames: String,
        /// Output PNG path.
        #[arg(long, default_value = "contact-sheet.png")]
        out: PathBuf,
        /// Long edge of the whole sheet in pixels (16..=2048).
        #[arg(long, default_value_t = feedback::DEFAULT_MAX_EDGE)]
        max_edge: u32,
        /// Tile a pass instead of the colour frames: depth, normal or object_id.
        #[arg(long)]
        pass: Option<String>,
    },
    /// Run a scene as a fixed-timestep game (loop 12): 60 Hz simulation
    /// in FixedUpdate, frames + input-log.json + state-trace.json +
    /// manifest.json in the output directory. `--headless` runs the
    /// deterministic offline path (no window); without it, a winit
    /// window opens (needs a display) and live keyboard/mouse input
    /// is sampled once per Main frame and drained into the next fixed
    /// tick — the windowed run is never pinned. A scene declaring
    /// [input] events, [[behaviour]] or [[zone]] only runs here
    /// (never under `render`).
    Run {
        /// Scene file (TOML) to run (required).
        #[arg(long)]
        scene: PathBuf,
        /// Headless deterministic run (no window). Without this, a
        /// window opens and live input is sampled.
        #[arg(long)]
        headless: bool,
        /// Exit after N fixed ticks. Headless: defaults to the scene's
        /// duration_frames. Windowed: no default — runs until the
        /// window closes.
        #[arg(long)]
        frames: Option<u32>,
        /// Output directory for frame_XXXXXX.png, input-log.json,
        /// state-trace.json and manifest.json (headless).
        #[arg(long, default_value = "renders/run")]
        out: PathBuf,
        /// Spiral-of-death cap: at most N fixed steps per frame
        /// (windowed only; headless always steps exactly once).
        /// Default 5.
        #[arg(long, default_value_t = 5)]
        max_steps: u32,
        /// Replay an input log (director-input-log-v1) instead of the
        /// scene's own [input] events. The replayed log is recorded in
        /// the manifest as the run's input log.
        #[arg(long)]
        replay: Option<PathBuf>,
        /// Print SHA-256 of every frame after the run.
        #[arg(long)]
        hash: bool,
        /// Write the physics state trace (one line per body per tick
        /// plus collision start/end event lines, 6 decimal places) to
        /// this file. Headless and windowed: in a windowed run the
        /// trace is written per fixed tick (same v1 format); windowed
        /// frames are never pinned, the trace is the observation
        /// channel. Only meaningful for scenes with a `[physics]`
        /// table — other scenes warn and ignore it, like
        /// `render --trace`.
        /// Loop 13: the run-mode physics trace is the primary gate
        /// for physics stepping in run mode (frame hashes alone
        /// cannot show the ball's y).
        #[arg(long)]
        trace: Option<PathBuf>,
        /// Print the finished manifest JSON to stdout after the run.
        #[arg(long)]
        print_manifest: bool,
    },
    /// Compare two render directories frame by frame: a per-frame table
    /// (mean abs pixel diff + % differing pixels) on stdout, plus a
    /// contact sheet PNG (A left, B right). Exit 0 iff every frame in
    /// A has a same-named, same-size match in B; differing pixels
    /// alone do not fail the run.
    Diff {
        /// First render directory (left side of the contact sheet).
        dir_a: PathBuf,
        /// Second render directory (right side of the contact sheet).
        dir_b: PathBuf,
        /// Contact sheet output path. Default:
        /// <DIR_B>/diff-contact-sheet.png (inside the second render
        /// directory, never the working directory).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Also compute SSIM per frame and print the `verify:` verdict
        /// line (same thresholds as `director verify`). The exit
        /// contract is unchanged: a diff is a report, not a test.
        #[arg(long)]
        perceptual: bool,
    },
    /// Perceptual verdict on two render directories: PASS iff every
    /// frame in A has a same-named, same-size match in B and every
    /// frame scores SSIM >= --ssim-min (default 0.99) and mean abs
    /// diff <= --mean-abs-max (default 1.0). This is the cross-host /
    /// web comparison: the same scene rendered on AMD vs Intel must
    /// PASS even though exact raw hashes differ. Exit 0 on PASS, 1
    /// on FAIL. No contact sheet is written (use `diff --perceptual`
    /// for the sheet).
    Verify {
        /// First render directory.
        dir_a: PathBuf,
        /// Second render directory.
        dir_b: PathBuf,
        /// Minimum mean SSIM (0–1). Default 0.99.
        #[arg(long, default_value_t = diff::DEFAULT_SSIM_MIN)]
        ssim_min: f64,
        /// Maximum mean abs pixel diff (0–255). Default 1.0.
        #[arg(long, default_value_t = diff::DEFAULT_MEAN_ABS_MAX)]
        mean_abs_max: f64,
    },
    /// Verify a render directory's `manifest.json` against the current
    /// environment and its own frames (see `manifest.rs`): environment
    /// first, then scene-file hash, then per-frame raw hashes.
    /// Exit 0 = MATCH, 2 = ENV-MISMATCH (recorded on a different
    /// host/driver/engine — hashes are NOT compared), 1 = MISMATCH
    /// (frames/inputs disagree) or unreadable manifest.
    VerifyManifest {
        /// Render directory holding `manifest.json` + frame_*.png.
        renders_dir: PathBuf,
    },
    /// Bake the scene's `source = "bake"` light probes into the bake
    /// cache (see docs/mechanisms.md "Light probes"), without rendering
    /// the scene. A render bakes on demand anyway; this command warms
    /// the cache and prints a JSON summary (key, cache path, hit/miss,
    /// seconds, per-probe texel hashes). Exit 1 when the scene has no
    /// baked probe or the bake fails.
    Bake {
        /// Scene file (TOML).
        scene: PathBuf,
        /// Re-bake even when the cache holds this key (the cache entry
        /// is replaced).
        #[arg(long)]
        force: bool,
    },
    /// Serve the engine as an MCP server over stdio (JSON-RPC 2.0), so an
    /// AI agent can list styles/scenes, render scenes, check
    /// determinism, and describe/validate scenes without rendering.
    /// Tools: list_styles, list_scenes, render_scene,
    /// check_determinism, render_demo, describe_scene, validate_scene,
    /// finish_video, save_scene, list_mechanisms, describe_mechanism,
    /// get_render_manifest, get_scene_schema, validate_shader_patch,
    /// get_frames, probe_scene, bake_scene.
    Mcp,
    /// Print a JSON Schema (draft 2020-12) of the scene TOML grammar to
    /// stdout, derived from the structs that parse a scene file. With
    /// --table, print only that top-level table's subschema (e.g.
    /// `entity`, `light`, `post`, `motion-blur`). Never renders.
    Schema {
        /// Top-level table name as written in TOML; an unknown name is
        /// an error listing the valid names.
        #[arg(long)]
        table: Option<String>,
        /// Print only the table of addresses a `kind = "param"` track
        /// may target (and the knobs that cannot be animated, with the
        /// reason). Same content as the schema's `x-director.animatable`.
        #[arg(long, conflicts_with = "table")]
        animatable: bool,
    },
    /// Check the environment: Rust toolchain, Vulkan driver, build (this
    /// binary exists), and a 1-frame render. Each check prints PASS/FAIL
    /// with the exact fix command on failure. Exit 0 iff all pass. The
    /// optional xvfb check (windowed `director run` only) prints WARN
    /// instead of FAIL and does not affect the exit code.
    /// With --fix, each failing check's fix is actually run (setup.sh
    /// for toolchain/driver, cargo build for the build), then the checks
    /// run again; the exit code is from the second run.
    Doctor {
        /// Run each failing check's fix command, then re-check.
        #[arg(long)]
        fix: bool,
    },
    /// Encode a rendered PNG frame sequence into a video (default:
    /// ffmpeg H.264/yuv420p MP4), then verify with ffprobe that the
    /// frame count equals the PNG count and the duration equals
    /// frames/fps. fps and encode settings come from the render's
    /// manifest.json (the scene's `fps` and `[output.video]`); the
    /// flags below override them for this call. Same behavior as
    /// scripts/finish.sh when nothing is configured.
    Finish {
        /// Directory of frame_%06d.png files (as produced by
        /// `director render --out <dir>`). Every frame 0..N-1 must be
        /// present (N = the scene length in manifest.json); missing
        /// frames are listed in the error.
        renders_dir: PathBuf,
        /// Output video path (created/overwritten). The extension
        /// picks the container (.mp4 / .mov / .mkv / .webm).
        out: PathBuf,
        /// Frames per second: an integer or NUM/DEN (e.g. 30000/1001).
        /// Default: the manifest's fps (the scene's `fps`), else 24.
        /// A value that contradicts the manifest wins, with a warning.
        fps: Option<String>,
        /// Mix in the film's ffmpeg-lavfi audio bed (brown noise +
        /// soft C-major pad, 2 s fades) as AAC, synthesized at the
        /// video's exact duration. No audio files needed. Mutually
        /// exclusive with an audio file.
        #[arg(long)]
        audio_bed: bool,
        /// Video codec: h264 | h265 | vp9 | prores (overrides
        /// [output.video] codec).
        #[arg(long)]
        codec: Option<String>,
        /// Constant rate factor (h264/h265 0-51, vp9 0-63).
        #[arg(long)]
        crf: Option<u32>,
        /// x264/x265 preset (ultrafast … veryslow).
        #[arg(long)]
        preset: Option<String>,
        /// Pixel format (allowed set depends on the codec).
        #[arg(long)]
        pix_fmt: Option<String>,
        /// ProRes profile: proxy | lt | standard | hq | 4444 | 4444xq.
        #[arg(long)]
        profile: Option<String>,
        /// Container (must match the output extension).
        #[arg(long)]
        container: Option<String>,
        /// Audio file to mux (padded with silence / trimmed to the
        /// video duration).
        #[arg(long)]
        audio: Option<PathBuf>,
        /// Audio bitrate in kbit/s (32-512, default 192).
        #[arg(long)]
        audio_bitrate: Option<u32>,
        /// Do not mux the [output.video] audio file for this call.
        #[arg(long)]
        no_audio: bool,
    },
    /// Loop 12 (ui-state): the save/load round-trip gate. Renders the
    /// scene three times — a full run, a part run that snapshots at
    /// `--tick`, and a restore run that resumes from that snapshot —
    /// then compares the per-tick state traces: the part run's ticks
    /// 0..=tick and the restore run's ticks tick+1.. must equal the
    /// full run's. Exit 0 = the round-trip preserves the trace,
    /// 1 = it does not (or a render failed). The gate is a trace
    /// comparison, not a pixel comparison.
    /// Loop 14 (snapshot v2): `--mode render` (default) is the
    /// render-mode check above — it covers declared-state snapshots
    /// only (no character/physics); `--mode run` is the run-mode
    /// check, which covers v2 snapshots (character + physics) and
    /// additionally compares `state-trace.json` on every leg and the
    /// physics trace `trace.txt` on the physics leg.
    SaveLoadCheck {
        /// Scene file (TOML) with a `[gameplay]` table.
        scene: PathBuf,
        /// Tick to snapshot at (0 <= tick < frames).
        #[arg(long)]
        tick: u32,
        /// Mode: `render` (default, current behaviour) or `run`
        /// (headless run mode, v2 snapshots). Any other value is a
        /// hard error naming the value.
        #[arg(long, default_value = "render")]
        mode: String,
        /// Scene length in frames. Default: the scene file's
        /// duration_frames.
        #[arg(long)]
        frames: Option<u32>,
        /// Output directory (full/ + part/ + restored/ + save.json).
        #[arg(long, default_value = "renders/save-load-check")]
        out: PathBuf,
    },
}

fn main() {
    bootstrap_asset_root();
    install_global_logger();
    let cli = Cli::parse();
    match cli.command {
        Commands::Render {
            scene,
            frames,
            out,
            width,
            height,
            pre_roll,
            hash,
            trace,
            print_manifest,
            preview,
            stride,
            frame_range,
            timeline,
            style,
            passes: passes_spec,
            depth_range,
            format,
        } => {
            // Fail fast with an actionable error naming the package, before
            // Bevy can panic with the bare `Unable to find a GPU!`.
            preflight_vulkan();
            // Item 5 (preview): an explicit --stride wins; --preview is
            // shorthand for stride 4; default is every frame.
            let stride = match stride {
                Some(n) => n,
                None => {
                    if preview {
                        4
                    } else {
                        1
                    }
                }
            };
            if stride == 0 {
                eprintln!("error: --stride must be >= 1, got 0");
                std::process::exit(1);
            }
            // Feedback passes: validated before any render starts.
            let pass_list = match &passes_spec {
                None => None,
                Some(spec) => match passes::parse_pass_spec(spec) {
                    Ok(list) => Some(list),
                    Err(e) => {
                        eprintln!("error: --passes: {e}");
                        std::process::exit(1);
                    }
                },
            };
            let depth_range = match depth_range {
                None => None,
                Some(v) => {
                    if !pass_list.as_ref().is_some_and(|l| l.contains(&passes::PassKind::Depth)) {
                        eprintln!("error: --depth-range needs --passes with depth");
                        std::process::exit(1);
                    }
                    match passes::validate_depth_range(v[0], v[1]) {
                        Ok(r) => Some(r),
                        Err(e) => {
                            eprintln!("error: --depth-range: {e}");
                            std::process::exit(1);
                        }
                    }
                }
            };
            if pass_list.is_some() && scene.is_none() {
                eprintln!("error: --passes needs a scene file (the demo / timeline modes have no named objects)");
                std::process::exit(1);
            }
            let format = match format.as_deref().map(frame_format::FrameFormat::parse_arg) {
                None => None,
                Some(Ok(f)) => Some(f),
                Some(Err(e)) => {
                    eprintln!("error: --format: {e}");
                    std::process::exit(1);
                }
            };
            if format.is_some() && scene.is_none() {
                eprintln!("error: --format needs a scene file (the demo / timeline modes render png8)");
                std::process::exit(1);
            }
            if let Some(scene_path) = scene {
                if timeline || style.is_some() {
                    eprintln!(
                        "note: scene file {:?} given; --timeline/--style are ignored (the scene file wins)",
                        scene_path
                    );
                }
                let mut parsed = match scene_file::load_scene_file(&scene_path) {
                    Ok(parsed) => parsed,
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                };
                if let Some(f) = format {
                    if let Err(e) = scene_file::set_frame_format(&mut parsed, f, "--format") {
                        eprintln!("error: {e}");
                        std::process::exit(1);
                    }
                }
                if parsed.output.format == frame_format::FrameFormat::Exr && depth_range.is_some() {
                    eprintln!("error: --depth-range normalizes the 16-bit PNG depth pass; an exr render writes depth as f32 metres (no range) — drop --depth-range, or use --format png8 / png16");
                    std::process::exit(1);
                }
                let frames_eff = frames.unwrap_or(parsed.duration_frames);
                let frame_range = validate_frame_range(frame_range, frames_eff);
                // Loop 12 (Team 1): `director render` must not silently
                // ignore game systems — a scene declaring [input]
                // events, [[behaviour]] or [[zone]] only runs under
                // `director run` (those systems do not exist on the
                // render path). Hard error, pointing at the run command
                // (loop-8 lesson: a silent no-op is worse than an error).
                // Loop 13 (wave): a [character] table or mouse-look
                // is a game system too — the controller and the
                // look systems only exist on the run path.
                let has_game_systems = parsed
                    .input
                    .as_ref()
                    .is_some_and(|i| !i.events.is_empty() || i.mouse_look)
                    || parsed.character.is_some()
                    || !parsed.behaviours.is_empty()
                    || !parsed.zones.is_empty();
                if has_game_systems {
                    eprintln!(
                        "error: scene {scene_path:?} declares game systems ([input] events, [input] mouse_look, [character], [[behaviour]] or [[zone]]) — those only run under `director run`; use `director run --headless --scene {scene_path:?}` instead of `director render`",
                        scene_path = scene_path
                    );
                    std::process::exit(1);
                }
                // WP-C: author-facing warnings (stderr only).
                for w in scene_file::probe_warnings(&parsed) {
                    eprintln!("warning: {w}");
                }
                // Loop 11 (Team T): bind the scene file into the
                // manifest. A hash failure here is impossible in
                // practice (the loader just read the same file), so a
                // missing hash degrades to None, never an error.
                let scene_hash = manifest::hash_file(&scene_path).ok();
                let scene_style = parsed.style_name.clone();
                let cfg = headless::RenderConfig {
                    frames: frames_eff,
                    out_dir: out,
                    width: width.unwrap_or(parsed.width),
                    height: height.unwrap_or(parsed.height),
                    pre_roll,
                    print_hash: hash,
                    trace_path: trace,
                    stride,
                    frame_range,
                    quiet: false,
                    scene_file: Some(scene_path),
                    scene_hash,
                    style: Some(scene_style),
                    print_manifest,
                    fixed_step: false,
                    seed: parsed.seed.map(|s| s.to_string()),
                    includes: parsed.includes.clone(),
                    images: parsed.images.clone(),
                    behaviours: parsed
                        .behaviours
                        .iter()
                        .map(|b| b.name.clone())
                        .collect(),
                    run_mode: "render".to_string(),
                    input_log: None,
                    input_log_hash: None,
                    save_at: None,
                    save_scene_hash: None,
                    load_snapshot: None,
                };
                if let Some(list) = pass_list {
                    run_render_with_passes_and_exit(cfg, parsed, &list, depth_range, hash);
                }
                run_render_and_exit(cfg, headless::SceneKind::SceneFile(parsed));
            } else {
                let style_name = style.as_deref().unwrap_or("pbr");
                if !timeline && style::style_by_name(style_name).is_none() {
                    eprintln!(
                        "unknown style {style_name:?}; available styles: {}",
                        style::available_styles().join(", ")
                    );
                    std::process::exit(1);
                }
                // `--timeline` routes before `--style` below, so a style
                // given with `--timeline` is silently ignored and the
                // render comes out PBR. Warn (same `note:` wording as
                // the scene-file warning above) instead of staying
                // silent; the render still succeeds, exit 0.
                if timeline {
                    if let Some(s) = &style {
                        eprintln!(
                            "note: --style {s:?} is ignored with --timeline (timeline mode renders PBR)"
                        );
                    }
                }
                let frames_eff = frames.unwrap_or(24);
                let frame_range = validate_frame_range(frame_range, frames_eff);
                // Loop 11 (Team T): the manifest records the named
                // style pack when one was explicitly requested; the
                // timeline / plain-demo paths have no single named
                // style, so they record None.
                let manifest_style = if timeline { None } else { style.clone() };
                let cfg = headless::RenderConfig {
                    frames: frames_eff,
                    out_dir: out,
                    width: width.unwrap_or(640),
                    height: height.unwrap_or(360),
                    pre_roll,
                    print_hash: hash,
                    trace_path: trace,
                    stride,
                    frame_range,
                    quiet: false,
                    scene_file: None,
                    scene_hash: None,
                    style: manifest_style,
                    print_manifest,
                    fixed_step: false,
                    seed: None,
                    includes: Vec::new(),
                    images: Vec::new(),
                    behaviours: Vec::new(),
                    run_mode: "render".to_string(),
                    input_log: None,
                    input_log_hash: None,
                    save_at: None,
                    save_scene_hash: None,
                    load_snapshot: None,
                };
                if timeline {
                    run_render_and_exit(cfg, headless::SceneKind::Timeline);
                } else if style.is_some() {
                    // An explicit --style goes through the styled scene
                    // (materials from the pack).
                    run_render_and_exit(
                        cfg,
                        headless::SceneKind::Styled(style_name.to_string()),
                    );
                } else {
                    // No --timeline, no --style: the plain M1 demo path.
                    run_render_and_exit(cfg, headless::SceneKind::Demo);
                }
            }
        }
        Commands::Run {
            scene,
            headless,
            frames,
            out,
            max_steps,
            replay,
            hash,
            trace,
            print_manifest,
        } => {
            // Loop 12 (Team 1): fixed-timestep game run. Same preflight
            // as `render` (a run needs a GPU too).
            preflight_vulkan();
            if max_steps == 0 {
                eprintln!("error: --max-steps must be >= 1, got 0");
                std::process::exit(1);
            }
            let parsed = match scene_file::load_scene_file(&scene) {
                Ok(parsed) => parsed,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            // `--replay`: parse the input log and hash it; the canonical
            // path is recorded in the manifest as the run's input log.
            let (replay_log, replay_path, replay_hash) = match &replay {
                None => (None, None, None),
                Some(path) => {
                    let text = match std::fs::read_to_string(path) {
                        Ok(t) => t,
                        Err(e) => {
                            eprintln!("error: cannot read replay log {}: {e}", path.display());
                            std::process::exit(1);
                        }
                    };
                    let ticks = match game::parse_input_log(&text, &path.to_string_lossy()) {
                        Ok(t) => t,
                        Err(e) => {
                            eprintln!("error: {e}");
                            std::process::exit(1);
                        }
                    };
                    let canon = std::fs::canonicalize(path)
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|_| path.to_string_lossy().into_owned());
                    let hash = manifest::hash_file(path).ok();
                    (
                        Some(game::ReplayLog {
                            path: canon.clone(),
                            hash: hash.clone().unwrap_or_default(),
                            ticks,
                        }),
                        Some(canon),
                        hash,
                    )
                }
            };
            let scene_hash = manifest::hash_file(&scene).ok();
            let scene_label = scene.to_string_lossy().into_owned();
            if headless {
                let frames_eff = frames.unwrap_or(parsed.duration_frames);
                let cfg = headless::RenderConfig {
                    frames: frames_eff,
                    out_dir: out,
                    width: parsed.width,
                    height: parsed.height,
                    pre_roll: 10,
                    print_hash: hash,
                    // Loop 13: the physics trace in run mode (was
                    // unconditionally None — no run ever wrote one).
                    trace_path: trace,
                    stride: 1,
                    frame_range: None,
                    quiet: false,
                    scene_file: Some(scene.clone()),
                    scene_hash,
                    style: Some(parsed.style_name.clone()),
                    print_manifest,
                    fixed_step: true,
                    seed: parsed.seed.map(|s| s.to_string()),
                    includes: parsed.includes.clone(),
                    images: parsed.images.clone(),
                    behaviours: parsed
                        .behaviours
                        .iter()
                        .map(|b| b.name.clone())
                        .collect(),
                    run_mode: "run".to_string(),
                    input_log: replay_path,
                    input_log_hash: replay_hash,
                    save_at: None,
                    save_scene_hash: None,
                    load_snapshot: None,
                };
                let setup = game::GameSetup {
                    replay: replay_log,
                    max_steps_per_frame: max_steps,
                    windowed_frames: None,
                    trace_path: None,
                    scene_label,
                };
                let exit = headless::run_unified(
                    cfg,
                    headless::SceneKind::SceneFile(parsed),
                    Some(setup),
                );
                std::process::exit(headless::app_exit_code(exit));
            } else {
                // Loop 14: --trace is threaded into the windowed run
                // via GameSetup.trace_path (same v1 format, per fixed
                // tick); windowed frames are never pinned.
                let setup = game::GameSetup {
                    replay: replay_log,
                    max_steps_per_frame: max_steps,
                    windowed_frames: frames,
                    trace_path: trace,
                    scene_label,
                };
                let exit = game::run_windowed_game(parsed, out, setup);
                std::process::exit(headless::app_exit_code(exit));
            }
        }
        Commands::Probe {
            scene,
            frames,
            out,
            render_dir,
            width,
            height,
            visibility,
            histogram_bins,
            clip_black,
            clip_white,
        } => {
            preflight_vulkan();
            let parsed = match scene_file::load_scene_file(&scene) {
                Ok(parsed) => parsed,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            let out = out.unwrap_or_else(|| {
                PathBuf::from(format!("renders/probe-{}", sanitize_name(&parsed.name)))
            });
            let args = feedback::ProbeArgs {
                scene_label: scene.to_string_lossy().into_owned(),
                scene_hash: manifest::hash_file(&scene).ok(),
                scene_file: Some(scene),
                scene: parsed,
                selection: feedback::FrameSelection::Spec(frames),
                width,
                height,
                out_dir: out,
                render_dir,
                visibility,
                stats: feedback::StatsOptions {
                    bins: histogram_bins,
                    clip_black,
                    clip_white,
                },
                quiet: true,
            };
            match feedback::run_probe(args) {
                Ok(v) => {
                    println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Commands::Sheet {
            dir,
            frames,
            out,
            max_edge,
            pass,
        } => {
            std::process::exit(run_sheet(&dir, &frames, &out, max_edge, pass.as_deref()));
        }
        Commands::Diff {
            dir_a,
            dir_b,
            out,
            perceptual,
        } => {
            std::process::exit(diff::run_diff(&dir_a, &dir_b, out, perceptual));
        }
        Commands::Verify {
            dir_a,
            dir_b,
            ssim_min,
            mean_abs_max,
        } => {
            std::process::exit(diff::run_verify(&dir_a, &dir_b, ssim_min, mean_abs_max));
        }
        Commands::Bake { scene, force } => {
            preflight_vulkan();
            std::process::exit(run_bake_command(&scene, force));
        }
        Commands::VerifyManifest { renders_dir } => {
            let report = manifest::verify_manifest(&renders_dir);
            match &report.verdict {
                manifest::ManifestVerdict::Match => {
                    let n_frames = manifest::load_manifest(&renders_dir)
                        .map(|m| m.frames.len())
                        .unwrap_or(0);
                    println!(
                        "verify-manifest: MATCH ({n_frames} frames, environment {} / {})",
                        manifest::current_environment().host_cpu,
                        manifest::current_environment().driver
                    );
                    for note in &report.unchecked {
                        println!("  unchecked: {note}");
                    }
                }
                manifest::ManifestVerdict::EnvMismatch(fields) => {
                    println!("verify-manifest: ENV-MISMATCH");
                    for f in fields {
                        println!("  env differs: {f}");
                    }
                    println!("  (hashes not compared — re-render on the manifest's host, or compare with `director verify`)");
                }
                manifest::ManifestVerdict::Mismatch(problems) => {
                    println!("verify-manifest: MISMATCH");
                    for p in problems {
                        println!("  {p}");
                    }
                }
            }
            std::process::exit(manifest::verify_exit_code(&report));
        }
        Commands::Mcp => {
            // Same preflight as `render`: the server must not start when no
            // render can succeed. Error goes to stderr, so the JSON-RPC
            // stream on stdout is untouched (quiet mode unaffected).
            preflight_vulkan();
            if let Err(e) = mcp::run_blocking() {
                eprintln!("director mcp: {e}");
                std::process::exit(1);
            }
        }
        Commands::Schema { animatable: true, .. } => print!("{}", scene_file::animatable_schema_json()),
        Commands::Schema { table, .. } => match scene_file::scene_schema_json(table.as_deref()) {
            Ok(text) => print!("{text}"),
            Err(e) => {
                eprintln!("director schema: {e}");
                std::process::exit(1);
            }
        },
        Commands::Doctor { fix } => {
            // No preflight here: doctor REPORTS the driver state as one of
            // its checks instead of exiting on it.
            std::process::exit(run_doctor(fix));
        }
        Commands::Finish {
            renders_dir,
            out,
            fps,
            audio_bed,
            codec,
            crf,
            preset,
            pix_fmt,
            profile,
            container,
            audio,
            audio_bitrate,
            no_audio,
        } => {
            let fps = match fps.as_deref() {
                None => None,
                Some("0") => {
                    eprintln!("error: fps must be >= 1, got 0");
                    std::process::exit(1);
                }
                Some(text) => match scene_file::Fps::parse_arg(text) {
                    Ok(f) => Some(f),
                    Err(e) => {
                        eprintln!("error: {e}");
                        std::process::exit(1);
                    }
                },
            };
            let opts = finish::FinishOptions {
                fps,
                audio_bed,
                video: scene_file::VideoSettings {
                    codec,
                    crf,
                    preset,
                    pix_fmt,
                    profile,
                    container,
                    audio: audio.map(|p| scene_file::AudioInput {
                        path: p.to_string_lossy().into_owned(),
                        sha256: String::new(),
                    }),
                    audio_bitrate,
                },
                no_audio,
            };
            std::process::exit(finish::run_finish_cli(&renders_dir, &out, &opts));
        }
        Commands::SaveLoadCheck {
            scene,
            tick,
            mode,
            frames,
            out,
        } => {
            std::process::exit(run_save_load_check(&scene, tick, &mode, frames, &out));
        }
    }
}

/// Validate `--frame-range START END` against the scene length
/// (`--frames` / duration_frames): requires 0 <= START <= END < frames.
/// Exits 1 with a message naming the bound on failure; returns the
/// (START, END) pair, or None without the flag.
fn validate_frame_range(raw: Option<Vec<u32>>, frames: u32) -> Option<(u32, u32)> {
    let Some(v) = raw else { return None };
    let (s, e) = (v[0], v[1]);
    if s > e || e >= frames {
        eprintln!(
            "error: --frame-range START END must satisfy 0 <= START <= END < {frames} (scene length), got {s} {e}"
        );
        std::process::exit(1);
    }
    Some((s, e))
}

/// `director render --passes`: the colour render exactly as without
/// passes, then the pass runs (same frames), then the manifest's
/// `passes` block. Exits the process.
fn run_render_with_passes_and_exit(
    cfg: headless::RenderConfig,
    parsed: scene_file::ParsedScene,
    list: &[passes::PassKind],
    depth_range: Option<(f32, f32)>,
    print_hash: bool,
) -> ! {
    if list.contains(&passes::PassKind::Depth) {
        let range = depth_range.unwrap_or_else(|| passes::default_depth_range(&parsed));
        if let Err(e) = passes::preflight_dir(&cfg.out_dir, cfg.scene_hash.as_deref(), Some(range)) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
    let pass_cfg = cfg.clone();
    let pass_scene = parsed.clone();
    let exit = headless::run_unified(cfg, headless::SceneKind::SceneFile(parsed), None);
    let code = headless::app_exit_code(exit);
    if code != 0 {
        std::process::exit(code);
    }
    let report = match passes::run_passes(&pass_cfg, &pass_scene, list, depth_range) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: passes: {e}");
            std::process::exit(1);
        }
    };
    if print_hash {
        for f in &report.files {
            println!("{}  {}", pass_cfg.out_dir.join(&f.file).display(), f.raw_hash);
        }
    }
    match passes::merge_into_manifest(&pass_cfg.out_dir, &report) {
        Ok(path) => println!(
            "passes: {} ({} files) recorded in {}",
            list.iter().map(|p| p.name()).collect::<Vec<_>>().join(", "),
            report.files.len(),
            path.display()
        ),
        Err(e) => {
            eprintln!("error: passes: {e}");
            std::process::exit(1);
        }
    }
    std::process::exit(0);
}

/// `director sheet`: tile frames into one PNG, print the grid JSON.
fn run_sheet(dir: &Path, frames: &str, out: &Path, max_edge: u32, pass: Option<&str>) -> i32 {
    let result = (|| -> Result<serde_json::Value, String> {
        let max_edge = feedback::validate_max_edge(Some(max_edge))?;
        let pass = feedback::parse_image_kind(pass)?;
        let available = feedback::available_frames(dir, pass)?;
        let selected = feedback::FrameSelection::Spec(frames.to_string()).select(&available)?;
        feedback::check_count(&selected, feedback::MAX_SHEET_TILES, "sheet")?;
        let (sheet, grid) = feedback::contact_sheet(dir, &selected, pass, max_edge)?;
        sheet
            .save(out)
            .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
        Ok(serde_json::json!({ "sheet": out.to_string_lossy(), "grid": grid }))
    })();
    match result {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

/// File-system-safe form of a scene name (letters, digits, '-', '_').
fn sanitize_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() { "scene".to_string() } else { s }
}

/// Run one render for the `render` subcommand and exit the process
/// with its status: 0 on a completed render, non-zero when the watchdog
/// fired (2). `mcp` and `doctor` call `run_unified` directly and handle
/// the return themselves instead of exiting.
fn run_render_and_exit(cfg: headless::RenderConfig, kind: headless::SceneKind) -> ! {
    let exit = headless::run_unified(cfg, kind, None);
    std::process::exit(headless::app_exit_code(exit));
}

/// Loop 12 (ui-state): the `save-load-check` gate. Three renders of
/// the same scene, then a trace comparison:
///
/// 1. Full run, N frames → `out/full/` (+ `trace.jsonl`).
/// 2. Part run, tick+1 frames, snapshot at `tick` → `out/part/` +
///    `out/save.json`.
/// 3. Restore run, resuming from the snapshot at `tick` and running
///    to N-1 → `out/restored/` (+ `trace.jsonl`).
///
/// PASS iff the part run's ticks 0..=tick AND the restore run's ticks
/// tick+1..N-1 equal the full run's trace over the same ticks. Prints
/// the verdict and returns the process exit code (0 = PASS).
fn run_save_load_check(scene_path: &Path, tick: u32, mode: &str, frames: Option<u32>, out: &Path) -> i32 {
    preflight_vulkan();
    // Loop 14 (snapshot v2): `--mode render` (default, current
    // behaviour) | `--mode run` (headless run mode, v2 snapshots).
    // Any other value is a hard error naming the value.
    let run_mode_flag = match mode {
        "render" => false,
        "run" => true,
        other => {
            eprintln!("error: --mode must be \"render\" or \"run\", got {other:?}");
            return 1;
        }
    };
    let parsed = match scene_file::load_scene_file(scene_path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    if parsed.gameplay.is_none() {
        eprintln!(
            "error: save-load-check needs a scene with a [gameplay] table — {:?} has none, so there is no declared state to snapshot",
            scene_path
        );
        return 1;
    }
    let frames_eff = frames.unwrap_or(parsed.duration_frames);
    if tick >= frames_eff {
        eprintln!(
            "error: --tick must satisfy 0 <= tick < {frames_eff} (scene length), got {tick}"
        );
        return 1;
    }
    let scene_hash = manifest::hash_file(scene_path).ok();
    let style = parsed.style_name.clone();
    let seed = parsed.seed;
    let full_dir = out.join("full");
    let part_dir = out.join("part");
    let restored_dir = out.join("restored");
    let save_path = out.join("save.json");

    // Render a scene file from scratch (the file is re-loaded per
    // render — cheap, deterministic, and each render gets a fresh
    // App, exactly like three separate CLI invocations).
    let render = |out_dir: PathBuf,
                  frames: u32,
                  frame_range: Option<(u32, u32)>,
                  save_at: Option<(u32, PathBuf)>,
                  load_snapshot: Option<gameplay::GameSnapshot>|
     -> Result<(), String> {
        let parsed = scene_file::load_scene_file(scene_path).map_err(|e| e.to_string())?;
        // Loop 14 (snapshot v2): in run mode the config is built
        // EXACTLY as the `run --headless` arm builds it
        // (`fixed_step: true`, `pre_roll: 10`, `run_mode: "run"`,
        // `game = Some(GameSetup{…})`), and the physics trace goes
        // to THIS run's own sub-directory (`<out>/full|part|restored/
        // trace.txt` — never a shared `<out>/trace.txt`) when the
        // scene has `[physics]` (else `None`). Render mode keeps the
        // render-mode config (`fixed_step: false`, `game: None`,
        // `trace_path: None`).
        let (fixed_step, run_mode, game, trace_path) = if run_mode_flag {
            (
                true,
                "run".to_string(),
                Some(game::GameSetup {
                    replay: None,
                    max_steps_per_frame: 5,
                    windowed_frames: None,
                    // Headless: the physics trace travels via
                    // `RenderConfig.trace_path` (the local
                    // `trace_path` below), never via `GameSetup`.
                    trace_path: None,
                    scene_label: scene_path.to_string_lossy().into_owned(),
                }),
                if parsed.physics.is_some() {
                    Some(out_dir.join("trace.txt"))
                } else {
                    None
                },
            )
        } else {
            (false, "render".to_string(), None, None)
        };
        let cfg = headless::RenderConfig {
            frames,
            out_dir: out_dir.clone(),
            width: parsed.width,
            height: parsed.height,
            pre_roll: 10,
            print_hash: false,
            trace_path,
            stride: 1,
            frame_range,
            quiet: true,
            scene_file: Some(scene_path.to_path_buf()),
            scene_hash: scene_hash.clone(),
            style: Some(style.clone()),
            print_manifest: false,
            fixed_step,
            seed: parsed.seed.map(|s| s.to_string()),
            includes: parsed.includes.clone(),
            images: parsed.images.clone(),
            behaviours: parsed
                .behaviours
                .iter()
                .map(|b| b.name.clone())
                .collect(),
            run_mode,
            input_log: None,
            input_log_hash: None,
            save_at,
            save_scene_hash: scene_hash.clone(),
            load_snapshot,
        };
        let exit = headless::run_unified(cfg, headless::SceneKind::SceneFile(parsed), game);
        let code = headless::app_exit_code(exit);
        if code == 0 {
            Ok(())
        } else {
            Err(format!(
                "render into {} failed (exit {code})",
                out_dir.display(),
            ))
        }
    };

    // 1. Full run.
    if let Err(e) = render(full_dir.clone(), frames_eff, None, None, None) {
        eprintln!("save-load-check: full run failed: {e}");
        return 1;
    }
    // 2. Part run with the snapshot at `tick`.
    if let Err(e) = render(
        part_dir.clone(),
        tick + 1,
        None,
        Some((tick, save_path.clone())),
        None,
    ) {
        eprintln!("save-load-check: part run failed: {e}");
        return 1;
    }
    let save_text = match std::fs::read_to_string(&save_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!(
                "save-load-check: part run wrote no save file {}: {e}",
                save_path.display()
            );
            return 1;
        }
    };
    let snapshot = match gameplay::snapshot_from_json(&save_text) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("save-load-check: {e}");
            return 1;
        }
    };
    if snapshot.tick != tick {
        eprintln!(
            "save-load-check: snapshot tick is {}, want {tick}",
            snapshot.tick
        );
        return 1;
    }
    if snapshot.scene_hash != scene_hash {
        eprintln!(
            "save-load-check: snapshot scene hash {:?} does not match this scene's hash {:?}",
            snapshot.scene_hash, scene_hash
        );
        return 1;
    }
    // 3. Restore run: resume at the snapshot tick, run to the end.
    if let Err(e) = render(
        restored_dir.clone(),
        frames_eff,
        Some((tick, frames_eff - 1)),
        None,
        Some(snapshot),
    ) {
        eprintln!("save-load-check: restore run failed: {e}");
        return 1;
    }

    // Traces: the part run must match the full run over 0..=tick,
    // the restore run over tick+1..=frames-1. (The restore run's
    // trace also carries a seam marker line at `tick` itself, which
    // the comparison range excludes by construction.)
    let load = |dir: &Path| gameplay::load_trace(&dir.join("trace.jsonl"));
    let (full, part, restored) = match (load(&full_dir), load(&part_dir), load(&restored_dir)) {
        (Ok(a), Ok(b), Ok(c)) => (a, b, c),
        (a, b, c) => {
            for (label, r) in [("full", a), ("part", b), ("restored", c)] {
                if let Err(e) = r {
                    eprintln!("save-load-check: cannot load {label} trace: {e}");
                }
            }
            return 1;
        }
    };
    if let Some(diff) = gameplay::compare_traces(&full, &part, 0, tick) {
        println!("save-load-check: FAIL (part run diverges from full run over ticks 0..={tick}):\n{diff}");
        return 1;
    }
    if tick + 1 <= frames_eff - 1 {
        if let Some(diff) =
            gameplay::compare_traces(&full, &restored, tick + 1, frames_eff - 1)
        {
            println!("save-load-check: FAIL (restore run diverges from full run over ticks {}..={}):\n{diff}", tick + 1, frames_eff - 1);
            return 1;
        }
    }
    // Loop 14 (snapshot v2, --mode run): also compare
    // `state-trace.json` on every leg (character position / grounded
    // live there) and the physics trace `trace.txt` when the scene
    // has `[physics]` (physics body state lives ONLY in the physics
    // trace — neither `trace.jsonl` nor `state-trace.json` carries
    // body positions — so a gate comparing only those two files
    // would pass a broken physics restore). Per-leg file lists
    // (§6.5 item 5): the character and tick-0 legs compare
    // `trace.jsonl` + `state-trace.json` ONLY; the physics leg adds
    // `trace.txt`. Render mode keeps the `trace.jsonl`-only
    // comparison above (no `state-trace.json` is written there).
    if run_mode_flag {
        let load_state = |dir: &Path| gameplay::load_state_trace(&dir.join("state-trace.json"));
        let (full_st, part_st, restored_st) = match (
            load_state(&full_dir),
            load_state(&part_dir),
            load_state(&restored_dir),
        ) {
            (Ok(a), Ok(b), Ok(c)) => (a, b, c),
            (a, b, c) => {
                for (label, r) in [("full", a), ("part", b), ("restored", c)] {
                    if let Err(e) = r {
                        eprintln!("save-load-check: cannot load {label} state-trace: {e}");
                    }
                }
                return 1;
            }
        };
        if let Some(diff) = gameplay::compare_state_traces(&full_st, &part_st, 0, tick) {
            println!("save-load-check: FAIL (part run state-trace diverges from full run over ticks 0..={tick}):\n{diff}");
            return 1;
        }
        if tick + 1 <= frames_eff - 1 {
            if let Some(diff) =
                gameplay::compare_state_traces(&full_st, &restored_st, tick + 1, frames_eff - 1)
            {
                println!("save-load-check: FAIL (restore run state-trace diverges from full run over ticks {}..={}):\n{diff}", tick + 1, frames_eff - 1);
                return 1;
            }
        }
        if parsed.physics.is_some() {
            let load_phys = |dir: &Path| gameplay::load_physics_trace(&dir.join("trace.txt"));
            let (full_ph, part_ph, restored_ph) = match (
                load_phys(&full_dir),
                load_phys(&part_dir),
                load_phys(&restored_dir),
            ) {
                (Ok(a), Ok(b), Ok(c)) => (a, b, c),
                (a, b, c) => {
                    for (label, r) in [("full", a), ("part", b), ("restored", c)] {
                        if let Err(e) = r {
                            eprintln!("save-load-check: cannot load {label} physics trace: {e}");
                        }
                    }
                    return 1;
                }
            };
            if let Some(diff) = gameplay::compare_physics_traces(&full_ph, &part_ph, 0, tick) {
                println!("save-load-check: FAIL (part run physics trace diverges from full run over ticks 0..={tick}):\n{diff}");
                return 1;
            }
            if tick + 1 <= frames_eff - 1 {
                if let Some(diff) =
                    gameplay::compare_physics_traces(&full_ph, &restored_ph, tick + 1, frames_eff - 1)
                {
                    println!("save-load-check: FAIL (restore run physics trace diverges from full run over ticks {}..={}):\n{diff}", tick + 1, frames_eff - 1);
                    return 1;
                }
            }
        }
    }
    println!(
        "save-load-check: PASS (snapshot at tick {tick}, {} ticks, part + restore traces match the full run; mode {mode})",
        frames_eff
    );
    0
}

/// Files that prove lavapipe (software Vulkan) is installed. Director
/// used to render headless on lavapipe only; since loop 3 it accepts any
/// usable Vulkan ICD (see `detect_vulkan_driver`), with lavapipe as the
/// fallback when no real-GPU driver exists. Without any driver Bevy
/// panics with the bare `Unable to find a GPU!` and no hint what to
/// install — that is what the preflight below prevents.
const LAVAPIPE_ICD: &str = "/usr/share/vulkan/icd.d/lvp_icd.json";
const LAVAPIPE_LIB: &str = "/usr/lib/x86_64-linux-gnu/libvulkan_lvp.so";
const MESA_PACKAGE: &str = "mesa-vulkan-drivers";
const MESA_DEB_URL: &str = "http://archive.ubuntu.com/ubuntu/pool/main/m/mesa/mesa-vulkan-drivers_25.2.8-0ubuntu0.24.04.4_amd64.deb";

/// Standard Vulkan ICD search dirs on Unix (the Vulkan loader's
/// defaults: the system dirs plus `$HOME/.local/share`, i.e.
/// `XDG_DATA_HOME`). The loader also honours `VK_ICD_FILENAMES` and
/// `VK_ADDITIONAL_DRIVER_FILES`; only the former is probed here, as an
/// explicit user override (see `detect_vulkan_driver`).
fn standard_vulkan_icd_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/usr/share/vulkan/icd.d"),
        PathBuf::from("/etc/vulkan/icd.d"),
        PathBuf::from("/usr/local/share/vulkan/icd.d"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/vulkan/icd.d"));
    }
    dirs
}

/// ICD search dirs actually used. Test-only override
/// `DIRECTOR_VULKAN_ICD_DIRS` (colon-separated, like PATH) replaces the
/// standard dirs outright — an empty value means "no dirs", which is how
/// the no-driver case is simulated without touching the system.
/// Unset in normal use.
fn vulkan_icd_search_dirs() -> Vec<PathBuf> {
    match std::env::var("DIRECTOR_VULKAN_ICD_DIRS") {
        Ok(v) => std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).collect(),
        Err(_) => standard_vulkan_icd_dirs(),
    }
}

/// Lib dirs a bare `library_path` (e.g. `libvulkan_nvidia.so`) is
/// resolved against. An absolute `library_path` is checked as-is.
fn vulkan_lib_search_dirs() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/lib/x86_64-linux-gnu"),
        PathBuf::from("/usr/lib"),
        PathBuf::from("/lib/x86_64-linux-gnu"),
        PathBuf::from("/usr/local/lib"),
    ]
}

/// True when an ICD's `library_path` names a driver library that
/// actually exists. A stale ICD json whose `.so` was uninstalled must
/// not count: the Vulkan loader would skip it, so the preflight must
/// too. (This VM's mesa install ships several such ICDs — asahi,
/// intel, radeon, … — whose libraries happen to exist, so they count
/// as usable; wgpu still picks the adapter at render time, and with
/// no real GPU hardware that is lavapipe.)
fn icd_library_exists(library_path: &str) -> bool {
    let p = Path::new(library_path);
    if p.is_absolute() {
        return p.is_file();
    }
    if library_path.contains('/') {
        return false;
    }
    vulkan_lib_search_dirs().iter().any(|d| d.join(library_path).is_file())
}

/// Resolve an ICD's `library_path` to the concrete file that exists
/// (same rules as `icd_library_exists`, but returning the path):
/// an absolute path as-is, a bare name against the lib search dirs.
/// `None` when no such file exists — which cannot happen for an ICD
/// that already passed `icd_library_exists`, so callers treat `None`
/// as "use the raw string" rather than failing.
fn resolve_icd_library(library_path: &str) -> Option<PathBuf> {
    let p = Path::new(library_path);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    if library_path.contains('/') {
        return None;
    }
    vulkan_lib_search_dirs()
        .iter()
        .map(|d| d.join(library_path))
        .find(|p| p.is_file())
}

/// What the Vulkan-driver detection found. The preflight is a presence
/// check only — wgpu picks the actual adapter at render time — so a
/// found ICD means "the loader can plausibly hand wgpu an adapter",
/// not "this exact driver will render".
enum DriverStatus {
    /// `VK_ICD_FILENAMES` is set and non-empty: the user is pointing
    /// at a driver themselves. Kept exactly as before (any non-empty
    /// value counts, even if the named files do not exist).
    Override,
    /// A usable non-lavapipe ICD (real GPU). The path is the ICD json.
    RealGpu(PathBuf),
    /// lavapipe's ICD, with its library present. The second path is the
    /// resolved library file the detection actually validated (from the
    /// ICD's own `library_path`) — NOT the hardcoded standard path, so
    /// the doctor line stays accurate when the ICD came from a custom
    /// dir (loop-4 nit fix).
    Lavapipe(PathBuf, PathBuf),
    /// Native backend, no Vulkan needed: Metal on macOS, DirectX 12
    /// on Windows. A Vulkan-only check would false-positive there.
    NativeBackend(&'static str),
    /// No usable driver found anywhere.
    None,
}

/// Detect the Vulkan driver state. Order: native backend (macOS /
/// Windows) first; then the `VK_ICD_FILENAMES` override; then a scan
/// of the ICD dirs for `*.json` files whose `library_path` exists.
/// Real-GPU preference: a usable non-lavapipe ICD anywhere in the
/// search dirs beats lavapipe anywhere (the whole scan runs so a
/// real GPU in a later dir still wins over lavapipe in an earlier
/// one); lavapipe is the fallback when nothing else exists. ICD
/// files are sorted within each dir so the result is deterministic.
fn detect_vulkan_driver() -> DriverStatus {
    // `cfg!` (not `#[cfg]`) on purpose: the native-backend branches
    // must stay compilable on every target, since the CI VM can only
    // build Linux. The macOS arm is run-tested on Apple silicon
    // (WP5, docs/real-gpu-test.md: wgpu picks the Metal adapter, no
    // Vulkan / MoltenVK involved); the Windows arm is still
    // code-reviewed only.
    if cfg!(target_os = "macos") {
        return DriverStatus::NativeBackend("Metal (macOS)");
    }
    if cfg!(target_os = "windows") {
        return DriverStatus::NativeBackend("DirectX 12 (Windows)");
    }
    if std::env::var("VK_ICD_FILENAMES")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        return DriverStatus::Override;
    }
    let mut first_real: Option<PathBuf> = None;
    let mut first_lavapipe: Option<(PathBuf, PathBuf)> = None;
    for dir in vulkan_icd_search_dirs() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        let mut jsons: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        jsons.sort();
        for icd in jsons {
            let text = match std::fs::read_to_string(&icd) {
                Ok(t) => t,
                Err(_) => continue,
            };
            let value: serde_json::Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let lib = match value
                .get("ICD")
                .and_then(|i| i.get("library_path"))
                .and_then(|l| l.as_str())
            {
                Some(l) => l,
                None => continue,
            };
            if !icd_library_exists(lib) {
                continue;
            }
            let is_lavapipe = icd
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.contains("lvp"));
            if is_lavapipe {
                if first_lavapipe.is_none() {
                    // The ICD just passed icd_library_exists, so the
                    // resolve must succeed; fall back to the raw string
                    // rather than dropping a usable driver.
                    let lib_path = resolve_icd_library(lib)
                        .unwrap_or_else(|| PathBuf::from(lib));
                    first_lavapipe = Some((icd, lib_path));
                }
            } else if first_real.is_none() {
                first_real = Some(icd);
            }
        }
    }
    if let Some(icd) = first_real {
        return DriverStatus::RealGpu(icd);
    }
    if let Some((icd, lib)) = first_lavapipe {
        return DriverStatus::Lavapipe(icd, lib);
    }
    DriverStatus::None
}

/// True when a Vulkan adapter is plausibly available: a native backend
/// (macOS / Windows), the `VK_ICD_FILENAMES` override, or any usable
/// ICD — real GPU preferred, lavapipe as fallback.
fn vulkan_driver_present() -> bool {
    !matches!(detect_vulkan_driver(), DriverStatus::None)
}

/// Old lavapipe-only probe, kept for doctor's "(lavapipe also present)"
/// note: the hardcoded ICD + library both exist.
fn lavapipe_present() -> bool {
    Path::new(LAVAPIPE_ICD).exists() && Path::new(LAVAPIPE_LIB).exists()
}

/// Startup preflight for `render` and `mcp`: fail fast with an actionable
/// error naming the package, instead of letting Bevy panic with the bare
/// `Unable to find a GPU!`. Never fires when a driver is present, and it
/// writes only to stderr (MCP quiet mode / the JSON-RPC stream are
/// untouched). On macOS / Windows this never fires: wgpu uses Metal /
/// DirectX 12 there, so no Vulkan driver is needed at all.
fn preflight_vulkan() {
    if vulkan_driver_present() {
        return;
    }
    eprintln!("error: no Vulkan adapter available — no usable Vulkan ICD found in the standard ICD dirs (/usr/share/vulkan/icd.d, /etc/vulkan/icd.d, /usr/local/share/vulkan/icd.d, $HOME/.local/share/vulkan/icd.d) and VK_ICD_FILENAMES is unset.");
    eprintln!("Director renders headless on Vulkan: a real GPU driver works, and software lavapipe works when no real GPU is present. On Ubuntu lavapipe comes from the {MESA_PACKAGE} package.");
    eprintln!("Install it with:");
    eprintln!("  curl -fsSL -o mesa-vulkan-drivers_25.2.8-0ubuntu0.24.04.4_amd64.deb {MESA_DEB_URL}");
    eprintln!("  sudo dpkg -i mesa-vulkan-drivers_25.2.8-0ubuntu0.24.04.4_amd64.deb");
    eprintln!("Or reproduce the whole working environment with:");
    eprintln!("  ./scripts/setup.sh");
    std::process::exit(1);
}

/// Project root derived from the exe path (`<root>/target/<profile>/director`),
/// when that root actually contains Cargo.toml. Same derivation as
/// `bootstrap_asset_root`, but for the manifest instead of assets.
fn project_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let root = exe.ancestors().nth(3)?;
    if root.join("Cargo.toml").is_file() {
        Some(root.to_path_buf())
    } else {
        None
    }
}

/// `director doctor` — environment self-check. Each prerequisite prints
/// PASS/FAIL with the exact fix command on failure. Returns the process
/// exit code: 0 iff all checks pass.
///
/// With `fix`, a failing first pass runs the corresponding repair, then
/// the checks run again and the exit code comes from the second pass.
/// Repairs (the same commands doctor prints as fixes):
/// toolchain or driver FAIL → `./scripts/setup.sh` (reinstalls Rust /
/// lavapipe, rebuilds, smoke-renders — it is idempotent, and it is the
/// one script that owns both installs); build FAIL on its own →
/// `cargo build`; a render FAIL on its own has no separate repair (its
/// causes are the toolchain/driver/build above), so it is only
/// re-checked. A repair step that itself fails is reported and the
/// second pass still runs, so the final verdict is always the checks,
/// never the repair's word for it.
fn run_doctor(fix: bool) -> i32 {
    let first = run_doctor_checks();
    if !fix || first == 0 {
        if first == 0 && fix {
            println!("doctor --fix: nothing to fix");
        }
        return first;
    }
    // First pass failed and --fix was asked: run the repair for the
    // checks that are actually down, probed cheaply (no second render).
    let driver_ok = vulkan_driver_present();
    let cargo_ok = cargo_version_ok();
    let exe_ok = std::env::current_exe()
        .map(|e| e.is_file())
        .unwrap_or(false);
    let root = project_root();
    if (!driver_ok || !cargo_ok) && !cfg!(target_os = "linux") {
        // setup.sh is Linux-only (x86_64 tarball, dpkg). The driver
        // check cannot fail here (native backend), so this is the
        // toolchain: print the rustup fix instead of running it — a
        // toolchain switch is the operator's call.
        println!("doctor --fix: toolchain down — no automatic repair off Linux; run: {}", toolchain_fix_hint());
    } else if !driver_ok || !cargo_ok {
        let setup = root
            .as_ref()
            .map(|r| r.join("scripts/setup.sh"))
            .unwrap_or_else(|| PathBuf::from("scripts/setup.sh"));
        println!("doctor --fix: toolchain/driver down — running {}", setup.display());
        match std::process::Command::new(&setup).status() {
            Ok(s) if s.success() => println!("doctor --fix: setup.sh exited 0"),
            Ok(s) => println!(
                "doctor --fix: setup.sh exited {} — re-checking anyway",
                s.code().unwrap_or(-1)
            ),
            Err(e) => println!("doctor --fix: could not run {}: {e}", setup.display()),
        }
    } else if !exe_ok {
        // Build only: the binary is missing but the toolchain is fine.
        println!("doctor --fix: build down — running cargo build --release");
        let mut cmd = std::process::Command::new(cargo_bin());
        cmd.arg("build").arg("--release").env("CARGO_BUILD_JOBS", "2");
        if let Some(home) = std::env::var_os("HOME") {
            let rust_bin = PathBuf::from(home).join(".rust/bin");
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut paths = vec![rust_bin];
            paths.extend(std::env::split_paths(&path));
            cmd.env("PATH", std::env::join_paths(paths).unwrap_or_default());
        }
        if let Some(r) = &root {
            cmd.current_dir(r);
        }
        match cmd.status() {
            Ok(s) if s.success() => println!("doctor --fix: cargo build --release exited 0"),
            Ok(s) => println!(
                "doctor --fix: cargo build --release exited {} — re-checking anyway",
                s.code().unwrap_or(-1)
            ),
            Err(e) => println!("doctor --fix: could not run cargo build: {e}"),
        }
    } else {
        println!("doctor --fix: toolchain, driver and build are up — the render check has no separate repair; re-checking");
    }
    println!("doctor --fix: re-running checks");
    run_doctor_checks()
}

/// The fix line for a toolchain FAIL. `scripts/setup.sh` installs the
/// x86_64 Linux tarball + the Ubuntu lavapipe .deb, so it is the fix
/// on Linux only; on macOS / Windows the pinned toolchain comes from
/// rustup (first real-GPU run, WP5: setup.sh on a Mac would download
/// a Linux toolchain that cannot run there).
fn toolchain_fix_hint() -> &'static str {
    if cfg!(target_os = "linux") {
        "./scripts/setup.sh"
    } else {
        "rustup toolchain install 1.99.1 && rustup override set 1.99.1 (scripts/setup.sh is Linux-only)"
    }
}

/// `cargo --version` starts with "cargo 1.99.1": the same probe the
/// toolchain check uses, factored out so --fix can decide whether the
/// toolchain (not just the driver) needs setup.sh.
fn cargo_version_ok() -> bool {
    let cargo = cargo_bin();
    match std::process::Command::new(&cargo).arg("--version").output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .trim()
            .starts_with("cargo 1.99.1"),
        _ => false,
    }
}

/// Path to the cargo binary: `$HOME/.rust/bin/cargo` first, else the
/// first `cargo` on PATH. The toolchain check in `run_doctor_checks`
/// uses the same order.
fn cargo_bin() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join(".rust/bin/cargo");
        if p.is_file() {
            return p;
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&paths) {
            let p = d.join("cargo");
            if p.is_file() {
                return p;
            }
        }
    }
    PathBuf::from("cargo")
}

/// One pass of the doctor checks. Each prerequisite prints PASS/FAIL
/// with the exact fix command on failure. Returns the process exit
/// code: 0 iff all checks pass.
///
/// Checks, in order: Rust toolchain, Vulkan driver, build (this binary
/// exists), 1-frame render, xvfb (loop 14; optional, so a missing piece is a
/// WARN that does not count as a failure). The render check runs only if the driver check
/// passed (without a driver it cannot succeed); a render panic is caught
/// and reported as FAIL instead of crashing doctor.
fn run_doctor_checks() -> i32 {
    let mut failures = 0;

    // 1. Rust toolchain: cargo 1.99.1 (prefer $HOME/.rust/bin, else PATH).
    let cargo_path = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".rust/bin/cargo"))
        .filter(|p| p.is_file())
        .or_else(|| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|d| d.join("cargo"))
                    .find(|p| p.is_file())
            })
        });
    match cargo_path {
        Some(cargo) => match std::process::Command::new(&cargo).arg("--version").output() {
            Ok(out) if out.status.success() => {
                let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if v.starts_with("cargo 1.99.1") {
                    println!("PASS  Rust toolchain: {v} ({})", cargo.display());
                } else {
                    println!("FAIL  Rust toolchain: found {v}, want cargo 1.99.1");
                    println!("      fix: {}", toolchain_fix_hint());
                    failures += 1;
                }
            }
            _ => {
                println!("FAIL  Rust toolchain: {} did not run", cargo.display());
                println!("      fix: {}", toolchain_fix_hint());
                failures += 1;
            }
        },
        None => {
            println!("FAIL  Rust toolchain: cargo not found ($HOME/.rust/bin/cargo or PATH)");
            println!("      fix: {}", toolchain_fix_hint());
            failures += 1;
        }
    }

    // 2. Vulkan driver: any usable ICD (real GPU preferred, lavapipe
    // fallback), the VK_ICD_FILENAMES override, or the native backend
    // (Metal on macOS, DirectX 12 on Windows). The line names what was
    // found, so a real-GPU machine and a lavapipe machine do not look
    // the same in doctor output. `doctor --fix` uses the same
    // `vulkan_driver_present()` gate, so it never installs lavapipe
    // when a real-GPU ICD already satisfies the check — the fix runs
    // only when NO driver exists at all.
    let driver_status = detect_vulkan_driver();
    match &driver_status {
        DriverStatus::Override => {
            println!("PASS  Vulkan driver: VK_ICD_FILENAMES override set");
        }
        DriverStatus::RealGpu(icd) => {
            if lavapipe_present() {
                println!(
                    "PASS  Vulkan driver (real GPU): {} (lavapipe also present as fallback)",
                    icd.display()
                );
            } else {
                println!("PASS  Vulkan driver (real GPU): {}", icd.display());
            }
        }
        DriverStatus::Lavapipe(icd, lib) => {
            println!("PASS  Vulkan driver (lavapipe): {icd} + {lib} present", icd = icd.display(), lib = lib.display());
        }
        DriverStatus::NativeBackend(name) => {
            println!("PASS  Vulkan driver: {name} — no Vulkan ICD needed");
        }
        DriverStatus::None => {
            println!("FAIL  Vulkan driver: no usable Vulkan ICD found in the standard ICD dirs (/usr/share/vulkan/icd.d, /etc/vulkan/icd.d, /usr/local/share/vulkan/icd.d, $HOME/.local/share/vulkan/icd.d) and VK_ICD_FILENAMES is unset");
            println!("      fix: curl -fsSL -o mesa-vulkan-drivers_25.2.8-0ubuntu0.24.04.4_amd64.deb {MESA_DEB_URL} && sudo dpkg -i mesa-vulkan-drivers_25.2.8-0ubuntu0.24.04.4_amd64.deb");
            println!("      (or: ./scripts/setup.sh)");
            failures += 1;
        }
    }
    let driver_ok = !matches!(driver_status, DriverStatus::None);

    // 3. Build: this binary exists. `current_exe()` reports the path
    // with a " (deleted)" suffix when cargo rebuilt the binary while
    // this process was running — exactly what `doctor --fix` does via
    // setup.sh, so the second pass would fail this check spuriously
    // without the strip. The stripped path is the rebuilt binary
    // itself; if it was deleted without a rebuild, the path does not
    // exist and this still FAILs, correctly.
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("target/release/director"));
    let exe_path: PathBuf = exe
        .to_string_lossy()
        .strip_suffix(" (deleted)")
        .map(PathBuf::from)
        .unwrap_or(exe);
    if exe_path.is_file() {
        println!("PASS  build: {} exists", exe_path.display());
    } else {
        println!("FAIL  build: binary not found at {}", exe_path.display());
        println!("      fix: export PATH=\"$HOME/.rust/bin:$PATH\" && CARGO_BUILD_JOBS=2 cargo build --release");
        failures += 1;
    }

    // 4. 1-frame render (demo scene, quiet so stdout stays doctor's own).
    if !driver_ok {
        println!("FAIL  1-frame render: skipped — no Vulkan driver (see Vulkan driver check above)");
        println!("      fix: ./scripts/setup.sh");
        failures += 1;
    } else {
        let out_dir = project_root()
            .map(|r| r.join("renders/doctor-check"))
            .unwrap_or_else(|| PathBuf::from("renders/doctor-check"));
        let cfg = headless::RenderConfig {
            frames: 1,
            out_dir: out_dir.clone(),
            width: 640,
            height: 360,
            pre_roll: 10,
            print_hash: false,
            trace_path: None,
            stride: 1,
            frame_range: None,
            quiet: true,
            scene_file: None,
            scene_hash: None,
            style: None,
            print_manifest: false,
            fixed_step: false,
            seed: None,
            includes: Vec::new(),
            images: Vec::new(),
            behaviours: Vec::new(),
            run_mode: "render".to_string(),
            input_log: None,
            input_log_hash: None,
            save_at: None,
            save_scene_hash: None,
            load_snapshot: None,
        };
        let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            headless::run_unified(cfg, headless::SceneKind::Demo, None);
        }));
        let frame = out_dir.join("frame_000000.png");
        match rendered {
            Ok(()) if frame.is_file() => {
                println!("PASS  1-frame render: {} written", frame.display());
            }
            _ => {
                println!("FAIL  1-frame render: no frame produced in {}", out_dir.display());
                println!("      fix: ./scripts/setup.sh");
                failures += 1;
            }
        }
    }

    // 5. xvfb (loop 14): the windowed gate checks need `xvfb-run`
    // plus `libxkbcommon-x11` (loop 12's windowed check failed on
    // exactly this missing library before the install). Passes iff
    // `xvfb-run` is on PATH AND `ldconfig -p` lists
    // `libxkbcommon-x11`. No auto-repair under `--fix` (apt needs
    // sudo / operator confirmation) — like the render check, `--fix`
    // re-runs the checks after the operator installs.
    // xvfb is a Linux (X11) dependency: on macOS / Windows windowed
    // runs use the native window system, so there is nothing to check
    // and the line is a SKIP, not a FAIL (first real-GPU run, WP5: the
    // check failed on every Mac with an apt fix that cannot apply).
    // On Linux a missing piece is a WARN, not a FAIL: only the windowed
    // `director run` and the checks that use it need it, never a render.
    let xvfb_ok = std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths)
                .map(|d| d.join("xvfb-run"))
                .any(|p| p.is_file())
        })
        .unwrap_or(false);
    if !cfg!(target_os = "linux") {
        println!("SKIP  xvfb: Linux-only (no X11 here; windowed runs use the native window system)");
    } else if !xvfb_ok {
        println!("WARN  xvfb: xvfb-run not installed (optional: only the windowed `director run` needs it)");
        println!("      fix: sudo apt install xvfb libxkbcommon-x11-0");
    } else {
        let lib_ok = std::process::Command::new("ldconfig")
            .arg("-p")
            .output()
            .map(|out| {
                String::from_utf8_lossy(&out.stdout).contains("libxkbcommon-x11")
            })
            .unwrap_or(false);
        if lib_ok {
            println!("PASS  xvfb: xvfb-run installed and libxkbcommon-x11 loadable");
        } else {
            println!("WARN  xvfb: libxkbcommon-x11 not loadable (ldconfig -p shows no libxkbcommon-x11; optional: only the windowed `director run` needs it)");
            println!("      fix: sudo apt install xvfb libxkbcommon-x11-0");
        }
    }

    if failures == 0 {
        println!("doctor: all checks passed");
        0
    } else {
        println!("doctor: {failures} check(s) failed — see fix commands above");
        1
    }
}

/// Install Bevy's global logger exactly once, before any App exists
/// (loop 13, B3). Every App the director builds goes through
/// `DefaultPlugins`, which includes `LogPlugin` — and `LogPlugin::build`
/// installs the global tracing subscriber and logs a bevy_log ERROR
/// ("Could not set global logger and tracing subscriber as they are
/// already set") on the second App in one process. `save-load-check`
/// builds three Apps in-process, so its 2nd and 3rd runs printed it.
/// The render/windowed Apps therefore disable `LogPlugin` (see
/// `headless.rs` / `game.rs`) and the logger is installed here instead:
/// building the plugin on a throwaway App installs the global
/// subscriber + `LogTracer` as a side effect, and both outlive the
/// App (dropping it un-installs nothing).
fn install_global_logger() {
    use bevy::app::Plugin;
    let mut app = bevy::app::App::new();
    bevy::log::LogPlugin::default().build(&mut app);
}

/// Bevy resolves file assets (e.g. the toon shader in `assets/`) under
/// `CARGO_MANIFEST_DIR` if set, else under the executable's directory.
/// `cargo run` sets `CARGO_MANIFEST_DIR`, but running the binary directly
/// (`./target/release/director ...`) does not — and the exe dir is
/// `target/release`, which has no `assets/` subdir, so file assets silently
/// fail to load (a custom-material mesh just never draws — M3 found this
/// the hard way; the failure IS logged now that the global logger is
/// installed once in `main()`, loop 13 B3). Derive the project root from
/// the exe path (`<root>/target/<profile>/director`) and set
/// `CARGO_MANIFEST_DIR` when that root actually contains an `assets/`
/// dir. An explicitly set `BEVY_ASSET_ROOT` / `CARGO_MANIFEST_DIR`
/// always wins.
fn bootstrap_asset_root() {
    if std::env::var("BEVY_ASSET_ROOT").is_ok() || std::env::var("CARGO_MANIFEST_DIR").is_ok() {
        return;
    }
    let Some(exe) = std::env::current_exe().ok() else {
        return;
    };
    // exe itself is ancestor 0; <root>/target/<profile> is ancestor 3.
    let Some(root) = exe.ancestors().nth(3) else {
        return;
    };
    if root.join("assets").is_dir() {
        std::env::set_var("CARGO_MANIFEST_DIR", root);
    } else {
        eprintln!(
            "warning: could not locate the project assets directory: looked for {:?} \
             (three levels above the binary {exe:?}, i.e. <root>/target/<profile>); \
             file-based assets (e.g. the toon shader, glTF models) may not load. \
             Set CARGO_MANIFEST_DIR=<project root> (read by the engine's model checks \
             and by Bevy's asset reader; BEVY_ASSET_ROOT also overrides Bevy's reader) \
             to run a binary from elsewhere.",
            root.join("assets")
        );
    }
}

/// `director bake <scene>`: bake the scene's probes into the cache and
/// print a JSON summary to stdout. Returns the exit code.
fn run_bake_command(scene: &std::path::Path, force: bool) -> i32 {
    let mut parsed = match scene_file::load_scene_file(scene) {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let inputs = bake::BakeInputs {
        scene_hash: manifest::hash_file(scene).ok(),
        includes: parsed.includes.clone(),
        images: parsed.images.clone(),
    };
    match bake::bake_summary(&mut parsed, &inputs, force) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}
