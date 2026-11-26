//! Render manifest (loop 11, Team T — trust mechanisms).
//!
//! Every `director render` writes `manifest.json` next to the frames.
//! The manifest binds the FULL input set of a render so a later agent
//! (or a later host) can answer "what exactly produced these pixels?":
//!
//! * engine: name, crate version, git commit at build time
//!   (`DIRECTOR_GIT_COMMIT`, baked by `build.rs`);
//! * environment: host CPU model, OS/arch, Vulkan driver
//!   (lavapipe + mesa-vulkan-drivers version);
//! * inputs: scene file path + SHA-256 of its bytes, SHA-256 of every
//!   asset the engine ships (assets/models/*.glb, assets/shaders/*),
//!   and SHA-256 of every image file the scene references (material
//!   texture maps + light cookies, canonical absolute path -> hash in
//!   inputs.images, schema 2; see the Tier 2 paragraph below);
//! * render parameters: frames, resolution, stride, frame range,
//!   pre-roll, style, seed (loop 12: the declared TOML `seed` when the
//!   scene sets one, else `null` — the engine has no other RNG);
//! * frames: per-frame raw-pixel SHA-256 (the same hash `render --hash`
//!   prints), in frame order.
//!
//! Loop 12 (Team 1) — scene-file path resolution rule (backlog item f):
//! `inputs.scene_file` is stored CANONICALIZED (absolute) when the file
//! exists at render time, so a render directory that travels to another
//! machine or is verified from another working directory still resolves
//! its scene input. `verify-manifest` resolves a recorded path in this
//! order: (1) as-given (covers absolute canonical paths and legacy
//! CWD-relative paths), (2) relative to the manifest's directory, (3)
//! relative to the project root. A path that resolves nowhere is
//! `unchecked`, never a failure. The same rule applies to every
//! `inputs.includes` entry and to `inputs.input_log`. For absolute
//! keys the manifest-dir and project-root fallbacks cannot fire
//! (joining an absolute path replaces the base); a travelled
//! render's absolute key therefore resolves as-given or not at all.
//!
//! Verification (`director verify-manifest`, MCP `get_render_manifest`,
//! `scripts/check-mechanisms.py`) is three-tiered, in order:
//!
//! 1. ENVIRONMENT — manifest environment vs the current environment.
//!    A mismatch is `ENV-MISMATCH`, reported distinctly from a pixel
//!    mismatch: the pixels may be fine, they were just rendered
//!    somewhere else (the loop-10 lesson: the same binary renders
//!    orbit `4c1a8334…` on AMD EPYC 9D25 and `bf7d15b5…` on Intel Xeon
//!    Platinum 8321HC). Never compare hashes across an env mismatch.
//! 2. INPUTS — the scene file, if it still exists at the recorded
//!    path, must hash to the recorded value. A missing scene file is
//!    reported as `unchecked`, not a failure (renders travel; the
//!    scene file may not have travelled with them). The same rule
//!    covers includes, the input log, and — schema 2 only — the image
//!    files in inputs.images, checked after includes: a changed image
//!    is MISMATCH, a missing image is `unchecked`, a present-but-
//!    unreadable image is MISMATCH, a non-absolute image key is
//!    `unchecked` without resolution. Schema 0/1 manifests skip the
//!    image check with an `unchecked` note naming their version; a
//!    schema-2 manifest with the images key deleted is MISMATCH; a
//!    schema >= 3 manifest skips the check with an `unchecked` note.
//!    A travelled render whose images did not travel is `unchecked`
//!    for images — unless the same absolute path exists on the
//!    verifying host, in which case the file at that path is re-checked.
//! 3. FRAMES — every recorded frame file must exist and its decoded
//!    raw RGBA pixels must hash to the recorded value.
//!
//! Exit codes for `director verify-manifest`: 0 = MATCH, 2 =
//! ENV-MISMATCH, 1 = MISMATCH (frames/inputs) or unreadable manifest.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// File name of the manifest inside a render output directory.
pub const MANIFEST_FILE: &str = "manifest.json";
/// Manifest schema version. Bump when a field is removed or renamed,
/// or changes meaning. Additive, optional fields (`render.fps`,
/// `render.output`, `render.shards`) keep the version: they are
/// `#[serde(default)]`, so older manifests still load (absent = the
/// pre-field behaviour: 24 fps, opaque 8-bit PNG, one call), and an
/// older verifier ignores them (no `deny_unknown_fields` here).
pub const SCHEMA_VERSION: u32 = 2;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct EngineInfo {
    pub name: String,
    pub version: String,
    pub git_commit: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Environment {
    pub host_cpu: String,
    pub os: String,
    pub arch: String,
    pub driver: String,
    pub mesa_version: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Inputs {
    /// Loop 12 (f): the scene file path as recorded — canonicalized
    /// (absolute) when the file existed at render time. See the module
    /// docs for the resolution rule `verify-manifest` applies.
    pub scene_file: Option<String>,
    pub scene_hash: Option<String>,
    pub assets: BTreeMap<String, String>,
    /// Loop 12 (f): how `scene_file` was recorded: `"canonical-absolute"`
    /// when it was canonicalized, `"as-given"` when the file did not
    /// exist at manifest time (demo / inline renders record `None`).
    #[serde(default)]
    pub scene_file_resolution: Option<String>,
    /// Loop 12 (§9 level loading): every `[[include]]` file the scene
    /// resolved, canonical path → SHA-256 of its bytes, in include
    /// order (BTreeMap sorts by path; order is recorded by the
    /// scene file itself). Empty when the scene has no includes.
    #[serde(default)]
    pub includes: BTreeMap<String, String>,
    /// Loop 14: every image file the scene references
    /// (material texture maps + light cookies), canonical path →
    /// SHA-256 of its bytes. `None` = the field is absent from the
    /// manifest: a schema-2 writer always writes it (`Some`, possibly
    /// empty), so absence in a schema-2 manifest means the manifest was
    /// hand-edited or written by a broken writer — see §5. `Some({})`
    /// means "checked: the scene references no image file". `Option`
    /// (not `#[serde(default)]` on a plain map) so absence stays
    /// distinguishable from empty on read.
    pub images: Option<BTreeMap<String, String>>,
    /// Loop 12 (§2 input replay): the input log file replayed for
    /// this run (`director run --replay`), canonical path. `None`
    /// when the run used the scene's own `[input]` table.
    #[serde(default)]
    pub input_log: Option<String>,
    /// SHA-256 of the replayed input log's bytes (`None` without one).
    #[serde(default)]
    pub input_log_hash: Option<String>,
    /// WP-C2: the probe bake this render used (key, frame, bounces,
    /// per-probe texel hashes). Absent when the scene bakes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bake: Option<crate::bake::BakeRecord>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RenderParams {
    pub frames: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub frame_range: Option<(u32, u32)>,
    pub pre_roll: u32,
    pub style: Option<String>,
    /// Loop 12 (§1/§6): the scene's declared `seed` (decimal), or
    /// `None` when the scene declares none. The engine's only RNG is
    /// SplitMix64 seeded from this value (see `game.rs`); no system
    /// reads unseeded randomness.
    pub seed: Option<String>,
    /// Loop 12 (§1): `"render"` for `director render`, `"run"` for
    /// headless `director run`. Defaults to `"render"` for manifests
    /// written before loop 12.
    #[serde(default = "default_run_mode")]
    pub run_mode: String,
    /// Loop 12 (§6): behaviour names in file (evaluation) order.
    /// Empty when the scene declares no behaviours. The order is part
    /// of the manifest because evaluation order is part of the run.
    #[serde(default)]
    pub behaviours: Vec<String>,
    /// The scene's frame rate as `[num, den]` (`fps` in the scene
    /// file, default `[24, 1]`). `None` = a manifest written before
    /// `fps` existed: finish then assumes 24, as it always did.
    #[serde(default)]
    pub fps: Option<[u32; 2]>,
    /// The scene's resolved `[output]` table (what the frames are and
    /// the encode settings `director finish` uses). `None` = a
    /// manifest written before `[output]` existed (opaque 8-bit PNG,
    /// legacy H.264 finish).
    #[serde(default)]
    pub output: Option<OutputRecord>,
    /// Multi-call renders: every call whose frames are in this
    /// directory, in call order, when the directory was filled by
    /// more than one call (see [`merge_with_existing`]). Empty for a
    /// single-call render; the top-level `stride` / `frame_range` /
    /// `pre_roll` always describe the most recent call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shards: Vec<ShardRecord>,
}

/// The `[output]` table as recorded in the manifest.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct OutputRecord {
    pub transparent_background: bool,
    /// Frame file format (`"png"` or `"exr"`).
    pub format: String,
    /// Bits per channel of the frame files (8 or 16; 16 = half float
    /// for `"exr"`).
    pub bit_depth: u32,
    /// `"opaque"` (alpha 255 everywhere), `"straight"` (real,
    /// non-premultiplied coverage alpha — `transparent_background`
    /// PNG) or `"premultiplied"` (transparent EXR).
    pub alpha: String,
    /// WP-A2: what the samples mean, for formats other than the
    /// default 8-bit PNG (absent for png8, so its manifest is
    /// unchanged): png16 `"srgb"`, exr `"linear"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer: Option<String>,
    /// WP-A2: the pipeline stage the frame files hold, for formats
    /// other than png8: png16 `"display (after tonemapping)"`, exr
    /// `"scene-linear (before tonemapping)"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// `[output.video]` encode settings, `None` when the table is
    /// absent (finish's legacy H.264 command).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<crate::scene_file::VideoSettings>,
}

/// One render call of a multi-call directory.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ShardRecord {
    pub frame_range: Option<(u32, u32)>,
    pub stride: u32,
    pub pre_roll: u32,
    /// Frames this call saved.
    pub frames_saved: u32,
}

