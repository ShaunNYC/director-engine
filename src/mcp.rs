//! M5: MCP server — lets an AI agent drive the engine over stdio.
//!
//! `director mcp` speaks MCP (JSON-RPC 2.0 over stdio) via the official
//! Rust SDK (`rmcp` 3.9.0). The server exposes the engine as tools:
//! `list_styles`, `list_scenes`, `render_scene`, `check_determinism`,
//! `render_demo`, `describe_scene`, `validate_scene`, `finish_video`,
//! `save_scene`, `list_mechanisms`, `describe_mechanism`,
//! `validate_shader_patch` (loop 11), `get_render_manifest` (loop 11, Team T),
//! `get_scene_schema` (the scene grammar as JSON Schema).
//!
//! Transport rules (the reason this module exists separately from the
//! renderer):
//! * **stdout is the protocol.** Nothing but JSON-RPC messages may be
//!   written to stdout while the server runs. Renders therefore run with
//!   `RenderConfig.quiet = true` (see `headless.rs`); diagnostics go to
//!   stderr via `eprintln!`.
//! * **Renders are blocking.** A render is ~0.5 s/frame of lavapipe CPU
//!   work inside a synchronous Bevy `App::run()`. It must never run on a
//!   tokio worker thread, so every render goes through
//!   `tokio::task::spawn_blocking`. There is exactly ONE renderer in this
//!   process at a time: a `Mutex` serializes render calls, so concurrent
//!   tool calls queue instead of deadlocking or interleaving two Bevy
//!   apps. Sequential renders are the normal case.
//! * **Same render path as the CLI.** Tools parse scenes with
//!   `scene_file::{load_scene_file, parse_scene_text}` and render with
//!   `headless::run_unified` — there is no second renderer. Frame hashes
//!   are computed after the render by decoding the PNGs and hashing the
//!   raw RGBA pixels, which is exactly what `--hash` does in
//!   `save_captured_frames`, so MCP hashes match CLI hashes bit-for-bit.
//! * **Validation errors are MCP errors, not crashes.** A bad style,
//!   shape, track, missing file, or bad TOML returns JSON-RPC
//!   `INVALID_PARAMS` (-32602) with the same message the CLI would print.
//!   `validate_scene` is exactly this path, without rendering: it parses
//!   with the same loader the CLI uses, so its errors are byte-identical
//!   to the CLI's by construction.
//! * **`describe_scene` / `validate_scene` never render.** They only
//!   parse the scene and report its structure, so they are fast and
//!   side-effect-free.

