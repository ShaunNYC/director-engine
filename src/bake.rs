//! WP-C2: baking `[[probe]] source = "bake"` in the engine.
//!
//! A bake is a render. Before the frames, the scene is rendered again
//! by the engine's own headless path (`headless::run_unified_ext`), once
//! per capture view: six 90-degree square views per capture point, as
//! scene-linear EXR frames (the `[output] format = "exr"` path, before
//! tonemapping). The scene is held at `bake_frame` for every view, and
//! a capture camera replaces the scene camera's pose, projection and
//! exposure (`BakeCapture`, see `headless`). What is captured is the
//! scene exactly as it renders at that frame, minus the camera's own
//! lens effects (bloom, depth of field, motion blur, vignette,
//! chromatic aberration, lens distortion, grain, halftone, colour
//! grading, auto-exposure, post AA and post shader patches) and minus
//! the baked probes themselves on the first bounce.
//!
//! * A reflection probe becomes the six faces at the box centre, in
//!   Bevy's cubemap layout; at render time Bevy's
//!   `GeneratedEnvironmentMapLight` filters it (no filtering here).
//! * An irradiance volume becomes six faces per voxel centre, each set
//!   reduced to the six ambient-cube texels of Bevy's
//!   `IrradianceVolume`: texel(D) = (1/pi) * sum over the captured
//!   texels of L * max(0, D . w) * solid angle, i.e. the irradiance a
//!   surface facing world axis D receives, divided by pi (the unit of
//!   Bevy's diffuse environment maps).
//!
//! The result is cached on disk (see [`cache_dir`]) under a key that
//! hashes everything the bake reads (see [`bake_key`]); a cache hit
//! hands the render the same bytes a fresh bake produces, so frames are
//! identical either way. The render's manifest records the key, the
//! frame, the bounces and the SHA-256 of each probe's texels.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::headless::{BakeCapture, RenderConfig, RenderExtras, SceneKind};
use crate::scene_file::{
    cube_texel_world_dir, volume_texels, ParsedScene, ProbeContent, ProbeKind, SceneProbe, SkyCubemap,
};

/// Bumped whenever the capture or the stored layout changes meaning.
pub const BAKE_FORMAT_VERSION: u32 = 1;

/// The capture camera's EV100: Bevy's default exposure (`Exposure`
/// default, `EV100_BLENDER`). The captures store exposed values, so a
/// baked probe's Bevy intensity is `intensity / exposure`.
pub const CAPTURE_EV100: f32 = bevy::camera::Exposure::EV100_BLENDER;

/// Near plane of the capture cameras, metres.
pub const CAPTURE_NEAR: f32 = 0.02;

/// Bevy's `Exposure::exposure()` for [`CAPTURE_EV100`].
pub fn capture_exposure() -> f32 {
    bevy::camera::Exposure { ev100: CAPTURE_EV100 }.exposure()
}

/// One baked probe in the manifest.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct BakedProbeRecord {
    pub name: String,
    pub kind: String,
    pub bake_size: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<[u32; 3]>,
    /// SHA-256 of the probe's texel bytes (Rgba16Float, Bevy layout).
    pub texels_sha256: String,
}

/// The bake a render used (`inputs.bake` in the manifest).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct BakeRecord {
    /// The cache key (SHA-256 of the bake inputs, see [`bake_key`]).
    pub key: String,
    pub frame: u32,
    pub bounces: u32,
    pub capture_ev100: f32,
    pub probes: Vec<BakedProbeRecord>,
}

/// What [`ensure_bakes`] did.
#[derive(Clone, Debug)]
pub struct BakeOutcome {
    pub record: BakeRecord,
    /// True when the texels came from the cache.
    pub cache_hit: bool,
    /// Wall time of the bake (0 on a hit), seconds.
    pub seconds: f64,
    /// Capture views rendered (0 on a hit).
    pub views: usize,
    pub cache_path: PathBuf,
}

/// What a bake key hashes besides the scene itself.
#[derive(Clone, Debug, Default)]
pub struct BakeInputs {
    /// SHA-256 of the scene file bytes (or of the inline TOML).
    pub scene_hash: Option<String>,
    pub includes: Vec<(String, String)>,
    pub images: Vec<(String, String)>,
}