/// Default `run_mode` for manifests written before loop 12.
fn default_run_mode() -> String {
    "render".to_string()
}

/// Loop 12: the extra manifest inputs beyond the original loop-11 set.
/// Carried as one struct so `build_manifest` stays readable; every
/// field defaults to the loop-11 behaviour.
#[derive(Clone, Debug, Default)]
pub struct ManifestExtra {
    /// The scene's declared seed, as a decimal string (`None` = none).
    pub seed: Option<String>,
    /// `"render"` or `"run"` (see `RenderParams::run_mode`).
    pub run_mode: String,
    /// Behaviour names in file order.
    pub behaviours: Vec<String>,
    /// Include files: canonical path → SHA-256.
    pub includes: BTreeMap<String, String>,
    /// Loop 14: image files the scene references:
    /// canonical path → SHA-256. Empty when the scene references no
    /// image file. (Plain map — internal, always written by the
    /// writer; the `Option` lives only on the serialized `Inputs`.)
    pub images: BTreeMap<String, String>,
    /// Replayed input log: canonical path (`None` without `--replay`).
    pub input_log: Option<String>,
    /// SHA-256 of the replayed input log (`None` without `--replay`).
    pub input_log_hash: Option<String>,
    /// The scene's frame rate (`None` = default 24 / 1 recorded).
    pub fps: Option<crate::scene_file::Fps>,
    /// The resolved `[output]` record (`None` = defaults recorded).
    pub output: Option<OutputRecord>,
    /// WP-C2: the probe bake the render used.
    pub bake: Option<crate::bake::BakeRecord>,
}

impl ManifestExtra {
    /// The loop-11 default: a plain `director render` with no seed,
    /// no behaviours, no includes, no replay.
    pub fn render() -> Self {
        Self {
            run_mode: "render".to_string(),
            ..Default::default()
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FrameEntry {
    pub file: String,
    pub raw_hash: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RenderManifest {
    pub schema_version: u32,
    pub engine: EngineInfo,
    pub environment: Environment,
    pub inputs: Inputs,
    pub render: RenderParams,
    pub frames: Vec<FrameEntry>,
    pub generated_unix_secs: u64,
}

/// SHA-256 hex of raw bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// SHA-256 hex of a file's bytes.
pub fn hash_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("{}: cannot read: {e}", path.display()))?;
    Ok(sha256_hex(&bytes))
}

/// Project root derived from the exe path
/// (`<root>/target/<profile>/director`), when that root actually
/// contains Cargo.toml — the same derivation as `main.rs`.
pub fn project_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let root = exe.ancestors().nth(3)?;
    if root.join("Cargo.toml").is_file() {
        Some(root.to_path_buf())
    } else {
        None
    }
}

/// Host CPU name: the first `model name` line of /proc/cpuinfo on
/// Linux; `sysctl -n machdep.cpu.brand_string` on macOS (e.g.
/// "Apple M6" — /proc does not exist there, so the old Linux-only
/// probe always gave "unknown" and the manifest could not tell two
/// Macs apart). `"unknown"` when neither source answers.
pub fn host_cpu() -> String {
    if let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") {
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("model name") {
                if let Some((_, name)) = v.split_once(':') {
                    return name.trim().to_string();
                }
            }
        }
    }
    if cfg!(target_os = "macos") {
        if let Ok(out) = std::process::Command::new("sysctl")
            .args(["-n", "machdep.cpu.brand_string"])
            .output()
        {
            let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if out.status.success() && !v.is_empty() {
                return v;
            }
        }
    }
    "unknown".to_string()
}