use crate::finish;
use crate::headless::{
    app_exit_code, run_unified, tonemapping_name, RenderConfig, SceneKind,
};
use crate::particles::ParticleEffect;
use crate::scene_file::{load_scene_file, parse_scene_text, LightKind, ParsedScene, Shape};
use crate::timeline::{Easing, Interpolation, TrackKind, TrackValue};
use crate::style::available_styles;
use crate::scene_file::BloomComposite;
use bevy::pbr::ScreenSpaceAmbientOcclusionQualityLevel;
use rmcp::{
    handler::server::{wrapper::Parameters},
    model::{
        CallToolResult, ContentBlock, Implementation, JsonRpcMessage, RequestId,
        ServerCapabilities, ServerConfig,
    },
    service::{RxJsonRpcMessage, TxJsonRpcMessage},
    tool, tool_handler, tool_router,
    transport::{async_rw::AsyncRwTransport, stdio, Transport},
    ErrorData as McpError, RoleServer, ServerHandler, ServiceExt,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashSet,
    future::Future,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

/// Hard cap on frames per tool call: a render is ~0.5 s/frame on lavapipe,
/// so 600 frames is ~5 minutes. Anything larger is almost certainly a
/// client mistake, not a real request.
const MAX_FRAMES: u32 = 600;

/// Counter so `check_determinism` temp dirs never collide between calls.
static DET_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Entry point from `main.rs`: build a multi-thread tokio runtime and
/// serve the MCP server over stdio until stdin closes.
pub fn run_blocking() -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(run())
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    eprintln!("director mcp: serving over stdio (tools: list_styles, list_scenes, render_scene, check_determinism, render_demo, describe_scene, validate_scene, finish_video, save_scene, list_mechanisms, describe_mechanism, validate_shader_patch, get_render_manifest)");
    // The stdio transport is wrapped (see `EofDrainTransport` below): on
    // stdin EOF the server keeps answering requests it already received
    // instead of exiting while a slow render is still running.
    let transport = EofDrainTransport::new(stdio());
    let service = DirectorServer::new().serve(transport).await?;
    service.waiting().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// EOF-draining stdio transport (loop 8, workstream E)
// ---------------------------------------------------------------------------

/// How often the transport re-checks whether the last pending responses
/// have been sent while it is holding stdin EOF open.
const EOF_DRAIN_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Safety valve on the EOF drain: if a request still has no response
/// after this long, give up and let the server exit rather than hang
/// forever on a wedged handler. 30 minutes covers the worst legitimate
/// case with margin — `check_determinism` at the 600-frame cap is two
/// ~5-minute renders — and a handler that outlives it is broken, not
/// slow. The normal case drains in seconds; this bound is never hit by
/// a healthy call.
const EOF_DRAIN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// A stdio transport that does not report stdin EOF to the rmcp serve
/// loop until every request already received has been answered.
///
/// Root cause (loop 7 bug): rmcp 3.9.0's serve loop breaks out as soon
/// as `receive()` returns `None` (stdin EOF), then drains in-flight
/// responses for at most 5 seconds (`QuitReason::Closed` drain in
/// `rmcp::service`), cancels the remaining handlers, closes the
/// transport, and the process exits. A client that writes a slow
/// request (e.g. a render) and closes stdin right after therefore gets
/// silence — exit code 0, no response — even though the render itself
/// runs to completion on disk. Fast calls fit inside the 5 s drain, so
/// only slow calls went silent.
///
/// This wrapper counts requests, not handlers: `receive()` records the
/// id of every inbound request, `send()` clears the id once the
/// response (or error) has been handed to the writer, and EOF is only
/// surfaced once the pending set is empty. The serve loop therefore
/// stays alive — still pumping responses through the normal path —
/// until the last answer is out, and only then breaks, drains (now a
/// no-op: every send was already dispatched), and exits. No tool
/// semantics, tool list, or response payload changes: the wrapper only
/// decides *when* EOF is visible to the serve loop.
///
/// Notes on the counting:
/// * A response is counted as sent when its `send` future is *built*,
///   not when the bytes hit the pipe. That is safe because rmcp's own
///   post-EOF drain waits for exactly those already-dispatched send
///   tasks before closing the transport.
/// * Notifications carry no id and expect no response, so they are
///   never counted. Id-less error responses (rmcp's own -32600 Invalid
///   Request for a well-formed but shapeless line) are written by the
///   inner transport during `receive()` itself, before EOF is ever
///   reported, so they reach the client too.
/// * The poll loop (rather than a notification) is deliberate: the
///   `receive()` future is dropped and re-created by the serve loop's
///   `select!` whenever another branch wins, so a wakeup-based wait
///   could lose its signal; a 10 ms re-check cannot.
struct EofDrainTransport {
    inner: AsyncRwTransport<RoleServer, tokio::io::Stdin, tokio::io::Stdout>,
    /// Ids of requests received but not yet answered.
    pending: HashSet<RequestId>,
    /// The inner transport has reported EOF; `receive()` is now waiting
    /// for `pending` to empty instead of reading.
    eof_seen: bool,
    /// When EOF was first observed (for the safety-valve timeout).
    eof_since: Instant,
}

impl EofDrainTransport {
    fn new(io: (tokio::io::Stdin, tokio::io::Stdout)) -> Self {
        Self {
            inner: AsyncRwTransport::new_server(io.0, io.1),
            pending: HashSet::new(),
            eof_seen: false,
            eof_since: Instant::now(),
        }
    }
}

impl Transport<RoleServer> for EofDrainTransport {
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleServer>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        match &item {
            JsonRpcMessage::Response(response) => {
                self.pending.remove(&response.id);
            }
            JsonRpcMessage::Error(error) => {
                if let Some(id) = &error.id {
                    self.pending.remove(id);
                }
            }
            _ => {}
        }
        self.inner.send(item)
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        loop {
            if self.eof_seen {
                if self.pending.is_empty() {
                    return None;
                }
                if self.eof_since.elapsed() > EOF_DRAIN_TIMEOUT {
                    eprintln!(
                        "director mcp: stdin EOF drain timed out after {:?} with {} request(s) still unanswered; exiting without their responses",
                        EOF_DRAIN_TIMEOUT,
                        self.pending.len()
                    );
                    return None;
                }
                tokio::time::sleep(EOF_DRAIN_POLL_INTERVAL).await;
                continue;
            }
            match self.inner.receive().await {
                Some(msg) => {
                    if let JsonRpcMessage::Request(request) = &msg {
                        self.pending.insert(request.id.clone());
                    }
                    return Some(msg);
                }
                None => {
                    self.eof_seen = true;
                    self.eof_since = Instant::now();
                    if !self.pending.is_empty() {
                        eprintln!(
                            "director mcp: stdin closed with {} request(s) still awaiting a response; waiting for them before exiting",
                            self.pending.len()
                        );
                    }
                    // Loop around: return None at once when nothing is
                    // pending, otherwise wait for the pending set to
                    // empty (or the safety-valve timeout).
                }
            }
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.inner.close().await
    }
}

/// The MCP server: the render mutex. (No `tool_router` field: rmcp's
/// `#[tool_handler]` calls the `Self::tool_router()` associated function
/// generated by `#[tool_router]`, not a stored field — keeping one only
/// produced a dead-code warning. The router still exists; it is the
/// generated function, not a field.)
pub struct DirectorServer {
    /// Serializes renders: at most one Bevy app runs at a time.
    render_lock: Arc<tokio::sync::Mutex<()>>,
}

#[tool_router]
impl DirectorServer {
    pub fn new() -> Self {
        Self {
            render_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// List the available style packs (e.g. "pbr", "toon").
    #[tool(description = "List the available visual style packs by name.")]
    async fn list_styles(&self) -> Result<CallToolResult, McpError> {
        Ok(text_json(json!({ "styles": available_styles() })))
    }

    /// List the TOML scene files under `scenes/`, subdirectories
    /// included (WP-G: `gltf/`, `acceptance/`, ... were not listed
    /// before). A top-level scene's `name` is its file stem as before;
    /// a nested one's is its path under `scenes/` without `.toml`
    /// (`acceptance/s1-nave-wide`). Each entry reports what the parsed
    /// scene cheaply offers — style, entity count, duration, and
    /// whether it has a timeline (any tracks or cuts) — parsed with the
    /// same loader the CLI uses. A file another listed scene pulls in
    /// through `[[include]]` is a fragment, not a scene: it is listed
    /// with `fragment: true` (and its parse error, if any, is not
    /// reported — a fragment alone is not meant to parse as a scene).
    /// Any other file that fails to parse is still listed, with
    /// `parse_error` instead of the metadata.
    #[tool(description = "List the TOML scene files found under scenes/ and its subdirectories (name + path + style + entity count + whether it has a timeline; include fragments are marked fragment: true).")]
    async fn list_scenes(&self) -> Result<CallToolResult, McpError> {
        let Some(dir) = scenes_dir() else {
            return Ok(text_json(json!({ "scenes": [] })));
        };
        let mut entries: Vec<(String, PathBuf)> = Vec::new();
        collect_scene_files(&dir, &dir, &mut entries)
            .map_err(|e| McpError::internal_error(e, None))?;
        entries.sort();
        let loaded: Vec<(String, PathBuf, Result<ParsedScene, String>)> = entries
            .into_iter()
            .map(|(name, path)| {
                let r = load_scene_file(&path);
                (name, path, r)
            })
            .collect();
        let included: std::collections::HashSet<String> = loaded
            .iter()
            .filter_map(|(_, _, r)| r.as_ref().ok())
            .flat_map(|p| p.includes.iter().map(|(path, _)| path.clone()))
            .collect();
        let scenes: Vec<_> = loaded
            .into_iter()
            .map(|(name, path, r)| {
                let canonical = std::fs::canonicalize(&path)
                    .map(|c| c.display().to_string())
                    .unwrap_or_default();
                let path = display_path(&path);
                if included.contains(&canonical) {
                    return json!({ "name": name, "path": path, "fragment": true });
                }
                match r {
                    Ok(parsed) => json!({
                        "name": name,
                        "path": path,
                        "style": parsed.style_name,
                        "entities": parsed.entities.len(),
                        "duration_frames": parsed.duration_frames,
                        "has_timeline": !parsed.timeline.tracks.is_empty()
                            || !parsed.timeline.cuts.is_empty(),
                    }),
                    Err(e) => json!({
                        "name": name,
                        "path": path,
                        "parse_error": e,
                    }),
                }
            })
            .collect();
        Ok(text_json(json!({ "scenes": scenes })))
    }

    /// Render a scene file (or inline TOML) to a PNG frame sequence.
    #[tool(
        description = "Render a scene to frame files (PNG by default; format png16 or exr, or the scene's [output] format, for 16-bit PNG or scene-linear OpenEXR). Give either scene_path (a TOML scene file) or scene_toml (inline TOML text). Returns frame count, output dir, and the per-frame raw-sample SHA-256 hashes (same values as `director render --hash`)."
    )]
    async fn render_scene(
        &self,
        Parameters(args): Parameters<RenderSceneArgs>,
    ) -> Result<CallToolResult, McpError> {
        let (mut parsed, label) = resolve_scene(&args.scene_path, &args.scene_toml)?;
        // Loop 11: an inline shader patch rides on the parsed scene
        // (same validator as the `[shader-patch]` table). It must not
        // duplicate a table already in the scene — one patch per
        // render, and a silent precedence rule would be a trap.
        if let Some(patch_args) = &args.shader_patch {
            if parsed.shader_patch.is_some() {
                return Err(invalid_params(
                    "shader_patch given but the scene already has a [shader-patch] table — pass only one patch per render".to_string(),
                ));
            }
            let uniforms = shader_patch_uniforms_json(&patch_args.uniforms)?;
            let patch = crate::shader_patch::validate_patch(
                &patch_args.hook,
                &patch_args.code,
                &uniforms,
                &parsed.style_name,
            )
            .map_err(invalid_params)?;
            parsed.shader_patch = Some(patch);
        }
        // WP-A2: `format` overrides `[output] format`; the scene's
        // cross-table rules are re-checked (also after an inline
        // shader patch, which may add a post.color hook).
        if let Some(f) = &args.format {
            let f = crate::frame_format::FrameFormat::parse_arg(f).map_err(invalid_params)?;
            crate::scene_file::set_frame_format(&mut parsed, f, "format").map_err(invalid_params)?;
        } else {
            crate::scene_file::check_scene_format(&parsed, "shader_patch").map_err(invalid_params)?;
        }
        let frame_format = parsed.output.format;
        let frames = args.frames.unwrap_or(parsed.duration_frames);
        let stride = args.stride.unwrap_or(1);
        if stride == 0 {
            return Err(invalid_params("stride must be >= 1".to_string()));
        }
        let frame_range = match args.frame_range {
            None => None,
            Some([s, e]) => {
                if s > e || e >= frames {
                    return Err(invalid_params(format!(
                        "frame_range [START, END] must satisfy 0 <= START <= END < {frames} (scene length), got [{s}, {e}]"
                    )));
                }
                Some((s, e))
            }
        };
        let (range_start, range_end) = frame_range.unwrap_or((0, frames.saturating_sub(1)));
        if frame_range.is_none() && stride == 1 {
            validate_render_params(frames, args.width, args.height)?;
        } else {
            if frames == 0 {
                return Err(invalid_params("frames must be >= 1".to_string()));
            }
            if args.width == Some(0) || args.height == Some(0) {
                return Err(invalid_params("width and height must be >= 1".to_string()));
            }
        }
        let width = args.width.unwrap_or(parsed.width);
        let height = args.height.unwrap_or(parsed.height);
        let out_dir = args
            .out_dir
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("renders/mcp-{}", sanitize(&parsed.name))));
        // The frames this call is asked for (range sampled by stride).
        let wanted: Vec<u32> = (range_start..=range_end).step_by(stride as usize).collect();
        // Feedback (passes, returned frames): validated before rendering;
        // `None` when not requested, and then nothing below changes.
        // return_frames selects among the frames this call covers.
        let feedback_req = validate_render_feedback(
            &args.passes,
            &args.depth_range,
            &args.return_frames,
            args.max_edge,
            &wanted,
        )?;
        if frame_format == crate::frame_format::FrameFormat::Exr && feedback_req.depth_range.is_some() {
            return Err(invalid_params(
                "depth_range normalizes the 16-bit PNG depth pass; an exr render writes depth as f32 metres (no range) — drop depth_range, or use format png8 / png16".to_string(),
            ));
        }
        let pass_scene = feedback_req.passes.as_ref().map(|_| clone_parsed(&parsed));
        let default_depth_range = crate::passes::default_depth_range(&parsed);
        let style = parsed.style_name.clone();
        // Loop 12: hoist the manifest extras — `parsed` moves into the
        // request below, so the seed/includes/behaviours must be
        // cloned up front (same pattern as `style`).
        let manifest_seed = parsed.seed.map(|s| s.to_string());
        let manifest_includes = parsed.includes.clone();
        let manifest_images = parsed.images.clone();
        let manifest_behaviours: Vec<String> = parsed
            .behaviours
            .iter()
            .map(|b| b.name.clone())
            .collect();
        // Loop 11 (Team T): bind the scene into the render manifest.
        // A file scene hashes its bytes; an inline scene hashes its
        // TOML text (the manifest records scene_file None for inline).
        let (manifest_scene_file, manifest_scene_hash) =
            match (&args.scene_path, &args.scene_toml) {
                (Some(p), None) => (
                    Some(PathBuf::from(p)),
                    crate::manifest::hash_file(Path::new(p)).ok(),
                ),
                (None, Some(t)) => {
                    (None, Some(crate::manifest::sha256_hex(t.as_bytes())))
                }
                _ => (None, None),
            };
        // Resume: drop the wanted frames the directory already holds
        // for THIS render (same manifest identity — see
        // `manifest::incompatibility` — and the PNG present).
        let mut skipped: Vec<u32> = Vec::new();
        let mut to_render = wanted.clone();
        if args.resume.unwrap_or(false) {
            if let Ok(old) = crate::manifest::load_manifest(&out_dir) {
                let template = crate::manifest::build_manifest(
                    manifest_scene_file.as_ref().map(|p| p.to_string_lossy().into_owned()),
                    manifest_scene_hash.clone(),
                    Some(style.clone()),
                    frames,
                    width,
                    height,
                    stride,
                    frame_range,
                    10,
                    &[],
                    crate::manifest::ManifestExtra {
                        seed: manifest_seed.clone(),
                        run_mode: "render".to_string(),
                        behaviours: manifest_behaviours.clone(),
                        includes: manifest_includes.iter().cloned().collect(),
                        images: manifest_images.iter().cloned().collect(),
                        input_log: None,
                        input_log_hash: None,
                        fps: Some(parsed.fps),
                        output: Some(parsed.output.record()),
                        bake: None,
                    },
                );
                if crate::manifest::incompatibility(&old, &template).is_none() {
                    let missing: std::collections::BTreeSet<u32> =
                        crate::manifest::missing_frames(&out_dir, frames, Some(&old)).into_iter().collect();
                    let (keep, skip): (Vec<u32>, Vec<u32>) =
                        wanted.iter().partition(|f| missing.contains(f));
                    to_render = keep;
                    skipped = skip;
                }
            }
        }
        if let Some(list) = &feedback_req.passes {
            if list.contains(&crate::passes::PassKind::Depth) {
                let range = feedback_req.depth_range.unwrap_or(default_depth_range);
                crate::passes::preflight_dir(&out_dir, manifest_scene_hash.as_deref(), Some(range))
                    .map_err(invalid_params)?;
            }
        }
        if to_render.len() as u32 > MAX_FRAMES {
            return Err(invalid_params(format!(
                "this call would render {} frames; the per-call cap is {MAX_FRAMES} — split the render with frame_range (e.g. [0, {}] then [{}, ...]) into the same out_dir",
                to_render.len(),
                range_start + MAX_FRAMES * stride - 1,
                range_start + MAX_FRAMES * stride
            )));
        }
        // Contiguous runs (consecutive sampled frames) -> one render
        // each, in frame order. Without resume there is exactly one.
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for &f in &to_render {
            match runs.last_mut() {
                Some((_, e)) if f == *e + stride => *e = f,
                _ => runs.push((f, f)),
            }
        }
        // Template for the pass runs (feedback): the colour runs' config
        // with the per-run frame_range filled in below.
        let pass_template = RenderConfig {
            frames,
            out_dir: out_dir.clone(),
            width,
            height,
            pre_roll: 10,
            print_hash: false,
            trace_path: None,
            stride,
            frame_range: None,
            quiet: true,
            scene_file: manifest_scene_file.clone(),
            scene_hash: manifest_scene_hash.clone(),
            style: Some(style.clone()),
            print_manifest: false,
            fixed_step: false,
            seed: manifest_seed.clone(),
            includes: manifest_includes.clone(),
            images: manifest_images.clone(),
            behaviours: manifest_behaviours.clone(),
            run_mode: "render".to_string(),
            input_log: None,
            input_log_hash: None,
            save_at: None,
            save_scene_hash: None,
            load_snapshot: None,
        };
        let mut hashes: Vec<String> = Vec::new();
        let n_runs = runs.len();
        for (i, (s, e)) in runs.into_iter().enumerate() {
            // Without a range / stride / resume this is the old single
            // full render (frame_range None), byte for byte.
            let call_range = if frame_range.is_none() && to_render.len() == wanted.len() && n_runs == 1 {
                None
            } else {
                Some((s, e))
            };
            let scene = if i + 1 == n_runs {
                let copy = clone_parsed(&parsed);
                std::mem::replace(&mut parsed, copy)
            } else {
                clone_parsed(&parsed)
            };
            let mut part = self
                .render_blocking(RenderRequest::Scene(scene), RenderConfig {
                    frames,
                    out_dir: out_dir.clone(),
                    width,
                    height,
                    pre_roll: 10,
                    print_hash: false,
                    trace_path: None,
                    stride,
                    frame_range: call_range,
                    quiet: true,
                    scene_file: manifest_scene_file.clone(),
                    scene_hash: manifest_scene_hash.clone(),
                    style: Some(style.clone()),
                    print_manifest: false,
                    fixed_step: false,
                    seed: manifest_seed.clone(),
                    includes: manifest_includes.clone(),
                    images: manifest_images.clone(),
                    behaviours: manifest_behaviours.clone(),
                    run_mode: "render".to_string(),
                    input_log: None,
                    input_log_hash: None,
                    save_at: None,
                    save_scene_hash: None,
                    load_snapshot: None,
                })
                .await?;
            hashes.append(&mut part);
        }
        // What the directory holds now (for the next call).
        let dir_manifest = crate::manifest::load_manifest(&out_dir).ok();
        let missing = crate::manifest::missing_frames(&out_dir, frames, dir_manifest.as_ref());
        let mut result = json!({
            "scene": label,
            "style": style,
            "frames": frames,
            "width": width,
            "height": height,
            "out_dir": display_path(&out_dir),
            "hash_kind": "raw-pixel-sha256",
            "files": to_render.iter().map(|i| display_path(&out_dir.join(frame_format.colour_file(*i)))).collect::<Vec<_>>(),
            "hashes": hashes,
        });
        if frame_range.is_some() || stride > 1 || args.resume.is_some() {
            result["frames_rendered"] = json!(to_render);
            result["frames_skipped"] = json!(skipped);
            result["directory"] = json!({
                "complete": missing.is_empty(),
                "missing_count": missing.len(),
                "missing": crate::manifest::format_frame_list(&missing),
            });
        }
                if let (Some(list), Some(scene)) = (feedback_req.passes.clone(), pass_scene) {
            // Pass images for every frame this call rendered, plus any
            // covered frame (skipped by resume) that lacks a requested
            // pass file. Same contiguous-run rule as the colour renders.
            let rendered: std::collections::BTreeSet<u32> = to_render.iter().copied().collect();
            let pass_frames: Vec<u32> = wanted
                .iter()
                .copied()
                .filter(|f| {
                    rendered.contains(f)
                        || list.iter().any(|p| {
                            !crate::feedback::frame_path(&out_dir, *f, Some(*p)).is_file()
                        })
                })
                .collect();
            let mut pass_runs: Vec<(u32, u32)> = Vec::new();
            for &f in &pass_frames {
                match pass_runs.last_mut() {
                    Some((_, e)) if f == *e + stride => *e = f,
                    _ => pass_runs.push((f, f)),
                }
            }
            let single_full = frame_range.is_none() && pass_frames.len() == wanted.len() && pass_runs.len() == 1;
            let depth_range = feedback_req.depth_range;
            let dir = out_dir.clone();
            let template = pass_template;
            self.run_locked(move || {
                for (s, e) in pass_runs {
                    let mut cfg = template.clone();
                    cfg.frame_range = if single_full { None } else { Some((s, e)) };
                    let report = crate::passes::run_passes(&cfg, &scene, &list, depth_range)?;
                    crate::passes::merge_into_manifest(&dir, &report)?;
                }
                Ok(())
            })
            .await?;
            result["passes"] = crate::passes::existing_block(&out_dir).unwrap_or(serde_json::Value::Null);
        }
        let mut content = Vec::new();
        if let Some(selected) = &feedback_req.return_frames {
            let images = crate::feedback::encode_frames(&out_dir, selected, None, feedback_req.max_edge)
                .map_err(|e| McpError::internal_error(e, None))?;
            result["returned_frames"] = images.iter().map(|i| i.info()).collect::<Vec<_>>().into();
            content.push(ContentBlock::text(result.to_string()));
            for img in images {
                content.push(image_block(&img.png));
            }
            return Ok(CallToolResult::success(content));
        }
        Ok(text_json(result))
    }

    /// Return frames of a render directory as MCP image content.
    #[tool(
        description = "Look at frames already on disk: returns the selected frames of a render directory as PNG image content (downscaled so the long edge is at most max_edge, default 512), in frame order, after one JSON text block. frames: a list of frame numbers or a spec string (N, A-B, first, last, all, every:N; comma-separated); at most 16 images, or up to 100 tiles with contact_sheet = true, which returns ONE image tiling the frames row-major plus the frame-number grid as JSON (numbers are not drawn). pass: color (default), depth, normal or object_id (pass images from render --passes; depth is shown normalized, near = white). png16 frames are shown as round(v / 257); exr frames (and exr depth / normal passes) as a preview: colour clamped to [0, 1] and sRGB-encoded, no tonemapping. Never renders."
    )]
    async fn get_frames(
        &self,
        Parameters(args): Parameters<GetFramesArgs>,
    ) -> Result<CallToolResult, McpError> {
        let dir = PathBuf::from(&args.render_dir);
        let max_edge = crate::feedback::validate_max_edge(args.max_edge).map_err(invalid_params)?;
        let pass = crate::feedback::parse_image_kind(args.pass.as_deref()).map_err(invalid_params)?;
        let available = crate::feedback::available_frames(&dir, pass).map_err(invalid_params)?;
        let selection = args
            .frames
            .unwrap_or_else(|| crate::feedback::FrameSelection::Spec("all".to_string()));
        let selected = selection.select(&available).map_err(invalid_params)?;
        let sheet = args.contact_sheet.unwrap_or(false);
        let pass_name = pass.map(|p| p.name()).unwrap_or("color");
        if sheet {
            crate::feedback::check_count(&selected, crate::feedback::MAX_SHEET_TILES, "get_frames contact_sheet")
                .map_err(invalid_params)?;
            let (img, grid) = crate::feedback::contact_sheet(&dir, &selected, pass, max_edge)
                .map_err(|e| McpError::internal_error(e, None))?;
            let png = crate::feedback::encode_png(&img).map_err(|e| McpError::internal_error(e, None))?;
            let info = json!({
                "render_dir": display_path(&dir),
                "pass": pass_name,
                "frames": selected,
                "contact_sheet": grid,
                "png_bytes": png.len(),
                "png_sha256": crate::manifest::sha256_hex(&png),
            });
            return Ok(CallToolResult::success(vec![
                ContentBlock::text(info.to_string()),
                image_block(&png),
            ]));
        }
        crate::feedback::check_count(&selected, crate::feedback::MAX_RETURN_FRAMES, "get_frames")
            .map_err(invalid_params)?;
        let images = crate::feedback::encode_frames(&dir, &selected, pass, max_edge)
            .map_err(|e| McpError::internal_error(e, None))?;
        let info = json!({
            "render_dir": display_path(&dir),
            "pass": pass_name,
            "max_edge": max_edge,
            "images": images.iter().map(|i| i.info()).collect::<Vec<_>>(),
        });
        let mut content = vec![ContentBlock::text(info.to_string())];
        for img in images {
            content.push(image_block(&img.png));
        }
        Ok(CallToolResult::success(content))
    }

    /// Measure a scene per frame (geometry + image statistics).
    #[tool(
        description = "Measure a scene instead of looking at it: per selected frame, JSON for every named object (world bounds, screen box clipped and unclipped in pixels, in_frame none/partial/full, frame fraction, distance, depth range, behind-camera and hidden flags), the camera (position, look, up, fov, near, far), the lights (position / direction, screen position) and luminance statistics of the rendered colour frame (histogram, mean, median, clipped black / white fractions, channel means). visibility = true adds exact visible_pixels, visible_box and occluded_fraction from the object_id pass. Renders the selected frames into out_dir (default renders/probe-<scene>), or reads an existing render_dir. frames: list or spec (N, A-B, first, last, all, every:N), at most 64. No scene-file changes; conventions are spelled out in the result."
    )]
    async fn probe_scene(
        &self,
        Parameters(args): Parameters<ProbeSceneArgs>,
    ) -> Result<CallToolResult, McpError> {
        let (parsed, label) = resolve_scene(&args.scene_path, &args.scene_toml)?;
        let (scene_file, scene_hash) = match (&args.scene_path, &args.scene_toml) {
            (Some(p), None) => (
                Some(PathBuf::from(p)),
                crate::manifest::hash_file(Path::new(p)).ok(),
            ),
            (None, Some(t)) => (None, Some(crate::manifest::sha256_hex(t.as_bytes()))),
            _ => (None, None),
        };
        if args.width == Some(0) || args.height == Some(0) {
            return Err(invalid_params("width and height must be >= 1".to_string()));
        }
        let defaults = crate::feedback::StatsOptions::default();
        let stats = crate::feedback::StatsOptions {
            bins: args.histogram_bins.unwrap_or(defaults.bins),
            clip_black: args.clip_black.unwrap_or(defaults.clip_black),
            clip_white: args.clip_white.unwrap_or(defaults.clip_white),
        }
        .validate()
        .map_err(invalid_params)?;
        if args.out_dir.is_some() && args.render_dir.is_some() {
            return Err(invalid_params(
                "give at most one of out_dir (render here) / render_dir (read an existing render)".to_string(),
            ));
        }
        let out_dir = args
            .out_dir
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("renders/probe-{}", sanitize(&parsed.name))));
        let probe_args = crate::feedback::ProbeArgs {
            scene: parsed,
            scene_label: label,
            scene_file,
            scene_hash,
            selection: args.frames,
            width: args.width,
            height: args.height,
            out_dir,
            render_dir: args.render_dir.map(PathBuf::from),
            visibility: args.visibility.unwrap_or(false),
            stats,
            quiet: true,
        };
        crate::feedback::probe_preflight(&probe_args).map_err(invalid_params)?;
        let value = self
            .run_locked(move || crate::feedback::run_probe(probe_args))
            .await?;
        Ok(text_json(value))
    }

    /// Bake a scene's `source = "bake"` light probes into the cache.
    #[tool(
        description = "Bake a scene's [[probe]] entries with source = \"bake\" (reflection cubemaps and irradiance volumes captured from the scene at bake_frame) into the on-disk bake cache, without rendering the scene. Renders bake on demand anyway; this warms the cache. Give scene_path or inline scene_toml; force = true re-bakes on a cache hit. Returns the cache key and path, cache_hit, seconds, capture_views, frame, bounces and per-probe texel SHA-256 (the same record a render's manifest carries under inputs.bake). An error when the scene has no baked probe."
    )]
    async fn bake_scene(
        &self,
        Parameters(args): Parameters<BakeSceneArgs>,
    ) -> Result<CallToolResult, McpError> {
        let (mut parsed, _label) = resolve_scene(&args.scene_path, &args.scene_toml)?;
        let scene_hash = match (&args.scene_path, &args.scene_toml) {
            (Some(p), None) => crate::manifest::hash_file(Path::new(p)).ok(),
            (None, Some(t)) => Some(crate::manifest::sha256_hex(t.as_bytes())),
            _ => None,
        };
        if !crate::bake::scene_needs_bake(&parsed) {
            return Err(invalid_params(format!(
                "scene {:?} has no [[probe]] with source = \"bake\" (nothing to bake)",
                parsed.name
            )));
        }
        let inputs = crate::bake::BakeInputs {
            scene_hash,
            includes: parsed.includes.clone(),
            images: parsed.images.clone(),
        };
        let force = args.force.unwrap_or(false);
        let value = self
            .run_locked(move || crate::bake::bake_summary(&mut parsed, &inputs, force))
            .await?;
        Ok(text_json(value))
    }

    /// Render a scene twice and compare every frame hash.
    #[tool(
        description = "Render a scene twice (scene_path or inline scene_toml) and compare all frame hashes. Returns pass/fail plus the frame count."
    )]
    async fn check_determinism(
        &self,
        Parameters(args): Parameters<CheckDeterminismArgs>,
    ) -> Result<CallToolResult, McpError> {
        let (parsed, label) = resolve_scene(&args.scene_path, &args.scene_toml)?;
        let frames = args.frames.unwrap_or(parsed.duration_frames);
        validate_render_params(frames, None, None)?;
        let width = parsed.width;
        let height = parsed.height;
        let n = DET_COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::current_dir()
            .map_err(|e| McpError::internal_error(format!("cannot read working directory: {e}"), None))?;
        let dir_a = base.join(format!("renders/mcp-det-{}-{}-a", std::process::id(), n));
        let dir_b = base.join(format!("renders/mcp-det-{}-{}-b", std::process::id(), n));
        // Two sequential renders through the SAME in-process path as the
        // CLI (no shelling out to scripts/check-determinism.sh, which only
        // covers the demo mode). ParsedScene is cloned per run: run_unified
        // takes ownership of the scene.
        // Loop 11 (Team T): hoist the style name — the second call moves
        // `parsed` into the request, so the manifest style must be
        // cloned up front.
        let style_name = parsed.style_name.clone();
        // Loop 12: same hoist for the seed/includes/behaviours.
        let manifest_seed = parsed.seed.map(|s| s.to_string());
        let manifest_includes = parsed.includes.clone();
        let manifest_images = parsed.images.clone();
        let manifest_behaviours: Vec<String> = parsed
            .behaviours
            .iter()
            .map(|b| b.name.clone())
            .collect();
        let hashes_a = self
            .render_blocking(RenderRequest::Scene(clone_parsed(&parsed)), RenderConfig {
                frames,
                out_dir: dir_a.clone(),
                width,
                height,
                pre_roll: 10,
                print_hash: false,
                trace_path: None,
                stride: 1,
                frame_range: None,
                quiet: true,
                scene_file: None,
                scene_hash: None,
                style: Some(style_name.clone()),
                print_manifest: false,
                fixed_step: false,
                seed: manifest_seed.clone(),
                includes: manifest_includes.clone(),
                images: manifest_images.clone(),
                behaviours: manifest_behaviours.clone(),
                run_mode: "render".to_string(),
                input_log: None,
                input_log_hash: None,
                save_at: None,
                save_scene_hash: None,
                load_snapshot: None,
            })
            .await?;
        let hashes_b = self
            .render_blocking(RenderRequest::Scene(parsed), RenderConfig {
                frames,
                out_dir: dir_b.clone(),
                width,
                height,
                pre_roll: 10,
                print_hash: false,
                trace_path: None,
                stride: 1,
                frame_range: None,
                quiet: true,
                scene_file: None,
                scene_hash: None,
                style: Some(style_name),
                print_manifest: false,
                fixed_step: false,
                seed: manifest_seed,
                includes: manifest_includes,
                images: manifest_images,
                behaviours: manifest_behaviours,
                run_mode: "render".to_string(),
                input_log: None,
                input_log_hash: None,
                save_at: None,
                save_scene_hash: None,
                load_snapshot: None,
            })
            .await?;
        let mut first_mismatch: Option<u32> = None;
        for i in 0..frames as usize {
            if hashes_a[i] != hashes_b[i] {
                first_mismatch = Some(i as u32);
                break;
            }
        }
        let deterministic = first_mismatch.is_none();
        if deterministic {
            // Clean up: the hashes are the evidence, the PNGs are not needed.
            let _ = std::fs::remove_dir_all(&dir_a);
            let _ = std::fs::remove_dir_all(&dir_b);
        }
        Ok(text_json(json!({
            "scene": label,
            "deterministic": deterministic,
            "frames": frames,
            "first_mismatch_frame": first_mismatch,
            "hashes": hashes_a,
            "temp_dirs": if deterministic { None } else { Some(json!([display_path(&dir_a), display_path(&dir_b)])) },
        })))
    }

    /// Render the built-in demo scene in a named style.
    #[tool(
        description = "Render the built-in demo scene (spinning cube) in a named style. Returns frame count, output dir, and the per-frame raw-pixel SHA-256 hashes."
    )]
    async fn render_demo(
        &self,
        Parameters(args): Parameters<RenderDemoArgs>,
    ) -> Result<CallToolResult, McpError> {
        let style = args.style.as_deref().unwrap_or("pbr");
        if crate::style::style_by_name(style).is_none() {
            return Err(invalid_params(format!(
                "unknown style {style:?}; available styles: {}",
                available_styles().join(", ")
            )));
        }
        let frames = args.frames.unwrap_or(24);
        validate_render_params(frames, args.width, args.height)?;
        let width = args.width.unwrap_or(640);
        let height = args.height.unwrap_or(360);
        let out_dir = args
            .out_dir
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("renders/mcp-demo-{}", sanitize(style))));
        let hashes = self
            .render_blocking(RenderRequest::Demo(style.to_string()), RenderConfig {
                frames,
                out_dir: out_dir.clone(),
                width,
                height,
                pre_roll: 10,
                print_hash: false,
                trace_path: None,
                stride: 1,
                frame_range: None,
                quiet: true,
                scene_file: None,
                scene_hash: None,
                style: Some(style.to_string()),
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
            })
            .await?;
        Ok(text_json(json!({
            "scene": "demo",
            "style": style,
            "frames": frames,
            "width": width,
            "height": height,
            "out_dir": display_path(&out_dir),
            "hash_kind": "raw-pixel-sha256",
            "files": (0..frames).map(|i| display_path(&out_dir.join(format!("frame_{:06}.png", i)))).collect::<Vec<_>>(),
            "hashes": hashes,
        })))
    }

    /// Describe a scene without rendering: entities, lights, timeline
    /// tracks/cuts, environment preset, dimensions — a structured
    /// summary of the scene file (or inline TOML).
    #[tool(
        description = "Describe a scene file (or inline TOML) without rendering. Returns a structured summary: name, style, duration/dimensions, entities (shape/size/position/color, image maps, relief, and the StandardMaterial scalars set in [entity.material]: clearcoat, anisotropy, emissive, reflectance, specular_tint, cull_mode, double_sided, unlit, fog_enabled, alpha_mode, alpha, depth_bias), lights, timeline tracks with keyframes, cuts, and the environment preset (or null); post-processing ([post] incl. lens_distortion, color_grading, aa incl. sharpening) and the cameras with their exposure (ev100 at frame 0 and its form: default, ev100 or physical). Lights report kind point / directional / spot / rect plus their rect size, contact / soft shadow and sun disk keys when set; shadows, skybox and atmosphere appear only when the scene sets [shadows], [skybox] or [atmosphere]; reflectors (planar reflection: entity, strength, blur, tint_linear, fresnel, distortion, resolution_scale, exclude, blur_stretch, blur_from_roughness, volumetrics) only when an entity has an [entity.reflector] table; transparency (order_independent and its oit_* knobs, transmission_steps, transmission_quality) only when the scene sets [transparency]; models (glTF entities, only when the scene has one) with their clips (name, index, duration_s), scene nodes (name, parent, joint), morph targets per mesh node (names, count, default weights), the [[animation]] entries on them, bone_mode / morph_mode, the objects attached to their nodes, and their materials (index, key = glTF name or \"#<index>\" as [entity.material.per_material] takes it, which textures each has, and the overrides each ends up with) — the exact names [[animation]] clip / bones, parent = \"<model>/<node>\" and the entity.<model>.clip|morph|bone param addresses take. Entity materials report alpha_mode, alpha_cutoff, alpha and depth_bias when set."
    )]
    async fn describe_scene(
        &self,
        Parameters(args): Parameters<DescribeSceneArgs>,
    ) -> Result<CallToolResult, McpError> {
        let (parsed, label) = resolve_scene(&args.scene_path, &args.scene_toml)?;
        Ok(text_json(describe_parsed(&parsed, &label)))
    }

    /// Validate a scene without rendering. A good scene returns
    /// `valid: true` plus counts; a bad scene returns a JSON-RPC
    /// `-32602` error carrying the exact message the CLI prints for
    /// that file (same loader, same validation — no second parser).
    #[tool(
        description = "Validate a scene file (or inline TOML) without rendering. Returns valid:true plus entity/track/cut counts for a good scene; for a bad scene returns a -32602 error with the same message the CLI prints for that file."
    )]
    async fn validate_scene(
        &self,
        Parameters(args): Parameters<DescribeSceneArgs>,
    ) -> Result<CallToolResult, McpError> {
        let (parsed, label) = resolve_scene(&args.scene_path, &args.scene_toml)?;
        let mut out = json!({
            "valid": true,
            "scene": label,
            "name": parsed.name,
            "style": parsed.style_name,
            "duration_frames": parsed.duration_frames,
            "width": parsed.width,
            "height": parsed.height,
            "entities": parsed.entities.len(),
            "lights": parsed.lights.len(),
            "tracks": parsed.timeline.tracks.len(),
            "cuts": parsed.timeline.cuts.len(),
        });
        let warnings = crate::scene_file::probe_warnings(&parsed);
        if !warnings.is_empty() {
            out["warnings"] = json!(warnings);
        }
        Ok(text_json(out))
    }

    /// Validate a shader patch (loop 11) without rendering. A good
    /// patch returns `valid: true` plus the resolved hook and uniform
    /// names; a bad patch returns a JSON-RPC `-32602` error naming the
    /// problem (unknown hook, hook/style mismatch, banned word,
    /// undeclared uniform, WGSL error). Same validator the scene
    /// loader uses, so a patch that validates here renders — no
    /// second parser, no drift.
    #[tool(
        description = "Validate a shader patch (hook + WGSL snippet + declared uniforms) without rendering. Returns valid:true plus the resolved hook and uniform names; for a bad patch returns a -32602 error naming the problem (unknown hook, banned word, undeclared uniform, WGSL error). Same validator the scene loader uses."
    )]
    async fn validate_shader_patch(
        &self,
        Parameters(args): Parameters<ValidateShaderPatchArgs>,
    ) -> Result<CallToolResult, McpError> {
        let uniforms = shader_patch_uniforms_json(&args.uniforms)?;
        let style = match &args.style {
            Some(s) => s.clone(),
            None => match args.hook.as_str() {
                "toon.fragment_color" => "toon".to_string(),
                "flat.fragment_color" => "flat".to_string(),
                _ => "pbr".to_string(),
            },
        };
        let patch = crate::shader_patch::validate_patch(
            &args.hook, &args.code, &uniforms, &style,
        )
        .map_err(invalid_params)?;
        Ok(text_json(json!({
            "valid": true,
            "hook": patch.hook.name(),
            "uniforms": patch
                .uniforms
                .iter()
                .map(|(n, v)| json!({"name": n, "value": v}))
                .collect::<Vec<_>>(),
            "style": style,
        })))
    }

    /// Mux a rendered PNG sequence into an MP4 — the `director finish`
    /// CLI as a tool. Same ffmpeg H.264/yuv420p mux + ffprobe
    /// verification (frame count == PNG count, duration == frames/fps
    /// within 0.05 s); a verification mismatch is an internal error,
    /// not a false success. Returns the MP4 path, frame count, and
    /// duration. Frames must be contiguous from frame 0 (ffmpeg
    /// image2 stops at the first gap).
    #[tool(
        description = "Encode a rendered PNG frame sequence into a verified video (default ffmpeg H.264/yuv420p MP4; ffprobe check: frame count == PNG count, duration == frames/fps). fps and encode settings come from the render's manifest.json (the scene's fps and [output.video]); the arguments override them for this call. A directory with missing frames is refused with the missing frame numbers. png16 frames are encoded at their depth into the pix_fmt; with a defaulted 8-bit pix_fmt they are refused (name pix_fmt explicitly, e.g. yuv420p10le with h265 or yuv422p10le with prores). exr frames are refused (scene-linear HDR is not a video signal; render png8 / png16 for video). Set audio_bed=true for the film's lavfi audio bed, or audio=<file> to mux a file (padded/trimmed to the video duration); not both."
    )]
    async fn finish_video(
        &self,
        Parameters(args): Parameters<FinishVideoArgs>,
    ) -> Result<CallToolResult, McpError> {
        let renders_dir = PathBuf::from(&args.renders_dir);
        let out = PathBuf::from(&args.out);
        let fps = match &args.fps {
            None => None,
            Some(FpsArg::Int(0)) => return Err(invalid_params("fps must be >= 1".to_string())),
            Some(FpsArg::Int(n)) => Some(crate::scene_file::Fps::new(*n, 1).map_err(invalid_params)?),
            Some(FpsArg::Text(t)) => Some(crate::scene_file::Fps::parse_arg(t).map_err(invalid_params)?),
        };
        let opts = finish::FinishOptions {
            fps,
            audio_bed: args.audio_bed.unwrap_or(false),
            video: crate::scene_file::VideoSettings {
                codec: args.codec.clone(),
                crf: args.crf,
                preset: args.preset.clone(),
                pix_fmt: args.pix_fmt.clone(),
                profile: args.profile.clone(),
                container: args.container.clone(),
                audio: args.audio.as_ref().map(|p| crate::scene_file::AudioInput {
                    path: p.clone(),
                    sha256: String::new(),
                }),
                audio_bitrate: args.audio_bitrate,
            },
            no_audio: args.no_audio.unwrap_or(false),
        };
        // ffmpeg/ffprobe are subprocesses, not a Bevy render: no render
        // mutex needed, but still off the tokio worker threads.
        let result = tokio::task::spawn_blocking(move || {
            finish::run_finish(&renders_dir, &out, &opts)
        })
        .await
        .map_err(|e| McpError::internal_error(format!("finish task failed: {e}"), None))?
        .map_err(|e| McpError::internal_error(e, None))?;
        let fps_json = if result.fps.den == 1 {
            json!(result.fps.num)
        } else {
            json!(format!("{}/{}", result.fps.num, result.fps.den))
        };
        Ok(text_json(json!({
            "out": display_path(&result.out),
            "frames": result.frames,
            "duration": result.duration,
            "fps": fps_json,
            "audio_bed": result.audio_bed,
            "audio": result.audio,
            "codec": result.codec,
            "encoder": result.encoder,
            "pix_fmt": result.pix_fmt,
            "probed": {"codec_name": result.probed_codec, "pix_fmt": result.probed_pix_fmt},
            "alpha": result.alpha,
            "warnings": result.warnings,
        })))
    }

    /// Save a scene under `scenes/<name>.toml`. The TOML is validated
    /// with the CLI's own loader FIRST — an invalid scene is a -32602
    /// error and nothing is written. Refuses to overwrite an existing
    /// file unless `overwrite` is true. The saved file is immediately
    /// usable by `render_scene`, `describe_scene`, and `validate_scene`.
    #[tool(
        description = "Save a TOML scene under scenes/<name>.toml. The scene is validated with the CLI's own loader first (an invalid scene errors and nothing is written). Refuses to overwrite an existing file unless overwrite=true."
    )]
    async fn save_scene(
        &self,
        Parameters(args): Parameters<SaveSceneArgs>,
    ) -> Result<CallToolResult, McpError> {
        let name = args.name.trim();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(invalid_params(format!(
                "scene name {name:?} is not a safe file name: use letters, digits, '-' or '_' only"
            )));
        }
        // Validate FIRST, with the CLI's own loader: a bad scene never
        // reaches the disk.
        let parsed = parse_scene_text(&args.scene_toml, "inline scene")
            .map_err(invalid_params)?;
        let Some(dir) = scenes_dir() else {
            return Err(McpError::internal_error(
                "cannot locate the scenes/ directory".to_string(),
                None,
            ));
        };
        let path = dir.join(format!("{name}.toml"));
        let existed = path.is_file();
        if existed && !args.overwrite.unwrap_or(false) {
            return Err(invalid_params(format!(
                "scenes/{name}.toml already exists; pass overwrite=true to replace it"
            )));
        }
        std::fs::write(&path, &args.scene_toml).map_err(|e| {
            McpError::internal_error(
                format!("cannot write {}: {e}", path.display()),
                None,
            )
        })?;
        Ok(text_json(json!({
            "name": name,
            "path": display_path(&path),
            "overwritten": existed,
            "style": parsed.style_name,
            "duration_frames": parsed.duration_frames,
            "entities": parsed.entities.len(),
            "tracks": parsed.timeline.tracks.len(),
            "cuts": parsed.timeline.cuts.len(),
            "has_timeline": !parsed.timeline.tracks.is_empty()
                || !parsed.timeline.cuts.is_empty(),
        })))
    }

    /// List the engine's mechanisms from the registry
    /// (`mechanisms.toml` at the repo root — see `docs/mechanisms.md`).
    /// The registry is the machine-readable catalog of everything the
    /// engine can do; the tools read the FILE, never a hard-coded
    /// duplicate, so the MCP view and the check script
    /// (`scripts/check-mechanisms.py`) can never drift apart. Filter
    /// by `kind` (e.g. `"style"`, `"light"`) or `status` (`"stable"` /
    /// `"reserved"`); reserved entries are slots for future work, not
    /// implemented mechanisms. Never renders.
    #[tool(
        description = "List the engine's mechanisms from mechanisms.toml (name + kind + status + summary). Filter by kind (e.g. \"style\", \"light\", \"gltf\") or status (\"stable\" / \"reserved\"). Reserved entries are slots for future work, not implemented mechanisms."
    )]
    async fn list_mechanisms(
        &self,
        Parameters(args): Parameters<ListMechanismsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let reg = load_registry()?;
        let mut mechs: Vec<&RegistryMechanism> = reg.mechanisms.iter().collect();
        if let Some(kind) = &args.kind {
            mechs.retain(|m| &m.kind == kind);
        }
        if let Some(status) = &args.status {
            mechs.retain(|m| &m.status == status);
        }
        Ok(text_json(json!({
            "registry_version": reg.registry_version,
            "count": mechs.len(),
            "mechanisms": mechs,
        })))
    }

    /// Describe one mechanism from the registry by name (e.g.
    /// `"style.toon"`). Returns the full registry entry: parameters
    /// with valid ranges and defaults, effects, example scene and
    /// pinned hash. An unknown name is a -32602 error listing the
    /// known names. Never renders.
    #[tool(
        description = "Describe one mechanism from mechanisms.toml by name (e.g. \"style.toon\"). Returns the full registry entry: parameters with ranges and defaults, effects, example scene and pinned hash. Unknown names return a -32602 error listing the known names."
    )]
    async fn describe_mechanism(
        &self,
        Parameters(args): Parameters<DescribeMechanismArgs>,
    ) -> Result<CallToolResult, McpError> {
        let reg = load_registry()?;
        match reg.mechanisms.iter().find(|m| m.name == args.name) {
            Some(m) => Ok(text_json(json!({ "mechanism": m }))),
            None => Err(invalid_params(format!(
                "unknown mechanism {:?}; known mechanisms: {}",
                args.name,
                reg.mechanisms
                    .iter()
                    .map(|m| m.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    /// Get + verify the render manifest of a render directory
    /// (loop 11, Team T). Returns the full `manifest.json` (engine
    /// commit, host CPU, driver, scene + asset hashes, render
    /// parameters, per-frame raw hashes) plus a three-tiered
    /// verification against THIS host: `MATCH` (environment, inputs
    /// and frames all agree), `ENV-MISMATCH` (recorded on a different
    /// host/driver/engine — hashes are NOT compared, so a mismatch
    /// here is not a pixel failure), or `MISMATCH` (frames or scene
    /// input disagree). A missing manifest is an MCP error (-32602).
    /// Never renders.
    #[tool(
        description = "Get and verify a render directory's manifest.json (engine commit, host CPU, driver, scene + include + image + asset hashes, render parameters, per-frame raw hashes). Returns the manifest plus a verification against this host: MATCH, ENV-MISMATCH (different host/driver/engine — hashes not compared), or MISMATCH (frames/inputs disagree). Never renders."
    )]
    async fn get_render_manifest(
        &self,
        Parameters(args): Parameters<GetRenderManifestArgs>,
    ) -> Result<CallToolResult, McpError> {
        let dir = PathBuf::from(&args.renders_dir);
        let manifest = crate::manifest::load_manifest(&dir).map_err(|e| {
            invalid_params(format!(
                "{}: no usable manifest (every render writes manifest.json — was this directory rendered by this engine?): {e}",
                dir.display()
            ))
        })?;
        let report = crate::manifest::verify_manifest(&dir);
        let (status, detail): (&str, serde_json::Value) = match &report.verdict {
            crate::manifest::ManifestVerdict::Match => {
                ("MATCH", json!({ "frames_verified": manifest.frames.len() }))
            }
            crate::manifest::ManifestVerdict::EnvMismatch(fields) => (
                "ENV-MISMATCH",
                json!({ "differing_fields": fields, "note": "hashes not compared — compare perceptually with `director verify` instead" }),
            ),
            crate::manifest::ManifestVerdict::Mismatch(problems) => {
                ("MISMATCH", json!({ "problems": problems }))
            }
        };
        Ok(text_json(json!({
            "renders_dir": display_path(&dir),
            "manifest": manifest,
            "verification": {
                "status": status,
                "detail": detail,
                "unchecked": report.unchecked,
            },
        })))
    }

    /// The JSON Schema (draft 2020-12) of the scene TOML grammar, the
    /// same bytes `director schema [--table <name>]` prints: derived
    /// from the serde structs that parse a scene, so it cannot drift
    /// from the loader. `table` narrows it to one top-level table; an
    /// unknown name is a -32602 error listing the valid names. Never
    /// renders.
    #[tool(
        description = "Get the JSON Schema (draft 2020-12) of the scene TOML grammar, derived from the structs that parse scene files: every table and key, its type, whether unknown keys are rejected, and the valid values of enumerated strings. Optional table (e.g. \"entity\", \"light\", \"post\", \"motion-blur\") returns only that top-level table's subschema; an unknown table returns a -32602 error listing the valid names. Value ranges and cross-field rules are checked by validate_scene, not by the schema. Never renders."
    )]
    async fn get_scene_schema(
        &self,
        Parameters(args): Parameters<GetSceneSchemaArgs>,
    ) -> Result<CallToolResult, McpError> {
        let text = crate::scene_file::scene_schema_json(args.table.as_deref())
            .map_err(invalid_params)?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    /// Run `f` on a blocking thread holding the render mutex (feedback
    /// passes and probes render too). An `Err` is an internal error.
    async fn run_locked<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, McpError> {
        let guard = self.render_lock.clone().lock_owned().await;
        let joined = tokio::task::spawn_blocking(f).await;
        drop(guard);
        match joined {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(McpError::internal_error(e, None)),
            Err(e) => Err(McpError::internal_error(format!("render task failed: {e}"), None)),
        }
    }

    /// Run one render on a blocking thread, holding the render mutex.
    /// Returns the per-frame raw-pixel hashes of the rendered PNGs.
    async fn render_blocking(
        &self,
        req: RenderRequest,
        cfg: RenderConfig,
    ) -> Result<Vec<String>, McpError> {
        let guard = self.render_lock.clone().lock_owned().await;
        let joined = tokio::task::spawn_blocking(move || run_render_blocking(req, cfg)).await;
        drop(guard);
        match joined {
            Ok(Ok(hashes)) => Ok(hashes),
            Ok(Err(e)) => Err(McpError::internal_error(e, None)),
            Err(e) => Err(McpError::internal_error(
                format!("render task failed: {e}"),
                None,
            )),
        }
    }
}

#[tool_handler]
impl ServerHandler for DirectorServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("director", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Headless 3D engine (Bevy). Save TOML scenes, render them \
                 or the demo scene to PNG frame sequences, mux sequences \
                 into verified MP4s with finish_video, and check \
                 determinism; every render returns raw-pixel SHA-256 \
                 hashes and writes a manifest.json binding scene, assets, \
                 engine commit, driver and host CPU, so an agent can verify \
                 determinism by re-rendering and provenance with \
                 get_render_manifest. list_mechanisms / describe_mechanism read \
                 the machine-readable mechanism registry (mechanisms.toml) \
                 — start there to learn what the engine can do; \
                 get_scene_schema returns the scene TOML grammar as JSON \
                 Schema.",
            )
    }
}