impl BakeInputs {
    pub fn from_config(cfg: &RenderConfig) -> Self {
        Self {
            scene_hash: cfg.scene_hash.clone(),
            includes: cfg.includes.clone(),
            images: cfg.images.clone(),
        }
    }
}

/// The bake cache: `$DIRECTOR_CACHE_DIR/bake`, else `<project
/// root>/cache/bake` (the root the manifest's asset hashes use: the
/// checkout holding the binary, or `CARGO_MANIFEST_DIR`), else
/// `./cache/bake`.
pub fn cache_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DIRECTOR_CACHE_DIR") {
        return PathBuf::from(d).join("bake");
    }
    let root = crate::manifest::project_root().unwrap_or_else(crate::gltf_spike::asset_root);
    root.join("cache").join("bake")
}

/// SHA-256 of the running executable (the engine build id: a rebuilt
/// binary never reuses a bake, even at the same git commit). Computed
/// once per process.
pub fn engine_build_id() -> String {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| crate::manifest::hash_file(&p).ok())
            .unwrap_or_else(|| "unknown".to_string());
        let e = crate::manifest::current_engine();
        format!("{} {} {} exe {exe}", e.name, e.version, e.git_commit)
    })
    .clone()
}

/// True when the scene has a probe to bake.
pub fn scene_needs_bake(parsed: &ParsedScene) -> bool {
    parsed.probes.iter().any(|p| p.bake.is_some())
}

/// The cache key: SHA-256 over the format version, the engine build
/// id, the scene text hash, every include, image and shipped asset
/// (assets/models, assets/shaders) hash, and every baked probe's
/// parameters. `None` when the scene text has no hash (nothing to key
/// on: the bake runs, uncached).
pub fn bake_key(parsed: &ParsedScene, inputs: &BakeInputs) -> Option<String> {
    let scene_hash = inputs.scene_hash.as_ref()?;
    let mut t = String::new();
    t.push_str(&format!("director-bake v{BAKE_FORMAT_VERSION}\n"));
    t.push_str(&format!("engine {}\n", engine_build_id()));
    t.push_str(&format!("capture ev100 {CAPTURE_EV100} near {CAPTURE_NEAR}\n"));
    t.push_str(&format!("scene {scene_hash}\n"));
    for (p, h) in &inputs.includes {
        t.push_str(&format!("include {p} {h}\n"));
    }
    for (p, h) in &inputs.images {
        t.push_str(&format!("image {p} {h}\n"));
    }
    for (p, h) in crate::manifest::collect_asset_hashes(&crate::gltf_spike::asset_root()) {
        t.push_str(&format!("asset {p} {h}\n"));
    }
    for (i, p) in parsed.probes.iter().enumerate() {
        if let Some(b) = p.bake {
            t.push_str(&format!(
                "probe {i} {} {} pos {:?} size {:?} rot {:?} res {:?} bake {} {} {}\n",
                p.name, p.kind.name(), p.position, p.size, p.rotation_deg, p.resolution, b.size, b.frame, b.bounces
            ));
        }
    }
    Some(crate::manifest::sha256_hex(t.as_bytes()))
}

#[derive(Serialize, Deserialize)]
struct CacheMeta {
    version: u32,
    key: String,
    frame: u32,
    bounces: u32,
    capture_ev100: f32,
    probes: Vec<CacheProbe>,
}

#[derive(Serialize, Deserialize)]
struct CacheProbe {
    index: usize,
    name: String,
    kind: String,
    bake_size: u32,
    /// Reflection: cubemap face edge. Irradiance: voxels per axis.
    dims: [u32; 3],
    file: String,
    sha256: String,
}