/// mesa-vulkan-drivers version from dpkg, else `None`.
pub fn mesa_version() -> Option<String> {
    let out = std::process::Command::new("dpkg-query")
        .args(["-W", "-f=${Version}", "mesa-vulkan-drivers"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
}

/// Driver label, in the exact form `check-mechanisms.py` reproduces:
/// `lavapipe (mesa-vulkan-drivers <version>)`, or `unknown (…)` when
/// the package is not installed. On macOS / Windows wgpu uses the
/// native backend and mesa is irrelevant, so the label names the
/// backend instead (`Metal (macOS)` / `DirectX 12 (Windows)`, the
/// same names `director doctor` prints); the GPU itself is
/// identified by `host_cpu` on Apple silicon (CPU and GPU are one
/// chip).
pub fn driver_label() -> String {
    if cfg!(target_os = "macos") {
        return "Metal (macOS)".to_string();
    }
    if cfg!(target_os = "windows") {
        return "DirectX 12 (Windows)".to_string();
    }
    match mesa_version() {
        Some(v) => format!("lavapipe (mesa-vulkan-drivers {v})"),
        None => "unknown (mesa-vulkan-drivers not installed)".to_string(),
    }
}

pub fn current_environment() -> Environment {
    Environment {
        host_cpu: host_cpu(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        driver: driver_label(),
        mesa_version: mesa_version(),
    }
}

pub fn current_engine() -> EngineInfo {
    EngineInfo {
        name: "director".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        git_commit: env!("DIRECTOR_GIT_COMMIT").to_string(),
    }
}

/// SHA-256 of every shipped asset file (assets/models/*.glb and
/// assets/shaders/*), keyed by path relative to the project root.
/// This is the asset set the engine can load; a render that uses one
/// glTF model therefore binds that model's bytes, and a render that
/// uses none still binds the (unchanged) asset tree.
pub fn collect_asset_hashes(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for sub in ["assets/models", "assets/shaders"] {
        let dir = root.join(sub);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
        paths.sort();
        for p in paths {
            if !p.is_file() {
                continue;
            }
            if let Ok(h) = hash_file(&p) {
                if let Ok(rel) = p.strip_prefix(root) {
                    out.insert(rel.to_string_lossy().into_owned(), h);
                }
            }
        }
    }
    out
}

/// Build the manifest for a finished render. `scene_file` is the path
/// as passed on the command line (or `None` for demo/inline renders);
/// `scene_hash` is the SHA-256 of the scene file's bytes (or, for an
/// inline MCP scene, of the inline TOML text). Loop 12 (f): when the
/// scene file exists it is stored CANONICALIZED (absolute) so
/// `verify-manifest` is not CWD-sensitive; `extra` carries the loop-12
/// inputs (seed, run mode, behaviours, includes, replay log).
#[allow(clippy::too_many_arguments)]
pub fn build_manifest(
    scene_file: Option<String>,
    scene_hash: Option<String>,
    style: Option<String>,
    frames: u32,
    width: u32,
    height: u32,
    stride: u32,
    frame_range: Option<(u32, u32)>,
    pre_roll: u32,
    frame_hashes: &[(u32, String)],
    extra: ManifestExtra,
) -> RenderManifest {
    let root = project_root();
    let assets = root
        .as_ref()
        .map(|r| collect_asset_hashes(r))
        .unwrap_or_default();
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Loop 12 (f): canonicalize the recorded scene path when the file
    // exists, so the manifest does not depend on the render's CWD.
    // Canonicalization failure (file moved between load and manifest)
    // degrades to the as-given path, never an error.
    let output_record = extra
        .output
        .clone()
        .unwrap_or_else(|| crate::scene_file::OutputSettings::default().record());
    let frame_format = crate::frame_format::FrameFormat::from_record(
        &output_record.format,
        output_record.bit_depth,
    )
    .unwrap_or_default();
    let (scene_file, scene_file_resolution) = match &scene_file {
        Some(p) => match std::fs::canonicalize(p) {
            Ok(canon) => (
                Some(canon.to_string_lossy().into_owned()),
                Some("canonical-absolute".to_string()),
            ),
            Err(_) => (Some(p.clone()), Some("as-given".to_string())),
        },
        None => (None, None),
    };
    RenderManifest {
        schema_version: SCHEMA_VERSION,
        engine: current_engine(),
        environment: current_environment(),
        inputs: Inputs {
            scene_file,
            scene_hash,
            assets,
            scene_file_resolution,
            includes: extra.includes,
            images: Some(extra.images),
            input_log: extra.input_log,
            input_log_hash: extra.input_log_hash,
            bake: extra.bake,
        },
        render: RenderParams {
            frames,
            width,
            height,
            stride,
            frame_range,
            pre_roll,
            style,
            seed: extra.seed,
            run_mode: if extra.run_mode.is_empty() {
                "render".to_string()
            } else {
                extra.run_mode
            },
            behaviours: extra.behaviours,
            fps: {
                let f = extra.fps.unwrap_or_default();
                Some([f.num, f.den])
            },
            output: Some(output_record.clone()),
            shards: Vec::new(),
        },
        frames: frame_hashes
            .iter()
            .map(|(n, h)| FrameEntry {
                file: frame_format.colour_file(*n),
                raw_hash: h.clone(),
            })
            .collect(),
        generated_unix_secs: secs,
    }
}

/// Loop 12 (f): resolve a path recorded in a manifest to a file that
/// exists, in the documented order: (1) as-given — an absolute
/// canonical path resolves here, as does a legacy CWD-relative path
/// when the verifier runs from the render's CWD; (2) relative to the
/// manifest's directory (a render that travelled with its scene);
/// (3) relative to the project root. `None` when no candidate exists.
pub fn resolve_manifest_input(recorded: &str, manifest_dir: &Path) -> Option<PathBuf> {
    let p = PathBuf::from(recorded);
    if p.is_file() {
        return Some(p);
    }
    let rel = manifest_dir.join(recorded);
    if rel.is_file() {
        return Some(rel);
    }
    if let Some(root) = project_root() {
        let rooted = root.join(recorded);
        if rooted.is_file() {
            return Some(rooted);
        }
    }
    None
}

/// Write the manifest as pretty JSON into the render output directory.
pub fn write_manifest(out_dir: &Path, manifest: &RenderManifest) -> Result<PathBuf, String> {
    let path = out_dir.join(MANIFEST_FILE);
    let text = serde_json::to_string_pretty(manifest)
        .map_err(|e| format!("cannot serialize manifest: {e}"))?;
    std::fs::write(&path, text)
        .map_err(|e| format!("{}: cannot write manifest: {e}", path.display()))?;
    Ok(path)
}

/// Load a manifest from a render output directory.
pub fn load_manifest(dir: &Path) -> Result<RenderManifest, String> {
    let path = dir.join(MANIFEST_FILE);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{}: cannot read manifest: {e}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|e| format!("{}: invalid manifest JSON: {e}", path.display()))
}

/// Frame number of a manifest frame entry (`frame_000042.png` or
/// `frame_000042.exr` → 42).
pub fn frame_number(file: &str) -> Option<u32> {
    crate::frame_format::colour_frame_number(file)
}

/// The frame format a manifest records (`render.output`; png8 when
/// absent or unknown).
pub fn manifest_frame_format(m: &RenderManifest) -> crate::frame_format::FrameFormat {
    m.render
        .output
        .as_ref()
        .and_then(|o| crate::frame_format::FrameFormat::from_record(&o.format, o.bit_depth))
        .unwrap_or_default()
}

/// Why `old` and `new` are not the same render (the first differing
/// field), or `None` when they are: same engine build, environment,
/// scene inputs and render parameters that change pixels (scene
/// length, resolution, style, seed, behaviours, fps, output). Call
/// parameters that only choose WHICH frames are rendered (stride,
/// frame range, pre-roll) are deliberately not compared.
pub fn incompatibility(old: &RenderManifest, new: &RenderManifest) -> Option<String> {
    let checks: [(&str, bool); 18] = [
        ("engine.version", old.engine.version == new.engine.version),
        ("engine.git_commit", old.engine.git_commit == new.engine.git_commit),
        ("environment.host_cpu", old.environment.host_cpu == new.environment.host_cpu),
        ("environment.driver", old.environment.driver == new.environment.driver),
        ("inputs.scene_file", old.inputs.scene_file == new.inputs.scene_file),
        ("inputs.scene_hash", old.inputs.scene_hash == new.inputs.scene_hash),
        ("inputs.includes", old.inputs.includes == new.inputs.includes),
        ("inputs.images", old.inputs.images == new.inputs.images),
        ("inputs.input_log_hash", old.inputs.input_log_hash == new.inputs.input_log_hash),
        ("render.frames", old.render.frames == new.render.frames),
        ("render.width", old.render.width == new.render.width),
        ("render.height", old.render.height == new.render.height),
        ("render.style", old.render.style == new.render.style),
        ("render.seed", old.render.seed == new.render.seed),
        ("render.run_mode", old.render.run_mode == new.render.run_mode && new.render.run_mode == "render"),
        ("render.behaviours", old.render.behaviours == new.render.behaviours),
        ("render.fps", old.render.fps == new.render.fps),
        ("render.output", old.render.output == new.render.output),
    ];
    checks
        .iter()
        .find(|(_, same)| !same)
        .map(|(name, _)| name.to_string())
}

/// The call record of a single-call manifest (its top-level fields).
fn own_shard(m: &RenderManifest) -> ShardRecord {
    ShardRecord {
        frame_range: m.render.frame_range,
        stride: m.render.stride,
        pre_roll: m.render.pre_roll,
        frames_saved: m.frames.len() as u32,
    }
}

/// Multi-call rule: merge the manifest a render call just built with
/// the `manifest.json` already in its output directory.
///
/// * No readable manifest there: `new` as is.
/// * The existing one is a different render (see [`incompatibility`]):
///   `new` replaces it (the pre-merge behaviour); a note says why.
/// * Same render, and this call re-rendered every frame the old
///   manifest lists: `new` as is (a plain re-render stays a
///   single-call manifest).
/// * Same render, and the old manifest lists frames this call did not
///   render: the frame lists are merged (union by frame number, this
///   call's entry wins for a frame both list, sorted by frame
///   number), and `render.shards` lists every call. A frame whose
///   hash changed is reported in a note (expected only for scenes
///   whose frames are not index-pure, e.g. motion blur shards).
///
/// Returns the manifest to write plus human-readable notes.
pub fn merge_with_existing(dir: &Path, new: RenderManifest) -> (RenderManifest, Vec<String>) {
    let mut notes = Vec::new();
    let Ok(old) = load_manifest(dir) else {
        return (new, notes);
    };
    if let Some(field) = incompatibility(&old, &new) {
        notes.push(format!(
            "note: replacing {} from a different render ({field} differs); frames it listed and this call did not render are no longer covered by the manifest",
            dir.join(MANIFEST_FILE).display()
        ));
        return (new, notes);
    }
    let new_frames: BTreeMap<u32, &FrameEntry> = new
        .frames
        .iter()
        .filter_map(|f| frame_number(&f.file).map(|n| (n, f)))
        .collect();
    let old_frames: BTreeMap<u32, &FrameEntry> = old
        .frames
        .iter()
        .filter_map(|f| frame_number(&f.file).map(|n| (n, f)))
        .collect();
    if old_frames.keys().all(|n| new_frames.contains_key(n)) {
        return (new, notes);
    }
    let mut changed = Vec::new();
    let mut merged: BTreeMap<u32, FrameEntry> = BTreeMap::new();
    for (n, f) in &old_frames {
        merged.insert(*n, (*f).clone());
    }
    for (n, f) in &new_frames {
        if let Some(prev) = merged.get(n) {
            if prev.raw_hash != f.raw_hash {
                changed.push(*n);
            }
        }
        merged.insert(*n, (*f).clone());
    }
    if !changed.is_empty() {
        notes.push(format!(
            "note: {} frame(s) re-rendered with a different hash than the directory's manifest recorded: {} (frames are not index-pure for this scene, e.g. motion blur — shards then differ from a full render)",
            changed.len(),
            format_frame_list(&changed)
        ));
    }
    let mut shards = if old.render.shards.is_empty() {
        vec![own_shard(&old)]
    } else {
        old.render.shards.clone()
    };
    shards.push(own_shard(&new));
    let mut out = new;
    out.frames = merged.into_values().collect();
    out.render.shards = shards;
    (out, notes)
}

/// Compact frame list: `0-23, 30, 32-40`.
pub fn format_frame_list(frames: &[u32]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < frames.len() {
        let start = frames[i];
        let mut end = start;
        while i + 1 < frames.len() && frames[i + 1] == end + 1 {
            i += 1;
            end = frames[i];
        }
        parts.push(if start == end {
            start.to_string()
        } else {
            format!("{start}-{end}")
        });
        i += 1;
    }
    parts.join(", ")
}

/// Frames `0..frames` (the scene length) that the directory does not
/// hold: not listed in `manifest` (when given) or with no PNG file.
pub fn missing_frames(dir: &Path, frames: u32, manifest: Option<&RenderManifest>) -> Vec<u32> {
    let listed: std::collections::BTreeSet<u32> = manifest
        .map(|m| m.frames.iter().filter_map(|f| frame_number(&f.file)).collect())
        .unwrap_or_default();
    let format = manifest.map(manifest_frame_format).unwrap_or_default();
    (0..frames)
        .filter(|n| {
            (manifest.is_some() && !listed.contains(n))
                || if manifest.is_some() {
                    !dir.join(format.colour_file(*n)).is_file()
                } else {
                    !crate::frame_format::find_colour_frame(dir, *n).is_file()
                }
        })
        .collect()
}

/// The three-tiered verification outcome (see module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestVerdict {
    /// Environment, inputs and frames all agree.
    Match,
    /// The manifest was recorded in a different environment. The
    /// differing field names are attached; hashes are NOT compared.
    EnvMismatch(Vec<String>),
    /// Environment agrees, but inputs or frames disagree (or the
    /// manifest is unreadable).
    Mismatch(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct VerifyReport {
    /// The verdict; `Mismatch` carries the problem list (see
    /// `ManifestVerdict`).
    pub verdict: ManifestVerdict,
    /// Input checks that could not run (e.g. the scene file no longer
    /// exists at the recorded path). Informational, never a failure.
    pub unchecked: Vec<String>,
}

/// Verify a render directory's manifest against the current
/// environment and its own frames. Environment first: on mismatch
/// the function returns `EnvMismatch` without touching hashes.
pub fn verify_manifest(dir: &Path) -> VerifyReport {
    let manifest = match load_manifest(dir) {
        Ok(m) => m,
        Err(e) => {
            return VerifyReport {
                verdict: ManifestVerdict::Mismatch(vec![e]),
                unchecked: vec![],
            };
        }
    };
    // Tier 1: environment.
    let current_env = current_environment();
    let current_engine = current_engine();
    let mut env_diff = Vec::new();
    if manifest.environment.host_cpu != current_env.host_cpu {
        env_diff.push(format!(
            "host_cpu: manifest {:?} vs current {:?}",
            manifest.environment.host_cpu, current_env.host_cpu
        ));
    }
    if manifest.environment.driver != current_env.driver {
        env_diff.push(format!(
            "driver: manifest {:?} vs current {:?}",
            manifest.environment.driver, current_env.driver
        ));
    }
    if manifest.engine.git_commit != current_engine.git_commit {
        env_diff.push(format!(
            "git_commit: manifest {:?} vs current {:?}",
            manifest.engine.git_commit, current_engine.git_commit
        ));
    }
    if manifest.engine.version != current_engine.version {
        env_diff.push(format!(
            "version: manifest {:?} vs current {:?}",
            manifest.engine.version, current_engine.version
        ));
    }
    if !env_diff.is_empty() {
        return VerifyReport {
            verdict: ManifestVerdict::EnvMismatch(env_diff),
            unchecked: vec![],
        };
    }
    // Tier 2: inputs (scene file, if it still exists).
    // Loop 12 (f): resolution follows the documented rule
    // (as-given → manifest dir → project root), so verification is
    // not CWD-sensitive. Includes and the replayed input log are
    // checked the same way; a missing input is `unchecked`, not a
    // failure (renders travel; their inputs may not have travelled).
    let mut problems = Vec::new();
    let mut unchecked = Vec::new();
    if let (Some(scene), Some(want)) = (&manifest.inputs.scene_file, &manifest.inputs.scene_hash) {
        match resolve_manifest_input(scene, dir) {
            Some(p) => match hash_file(&p) {
                Ok(got) if got == *want => {}
                Ok(got) => problems.push(format!(
                    "scene file {scene}: hash {got:.12}… != manifest {want:.12}…"
                )),
                Err(e) => problems.push(format!("scene file {scene}: {e}")),
            },
            None => unchecked.push(format!(
                "scene file {scene} not found — input hash not re-checked"
            )),
        }
    }
    for (include, want) in &manifest.inputs.includes {
        match resolve_manifest_input(include, dir) {
            Some(p) => match hash_file(&p) {
                Ok(got) if got == *want => {}
                Ok(got) => problems.push(format!(
                    "include {include}: hash {got:.12}… != manifest {want:.12}…"
                )),
                Err(e) => problems.push(format!("include {include}: {e}")),
            },
            None => unchecked.push(format!(
                "include {include} not found — input hash not re-checked"
            )),
        }
    }
    // Loop 14: image inputs (version gate + loop, §5).
    // Placed after the Tier-1 early return and after the includes loop.
    if manifest.schema_version == 2 {
        // `images` is `Option` so a schema-2 manifest with the key deleted
        // is distinguishable from an imageless scene (see §5): `None` here
        // is a MISMATCH, `Some({})` is a clean no-op.
        if let Some(images) = &manifest.inputs.images {
            for (image, want) in images {
                // Non-absolute keys are never resolved: a hand-edited
                // relative key must not reach `resolve_manifest_input`'s
                // fallbacks (see §1.4). Writer-produced keys are always
                // absolute, so this arm never fires on a real render.
                if !std::path::Path::new(image).is_absolute() {
                    unchecked.push(format!(
                        "image {image} is not an absolute path — input hash not re-checked"
                    ));
                    continue;
                }
                match resolve_manifest_input(image, dir) {
                    Some(p) => match hash_file(&p) {
                        Ok(got) if got == *want => {}
                        Ok(got) => problems.push(format!(
                            "image {image}: hash {got:.12}… != manifest {want:.12}…"
                        )),
                        Err(e) => problems.push(format!("image {image}: {e}")),
                    },
                    None => unchecked.push(format!(
                        "image {image} not found — input hash not re-checked"
                    )),
                }
            }
        } else {
            problems.push(
                "images: field missing from a schema 2 manifest — input hashes not re-checked"
                    .to_string(),
            );
        }
    } else if manifest.schema_version <= 1 {
        // Schemas 0 and 1 predate image hashing (§5). The note is
        // parameterized by the actual version, never hard-coded.
        unchecked.push(format!(
            "images not recorded (manifest schema {} predates image hashing) — input hashes not re-checked",
            manifest.schema_version
        ));
    } else {
        // Schema >= 3: a future version may rename or restructure `images`;
        // this verifier must not assume it means the same thing (§5).
        unchecked.push(format!(
            "images not checked (manifest schema {} is newer than this verifier, which understands up to schema 2) — input hashes not re-checked",
            manifest.schema_version
        ));
    }
    if let (Some(log), Some(want)) = (&manifest.inputs.input_log, &manifest.inputs.input_log_hash) {
        match resolve_manifest_input(log, dir) {
            Some(p) => match hash_file(&p) {
                Ok(got) if got == *want => {}
                Ok(got) => problems.push(format!(
                    "input log {log}: hash {got:.12}… != manifest {want:.12}…"
                )),
                Err(e) => problems.push(format!("input log {log}: {e}")),
            },
            None => unchecked.push(format!(
                "input log {log} not found — input hash not re-checked"
            )),
        }
    }
    // `[output.video] audio`: the supplied audio file finish muxes.
    // Same rule as an include: changed = MISMATCH, missing = unchecked.
    if let Some(audio) = manifest
        .render
        .output
        .as_ref()
        .and_then(|o| o.video.as_ref())
        .and_then(|v| v.audio.as_ref())
    {
        match resolve_manifest_input(&audio.path, dir) {
            Some(p) => match hash_file(&p) {
                Ok(got) if got == audio.sha256 => {}
                Ok(got) => problems.push(format!(
                    "audio {}: hash {got:.12}… != manifest {:.12}…",
                    audio.path, audio.sha256
                )),
                Err(e) => problems.push(format!("audio {}: {e}", audio.path)),
            },
            None => unchecked.push(format!(
                "audio {} not found — input hash not re-checked",
                audio.path
            )),
        }
    }
    // Tier 3: frames.
    for entry in &manifest.frames {
        let path = dir.join(&entry.file);
        if !path.is_file() {
            problems.push(format!("{}: missing", entry.file));
            continue;
        }
        match crate::frame_format::colour_file_raw_hash(&path) {
            Ok(got) => {
                if got != entry.raw_hash {
                    problems.push(format!(
                        "{}: raw hash {got:.12}… != manifest {:.12}…",
                        entry.file, entry.raw_hash
                    ));
                }
            }
            Err(e) => problems.push(format!("{}: cannot decode: {e}", entry.file)),
        }
    }
    // Feedback passes: the optional `passes` block (absent from older
    // manifests, which therefore verify exactly as before).
    problems.extend(crate::passes::verify_pass_files(dir));
    // Extra frames beyond the manifest are not a mismatch by
    // themselves (a directory may hold a longer run), but a missing
    // frame is, and that is covered above.
    if problems.is_empty() {
        VerifyReport {
            verdict: ManifestVerdict::Match,
            unchecked,
        }
    } else {
        VerifyReport {
            verdict: ManifestVerdict::Mismatch(problems),
            unchecked,
        }
    }
}

/// Exit code for `director verify-manifest`: 0 Match, 2 EnvMismatch,
/// 1 Mismatch.
pub fn verify_exit_code(report: &VerifyReport) -> i32 {
    match report.verdict {
        ManifestVerdict::Match => 0,
        ManifestVerdict::EnvMismatch(_) => 2,
        ManifestVerdict::Mismatch(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn fresh_dir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("director-item5-{tag}-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_bytes(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, bytes).unwrap();
    }

    /// The §7.1 fixture manifest: the scene file exists with fixed bytes
    /// and a matching recorded hash; assets/includes empty; input log
    /// none; frames empty. Tests mutate fields / overwrite files after
    /// building, then verify.
    fn fixture_manifest(
        dir: &Path,
        schema_version: u32,
        images: Option<BTreeMap<String, String>>,
    ) -> RenderManifest {
        let scene_path = dir.join("scene.toml");
        write_bytes(&scene_path, b"scene = true\n");
        let scene_hash = sha256_hex(b"scene = true\n");
        RenderManifest {
            schema_version,
            engine: current_engine(),
            environment: current_environment(),
            inputs: Inputs {
                scene_file: Some(scene_path.to_string_lossy().into_owned()),
                scene_hash: Some(scene_hash),
                assets: BTreeMap::new(),
                scene_file_resolution: None,
                includes: BTreeMap::new(),
                images,
                input_log: None,
                input_log_hash: None,
                bake: None,
            },
            render: RenderParams {
                frames: 1,
                width: 640,
                height: 360,
                stride: 1,
                frame_range: None,
                pre_roll: 0,
                style: Some("pbr".to_string()),
                seed: None,
                run_mode: "render".to_string(),
                behaviours: vec![],
                fps: None,
                output: None,
                shards: vec![],
            },
            frames: vec![],
            generated_unix_secs: 0,
        }
    }

    fn verify_fabricated(dir: &Path, manifest: &RenderManifest) -> VerifyReport {
        write_manifest(dir, manifest).expect("write fixture manifest");
        verify_manifest(dir)
    }

    /// One temp image file with fixed bytes; returns (path, sha256).
    fn temp_image(dir: &Path, name: &str, bytes: &[u8]) -> (String, String) {
        let path = dir.join(name);
        write_bytes(&path, bytes);
        (
            path.to_string_lossy().into_owned(),
            sha256_hex(bytes),
        )
    }

    fn image_line(path: &str, got: &str, want: &str) -> String {
        format!("image {path}: hash {got:.12}… != manifest {want:.12}…")
    }

    fn image_missing_line(path: &str) -> String {
        format!("image {path} not found — input hash not re-checked")
    }

    /// The §7.1 shared JSON template for the JSON-text tests (M4, M6,
    /// M10, M25, M26), as a `serde_json::Value` plus the paths/hashes
    /// the per-test overrides need. The scene file and the image file
    /// exist with fixed bytes, so the scene check is silent.
    fn json_template(dir: &Path) -> (serde_json::Value, PathBuf, PathBuf, String, String) {
        let scene_path = dir.join("scene.toml");
        write_bytes(&scene_path, b"scene = true\n");
        let scene_hash = sha256_hex(b"scene = true\n");
        let img_path = dir.join("img.png");
        write_bytes(&img_path, b"image-bytes\n");
        let img_hash = sha256_hex(b"image-bytes\n");
        let value = serde_json::json!({
            "schema_version": 2,
            "engine": serde_json::to_value(current_engine()).unwrap(),
            "environment": serde_json::to_value(current_environment()).unwrap(),
            "inputs": {
                "scene_file": scene_path.to_string_lossy(),
                "scene_hash": scene_hash,
                "assets": {},
                "scene_file_resolution": null,
                "includes": {},
                "input_log": null,
                "input_log_hash": null,
                "images": { img_path.to_string_lossy(): img_hash },
            },
            "render": {
                "frames": 1,
                "width": 640,
                "height": 360,
                "stride": 1,
                "frame_range": null,
                "pre_roll": 0,
                "style": "pbr",
                "seed": null,
                "run_mode": "render",
                "behaviours": [],
            },
            "frames": [],
            "generated_unix_secs": 0,
        });
        (value, scene_path, img_path, scene_hash, img_hash)
    }

    fn verify_json_text(dir: &Path, text: &str) -> VerifyReport {
        std::fs::write(dir.join(MANIFEST_FILE), text).unwrap();
        verify_manifest(dir)
    }

    fn load_failure_prefix(dir: &Path) -> String {
        format!("{}: invalid manifest JSON: ", dir.join(MANIFEST_FILE).display())
    }

    #[test]
    fn images_match_is_match() {
        let dir = fresh_dir("m1");
        let (path, hash) = temp_image(&dir, "img.png", b"image-bytes\n");
        let manifest = fixture_manifest(&dir, 2, Some(BTreeMap::from([(path, hash)])));
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert!(report.unchecked.is_empty());
    }

    #[test]
    fn swapped_image_is_mismatch() {
        let dir = fresh_dir("m2");
        let (path, hash) = temp_image(&dir, "img.png", b"image-bytes\n");
        let manifest = fixture_manifest(&dir, 2, Some(BTreeMap::from([(path.clone(), hash.clone())])));
        write_manifest(&dir, &manifest).expect("write fixture manifest");
        write_bytes(dir.join("img.png").as_path(), b"different-bytes\n");
        let got = sha256_hex(b"different-bytes\n");
        let report = verify_manifest(&dir);
        assert_eq!(
            report.verdict,
            ManifestVerdict::Mismatch(vec![image_line(&path, &got, &hash)])
        );
        assert!(report.unchecked.is_empty());
    }

    #[test]
    fn missing_image_is_unchecked_not_failure() {
        let dir = fresh_dir("m3");
        let path = dir.join("img.png").to_string_lossy().into_owned();
        let hash = sha256_hex(b"image-bytes\n");
        let manifest = fixture_manifest(&dir, 2, Some(BTreeMap::from([(path.clone(), hash)])));
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(report.unchecked, vec![image_missing_line(&path)]);
    }

    #[test]
    fn schema1_manifest_verifies_with_note() {
        let dir = fresh_dir("m4");
        let (mut value, _, _, _, _) = json_template(&dir);
        value["schema_version"] = serde_json::json!(1);
        value["inputs"]
            .as_object_mut()
            .unwrap()
            .remove("images");
        let report = verify_json_text(&dir, &value.to_string());
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(
            report.unchecked,
            vec!["images not recorded (manifest schema 1 predates image hashing) — input hashes not re-checked".to_string()]
        );
    }

    #[test]
    fn schema2_empty_images_no_note() {
        let dir = fresh_dir("m5");
        let manifest = fixture_manifest(&dir, 2, Some(BTreeMap::new()));
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert!(report.unchecked.is_empty());
    }

    #[test]
    fn schema2_missing_images_key_is_mismatch() {
        let dir = fresh_dir("m6");
        let (mut value, _, _, _, _) = json_template(&dir);
        value["inputs"]
            .as_object_mut()
            .unwrap()
            .remove("images");
        let report = verify_json_text(&dir, &value.to_string());
        assert_eq!(
            report.verdict,
            ManifestVerdict::Mismatch(vec![
                "images: field missing from a schema 2 manifest — input hashes not re-checked".to_string()
            ])
        );
    }

    #[test]
    fn schema0_manifest_verifies_with_note() {
        let dir = fresh_dir("m7");
        let manifest = fixture_manifest(&dir, 0, None);
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(
            report.unchecked,
            vec!["images not recorded (manifest schema 0 predates image hashing) — input hashes not re-checked".to_string()]
        );
    }

    #[test]
    fn future_schema3_skips_images_with_note() {
        let dir = fresh_dir("m8");
        let (path, _) = temp_image(&dir, "img.png", b"image-bytes\n");
        let wrong = "0".repeat(64);
        let manifest = fixture_manifest(&dir, 3, Some(BTreeMap::from([(path, wrong)])));
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(
            report.unchecked,
            vec!["images not checked (manifest schema 3 is newer than this verifier, which understands up to schema 2) — input hashes not re-checked".to_string()]
        );
    }

    #[test]
    fn schema1_with_images_key_ignores_images() {
        let dir = fresh_dir("m9");
        let (path, _) = temp_image(&dir, "img.png", b"image-bytes\n");
        let wrong = "0".repeat(64);
        let manifest = fixture_manifest(&dir, 1, Some(BTreeMap::from([(path, wrong)])));
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(
            report.unchecked,
            vec!["images not recorded (manifest schema 1 predates image hashing) — input hashes not re-checked".to_string()]
        );
    }

    #[test]
    fn missing_schema_version_is_mismatch() {
        let dir = fresh_dir("m10");
        let (mut value, _, _, _, _) = json_template(&dir);
        value.as_object_mut().unwrap().remove("schema_version");
        let report = verify_json_text(&dir, &value.to_string());
        let prefix = load_failure_prefix(&dir);
        match &report.verdict {
            ManifestVerdict::Mismatch(problems) => {
                assert_eq!(problems.len(), 1);
                assert!(
                    problems[0].starts_with(&format!("{prefix}missing field `schema_version`")),
                    "unexpected problem: {}",
                    problems[0]
                );
            }
            other => panic!("expected Mismatch, got {other:?}"),
        }
        assert!(report.unchecked.is_empty());
    }

    #[test]
    fn tier1_gates_images() {
        let dir = fresh_dir("m11");
        let (path, _) = temp_image(&dir, "img.png", b"image-bytes\n");
        let wrong = "0".repeat(64);
        let mut manifest = fixture_manifest(&dir, 2, Some(BTreeMap::from([(path, wrong)])));
        manifest.environment.host_cpu = "forged-cpu".to_string();
        let report = verify_fabricated(&dir, &manifest);
        match &report.verdict {
            ManifestVerdict::EnvMismatch(_) => {}
            other => panic!("expected EnvMismatch, got {other:?}"),
        }
        assert!(report.unchecked.is_empty());
    }

    #[test]
    fn mixed_present_and_missing() {
        let dir = fresh_dir("m12");
        let (present, present_hash) = temp_image(&dir, "present.png", b"present-bytes\n");
        let missing = dir.join("missing.png").to_string_lossy().into_owned();
        let missing_hash = sha256_hex(b"missing-bytes\n");
        let manifest = fixture_manifest(
            &dir,
            2,
            Some(BTreeMap::from([
                (present, present_hash),
                (missing.clone(), missing_hash),
            ])),
        );
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(report.unchecked, vec![image_missing_line(&missing)]);
    }

    #[test]
    fn multiple_swapped_images_sorted_order() {
        let dir = fresh_dir("m13");
        let (a_path, a_hash) = temp_image(&dir, "a-img.png", b"a-bytes\n");
        let (b_path, b_hash) = temp_image(&dir, "b-img.png", b"b-bytes\n");
        let manifest = fixture_manifest(
            &dir,
            2,
            Some(BTreeMap::from([
                (a_path.clone(), a_hash.clone()),
                (b_path.clone(), b_hash.clone()),
            ])),
        );
        write_manifest(&dir, &manifest).expect("write fixture manifest");
        write_bytes(dir.join("a-img.png").as_path(), b"a-swapped\n");
        write_bytes(dir.join("b-img.png").as_path(), b"b-swapped\n");
        let a_got = sha256_hex(b"a-swapped\n");
        let b_got = sha256_hex(b"b-swapped\n");
        let report = verify_manifest(&dir);
        assert_eq!(
            report.verdict,
            ManifestVerdict::Mismatch(vec![
                image_line(&a_path, &a_got, &a_hash),
                image_line(&b_path, &b_got, &b_hash),
            ])
        );
    }

    #[test]
    fn swapped_image_plus_swapped_scene() {
        let dir = fresh_dir("m14");
        let (img_path, img_hash) = temp_image(&dir, "img.png", b"image-bytes\n");
        let manifest = fixture_manifest(&dir, 2, Some(BTreeMap::from([(img_path.clone(), img_hash.clone())])));
        write_manifest(&dir, &manifest).expect("write fixture manifest");
        let scene_path = dir.join("scene.toml");
        write_bytes(&scene_path, b"scene = false\n");
        write_bytes(dir.join("img.png").as_path(), b"different-bytes\n");
        let scene_got = sha256_hex(b"scene = false\n");
        let scene_want = sha256_hex(b"scene = true\n");
        let img_got = sha256_hex(b"different-bytes\n");
        let scene_str = scene_path.to_string_lossy().into_owned();
        let report = verify_manifest(&dir);
        assert_eq!(
            report.verdict,
            ManifestVerdict::Mismatch(vec![
                format!("scene file {scene_str}: hash {scene_got:.12}… != manifest {scene_want:.12}…"),
                image_line(&img_path, &img_got, &img_hash),
            ])
        );
    }

    #[test]
    fn directory_as_image_is_unchecked() {
        let dir = fresh_dir("m15");
        let img_dir = dir.join("imgdir");
        std::fs::create_dir_all(&img_dir).unwrap();
        let path = img_dir.to_string_lossy().into_owned();
        let hash = sha256_hex(b"image-bytes\n");
        let manifest = fixture_manifest(&dir, 2, Some(BTreeMap::from([(path.clone(), hash)])));
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(report.unchecked, vec![image_missing_line(&path)]);
    }

    #[test]
    #[cfg(unix)]
    fn dangling_symlink_is_unchecked() {
        let dir = fresh_dir("m16");
        let link = dir.join("img.png");
        std::os::unix::fs::symlink(dir.join("no-such-target.png"), &link).unwrap();
        let path = link.to_string_lossy().into_owned();
        let hash = sha256_hex(b"image-bytes\n");
        let manifest = fixture_manifest(&dir, 2, Some(BTreeMap::from([(path.clone(), hash)])));
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(report.unchecked, vec![image_missing_line(&path)]);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn unreadable_image_is_mismatch() {
        let dir = fresh_dir("m17");
        let path = "/proc/self/mem".to_string();
        let wrong = "0".repeat(64);
        let manifest = fixture_manifest(&dir, 2, Some(BTreeMap::from([(path, wrong)])));
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(
            report.verdict,
            ManifestVerdict::Mismatch(vec![
                "image /proc/self/mem: /proc/self/mem: cannot read: Input/output error (os error 5)".to_string()
            ])
        );
    }

    #[test]
    fn hash_file_error_format() {
        let dir = fresh_dir("m18");
        let path = dir.join("no-such-file.png");
        let err = hash_file(&path).expect_err("hash_file must fail on a missing file");
        assert_eq!(
            err,
            format!("{}: cannot read: No such file or directory (os error 2)", path.display())
        );
    }

    fn canonical_test_image(name: &str) -> (String, String) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/textures")
            .join(name);
        let canonical = std::fs::canonicalize(&path).unwrap();
        let hash = hash_file(&canonical).unwrap();
        (canonical.to_string_lossy().into_owned(), hash)
    }

    fn build_manifest_call(images: BTreeMap<String, String>) -> RenderManifest {
        build_manifest(
            None,                        // scene_file (no scene file in this test)
            None,                        // scene_hash
            Some("pbr".to_string()),     // style
            1,                           // frames
            640,                         // width
            360,                         // height
            1,                           // stride
            None,                        // frame_range
            0,                           // pre_roll
            &[],                         // frame_hashes
            ManifestExtra {
                seed: None,
                run_mode: "render".to_string(),
                behaviours: vec![],
                includes: BTreeMap::new(),
                input_log: None,
                input_log_hash: None,
                images,
                fps: None,
                output: None,
                bake: None,
            },
        )
    }

    #[test]
    fn build_manifest_sorts_images() {
        // Reverse-alphabetical input Vec: tiles, stripes, bumps.
        let (tiles_key, tiles_hash) = canonical_test_image("test-tiles.png");
        let (stripes_key, stripes_hash) = canonical_test_image("test-stripes.png");
        let (bumps_key, bumps_hash) = canonical_test_image("test-bumps.png");
        // The §2.1 full hashes, asserted as a guard against fixture drift.
        assert_eq!(tiles_hash, "f7637c886ccd5a82bed7e323b7614cc17ae4b0298b397427954bc8f71a78d4c8");
        assert_eq!(stripes_hash, "3e4c6adcf34f4dfba63a34eb020c8f7b18d2408a1b575b12a67d4e9485aa97ad");
        assert_eq!(bumps_hash, "cb408b28b25e3f44a61e7e163b3641fbece16d49e1a3ff41fd427f11674eaea2");
        let vec = vec![
            (tiles_key.clone(), tiles_hash),
            (stripes_key.clone(), stripes_hash),
            (bumps_key.clone(), bumps_hash),
        ];
        let manifest = build_manifest_call(vec.iter().cloned().collect());
        let text = serde_json::to_string(&manifest).unwrap();
        let bumps_at = text.find(&bumps_key).expect("bumps key in JSON");
        let stripes_at = text.find(&stripes_key).expect("stripes key in JSON");
        let tiles_at = text.find(&tiles_key).expect("tiles key in JSON");
        assert!(bumps_at < stripes_at && stripes_at < tiles_at, "keys not sorted: {text}");
        // Build twice → identical JSON except `generated_unix_secs`.
        let second = build_manifest_call(vec.iter().cloned().collect());
        let mut first_value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let mut second_value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&second).unwrap()).unwrap();
        first_value["generated_unix_secs"] = serde_json::json!(0);
        second_value["generated_unix_secs"] = serde_json::json!(0);
        assert_eq!(first_value, second_value);
    }

    #[test]
    fn build_manifest_writes_some_empty_map() {
        let manifest = build_manifest_call(BTreeMap::new());
        let text = serde_json::to_string(&manifest).unwrap();
        assert!(text.contains("\"images\":{}"), "expected empty images map: {text}");
        let back: RenderManifest = serde_json::from_str(&text).unwrap();
        assert_eq!(back.inputs.images, Some(BTreeMap::new()));
    }

    #[test]
    fn relative_image_key_is_unchecked() {
        let dir = fresh_dir("m21");
        // A same-named file exists under the manifest directory, so the
        // fallbacks COULD resolve the relative key if they were reached.
        let repo_img = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/textures/test-tiles.png");
        let bytes = std::fs::read(&repo_img).unwrap();
        write_bytes(&dir.join("textures/test-tiles.png"), &bytes);
        let hash = sha256_hex(&bytes);
        let manifest = fixture_manifest(
            &dir,
            2,
            Some(BTreeMap::from([("textures/test-tiles.png".to_string(), hash)])),
        );
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(
            report.unchecked,
            vec!["image textures/test-tiles.png is not an absolute path — input hash not re-checked".to_string()]
        );
    }

    #[test]
    fn schema0_with_images_key_ignores_images() {
        let dir = fresh_dir("m22");
        let (path, _) = temp_image(&dir, "img.png", b"image-bytes\n");
        let wrong = "0".repeat(64);
        let manifest = fixture_manifest(&dir, 0, Some(BTreeMap::from([(path, wrong)])));
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(
            report.unchecked,
            vec!["images not recorded (manifest schema 0 predates image hashing) — input hashes not re-checked".to_string()]
        );
    }

    #[test]
    fn future_schema3_missing_key_skips_with_note() {
        let dir = fresh_dir("m23");
        let manifest = fixture_manifest(&dir, 3, None);
        let report = verify_fabricated(&dir, &manifest);
        assert_eq!(report.verdict, ManifestVerdict::Match);
        assert_eq!(
            report.unchecked,
            vec!["images not checked (manifest schema 3 is newer than this verifier, which understands up to schema 2) — input hashes not re-checked".to_string()]
        );
    }

    #[test]
    fn full_problem_order() {
        let dir = fresh_dir("m24");
        let (img_path, img_hash) = temp_image(&dir, "img.png", b"image-bytes\n");
        let inc_path = dir.join("inc.toml");
        write_bytes(&inc_path, b"include = true\n");
        let inc_hash = sha256_hex(b"include = true\n");
        let log_path = dir.join("m24-input.log");
        write_bytes(&log_path, b"log-bytes\n");
        let log_hash = sha256_hex(b"log-bytes\n");
        let mut manifest = fixture_manifest(&dir, 2, Some(BTreeMap::from([(img_path.clone(), img_hash.clone())])));
        manifest.inputs.includes = BTreeMap::from([(
            inc_path.to_string_lossy().into_owned(),
            inc_hash.clone(),
        )]);
        manifest.inputs.input_log = Some(log_path.to_string_lossy().into_owned());
        manifest.inputs.input_log_hash = Some(log_hash.clone());
        write_manifest(&dir, &manifest).expect("write fixture manifest");
        // Swap every input, the M2 pattern for each.
        write_bytes(dir.join("scene.toml").as_path(), b"scene = false\n");
        write_bytes(&inc_path, b"include = false\n");
        write_bytes(dir.join("img.png").as_path(), b"different-bytes\n");
        write_bytes(&log_path, b"log-swapped\n");
        let scene_got = sha256_hex(b"scene = false\n");
        let scene_want = sha256_hex(b"scene = true\n");
        let inc_got = sha256_hex(b"include = false\n");
        let img_got = sha256_hex(b"different-bytes\n");
        let log_got = sha256_hex(b"log-swapped\n");
        let scene_str = dir.join("scene.toml").to_string_lossy().into_owned();
        let inc_str = inc_path.to_string_lossy().into_owned();
        let log_str = log_path.to_string_lossy().into_owned();
        let report = verify_manifest(&dir);
        assert_eq!(
            report.verdict,
            ManifestVerdict::Mismatch(vec![
                format!("scene file {scene_str}: hash {scene_got:.12}… != manifest {scene_want:.12}…"),
                format!("include {inc_str}: hash {inc_got:.12}… != manifest {inc_hash:.12}…"),
                image_line(&img_path, &img_got, &img_hash),
                format!("input log {log_str}: hash {log_got:.12}… != manifest {log_hash:.12}…"),
            ])
        );
    }

    #[test]
    fn malformed_images_value_is_mismatch() {
        let dir = fresh_dir("m25");
        let (mut value, _, _, _, _) = json_template(&dir);
        value["inputs"]["images"] = serde_json::json!("not-a-map");
        let report = verify_json_text(&dir, &value.to_string());
        let prefix = load_failure_prefix(&dir);
        match &report.verdict {
            ManifestVerdict::Mismatch(problems) => {
                assert_eq!(problems.len(), 1);
                assert!(
                    problems[0].starts_with(&prefix),
                    "unexpected problem: {}",
                    problems[0]
                );
            }
            other => panic!("expected Mismatch, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_images_keys_is_load_failure() {
        let dir = fresh_dir("m26");
        let (value, _, img_path, _, img_hash) = json_template(&dir);
        let wrong = "0".repeat(64);
        let img_str = img_path.to_string_lossy().into_owned();
        // String surgery on the compact template text: duplicate the
        // `"images"` key inside `inputs`. First a wrong hash, second
        // the correct hash.
        let base = value.to_string();
        let first_entry = format!("\"images\":{{\"{img_str}\":\"{wrong}\"}}");
        let second_entry = format!("\"images\":{{\"{img_str}\":\"{img_hash}\"}}");
        let check = |text: &str| {
            let report = verify_json_text(&dir, text);
            let prefix = load_failure_prefix(&dir);
            match &report.verdict {
                ManifestVerdict::Mismatch(problems) => {
                    assert_eq!(problems.len(), 1);
                    assert!(
                        problems[0].starts_with(&format!("{prefix}duplicate field `images`")),
                        "unexpected problem: {}",
                        problems[0]
                    );
                }
                other => panic!("expected Mismatch, got {other:?}"),
            }
            assert!(report.unchecked.is_empty());
        };
        // The template's own images entry (correct hash) is replaced by
        // the wrong-hash entry, then the correct-hash entry is inserted
        // right after it, still inside `inputs`.
        let original_entry = format!("\"images\":{{\"{img_str}\":\"{img_hash}\"}}");
        let pos = base.find(&original_entry).expect("images entry in template");
        let end = pos + original_entry.len();
        let mut text = String::with_capacity(base.len() + second_entry.len() + 1);
        text.push_str(&base[..pos]);
        text.push_str(&first_entry);
        text.push(',');
        text.push_str(&second_entry);
        text.push_str(&base[end..]);
        check(&text);
        // Reversed order (correct first, wrong second): identical
        // single-problem Mismatch — key order is irrelevant.
        let mut reversed = String::with_capacity(base.len() + first_entry.len() + 1);
        reversed.push_str(&base[..pos]);
        reversed.push_str(&original_entry);
        reversed.push(',');
        reversed.push_str(&first_entry);
        reversed.push_str(&base[end..]);
        check(&reversed);
    }

    fn frames_manifest(dir: &Path, frames: &[(u32, &str)], range: Option<(u32, u32)>) -> RenderManifest {
        let mut m = fixture_manifest(dir, 2, Some(BTreeMap::new()));
        m.render.frames = 8;
        m.render.frame_range = range;
        m.render.fps = Some([24, 1]);
        m.frames = frames
            .iter()
            .map(|(n, h)| FrameEntry { file: format!("frame_{n:06}.png"), raw_hash: h.to_string() })
            .collect();
        m
    }

    fn numbers(m: &RenderManifest) -> Vec<u32> {
        m.frames.iter().map(|f| frame_number(&f.file).unwrap()).collect()
    }

    #[test]
    fn merge_without_existing_is_identity() {
        let dir = fresh_dir("merge0");
        let new = frames_manifest(&dir, &[(0, "a"), (1, "b")], Some((0, 1)));
        let (out, notes) = merge_with_existing(&dir, new.clone());
        assert_eq!(numbers(&out), vec![0, 1]);
        assert!(out.render.shards.is_empty() && notes.is_empty());
    }

    #[test]
    fn merge_two_ranges_unions_frames_and_records_shards() {
        let dir = fresh_dir("merge1");
        let first = frames_manifest(&dir, &[(0, "a"), (1, "b"), (2, "c")], Some((0, 2)));
        write_manifest(&dir, &first).unwrap();
        let second = frames_manifest(&dir, &[(5, "f"), (3, "d"), (4, "e")], Some((3, 5)));
        let (out, notes) = merge_with_existing(&dir, second);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(numbers(&out), vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(out.render.shards.len(), 2);
        assert_eq!(out.render.shards[0].frame_range, Some((0, 2)));
        assert_eq!(out.render.shards[1].frame_range, Some((3, 5)));
        assert_eq!(out.render.shards[1].frames_saved, 3);
        // A third call appends a third shard.
        write_manifest(&dir, &out).unwrap();
        let third = frames_manifest(&dir, &[(6, "g"), (7, "h")], Some((6, 7)));
        let (out3, _) = merge_with_existing(&dir, third);
        assert_eq!(numbers(&out3), (0..8).collect::<Vec<_>>());
        assert_eq!(out3.render.shards.len(), 3);
        assert_eq!(missing_frames(&dir, 8, Some(&out3)).len(), 8, "no PNGs on disk: every frame is missing");
    }

    #[test]
    fn merge_rerender_of_covered_frames_is_single_call() {
        let dir = fresh_dir("merge2");
        let first = frames_manifest(&dir, &[(0, "a"), (1, "b")], None);
        write_manifest(&dir, &first).unwrap();
        let again = frames_manifest(&dir, &[(0, "a"), (1, "b"), (2, "c")], None);
        let (out, notes) = merge_with_existing(&dir, again);
        assert_eq!(numbers(&out), vec![0, 1, 2]);
        assert!(out.render.shards.is_empty() && notes.is_empty());
    }

    #[test]
    fn merge_changed_hash_new_wins_with_note() {
        let dir = fresh_dir("merge3");
        let first = frames_manifest(&dir, &[(0, "a"), (1, "b"), (2, "c")], None);
        write_manifest(&dir, &first).unwrap();
        let shard = frames_manifest(&dir, &[(2, "X")], Some((2, 2)));
        let (out, notes) = merge_with_existing(&dir, shard);
        assert_eq!(out.frames[2].raw_hash, "X");
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains(": 2 ("), "{}", notes[0]);
    }

    #[test]
    fn merge_incompatible_replaces_with_note() {
        let dir = fresh_dir("merge4");
        let first = frames_manifest(&dir, &[(0, "a"), (1, "b")], Some((0, 1)));
        write_manifest(&dir, &first).unwrap();
        for mutate in [
            (|m: &mut RenderManifest| m.render.width = 1920) as fn(&mut RenderManifest),
            |m| m.render.fps = Some([30, 1]),
            |m| m.inputs.scene_hash = Some("other".into()),
            |m| m.render.run_mode = "run".into(),
            |m| m.render.output = Some(crate::scene_file::OutputSettings { transparent_background: true, video: None, ..Default::default() }.record()),
        ] {
            let mut second = frames_manifest(&dir, &[(2, "c")], Some((2, 2)));
            mutate(&mut second);
            let (out, notes) = merge_with_existing(&dir, second);
            assert_eq!(numbers(&out), vec![2]);
            assert!(out.render.shards.is_empty());
            assert!(notes[0].contains("different render"), "{notes:?}");
        }
    }

    #[test]
    fn old_manifest_without_new_fields_loads() {
        let dir = fresh_dir("merge5");
        let (value, _, _, _, _) = json_template(&dir);
        // json_template is a pre-fps manifest: no fps / output / shards.
        assert!(value["render"].get("fps").is_none());
        let m: RenderManifest = serde_json::from_value(value).unwrap();
        assert_eq!((m.render.fps, m.render.output.is_none(), m.render.shards.len()), (None, true, 0));
    }

    #[test]
    fn frame_list_formatting() {
        assert_eq!(format_frame_list(&[0, 1, 2, 5, 7, 8]), "0-2, 5, 7-8");
        assert_eq!(format_frame_list(&[]), "");
    }
}