// ---------------------------------------------------------------------------
// Mechanism registry (loop 7): `mechanisms.toml` at the repo root
// ---------------------------------------------------------------------------

/// One `[[mechanism]]` entry of `mechanisms.toml`, as the MCP tools
/// return it. Every field is the file's field: `list_mechanisms` /
/// `describe_mechanism` serialize the parsed file, never a hard-coded
/// duplicate — the registry is the single source of truth, and
/// `scripts/check-mechanisms.py` fails if the engine drifts from it.
/// Optional fields default so older/shorter entries still parse.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
struct RegistryMechanism {
    name: String,
    kind: String,
    status: String,
    summary: String,
    #[serde(default)]
    inputs: Vec<String>,
    #[serde(default)]
    styles: Vec<String>,
    #[serde(default)]
    scenes: Vec<String>,
    #[serde(default)]
    example_scene: Option<String>,
    #[serde(default)]
    example_style: Option<String>,
    #[serde(default)]
    example_frames: Option<u32>,
    #[serde(default)]
    example_frame: Option<u32>,
    #[serde(default)]
    example_hash: Option<String>,
    #[serde(default)]
    parameters: Vec<RegistryParameter>,
    #[serde(default)]
    effects: Vec<String>,
    #[serde(default)]
    mcp_tools: Vec<String>,
    #[serde(default)]
    verify: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

/// One knob of a mechanism: the TOML path, the value's type and valid
/// range, the default, and what changing it does. `min` / `max` /
/// `default` are JSON values because knobs are not all floats (an
/// environment preset is a string enum); `values` lists the enum when
/// there is one.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
struct RegistryParameter {
    name: String,
    #[serde(default)]
    toml_key: Option<String>,
    #[serde(rename = "type")]
    param_type: String,
    #[serde(default)]
    min: Option<serde_json::Value>,
    #[serde(default)]
    max: Option<serde_json::Value>,
    #[serde(default)]
    default: Option<serde_json::Value>,
    #[serde(default)]
    values: Vec<String>,
    effect: String,
}

#[derive(Debug, Deserialize)]
struct Registry {
    registry_version: u32,
    #[serde(default)]
    mechanisms: Vec<RegistryMechanism>,
}

/// Read `mechanisms.toml` from disk (parsed fresh on every call — the
/// file is small, and a stale cache would be a second source of
/// truth). A missing or unparsable registry is an internal error, not
/// an empty list: a server that cannot see its own catalog must say
/// so, not pretend the engine has no mechanisms.
fn load_registry() -> Result<Registry, McpError> {
    let Some(path) = registry_path() else {
        return Err(McpError::internal_error(
            "cannot locate mechanisms.toml (looked in the working directory and the project root derived from the exe path)".to_string(),
            None,
        ));
    };
    let text = std::fs::read_to_string(&path).map_err(|e| {
        McpError::internal_error(format!("cannot read {}: {e}", path.display()), None)
    })?;
    toml::from_str(&text).map_err(|e| {
        McpError::internal_error(
            format!("{}: invalid registry TOML: {e}", path.display()),
            None,
        )
    })
}

/// Locate `mechanisms.toml`: the working directory first (the normal
/// case: the server runs from the project root), else the project root
/// derived from the exe path (same derivation as `scenes_dir`).
fn registry_path() -> Option<PathBuf> {
    if let Ok(cwd) = std::env::current_dir() {
        let path = cwd.join("mechanisms.toml");
        if path.is_file() {
            return Some(path);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let root = exe.ancestors().nth(3)?;
    let path = root.join("mechanisms.toml");
    if path.is_file() {
        Some(path)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Tool argument schemas
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
struct RenderSceneArgs {
    /// Path to a TOML scene file, relative to the server working directory.
    #[schemars(description = "Path to a TOML scene file (e.g. \"scenes/orbit.toml\"). Exactly one of scene_path / scene_toml is required.")]
    scene_path: Option<String>,
    /// Inline TOML scene text.
    #[schemars(description = "Inline TOML scene text. Exactly one of scene_path / scene_toml is required.")]
    scene_toml: Option<String>,
    /// Frames to render; overrides the scene file's duration_frames.
    #[schemars(description = "Frames to render (after pre-roll). Overrides the scene file's duration_frames. Default: the scene's duration_frames. Max 600.")]
    frames: Option<u32>,
    /// Output directory for frame_XXXXXX.png files.
    #[schemars(description = "Output directory for frame_XXXXXX.png files. Default: renders/mcp-<scene-name>.")]
    out_dir: Option<String>,
    /// Frame width in pixels; overrides the scene file's width.
    #[schemars(description = "Frame width in pixels. Overrides the scene file's width.")]
    width: Option<u32>,
    /// Frame height in pixels; overrides the scene file's height.
    #[schemars(description = "Frame height in pixels. Overrides the scene file's height.")]
    height: Option<u32>,
    /// WP-A2: frame file format; overrides `[output] format`.
    #[schemars(description = "Frame file format, overriding the scene's [output] format (the CLI's --format): \"png8\" (default; 8-bit sRGB RGBA PNG), \"png16\" (16-bit sRGB RGBA PNG of the same pipeline read back from a 16-bit linear target; round(v / 257) is the png8 value or one code away), \"exr\" (frame_NNNNNN.exr, half-float RGBA OpenEXR, scene-linear before tonemapping, unclamped, premultiplied alpha; with passes, depth and normal become f32 EXR). exr is a hard error with [post] film_grain / halftone, [aa] fxaa / smaa / sharpening_strength, [color-grading] (graded inside the tonemapping pass, which exr switches off), a post.color shader patch, and depth_range. Hashes follow the format (png16: big-endian u16 RGBA; exr: half RGBA bits).", extend("enum" = ["png8", "png16", "exr"]))]
    format: Option<String>,
    /// Optional inline shader patch (loop 11): validated like a
    /// `[shader-patch]` table; conflicts with a `[shader-patch]`
    /// table already in the scene (one patch per render).
    #[schemars(description = "Optional inline shader patch {hook, code, uniforms}: validated like a [shader-patch] table; conflicts with a [shader-patch] table already in the scene.")]
    shader_patch: Option<ShaderPatchArgs>,
    /// Render only frames START..=END (inclusive), original numbering.
    #[schemars(description = "Render only frames [START, END] (inclusive, original frame numbers; 0 <= START <= END < frames) — the CLI's --frame-range. Frames are a pure function of the frame index, so calls rendering different ranges into the same out_dir produce exactly a full render (except motion blur, whose shards differ); manifest.json then covers every frame in the directory. The 600-frame cap applies per call.")]
    frame_range: Option<[u32; 2]>,
    /// Render every Nth frame (the CLI's --stride).
    #[schemars(description = "Render every Nth frame of the range (the CLI's --stride). Default 1.")]
    stride: Option<u32>,
    /// Skip frames the out_dir already holds.
    #[schemars(description = "Render only the requested frames that out_dir does not already hold (listed in its manifest.json for the same render AND present as PNG). Default false.")]
    resume: Option<bool>,
    /// Feedback: auxiliary passes to render next to the colour frames.
    #[schemars(description = "Optional auxiliary passes: any of \"depth\", \"normal\", \"object_id\". Each writes frame_NNNNNN.<pass>.png next to every colour frame (separate render; colour frames are byte-identical with or without passes) and is listed in the manifest's passes block; object_id also writes object_id_legend.json. \"motion\" is not supported (hard error).")]
    passes: Option<Vec<String>>,
    /// Feedback: depth pass range [near, far] in metres.
    #[schemars(description = "Depth pass range [near, far] in metres: linear view-space depth near maps to 0, far to 65535. Default: the camera's near / far (0.1, 1000 without [[camera]]; with several [[camera]] entries the smallest near and largest far). Needs \"depth\" in passes.")]
    depth_range: Option<Vec<f32>>,
    /// Feedback: return these frames as image content.
    #[schemars(description = "Return frames of this call as PNG image content (after the JSON text block, in frame order), chosen among the frames the call covers (frame_range / stride, including frames resume skipped): a list of frame numbers or a spec string (N, A-B, first, last, all, every:N; comma-separated). At most 16.")]
    return_frames: Option<crate::feedback::FrameSelection>,
    /// Feedback: long-edge limit of returned images.
    #[schemars(description = "Downscale returned frames so the long edge is at most this many pixels (16..=2048). Default 512. Never upscales.")]
    max_edge: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct GetFramesArgs {
    #[schemars(description = "Render directory holding frame_NNNNNN.png files (e.g. \"renders/mcp-orbit\").")]
    render_dir: String,
    #[schemars(description = "Frames: a list of frame numbers or a spec string (N, A-B, first, last, all, every:N; comma-separated). Default \"all\". At most 16 images (100 tiles with contact_sheet).")]
    frames: Option<crate::feedback::FrameSelection>,
    #[schemars(description = "Long edge of each returned image (or of the whole contact sheet) in pixels, 16..=2048. Default 512.")]
    max_edge: Option<u32>,
    #[schemars(description = "Return ONE image tiling the selected frames row-major (ceil(sqrt(n)) columns) plus the frame-number grid as JSON. Default false.")]
    contact_sheet: Option<bool>,
    #[schemars(description = "Which image of each frame: \"color\" (default), \"depth\", \"normal\" or \"object_id\" (pass images from render passes).")]
    pass: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ProbeSceneArgs {
    #[schemars(description = "Path to a TOML scene file. Exactly one of scene_path / scene_toml is required.")]
    scene_path: Option<String>,
    #[schemars(description = "Inline TOML scene text. Exactly one of scene_path / scene_toml is required.")]
    scene_toml: Option<String>,
    #[schemars(description = "Frames to measure: a list of frame numbers or a spec string (N, A-B, first, last, all, every:N; comma-separated). At most 64.")]
    frames: crate::feedback::FrameSelection,
    #[schemars(description = "Frame width in pixels. Default: the scene's width (or the render_dir frames' width).")]
    width: Option<u32>,
    #[schemars(description = "Frame height in pixels. Default: the scene's height.")]
    height: Option<u32>,
    #[schemars(description = "Render the measured frames here. Default renders/probe-<scene name>. Exclusive with render_dir.")]
    out_dir: Option<String>,
    #[schemars(description = "Measure the frames of this existing render instead of rendering them (geometry is still recomputed; with visibility it must hold the object_id pass and legend).")]
    render_dir: Option<String>,
    #[schemars(description = "Add exact visible_pixels, visible_box, coverage_pixels (the object alone) and occluded_fraction per object from the object_id pass. Default false.")]
    visibility: Option<bool>,
    #[schemars(description = "Luminance histogram bins, 1..=256. Default 32.")]
    histogram_bins: Option<u32>,
    #[schemars(description = "A pixel is clipped at black when R, G, B are all <= this (0..=254). Default 0.")]
    clip_black: Option<u8>,
    #[schemars(description = "A pixel is clipped at white when R, G, B are all >= this. Default 255.")]
    clip_white: Option<u8>,
}

/// One inline shader patch for `render_scene` (loop 11): the same
/// three fields as the `[shader-patch]` TOML table.
#[derive(Debug, Deserialize, JsonSchema)]
struct ShaderPatchArgs {
    /// Hook name: "toon.fragment_color", "flat.fragment_color", or "post.color".
    #[schemars(description = "Hook name: \"toon.fragment_color\", \"flat.fragment_color\", or \"post.color\".")]
    hook: String,
    /// WGSL snippet: straight-line statements assigning to `color`.
    #[schemars(description = "WGSL snippet: straight-line statements assigning to `color`; see docs/mechanisms.md (Shader patches).")]
    code: String,
    /// Declared uniforms: name -> scalar f32 value (max 8).
    #[schemars(description = "Declared uniforms: name -> scalar f32 value (max 8).")]
    uniforms: Option<std::collections::BTreeMap<String, serde_json::Value>>,
}

/// Arguments for `validate_shader_patch` (loop 11).
#[derive(Debug, Deserialize, JsonSchema)]
struct ValidateShaderPatchArgs {
    /// Hook name: "toon.fragment_color", "flat.fragment_color", or "post.color".
    #[schemars(description = "Hook name: \"toon.fragment_color\", \"flat.fragment_color\", or \"post.color\".")]
    hook: String,
    /// WGSL snippet to validate.
    #[schemars(description = "WGSL snippet to validate.")]
    code: String,
    /// Declared uniforms: name -> scalar f32 value (max 8).
    #[schemars(description = "Declared uniforms: name -> scalar f32 value (max 8).")]
    uniforms: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    /// Scene style the patch will render under (hook/style check).
    #[schemars(description = "Scene style the patch will render under (for the hook/style check). Default: the hook's own style for material hooks, \"pbr\" for post.color.")]
    style: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct CheckDeterminismArgs {
    /// Path to a TOML scene file.
    #[schemars(description = "Path to a TOML scene file (e.g. \"scenes/orbit.toml\"). Exactly one of scene_path / scene_toml is required.")]
    scene_path: Option<String>,
    /// Inline TOML scene text.
    #[schemars(description = "Inline TOML scene text. Exactly one of scene_path / scene_toml is required.")]
    scene_toml: Option<String>,
    /// Frames to render in each run; default is the scene's duration_frames.
    #[schemars(description = "Frames to render in each of the two runs. Default: the scene's duration_frames. Max 600.")]
    frames: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct BakeSceneArgs {
    #[schemars(description = "Path to a TOML scene file (e.g. \"scenes/room-bounce-probe.toml\"). Exactly one of scene_path / scene_toml is required.")]
    scene_path: Option<String>,
    #[schemars(description = "Inline TOML scene text. Exactly one of scene_path / scene_toml is required.")]
    scene_toml: Option<String>,
    #[schemars(description = "Re-bake even when the cache holds this key (default false).")]
    force: Option<bool>,
}

/// Arguments shared by `describe_scene` and `validate_scene`: exactly
/// one scene source, no render parameters (neither tool renders).
#[derive(Debug, Deserialize, JsonSchema)]
struct DescribeSceneArgs {
    /// Path to a TOML scene file, relative to the server working directory.
    #[schemars(description = "Path to a TOML scene file (e.g. \"scenes/orbit.toml\"). Exactly one of scene_path / scene_toml is required.")]
    scene_path: Option<String>,
    /// Inline TOML scene text.
    #[schemars(description = "Inline TOML scene text. Exactly one of scene_path / scene_toml is required.")]
    scene_toml: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FinishVideoArgs {
    /// Directory of frame_XXXXXX.png files, contiguous from frame 0.
    #[schemars(description = "Directory of frame_XXXXXX.png files (e.g. \"renders/mcp-orbit\"). Every frame 0..N-1 of the render must be present (several render_scene calls may have filled it).")]
    renders_dir: String,
    /// Output MP4 path (created/overwritten).
    #[schemars(description = "Output MP4 path (created/overwritten), e.g. \"renders/orbit.mp4\".")]
    out: String,
    /// Frames per second: an integer or "NUM/DEN". Default: the
    /// manifest's fps, else 24.
    #[schemars(description = "Frames per second: an integer (24) or a \"NUM/DEN\" string (\"30000/1001\"). Default: the render manifest's fps (the scene's fps), else 24. A value contradicting the manifest wins, with a warning.")]
    fps: Option<FpsArg>,
    /// Mix in the film's lavfi audio bed (brown noise + C-major pad) as AAC.
    #[schemars(description = "Mix in the film's ffmpeg-lavfi audio bed (brown noise + soft C-major pad) as AAC. Default: false. Mutually exclusive with an audio file.")]
    audio_bed: Option<bool>,
    #[schemars(description = "Video codec: h264 | h265 | vp9 | prores. Overrides [output.video] codec.")]
    codec: Option<String>,
    #[schemars(description = "Constant rate factor: h264/h265 0-51, vp9 0-63 (not prores).")]
    crf: Option<u32>,
    #[schemars(description = "x264/x265 preset: ultrafast ... veryslow (h264/h265 only).")]
    preset: Option<String>,
    #[schemars(description = "Pixel format; allowed set depends on the codec (alpha: vp9 yuva420p, prores yuva444p10le).")]
    pix_fmt: Option<String>,
    #[schemars(description = "ProRes profile: proxy | lt | standard | hq | 4444 | 4444xq.")]
    profile: Option<String>,
    #[schemars(description = "Container: mp4 | mov | mkv | webm; must match the out extension. Default: the extension.")]
    container: Option<String>,
    #[schemars(description = "Audio file to mux (padded with silence / trimmed to the video duration). Overrides [output.video] audio.")]
    audio: Option<String>,
    #[schemars(description = "Audio bitrate in kbit/s (32-512, default 192).")]
    audio_bitrate: Option<u32>,
    #[schemars(description = "Do not mux the [output.video] audio file for this call. Default: false.")]
    no_audio: Option<bool>,
}

/// `fps` argument: a number or a `"NUM/DEN"` string.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
enum FpsArg {
    Int(u32),
    Text(String),
}

#[derive(Debug, Deserialize, JsonSchema)]
struct SaveSceneArgs {
    /// Scene file name (without .toml): letters, digits, '-' or '_' only.
    #[schemars(description = "Scene file name without .toml (letters, digits, '-' or '_' only). Saved as scenes/<name>.toml.")]
    name: String,
    /// Full TOML scene text (validated with the CLI's own loader first).
    #[schemars(description = "Full TOML scene text. Validated with the CLI's own loader before anything is written.")]
    scene_toml: String,
    /// Replace scenes/<name>.toml if it already exists. Default: false.
    #[schemars(description = "Replace scenes/<name>.toml if it already exists. Default: false (refuses to overwrite).")]
    overwrite: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ListMechanismsArgs {
    /// Filter by kind: style, style-params, light, fog, environment,
    /// timeline, kit, gltf, determinism, mcp-tool, reserved, scene,
    /// material, water. Omit for all.
    #[schemars(description = "Filter by kind: style, style-params, light, fog, environment, timeline, kit, gltf, determinism, mcp-tool, reserved, scene, material, water. Omit for all kinds.")]
    kind: Option<String>,
    /// Filter by status: stable or reserved. Omit for all.
    #[schemars(description = "Filter by status: \"stable\" (implemented) or \"reserved\" (a slot for future work). Omit for all.")]
    status: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct DescribeMechanismArgs {
    /// Mechanism name, e.g. "style.toon". See list_mechanisms.
    #[schemars(description = "Mechanism name, e.g. \"style.toon\". See list_mechanisms for the full list.")]
    name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct GetRenderManifestArgs {
    /// Render directory holding manifest.json + frame_*.png files.
    #[schemars(description = "Render directory holding manifest.json and frame_*.png files (e.g. \"renders/mcp-orbit\").")]
    renders_dir: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct GetSceneSchemaArgs {
    /// Top-level table name as written in TOML; omit for the whole file.
    #[schemars(description = "Top-level table name as written in TOML (e.g. \"entity\", \"light\", \"post\", \"motion-blur\"). Omit for the whole scene file.")]
    table: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct RenderDemoArgs {
    /// Style pack name ("pbr" | "toon").
    #[schemars(description = "Style pack name: \"pbr\" or \"toon\". Default: \"pbr\".")]
    style: Option<String>,
    /// Frames to render; default 24.
    #[schemars(description = "Frames to render (after pre-roll). Default: 24. Max 600.")]
    frames: Option<u32>,
    /// Output directory for frame_XXXXXX.png files.
    #[schemars(description = "Output directory for frame_XXXXXX.png files. Default: renders/mcp-demo-<style>.")]
    out_dir: Option<String>,
    /// Frame width in pixels; default 640.
    #[schemars(description = "Frame width in pixels. Default: 640.")]
    width: Option<u32>,
    /// Frame height in pixels; default 360.
    #[schemars(description = "Frame height in pixels. Default: 360.")]
    height: Option<u32>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// WP-E: one model for `describe_scene`: file, pose, parent, the clips
/// (name, index, duration in seconds, animated node count, whether it
/// drives morph weights), the scene nodes (name, parent, joint, mesh),
/// the morph targets per mesh node, the `[[animation]]` entries and the
/// pose-track modes. The names are exactly what `[[animation]] clip`,
/// `bones`, `parent = "<model>/<node>"` and the `entity.<model>.clip.*`,
/// `.morph.*`, `.bone.*` param addresses take.
fn describe_model(m: &crate::gltf_spike::GltfModelEntity, parsed: &ParsedScene) -> serde_json::Value {
    let rig = &m.model.rig;
    let clips: Vec<_> = rig
        .clips
        .iter()
        .enumerate()
        .map(|(i, c)| {
            json!({
                "index": i,
                "name": c.name,
                "duration_s": c.duration,
                "animated_nodes": c.transform_nodes.len(),
                "morph_weights": !c.weight_nodes.is_empty(),
            })
        })
        .collect();
    let nodes: Vec<_> = rig
        .nodes
        .iter()
        .filter(|n| n.in_scene)
        .map(|n| {
            json!({
                "name": n.name,
                "parent": n.parent.map(|p| rig.nodes[p].name.clone()),
                "joint": n.joint,
                "mesh": n.mesh.is_some(),
            })
        })
        .collect();
    let morphs: Vec<_> = rig
        .morph_meshes
        .iter()
        .map(|mm| {
            json!({
                "node": mm.node_name,
                "node_index": mm.node,
                "count": mm.count,
                "names": mm.names,
                "default_weights": mm.default_weights,
            })
        })
        .collect();
    let animations: Vec<_> = parsed
        .animations
        .iter()
        .filter(|a| a.target == m.name)
        .map(|a| {
            json!({
                "clip": a.clip_name,
                "clip_index": a.clip_index,
                "mode": format!("{:?}", a.mode).to_lowercase(),
                "speed": a.speed,
                "weight": a.weight,
                "start_frame": a.start_frame,
                "time_offset": a.time_offset,
                "fade_in": a.window.map(|w| w.fade_in),
                "stop_frame": a.window.and_then(|w| w.stop),
                "fade_out": a.window.map(|w| w.fade_out),
                "bones": a.bones,
                "exclude_bones": a.exclude_bones,
                "weight_track": a.weight_track.as_ref().map(|t| t.name.clone()),
                "speed_track": a.speed_clock.is_some(),
                "time_track": a.time_track.as_ref().map(|t| t.name.clone()),
            })
        })
        .collect();
    // WP-I1: the file's materials, as `[entity.material.per_material]`
    // keys address them, with the overrides each one ends up with.
    let materials: Vec<_> = m
        .model
        .materials
        .iter()
        .enumerate()
        .map(|(i, mat)| {
            let over = m.material.for_material(Some(i));
            json!({
                "index": i,
                "key": mat.name.clone().unwrap_or_else(|| format!("#{i}")),
                "name": mat.name,
                "base_color_texture": mat.base_color_texture,
                "metallic_roughness_texture": mat.metallic_roughness_texture,
                "normal_texture": mat.normal_texture,
                "emissive_texture": mat.emissive_texture,
                "occlusion_texture": mat.occlusion_texture,
                "overrides": if over.is_empty() { serde_json::Value::Null } else { over.describe() },
            })
        })
        .collect();
    json!({
        "name": m.name,
        "model": m.model.path,
        "materials": materials,
        "uses_default_material": m.model.uses_default_material,
        "material_tracks": m.material.animated,
        "position": m.position,
        "scale": m.scale,
        "rotation_euler_deg": m.rotation_euler_deg,
        "parent": m.parent,
        "clips": clips,
        "nodes": nodes,
        "morph_targets": morphs,
        "animations": animations,
        "bone_mode": if m.bone_add == Some(true) { "add" } else { "override" },
        "morph_mode": if m.morph_add == Some(true) { "add" } else { "override" },
        "attached": parsed
            .rig
            .attachments
            .iter()
            .filter(|a| a.model == m.name)
            .map(|a| json!({"node": a.node, "child": match &a.child {
                crate::rig::AttachChild::Shape(n) => json!({"entity": n}),
                crate::rig::AttachChild::Model(n) => json!({"model": n}),
            }}))
            .collect::<Vec<_>>(),
        // WP-J1: spring-bone chains on this model.
        "springs": parsed
            .rig
            .springs
            .iter()
            .filter(|s| s.model == m.name)
            .map(|s| json!({
                "joints": s.joints,
                "simulated": s.simulated(),
                "tip": s.joints.last(),
                "stiffness": s.stiffness,
                "damping": s.damping,
                "gravity": s.gravity,
                "gravity_dir": s.gravity_dir.to_array(),
                "radius": s.radius,
                "colliders": s.colliders.iter().map(|c| json!({
                    "model": c.model,
                    "node": c.node,
                    "offset": c.offset.to_array(),
                    "radius": c.radius,
                    "kind": if c.tail.is_some() { "capsule" } else { "sphere" },
                    "tail": c.tail.map(|t| t.to_array()),
                })).collect::<Vec<_>>(),
                "wind": s.wind.to_array(),
                "wind_turbulence": s.wind_turbulence,
                "wind_frequency": s.wind_frequency,
                "wind_seed": s.wind_seed,
                "substep_hz": crate::spring::SUBSTEP_HZ,
            }))
            .collect::<Vec<_>>(),
    })
}

/// Structured summary of a parsed scene, for `describe_scene`. Pure
/// reporting on the already-validated scene — no rendering, no I/O.
fn describe_parsed(parsed: &ParsedScene, label: &str) -> serde_json::Value {
    let entities: Vec<_> = parsed
        .entities
        .iter()
        .map(|e| {
            json!({
                "name": e.name,
                "shape": shape_name(e.shape),
                "size": e.size,
                "position": e.position,
                "color": e.color,
                "scale": e.scale,
                "rotation_euler_deg": e.rotation_euler_deg,
                // Hierarchy: the parent's name (null at the top level).
                // position / rotation / scale are then local to it.
                "parent": e.parent,
                // New shapes: the built mesh's vertex / triangle counts
                // and whether it is closed (null for cube / sphere /
                // disc / plane).
                "geometry": e.geometry.as_ref().map(|g| {
                    let (vertices, triangles) = crate::geometry::counts(&g.mesh);
                    json!({"vertices": vertices, "triangles": triangles, "closed": g.closed})
                }),
                // Texture input: `[entity.material.maps]` (null when
                // the entity has no image maps).
                "maps": crate::texture::describe_maps(e.material.maps.as_deref()),
                // Height-driven relief (null when neither table is set).
                "relief": crate::relief::describe(e.material.parallax.as_ref(), e.material.displacement.as_ref()),
                // WP-B2: the StandardMaterial scalars set on this
                // entity (null when none is set).
                "standard_material": e.material.standard.describe(),
            })
        })
        .collect();
    let lights: Vec<_> = parsed
        .lights
        .iter()
        .map(|l| {
            let mut j = json!({
                "kind": l.kind.name(),
                "position": l.position,
                "direction": l.direction,
                "intensity": l.intensity,
                "shadows": l.shadows,
                "volumetric": l.volumetric,
                "extras": crate::many_lights::describe(&l.extras),
                // Point / spot range (null = Bevy default 20 m) and the
                // spot cone in degrees (null on other kinds).
                "range": l.range,
                "inner_angle": l.inner_angle,
                "outer_angle": l.outer_angle,
                // `[light.cookie]` (null = no cookie).
                "cookie": crate::cookie::describe(l.cookie.as_deref(), l.kind == LightKind::Directional),
            });
            // `[[light]] name`: only when set, so unnamed lights
            // describe exactly as before.
            if let Some(name) = &l.name {
                j["name"] = json!(name);
            }
            // WP-B3 per-light keys: only when set.
            if let Some([w, h]) = l.rect_size {
                j["width"] = json!(w);
                j["height"] = json!(h);
            }
            if l.contact_shadows {
                j["contact_shadows"] = json!(true);
            }
            match l.soft_shadows {
                crate::scene_file::SoftShadows::Off => {}
                crate::scene_file::SoftShadows::On => j["soft_shadows"] = json!(true),
                crate::scene_file::SoftShadows::Size(v) => j["soft_shadow_size"] = json!(v),
            }
            if let Some([a, i]) = l.sun_disk {
                j["sun_disk_angle"] = json!(a);
                j["sun_disk_intensity"] = json!(i);
            }
            j
        })
        .collect();
    let tracks: Vec<_> = parsed
        .timeline
        .tracks
        .iter()
        .map(|t| {
            let mut j = json!({
                "name": t.name,
                "kind": track_kind_name(t.kind),
                "target": t.target,
                "keyframes": t.keyframes.iter().map(|k| json!({
                    "frame": k.frame,
                    "value": track_value_json(k.value),
                    "easing": easing_name(k.easing),
                })).collect::<Vec<_>>(),
            });
            // Only non-default extras are added, so existing scenes
            // describe exactly as before.
            if t.interpolation != Interpolation::Linear {
                j["interpolation"] = json!(t.interpolation.name());
            }
            if let Some(n) = &t.noise {
                j["noise"] = json!({
                    "amplitude": n.amplitude,
                    "frequency_hz": n.frequency,
                    "seed": n.seed,
                    "octaves": n.octaves,
                });
            }
            if let Some(b) = parsed.params.iter().find(|b| b.track == t.name) {
                j["param"] = json!({
                    "address": b.address,
                    "type": b.ty.name(),
                    "note": "keyframe values are stored as resolved: colours in linear RGB 0..1, uniform scale expanded to [x, y, z]",
                });
            }
            j
        })
        .collect();
    let cuts: Vec<_> = parsed
        .timeline
        .cuts
        .iter()
        .map(|c| json!({ "frame": c.frame, "camera": c.camera_track_name }))
        .collect();
    let environment = match &parsed.environment {
        None => serde_json::Value::Null,
        Some(env) => json!({
            "sky": env.sky,
            "sun_position": env.sun_position,
            "sun_intensity_scale": env.sun_intensity_scale,
            "sun_light_color": env.sun_light_color,
            "fog_density": env.fog_density,
            "ambient_brightness": env.ambient_brightness,
            "sun_disc_color": env.sun_disc_color,
            "sun_disc_radius": env.sun_disc_radius,
        }),
    };
    // Loop 9 `[volumetrics]`: null when the table is absent/disabled
    // — same shape as `environment` above.
    let volumetrics = match &parsed.volumetrics {
        None => serde_json::Value::Null,
        Some(v) => json!({
            "density": v.density,
            "color": v.color,
            "absorption": v.absorption,
            "scattering": v.scattering,
            "scattering_asymmetry": v.scattering_asymmetry,
            "light_tint": v.light_tint,
            "light_intensity": v.light_intensity,
            "ambient_color": v.ambient_color,
            "ambient_intensity": v.ambient_intensity,
            "step_count": v.step_count,
            "jitter": v.jitter,
            "center": v.center,
            "size": v.size,
            "density_noise": v.density_noise.as_ref().map(crate::fog_noise::describe),
        }),
    };
    // Loop 7 `[post]`: tonemapping name + bloom on/off with its knobs
    // (null when bloom is off — same shape as `environment` above).
    // Loop 9 adds the cheap wins in the same shape: strength knobs are
    // null when off, auto-exposure is null unless enabled.
    let post = json!({
        "tonemapping": tonemapping_name(parsed.post.tonemapping),
        "bloom": match &parsed.post.bloom {
            None => serde_json::Value::Null,
            Some(b) => json!({
                "intensity": b.intensity,
                "low_frequency_boost": b.low_frequency_boost,
                "low_frequency_boost_curvature": b.low_frequency_boost_curvature,
                "high_pass_frequency": b.high_pass_frequency,
                "threshold": b.threshold,
                "threshold_softness": b.threshold_softness,
                "scale": b.scale,
                "composite": match b.composite {
                    BloomComposite::EnergyConserving => "energy-conserving",
                    BloomComposite::Additive => "additive",
                },
            }),
        },
        "vignette": match &parsed.post.vignette {
            None => serde_json::Value::Null,
            Some(v) => json!({
                "strength": v.strength,
                "radius": v.radius,
                "smoothness": v.smoothness,
                "roundness": v.roundness,
            }),
        },
        "chromatic_aberration": match &parsed.post.chromatic_aberration {
            None => serde_json::Value::Null,
            Some(c) => json!({ "strength": c.strength }),
        },
        "film_grain": match &parsed.post.film_grain {
            None => serde_json::Value::Null,
            Some(g) => json!({ "strength": g.strength, "seed": g.seed }),
        },
        "auto_exposure": match &parsed.post.auto_exposure {
            None => serde_json::Value::Null,
            Some(a) => json!({ "target": a.target, "speed": a.speed }),
        },
        // WP-B1: Bevy LensDistortion knobs (null when off).
        "lens_distortion": match &parsed.post.lens_distortion {
            None => serde_json::Value::Null,
            Some(l) => json!({
                "intensity": l.intensity,
                "scale": l.scale,
                "multiplier": l.multiplier,
                "center": l.center,
                "edge_curvature": l.edge_curvature,
            }),
        },
    });
    // WP-B1 `[color-grading]`: Bevy ColorGrading as resolved (hue
    // normalised to [0, 2 pi)); null when the table is absent.
    let section = |s: &bevy::render::view::ColorGradingSection| json!({
        "saturation": s.saturation,
        "contrast": s.contrast,
        "gamma": s.gamma,
        "gain": s.gain,
        "lift": s.lift,
    });
    let color_grading = match &parsed.post.color_grading {
        None => serde_json::Value::Null,
        Some(g) => json!({
            "exposure": g.global.exposure,
            "temperature": g.global.temperature,
            "tint": g.global.tint,
            "hue": g.global.hue,
            "post_saturation": g.global.post_saturation,
            "midtones_range": [g.global.midtones_range.start, g.global.midtones_range.end],
            "shadows": section(&g.shadows),
            "midtones": section(&g.midtones),
            "highlights": section(&g.highlights),
        }),
    };
    // Loop 9 `[ao]`: enabled + knobs (null when AO is off — same
    // shape as `bloom` above). `Custom` can never come out of the
    // scene loader (resolve_ao only produces the four named levels),
    // but the match stays exhaustive.
    let ao = match parsed.ao.ssao_component() {
        None => serde_json::Value::Null,
        Some(_) => json!({
            "enabled": true,
            "quality": match parsed.ao.quality {
                ScreenSpaceAmbientOcclusionQualityLevel::Low => "low",
                ScreenSpaceAmbientOcclusionQualityLevel::Medium => "medium",
                ScreenSpaceAmbientOcclusionQualityLevel::High => "high",
                ScreenSpaceAmbientOcclusionQualityLevel::Ultra => "ultra",
                ScreenSpaceAmbientOcclusionQualityLevel::Custom { .. } => "custom",
            },
            "radius": parsed.ao.radius,
            "thickness": parsed.ao.thickness,
        }),
    };
    // Loop 9 `[gi]`: mode + intensity (null when the table is
    // absent — same shape as `environment` above).
    let gi = match &parsed.gi {
        None => serde_json::Value::Null,
        Some(g) => json!({
            "mode": g.mode,
            "intensity": g.intensity,
        }),
    };
    // Loop 10 `[dof]` / `[motion-blur]` / `[aa]`: knobs (null when
    // off — same shape as `ao` above).
    let dof = match parsed.dof.dof_component() {
        None => serde_json::Value::Null,
        Some(_) => json!({
            "enabled": true,
            "mode": match parsed.dof.mode {
                bevy::post_process::dof::DepthOfFieldMode::Gaussian => "gaussian",
                bevy::post_process::dof::DepthOfFieldMode::Bokeh => "bokeh",
            },
            "focal_distance": parsed.dof.focal_distance,
            "aperture_f_stops": parsed.dof.aperture_f_stops,
            "sensor_height": parsed.dof.sensor_height,
            "max_circle_of_confusion_diameter": parsed.dof.max_circle_of_confusion_diameter,
            // WP-G: null = Bevy's default (infinity).
            "max_depth": parsed.dof.max_depth.is_finite().then_some(parsed.dof.max_depth),
        }),
    };
    let motion_blur = match parsed.motion_blur.motion_blur_component() {
        None => serde_json::Value::Null,
        Some(_) => json!({
            "enabled": true,
            "shutter_angle": parsed.motion_blur.shutter_angle,
            "samples": parsed.motion_blur.samples,
        }),
    };
    let aa = match (parsed.aa.msaa, &parsed.aa.fxaa, &parsed.aa.smaa, &parsed.aa.cas) {
        (None, None, None, None) => serde_json::Value::Null,
        (msaa, fxaa, smaa, cas) => json!({
            // WP-B1: contrast adaptive sharpening (null when off).
            "sharpening": cas.as_ref().map(|c| json!({
                "strength": c.sharpening_strength,
                "denoise": c.denoise,
            })),
            "msaa": msaa.map(|m| m.samples()),
            "fxaa": fxaa.as_ref().map(|fx| json!({
                "enabled": fx.enabled,
                "sensitivity": fx.edge_threshold.get_str().to_lowercase(),
            })),
            "smaa": smaa.as_ref().map(|sm| json!({
                "preset": match sm.preset {
                    bevy::anti_alias::smaa::SmaaPreset::Low => "low",
                    bevy::anti_alias::smaa::SmaaPreset::Medium => "medium",
                    bevy::anti_alias::smaa::SmaaPreset::High => "high",
                    bevy::anti_alias::smaa::SmaaPreset::Ultra => "ultra",
                },
            })),
        }),
    };
    // Loop 10 `[water]`: the whole resolved table (null when the
    // table is absent/disabled — same shape as `volumetrics` above).
    let water = match &parsed.water {
        None => serde_json::Value::Null,
        Some(w) => json!({
            "center": w.center,
            "size": w.size,
            "segments": w.segments,
            "color": w.color,
            "roughness": w.roughness,
            "transmission": w.transmission,
            "thickness": w.thickness,
            "ior": w.ior,
            "attenuation_color": w.attenuation_color,
            "attenuation_distance": w.attenuation_distance,
            "wave_amplitude": w.wave_amplitude,
            "wave_length": w.wave_length,
            "wave_speed": w.wave_speed,
            "wave_direction": w.wave_direction,
        }),
    };
    // Loop 10 `[sky]`: resolved settings (null when the table is
    // absent — same shape as `environment` above).
    let sky = match &parsed.sky {
        None => serde_json::Value::Null,
        Some(s) => json!({
            "zenith": s.zenith,
            "horizon": s.horizon,
            "sun_glow": s.sun_glow,
            "clouds": s.clouds,
            "cloud_seed": s.cloud_seed,
            "cloud_scale": s.cloud_scale,
            "cloud_octaves": s.cloud_octaves,
            "cloud_color": s.cloud_color,
        }),
    };
    // Loop 10 particles: one entry per emitter (empty when the scene
    // has none). The particle entities themselves appear in
    // `entities` under `{name}#p{global}`.
    let particles: Vec<_> = parsed
        .particles
        .iter()
        .map(|em| {
            json!({
                "name": em.name,
                "effect": match em.effect {
                    ParticleEffect::Rain => "rain",
                    ParticleEffect::Snow => "snow",
                    ParticleEffect::Smoke => "smoke",
                    ParticleEffect::Fire => "fire",
                    ParticleEffect::Dust => "dust",
                    ParticleEffect::Speedlines => "speedlines",
                },
                "origin": em.origin,
                "yaw_deg": em.yaw_deg,
                "count": em.count,
                "seed": em.seed,
                "area": em.area,
                "height": em.height,
                "speed": em.speed,
                "base_size": em.base_size,
                "size_scale": em.size_scale,
                "first_index": em.first_index,
            })
        })
        .collect();
    // Loop 10 heightmaps: one entry per terrain (empty when the scene
    // has none).
    let heightmaps: Vec<_> = parsed
        .heightmaps
        .iter()
        .map(|h| {
            json!({
                "name": h.name,
                "position": h.position,
                "size": h.size,
                "scale": h.scale,
                "rotation_euler_deg": h.rotation_euler_deg,
                "color": h.color,
                "seed": h.seed,
                "noise_scale": h.noise_scale,
                "noise_octaves": h.noise_octaves,
                "amplitude": h.amplitude,
                "resolution": h.resolution,
            })
        })
        .collect();
    // Loop 11 `[shader-patch]`: null when the table is absent — same
    // shape as `environment` above.
    let shader_patch = match &parsed.shader_patch {
        None => serde_json::Value::Null,
        Some(p) => json!({
            "hook": p.hook.name(),
            "uniforms": p
                .uniforms
                .iter()
                .map(|(n, v)| json!({"name": n, "value": v}))
                .collect::<Vec<_>>(),
        }),
    };
    // Loop 12 `[audio]`: null when the table is absent — same shape
    // as `environment` above. Clips carry their resolved mode and
    // volume; triggers carry the declared tick/volume/pan and the
    // source kind (the geometry-computed pan/distance live in the
    // headless trigger log, not here — `describe_scene` never
    // renders).
    let audio = match &parsed.audio {
        None => serde_json::Value::Null,
        Some(a) => json!({
            "global_volume": a.global_volume,
            "listener_gap": a.listener_gap,
            "clips": a
                .clips
                .iter()
                .map(|c| json!({
                    "name": c.name,
                    "file": c.file,
                    "mode": c.mode.name(),
                    "volume": c.volume,
                }))
                .collect::<Vec<_>>(),
            "triggers": a
                .triggers
                .iter()
                .map(|t| json!({
                    "clip": t.clip,
                    "tick": t.tick,
                    "volume": t.volume,
                    "pan": t.pan,
                    "source": match &t.source {
                        None => serde_json::Value::Null,
                        Some(crate::audio::TriggerSource::Fixed(p)) =>
                            json!({"at": p}),
                        Some(crate::audio::TriggerSource::Entity(n)) =>
                            json!({"entity": n}),
                    },
                }))
                .collect::<Vec<_>>(),
        }),
    };
    let mut out = json!({
        "scene": label,
        "name": parsed.name,
        "style": parsed.style_name,
        "duration_frames": parsed.duration_frames,
        "width": parsed.width,
        "height": parsed.height,
        // `fps` (default [24, 1]) and the resolved `[output]` table
        // (defaults when absent), as recorded in manifest.json.
        "fps": [parsed.fps.num, parsed.fps.den],
        "output": parsed.output.record(),
        "entities": entities,
        "lights": lights,
        "tracks": tracks,
        "cuts": cuts,
        // `[[camera]]`: projection, effective vertical fov, lens,
        // near / far, roll, and the camera active from each cut on
        // (a default perspective camera when the table is absent).
        "camera": crate::scene_camera::describe(&parsed.cameras, &parsed.timeline),
        "environment": environment,
        "gi": gi,
        "sky": sky,
        "particles": particles,
        "emitters": parsed.sim_emitters.iter().map(crate::particle_sim::describe).collect::<Vec<_>>(),
        "lighting": parsed.lighting.as_ref().map(crate::many_lights::describe_lighting),
        "heightmaps": heightmaps,
        "volumetrics": volumetrics,
        "water": water,
        "post": post,
        "color_grading": color_grading,
        "ao": ao,
        "dof": dof,
        "motion_blur": motion_blur,
        "aa": aa,
        "shader_patch": shader_patch,
        "audio": audio,
        "counts": {
            "entities": parsed.entities.len(),
            "lights": parsed.lights.len(),
            "tracks": parsed.timeline.tracks.len(),
            "cuts": parsed.timeline.cuts.len(),
            "particles": parsed.particles.len(),
            "emitters": parsed.sim_emitters.len(),
            "heightmaps": parsed.heightmaps.len(),
        },
    });
    // WP-B3 `[shadows]` / `[skybox]` / `[atmosphere]`: only when set,
    // so every other scene describes exactly as before.
    if parsed.shadows != crate::scene_file::ShadowSettings::default() {
        out["shadows"] = json!({
            "filter": parsed.shadows.filter.map(|f| match f {
                crate::scene_file::ShadowFilter::Hardware2x2 => "hardware_2x2",
                crate::scene_file::ShadowFilter::Gaussian => "gaussian",
            }),
            "contact": parsed.shadows.contact.map(|c| json!({
                "steps": c.steps,
                "thickness": c.thickness,
                "length": c.length,
            })),
        });
    }
    if let Some(sb) = &parsed.skybox {
        out["skybox"] = json!({
            "path": sb.resolved.display().to_string(),
            "face_size": sb.cubemap.face_size,
            "brightness": sb.brightness,
            "rotation": sb.rotation_deg,
            "environment_intensity": sb.environment_intensity,
        });
    }
    // WP-E: glTF models with what a scene can address in them (clips
    // with durations, nodes / bones, morph targets), the [[animation]]
    // entries and the node attachments. Only when the scene has models.
    if !parsed.models.is_empty() {
        out["models"] = serde_json::Value::Array(parsed.models.iter().map(|m| describe_model(m, parsed)).collect());
    }
    // WP-H2 `[entity.light]`: only when an entity carries a light.
    if !parsed.entity_lights.is_empty() {
        out["entity_lights"] = serde_json::Value::Array(
            parsed.entity_lights.iter().map(crate::scene_file::entity_light_describe).collect(),
        );
    }
    // WP-B4 `[transparency]`: only when set.
    if parsed.transparency != crate::scene_file::TransparencySettings::default() {
        out["transparency"] = parsed.transparency.describe();
    }
    // WP-D1 `[entity.reflector]`: only when a scene has one.
    if !parsed.reflectors.is_empty() {
        out["reflectors"] = serde_json::Value::Array(
            parsed
                .reflectors
                .iter()
                .map(|r| {
                    json!({
                        "entity": r.entity,
                        "strength": r.knobs.strength,
                        "blur": r.knobs.blur,
                        "tint_linear": r.knobs.tint,
                        "fresnel": r.knobs.fresnel,
                        "distortion": r.knobs.distortion,
                        "resolution_scale": r.resolution_scale,
                        "exclude": r.exclude,
                        "blur_stretch": r.knobs.blur_stretch,
                        "blur_from_roughness": r.blur_from_roughness,
                        "volumetrics": r.volumetrics,
                    })
                })
                .collect(),
        );
    }
    if let Some(a) = &parsed.atmosphere {
        out["atmosphere"] = json!({
            "inner_radius": a.inner_radius,
            "outer_radius": a.outer_radius,
            "ground_albedo": a.ground_albedo,
            "density": a.density,
            "rendering": if a.raymarched { "raymarched" } else { "lut" },
            "sky_samples": a.sky_samples,
            "aerial_view_max_distance": a.aerial_view_max_distance,
            "environment": a.environment.map(|(i, size)| json!({"intensity": i, "size": size})),
        });
    }
    // WP-C `[[probe]]`: only when set.
    if !parsed.probes.is_empty() {
        out["probes"] = json!(parsed
            .probes
            .iter()
            .map(|p| json!({
                "name": p.name,
                "kind": p.kind.name(),
                "source": if p.bake.is_some() { "bake" } else { "file" },
                "position": p.position,
                "size": p.size,
                "rotation": p.rotation_deg,
                "falloff": p.falloff,
                "intensity": p.intensity,
                "resolution": (p.kind == crate::scene_file::ProbeKind::Irradiance).then_some(p.resolution),
                "bake": p.bake.map(|b| json!({"size": b.size, "frame": b.frame, "bounces": b.bounces})),
            }))
            .collect::<Vec<_>>());
    }
    let warnings = crate::scene_file::probe_warnings(parsed);
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    out
}

fn shape_name(shape: Shape) -> &'static str {
    shape.name()
}

fn track_kind_name(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Translation => "translation",
        TrackKind::RotationEuler => "rotation_euler",
        TrackKind::CameraPosition => "camera_position",
        TrackKind::CameraLookAt => "camera_look_at",
        TrackKind::Scalar => "scalar",
        TrackKind::Param => "param",
    }
}

fn easing_name(easing: Easing) -> String {
    easing.describe()
}

fn track_value_json(value: TrackValue) -> serde_json::Value {
    match value {
        TrackValue::Vec3(v) => json!([v.x, v.y, v.z]),
        TrackValue::Scalar(s) => json!(s),
        TrackValue::Bool(b) => json!(b),
    }
}

fn invalid_params(msg: String) -> McpError {
    McpError::invalid_params(msg, None)
}

fn text_json(value: serde_json::Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(value.to_string())])
}

/// An MCP image content block (base64 PNG). The encoding is rmcp's own
/// (`PromptMessage::new_image`, rmcp's default `base64` feature), so the
/// engine takes no direct base64 dependency. (Before WP8 adding one
/// changed the crate's metadata hash and with it a pixel of an existing
/// scene, film-shot2-village frame 5; `asset_order` has since made the
/// material draw order independent of the build, see that module.)
fn image_block(png: &[u8]) -> ContentBlock {
    rmcp::model::PromptMessage::new_image(rmcp::model::Role::User, png, "image/png", None, None).content
}

/// The validated feedback options of one `render_scene` call.
struct RenderFeedback {
    passes: Option<Vec<crate::passes::PassKind>>,
    depth_range: Option<(f32, f32)>,
    return_frames: Option<Vec<u32>>,
    max_edge: u32,
}

/// Validate `passes` / `depth_range` / `return_frames` / `max_edge`
/// before anything renders; every bad value is a -32602 error.
fn validate_render_feedback(
    passes: &Option<Vec<String>>,
    depth_range: &Option<Vec<f32>>,
    return_frames: &Option<crate::feedback::FrameSelection>,
    max_edge: Option<u32>,
    rendered: &[u32],
) -> Result<RenderFeedback, McpError> {
    let passes = match passes {
        None => None,
        Some(list) => Some(crate::passes::parse_pass_list(list).map_err(invalid_params)?),
    };
    let depth_range = match depth_range {
        None => None,
        Some(v) => {
            if v.len() != 2 {
                return Err(invalid_params(format!(
                    "depth_range must be [near, far], got {} values",
                    v.len()
                )));
            }
            if !passes
                .as_ref()
                .is_some_and(|l| l.contains(&crate::passes::PassKind::Depth))
            {
                return Err(invalid_params("depth_range needs \"depth\" in passes".to_string()));
            }
            Some(crate::passes::validate_depth_range(v[0], v[1]).map_err(invalid_params)?)
        }
    };
    if max_edge.is_some() && return_frames.is_none() {
        return Err(invalid_params("max_edge needs return_frames".to_string()));
    }
    let max_edge = crate::feedback::validate_max_edge(max_edge).map_err(invalid_params)?;
    let return_frames = match return_frames {
        None => None,
        Some(sel) => {
            let s = sel.select(rendered).map_err(invalid_params)?;
            crate::feedback::check_count(&s, crate::feedback::MAX_RETURN_FRAMES, "return_frames")
                .map_err(invalid_params)?;
            Some(s)
        }
    };
    Ok(RenderFeedback {
        passes,
        depth_range,
        return_frames,
        max_edge,
    })
}

/// One render job for the blocking thread: either a parsed scene file or
/// the demo scene in a named style.
enum RenderRequest {
    Scene(ParsedScene),
    Demo(String),
}

/// Synchronous render + hash collection. Runs on a `spawn_blocking` thread:
/// `run_unified` blocks until the Bevy app exits after the last frame.
/// A non-zero app exit (the 60 s watchdog) is a failed render, not a
/// hash list: the MCP server reports it as an internal error and stays
/// alive (the process is NOT exited — the watchdog only ends the render).
fn run_render_blocking(req: RenderRequest, cfg: RenderConfig) -> Result<Vec<String>, String> {
    // The frame numbers this call saves: the range (whole scene
    // without one) sampled by the stride — the same set `RenderJob`
    // saves.
    let (start, end) = cfg.frame_range.unwrap_or((0, cfg.frames.saturating_sub(1)));
    let saved: Vec<u32> = if cfg.frames == 0 {
        Vec::new()
    } else {
        (start..=end).step_by(cfg.stride.max(1) as usize).collect()
    };
    let out_dir = cfg.out_dir.clone();
    let exit = match req {
        RenderRequest::Scene(parsed) => {
            // Loop 12 (ui-state): the manifest records the scene's
            // declared seed — thread it from the parsed scene (the
            // call sites build the config before they own the scene).
            let mut cfg = cfg;
            cfg.seed = parsed.seed.map(|s| s.to_string());
            run_unified(cfg, SceneKind::SceneFile(parsed), None)
        }
        RenderRequest::Demo(style) => run_unified(cfg, SceneKind::Styled(style), None),
    };
    let code = app_exit_code(exit);
    if code != 0 {
        return Err(format!(
            "render exited with code {code} (a render watchdog fired — see the server stderr for the diagnostic)"
        ));
    }
    frame_hashes(&out_dir, &saved)
}

/// Raw-sample SHA-256 of each rendered frame — the same hash the CLI
/// prints with `--hash` (`save_captured_frames` hashes the samples it
/// encodes: RGBA8 for png8, big-endian u16 RGBA for png16, half RGBA
/// for exr; see `frame_format`).
fn frame_hashes(out_dir: &Path, frames: &[u32]) -> Result<Vec<String>, String> {
    let mut hashes = Vec::with_capacity(frames.len());
    for &i in frames {
        let path = crate::frame_format::find_colour_frame(out_dir, i);
        let hash = crate::frame_format::colour_file_raw_hash(&path)
            .map_err(|e| format!("{}: cannot read rendered frame: {e}", path.display()))?;
        hashes.push(hash);
    }
    Ok(hashes)
}

/// Resolve exactly one scene source into a parsed scene. The label is what
/// the result reports as the scene (file path, or the inline scene's name).
fn resolve_scene(
    scene_path: &Option<String>,
    scene_toml: &Option<String>,
) -> Result<(ParsedScene, String), McpError> {
    match (scene_path, scene_toml) {
        (Some(path), None) => {
            let parsed = load_scene_file(Path::new(path)).map_err(invalid_params)?;
            Ok((parsed, path.clone()))
        }
        (None, Some(text)) => {
            let parsed = parse_scene_text(text, "inline scene").map_err(invalid_params)?;
            let label = if parsed.name.is_empty() {
                "inline scene".to_string()
            } else {
                parsed.name.clone()
            };
            Ok((parsed, label))
        }
        (Some(_), Some(_)) => Err(invalid_params(
            "give exactly one of scene_path / scene_toml, not both".to_string(),
        )),
        (None, None) => Err(invalid_params(
            "give exactly one of scene_path / scene_toml".to_string(),
        )),
    }
}

fn validate_render_params(
    frames: u32,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<(), McpError> {
    if frames == 0 {
        return Err(invalid_params("frames must be >= 1".to_string()));
    }
    if frames > MAX_FRAMES {
        return Err(invalid_params(format!(
            "frames must be <= {MAX_FRAMES}, got {frames}"
        )));
    }
    if width == Some(0) || height == Some(0) {
        return Err(invalid_params("width and height must be >= 1".to_string()));
    }
    Ok(())
}

/// Convert MCP shader-patch uniform JSON (name -> number) to the
/// validator's `Vec<(String, f32)>`. A non-number value is a -32602
/// error naming the uniform — never a silent default.
fn shader_patch_uniforms_json(
    uniforms: &Option<std::collections::BTreeMap<String, serde_json::Value>>,
) -> Result<Vec<(String, f32)>, McpError> {
    let mut out = Vec::new();
    if let Some(map) = uniforms {
        for (name, value) in map {
            let v = match value {
                serde_json::Value::Number(n) => n.as_f64().map(|f| f as f32).ok_or_else(|| {
                    invalid_params(format!(
                        "shader patch uniform {name:?} must be a finite number, got {value}"
                    ))
                })?,
                _ => {
                    return Err(invalid_params(format!(
                        "shader patch uniform {name:?} must be a number, got {value}"
                    )));
                }
            };
            out.push((name.clone(), v));
        }
    }
    Ok(out)
}

/// Rebuild a second copy of a parsed scene for the second determinism
/// run. `ParsedScene` has no `Clone` impl (M4), but every field is
/// `Clone`, so this is a field-by-field copy of the already-validated
/// scene — no re-parsing, no re-validation.
fn clone_parsed(parsed: &ParsedScene) -> ParsedScene {    ParsedScene {
        name: parsed.name.clone(),
        style_name: parsed.style_name.clone(),
        duration_frames: parsed.duration_frames,
        width: parsed.width,
        height: parsed.height,
        fps: parsed.fps,
        output: parsed.output.clone(),
        entities: parsed.entities.clone(),
        models: parsed.models.clone(),
        lights: parsed.lights.clone(),
        timeline: parsed.timeline.clone(),
        // Item 2 (kit): ParsedScene gained the resolved environment
        // preset; it is Clone like every other field.
        environment: parsed.environment.clone(),
        // Loop 9: volumetric fog / light shafts (`[volumetrics]`);
        // Clone like every other field.
        volumetrics: parsed.volumetrics.clone(),
        // Loop 10: water surface (`[water]`); Clone like the rest.
        water: parsed.water.clone(),
        // Loop 7 (outlines): the resolved `[outline]` configuration.
        outline: parsed.outline.clone(),
        // Loop 7: post-processing settings (tonemapping + optional
        // Bloom) are Clone like every other field.
        post: parsed.post.clone(),
        // Loop 9: ambient-occlusion settings; Clone like the rest.
        ao: parsed.ao.clone(),
        // Loop 10: depth-of-field settings; Clone like the rest.
        dof: parsed.dof.clone(),
        // Loop 10: motion-blur settings; Clone like the rest.
        motion_blur: parsed.motion_blur.clone(),
        // Loop 10: anti-aliasing settings; Clone like the rest.
        aa: parsed.aa.clone(),
        // Loop 7: `[style-params]` overrides; Clone like the rest.
        style_params: parsed.style_params,
        // Loop 11: `[shader-patch]`; Clone like the rest.
        shader_patch: parsed.shader_patch.clone(),
        // Loop 12: `[audio]`; Clone like the rest.
        audio: parsed.audio.clone(),
        // Loop 9: `[gi]` settings; Clone like the rest.
        gi: parsed.gi.clone(),
        // Loop 12: `[physics]` settings; Clone like the rest.
        physics: parsed.physics.clone(),
        // Loop 10: forward decals + occlusion culling; Clone like
        // the rest.
        decals: parsed.decals.clone(),
        culling: parsed.culling.clone(),
        // Loop 10: reflection settings (SSR + probe); Clone like the rest.
        reflections: parsed.reflections.clone(),
        // Loop 10: `[sky]` settings; Clone like the rest.
        sky: parsed.sky.clone(),
        // Loop 10: particle emitters; Clone like the rest.
        particles: parsed.particles.clone(),
        // Simulated emitters (`[entity.emitter]`); Clone like the rest.
        sim_emitters: parsed.sim_emitters.clone(),
        lighting: parsed.lighting.clone(),
        // Loop 10: heightmap terrains; Clone like the rest.
        heightmaps: parsed.heightmaps.clone(),
        // Loop 12 (§1): declared RNG seed; Clone like the rest.
        seed: parsed.seed,
        // Loop 12 (§2): deterministic input table; Clone like the rest.
        input: parsed.input.clone(),
        // Loop 13 (wave): the kinematic character controller;
        // Clone like the rest.
        character: parsed.character.clone(),
        // Loop 12 (§6): behaviours, zones, state values, spawn
        // templates; Clone like the rest.
        behaviours: parsed.behaviours.clone(),
        zones: parsed.zones.clone(),
        state_values: parsed.state_values.clone(),
        spawn_templates: parsed.spawn_templates.clone(),
        // Loop 12 (§9): resolved includes (path, hash); Clone like
        // the rest.
        includes: parsed.includes.clone(),
        images: parsed.images.clone(),
        // Loop 12: directed skeletal animation (`[[animation]]`) and
        // IK (`[[ik]]`); Clone like the rest.
        animations: parsed.animations.clone(),
        rig: parsed.rig.clone(),
        ik: parsed.ik.clone(),
        gameplay: parsed.gameplay.clone(),
        hud: parsed.hud.clone(),
        params: parsed.params.clone(),
        cameras: parsed.cameras.clone(),
        shadows: parsed.shadows.clone(),
        skybox: parsed.skybox.clone(),
        atmosphere: parsed.atmosphere.clone(),
        reflectors: parsed.reflectors.clone(),
        probes: parsed.probes.clone(),
        transparency: parsed.transparency.clone(),
        entity_lights: parsed.entity_lights.clone(),
    }
}

/// Keep a file stem / scene name safe for use as a directory name.
fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "scene".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Render a path for display: relative to the working directory when the
/// path is under it, so results read as `renders/mcp-...` not absolute.
fn display_path(path: &Path) -> String {
    if let Ok(cwd) = std::env::current_dir() {
        if let Ok(rel) = path.strip_prefix(&cwd) {
            return rel.display().to_string();
        }
    }
    path.display().to_string()
}

/// Locate the `scenes/` directory: the working directory first (the
/// normal case: the server runs from the project root), else the project
/// root derived from the exe path (same derivation as `bootstrap_asset_root`
/// in main.rs).
/// WP-G: every `*.toml` under `dir`, recursively, as (name, path):
/// the name is the path relative to `root` without the extension,
/// with `/` separators. Directories are walked in sorted order (the
/// caller sorts the result anyway).
fn collect_scene_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let read = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = read.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_scene_files(root, &path, out)?;
        } else if path.extension().is_some_and(|ext| ext == "toml") {
            let rel = path.strip_prefix(root).unwrap_or(&path).with_extension("");
            let name = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push((name, path));
        }
    }
    Ok(())
}

fn scenes_dir() -> Option<PathBuf> {
    if let Ok(cwd) = std::env::current_dir() {
        let dir = cwd.join("scenes");
        if dir.is_dir() {
            return Some(dir);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let root = exe.ancestors().nth(3)?;
    let dir = root.join("scenes");
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}