/// Fill every baked probe's content: from the cache when present and
/// intact, else by baking (and storing). `force` re-bakes even on a
/// hit. `Ok(None)` = the scene bakes nothing.
pub fn ensure_bakes(parsed: &mut ParsedScene, inputs: &BakeInputs, force: bool) -> Result<Option<BakeOutcome>, String> {
    if !scene_needs_bake(parsed) {
        return Ok(None);
    }
    let first = parsed.probes.iter().find_map(|p| p.bake).expect("a baked probe");
    let key = bake_key(parsed, inputs);
    let dir = key.as_ref().map(|k| cache_dir().join(k));
    let scale = 1.0 / capture_exposure();
    // Already filled in this process (an explicit bake, then the render).
    if !force && parsed.probes.iter().all(|p| p.bake.is_none() || p.content.is_some()) {
        let record = record_for(parsed, key.as_deref().unwrap_or("uncached"), first.frame, first.bounces);
        return Ok(Some(BakeOutcome { record, cache_hit: true, seconds: 0.0, views: 0, cache_path: dir.unwrap_or_default() }));
    }
    if !force {
        if let Some(d) = &dir {
            if let Some(contents) = load_cache(d, parsed) {
                for (i, c) in contents {
                    parsed.probes[i].content = Some(c);
                    parsed.probes[i].content_scale = scale;
                }
                let record = record_for(parsed, key.as_deref().unwrap_or("uncached"), first.frame, first.bounces);
                return Ok(Some(BakeOutcome { record, cache_hit: true, seconds: 0.0, views: 0, cache_path: d.clone() }));
            }
        }
    }
    let t0 = std::time::Instant::now();
    let (contents, views) = run_bake(parsed, first.frame, first.bounces)?;
    let seconds = t0.elapsed().as_secs_f64();
    for (i, c) in &contents {
        parsed.probes[*i].content = Some(c.clone());
        parsed.probes[*i].content_scale = scale;
    }
    if let (Some(d), Some(k)) = (&dir, &key) {
        store_cache(d, k, parsed, first.frame, first.bounces)?;
    }
    let record = record_for(parsed, key.as_deref().unwrap_or("uncached"), first.frame, first.bounces);
    Ok(Some(BakeOutcome {
        record,
        cache_hit: false,
        seconds,
        views,
        cache_path: dir.unwrap_or_default(),
    }))
}

/// `director bake` / MCP `bake_scene`: bake (or load) the scene's
/// probes and describe the outcome as JSON. An error when the scene has
/// no `source = "bake"` probe.
pub fn bake_summary(parsed: &mut ParsedScene, inputs: &BakeInputs, force: bool) -> Result<serde_json::Value, String> {
    if !scene_needs_bake(parsed) {
        return Err(format!(
            "scene {:?} has no [[probe]] with source = \"bake\" (nothing to bake)",
            parsed.name
        ));
    }
    if inputs.scene_hash.is_none() {
        return Err("bake: the scene text has no hash, so the bake cannot be cached".to_string());
    }
    let o = ensure_bakes(parsed, inputs, force)?.expect("scene bakes");
    Ok(serde_json::json!({
        "scene": parsed.name,
        "key": o.record.key,
        "cache_path": o.cache_path.display().to_string(),
        "cache_hit": o.cache_hit,
        "seconds": (o.seconds * 1000.0).round() / 1000.0,
        "capture_views": o.views,
        "frame": o.record.frame,
        "bounces": o.record.bounces,
        "capture_ev100": (o.record.capture_ev100 as f64 * 1000.0).round() / 1000.0,
        "probes": o.record.probes,
    }))
}

fn record_for(parsed: &ParsedScene, key: &str, frame: u32, bounces: u32) -> BakeRecord {
    BakeRecord {
        key: key.to_string(),
        frame,
        bounces,
        capture_ev100: CAPTURE_EV100,
        probes: parsed
            .probes
            .iter()
            .filter_map(|p| {
                let b = p.bake?;
                Some(BakedProbeRecord {
                    name: p.name.clone(),
                    kind: p.kind.name().to_string(),
                    bake_size: b.size,
                    resolution: (p.kind == ProbeKind::Irradiance).then_some(p.resolution),
                    texels_sha256: crate::manifest::sha256_hex(p.content.as_ref().expect("baked").bytes()),
                })
            })
            .collect(),
    }
}

fn load_cache(dir: &Path, parsed: &ParsedScene) -> Option<Vec<(usize, ProbeContent)>> {
    let meta: CacheMeta = serde_json::from_slice(&std::fs::read(dir.join("meta.json")).ok()?).ok()?;
    if meta.version != BAKE_FORMAT_VERSION {
        return None;
    }
    let mut out = Vec::new();
    for (i, p) in parsed.probes.iter().enumerate() {
        let Some(b) = p.bake else { continue };
        let m = meta.probes.iter().find(|m| m.index == i)?;
        if m.name != p.name || m.kind != p.kind.name() || m.bake_size != b.size {
            return None;
        }
        let bytes = std::fs::read(dir.join(&m.file)).ok()?;
        if crate::manifest::sha256_hex(&bytes) != m.sha256 {
            eprintln!("warning: bake cache {}: {} does not match its recorded hash; baking again", dir.display(), m.file);
            return None;
        }
        let content = match p.kind {
            ProbeKind::Reflection => {
                let n = m.dims[0];
                if bytes.len() != (n * n * 6 * 8) as usize {
                    return None;
                }
                ProbeContent::Cubemap(Arc::new(SkyCubemap { face_size: n, data: bytes }))
            }
            ProbeKind::Irradiance => {
                let r = m.dims;
                if r != p.resolution || bytes.len() != (r[0] * 2 * r[1] * 3 * r[2] * 8) as usize {
                    return None;
                }
                ProbeContent::Volume { resolution: r, data: Arc::new(bytes) }
            }
        };
        out.push((i, content));
    }
    Some(out)
}

fn store_cache(dir: &Path, key: &str, parsed: &ParsedScene, frame: u32, bounces: u32) -> Result<(), String> {
    let parent = dir.parent().ok_or("bake cache path has no parent")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("bake cache {}: {e}", parent.display()))?;
    let tmp = parent.join(format!("{key}.tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("bake cache {}: {e}", tmp.display()))?;
    let mut probes = Vec::new();
    for (i, p) in parsed.probes.iter().enumerate() {
        let Some(b) = p.bake else { continue };
        let content = p.content.as_ref().expect("baked");
        let file = format!("probe-{i}.bin");
        std::fs::write(tmp.join(&file), content.bytes()).map_err(|e| format!("bake cache {}: {e}", tmp.display()))?;
        let dims = match content {
            ProbeContent::Cubemap(c) => [c.face_size, c.face_size, 6],
            ProbeContent::Volume { resolution, .. } => *resolution,
        };
        probes.push(CacheProbe {
            index: i,
            name: p.name.clone(),
            kind: p.kind.name().to_string(),
            bake_size: b.size,
            dims,
            file,
            sha256: crate::manifest::sha256_hex(content.bytes()),
        });
    }
    let meta = CacheMeta { version: BAKE_FORMAT_VERSION, key: key.to_string(), frame, bounces, capture_ev100: CAPTURE_EV100, probes };
    std::fs::write(tmp.join("meta.json"), serde_json::to_vec_pretty(&meta).expect("meta serializes"))
        .map_err(|e| format!("bake cache {}: {e}", tmp.display()))?;
    let _ = std::fs::remove_dir_all(dir);
    std::fs::rename(&tmp, dir).map_err(|e| format!("bake cache {}: {e}", dir.display()))?;
    Ok(())
}

/// The capture camera transform for cubemap layer `face` at `p`: the
/// view whose pixel (i, j) looks along `cube_texel_world_dir(face, s,
/// t)` with s = 2 (i + 0.5) / n - 1, t = 2 (j + 0.5) / n - 1.
pub fn face_transform(p: Vec3, face: usize) -> Transform {
    let f = Vec3::from_array(cube_texel_world_dir(face, 0.0, 0.0));
    let up = Vec3::from_array(cube_texel_world_dir(face, 0.0, -1.0)) - f;
    Transform::from_translation(p).looking_to(f, up)
}

/// The capture points of a probe: the box centre for a reflection
/// probe, the voxel centres (x fastest, then y, then z) for a volume.
fn capture_points(p: &SceneProbe) -> Vec<Vec3> {
    match p.kind {
        ProbeKind::Reflection => vec![Vec3::from_array(p.position)],
        ProbeKind::Irradiance => {
            let t = p.transform();
            let [rx, ry, rz] = p.resolution;
            let mut out = Vec::new();
            for z in 0..rz {
                for y in 0..ry {
                    for x in 0..rx {
                        let local = Vec3::new(
                            (x as f32 + 0.5) / rx as f32 - 0.5,
                            (y as f32 + 0.5) / ry as f32 - 0.5,
                            (z as f32 + 0.5) / rz as f32 - 0.5,
                        );
                        out.push(t.transform_point(local));
                    }
                }
            }
            out
        }
    }
}

/// The scene as a capture renders it (see the module docs).
fn capture_scene(parsed: &ParsedScene, size: u32, probes: Vec<SceneProbe>) -> ParsedScene {
    let mut s = parsed.clone();
    s.width = size;
    s.height = size;
    s.output.format = crate::frame_format::FrameFormat::Exr;
    s.output.transparent_background = false;
    s.output.video = None;
    s.post = crate::scene_file::PostSettings { tonemapping: s.post.tonemapping, ..Default::default() };
    s.dof = Default::default();
    s.motion_blur = Default::default();
    s.aa = crate::scene_file::AaSettings { msaa: s.aa.msaa, ..Default::default() };
    s.culling = None;
    if s.shader_patch.as_ref().is_some_and(|p| !p.hook.is_material_hook()) {
        s.shader_patch = None;
    }
    s.audio = None;
    s.params.retain(|b| {
        !["post.", "dof.", "motion-blur.", "color-grading.", "aa."]
            .iter()
            .any(|p| b.address.starts_with(p))
    });
    // Planar reflectors (`[entity.reflector]`) render as their plain
    // StandardMaterial in a capture: no mirrored cameras (one per
    // reflector per capture view would multiply the views, and their
    // image is a screen-space effect of the scene camera), no reflector
    // tracks.
    s.reflectors.clear();
    s.params.retain(|b| {
        !matches!(
            b.prop,
            crate::scene_file::ParamProp::ReflStrength
                | crate::scene_file::ParamProp::ReflBlur
                | crate::scene_file::ParamProp::ReflTint
                | crate::scene_file::ParamProp::ReflFresnel
                | crate::scene_file::ParamProp::ReflDistortion
        )
    });
    s.probes = probes;
    s
}

/// Render `views` of `scene` (held at `frame`) and return each view's
/// RGB texels as half floats, row-major from the top row.
fn render_views(scene: ParsedScene, size: u32, frame: u32, views: Vec<Transform>) -> Result<Vec<Vec<[half::f16; 3]>>, String> {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = views.len();
    let tmp = cache_dir().join(format!(
        "capture-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    let style = scene.style_name.clone();
    let cfg = RenderConfig {
        frames: n as u32,
        out_dir: tmp.clone(),
        width: size,
        height: size,
        pre_roll: 10,
        print_hash: false,
        trace_path: None,
        stride: 1,
        frame_range: None,
        quiet: true,
        scene_file: None,
        scene_hash: None,
        style: Some(style),
        print_manifest: false,
        fixed_step: false,
        seed: None,
        includes: Vec::new(),
        images: Vec::new(),
        behaviours: Vec::new(),
        run_mode: "bake".to_string(),
        input_log: None,
        input_log_hash: None,
        save_at: None,
        save_scene_hash: None,
        load_snapshot: None,
    };
    let extras = RenderExtras {
        bake: Some(BakeCapture { scene_frame: frame, views, current: 0 }),
        ..Default::default()
    };
    let exit = crate::headless::run_unified_ext(cfg, SceneKind::SceneFile(scene), None, extras);
    let code = crate::headless::app_exit_code(exit);
    if code != 0 {
        return Err(format!("bake: the capture render failed (exit code {code}); see the messages above"));
    }
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let path = tmp.join(crate::frame_format::FrameFormat::Exr.colour_file(k as u32));
        let img = crate::frame_format::read_exr(&path)?;
        if img.width != size || img.height != size {
            return Err(format!("bake: capture {} is {}x{}, expected {size}x{size}", path.display(), img.width, img.height));
        }
        let r = img.channel_f16("R")?;
        let g = img.channel_f16("G")?;
        let b = img.channel_f16("B")?;
        out.push((0..r.len()).map(|i| [r[i], g[i], b[i]]).collect());
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(out)
}

/// WP-H4: most capture views one capture run renders. A group with
/// more views (a volume above 512 voxels) is rendered in several runs of
/// at most this many; a group at or under it is one run, exactly as
/// before. Each view is a separate render of the held frame, so the
/// split does not change the captured texels (checked by forcing small
/// chunks with `DIRECTOR_BAKE_CHUNK_VIEWS`, a multiple of 6, see
/// docs/mechanisms.md "Larger baked irradiance volumes").
pub const BAKE_CHUNK_VIEWS: usize = 3072;

fn chunk_views() -> usize {
    std::env::var("DIRECTOR_BAKE_CHUNK_VIEWS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n >= 6 && n % 6 == 0)
        .unwrap_or(BAKE_CHUNK_VIEWS)
}

fn render_views_chunked(scene: ParsedScene, size: u32, frame: u32, views: Vec<Transform>) -> Result<Vec<Vec<[half::f16; 3]>>, String> {
    let chunk = chunk_views();
    if views.len() <= chunk {
        return render_views(scene, size, frame, views);
    }
    let mut out = Vec::with_capacity(views.len());
    for part in views.chunks(chunk) {
        out.extend(render_views(scene.clone(), size, frame, part.to_vec())?);
    }
    Ok(out)
}

/// Solid angle of texel (i, j) of an n x n cube face.
fn texel_solid_angle(i: u32, j: u32, n: u32) -> f64 {
    let a = |x: f64, y: f64| (x * y).atan2((x * x + y * y + 1.0).sqrt());
    let h = 2.0 / n as f64;
    let (x0, y0) = (-1.0 + i as f64 * h, -1.0 + j as f64 * h);
    let (x1, y1) = (x0 + h, y0 + h);
    a(x0, y0) - a(x0, y1) - a(x1, y0) + a(x1, y1)
}

/// Reduce six captured faces (layer order) to the six ambient-cube
/// texels (+X, -X, +Y, -Y, +Z, -Z): the cosine-weighted integral of the
/// captured radiance over the hemisphere around each axis, normalised by
/// the discrete Σ cos·dω (π in the limit).
pub fn ambient_cube(faces: &[Vec<[half::f16; 3]>], n: u32) -> [[f32; 3]; 6] {
    let mut acc = [[0f64; 3]; 6];
    // Σ cos·dω per direction: π analytically; dividing by the discrete
    // sum instead makes a uniform environment exact at any size.
    let mut wsum = [0f64; 6];
    for (face, texels) in faces.iter().enumerate().take(6) {
        for j in 0..n {
            for i in 0..n {
                let s = 2.0 * (i as f32 + 0.5) / n as f32 - 1.0;
                let t = 2.0 * (j as f32 + 0.5) / n as f32 - 1.0;
                let d = Vec3::from_array(cube_texel_world_dir(face, s, t)).normalize();
                let w = texel_solid_angle(i, j, n);
                let l = texels[(j * n + i) as usize];
                for (dir, a) in acc.iter_mut().enumerate() {
                    let axis = dir / 2;
                    let c = if dir % 2 == 0 { d[axis] } else { -d[axis] } as f64;
                    if c > 0.0 {
                        wsum[dir] += c * w;
                        for k in 0..3 {
                            a[k] += l[k].to_f64().max(0.0) * c * w;
                        }
                    }
                }
            }
        }
    }
    let mut out = [[0f32; 3]; 6];
    for ((o, a), ws) in out.iter_mut().zip(acc.iter()).zip(wsum) {
        for k in 0..3 {
            o[k] = (a[k] / ws) as f32;
        }
    }
    out
}

/// Bake every probe with `source = "bake"`: `bounces` passes, each
/// capturing the scene lit by the previous pass's probes (none on the
/// first). Returns (probe index, content) and the number of views.
fn run_bake(parsed: &ParsedScene, frame: u32, bounces: u32) -> Result<(Vec<(usize, ProbeContent)>, usize), String> {
    let baked: Vec<usize> = (0..parsed.probes.len()).filter(|i| parsed.probes[*i].bake.is_some()).collect();
    let mut sizes: Vec<u32> = baked.iter().map(|i| parsed.probes[*i].bake.unwrap().size).collect();
    sizes.sort_unstable();
    sizes.dedup();
    let scale = 1.0 / capture_exposure();
    let mut current: Vec<(usize, ProbeContent)> = Vec::new();
    let mut total_views = 0usize;
    for _bounce in 1..=bounces {
        // The probes this pass's captures see: every file probe, plus
        // the previous pass's baked probes from bounce 2 on.
        let mut seen: Vec<SceneProbe> = Vec::new();
        for (i, p) in parsed.probes.iter().enumerate() {
            if p.bake.is_none() {
                seen.push(p.clone());
            } else if let Some((_, c)) = current.iter().find(|(k, _)| *k == i) {
                let mut q = p.clone();
                q.content = Some(c.clone());
                q.content_scale = scale;
                seen.push(q);
            }
        }
        let mut next: Vec<(usize, ProbeContent)> = Vec::new();
        for &size in &sizes {
            let group: Vec<usize> = baked.iter().copied().filter(|i| parsed.probes[*i].bake.unwrap().size == size).collect();
            let mut views = Vec::new();
            let mut spans = Vec::new();
            for &i in &group {
                let pts = capture_points(&parsed.probes[i]);
                spans.push((i, views.len(), pts.len()));
                for p in pts {
                    for face in 0..6 {
                        views.push(face_transform(p, face));
                    }
                }
            }
            total_views += views.len();
            let scene = capture_scene(parsed, size, seen.clone());
            let frames = render_views_chunked(scene, size, frame, views)?;
            for (i, start, npts) in spans {
                let p = &parsed.probes[i];
                let content = match p.kind {
                    ProbeKind::Reflection => {
                        let mut data = Vec::with_capacity((size * size * 6 * 8) as usize);
                        for face in &frames[start..start + 6] {
                            for px in face {
                                for v in px {
                                    data.extend_from_slice(&v.to_le_bytes());
                                }
                                data.extend_from_slice(&half::f16::from_f32(1.0).to_le_bytes());
                            }
                        }
                        ProbeContent::Cubemap(Arc::new(SkyCubemap { face_size: size, data }))
                    }
                    ProbeKind::Irradiance => {
                        let cubes: Vec<[[f32; 3]; 6]> = (0..npts)
                            .map(|k| ambient_cube(&frames[start + 6 * k..start + 6 * k + 6], size))
                            .collect();
                        let [rx, ry, _] = p.resolution;
                        let data = volume_texels(p.resolution, |x, y, z, d| {
                            cubes[((z * ry + y) * rx + x) as usize][d]
                        });
                        ProbeContent::Volume { resolution: p.resolution, data: Arc::new(data) }
                    }
                };
                next.push((i, content));
            }
        }
        next.sort_by_key(|(i, _)| *i);
        current = next;
    }
    Ok((current, total_views))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each capture camera's pixel (i, j) looks along the cubemap
    /// texel direction the bake stores it as.
    #[test]
    fn face_cameras_match_the_cubemap_layout() {
        for face in 0..6 {
            let t = face_transform(Vec3::new(1.0, 2.0, 3.0), face);
            for &(s, tt) in &[(0.0f32, 0.0f32), (0.5, -0.25), (-0.75, 0.6), (0.9, 0.9)] {
                let d = Vec3::from_array(cube_texel_world_dir(face, s, tt));
                let v = t.rotation.inverse() * d;
                assert!(v.z < 0.0, "face {face}: direction behind the camera");
                // Bevy view space: -Z forward, +X right, +Y up; image
                // row j grows downward.
                let x = v.x / -v.z;
                let y = v.y / -v.z;
                assert!((x - s).abs() < 1e-5 && (y + tt).abs() < 1e-5, "face {face} ({s}, {tt}) -> ({x}, {y})");
            }
        }
    }

    #[test]
    fn texel_solid_angles_cover_the_sphere() {
        let n = 8;
        let mut total = 0.0;
        for j in 0..n {
            for i in 0..n {
                total += texel_solid_angle(i, j, n);
            }
        }
        assert!((total * 6.0 - 4.0 * std::f64::consts::PI).abs() < 1e-9);
    }

    /// A uniform environment of radiance L gives every ambient-cube
    /// texel L (irradiance pi L over pi); light from +Y only reaches the
    /// +Y texel and none of -Y.
    #[test]
    fn ambient_cube_of_known_environments() {
        let n = 16;
        let one = half::f16::from_f32(1.0);
        let zero = half::f16::from_f32(0.0);
        let uniform: Vec<Vec<[half::f16; 3]>> = (0..6).map(|_| vec![[one; 3]; (n * n) as usize]).collect();
        for c in ambient_cube(&uniform, n) {
            for v in c {
                assert!((v - 1.0).abs() < 1e-4, "{v}");
            }
        }
        let mut up: Vec<Vec<[half::f16; 3]>> = (0..6).map(|_| vec![[zero; 3]; (n * n) as usize]).collect();
        up[2] = vec![[one; 3]; (n * n) as usize];
        let c = ambient_cube(&up, n);
        assert_eq!(c[3], [0.0; 3]);
        assert!(c[2][0] > 0.5 && c[2][0] < 1.0);
        // Sideways faces see part of the +Y face.
        assert!(c[0][0] > 0.0 && c[0][0] < c[2][0]);
    }
}
