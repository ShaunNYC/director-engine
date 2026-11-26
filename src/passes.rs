//! Auxiliary render passes: `object_id`, `depth`, `normal`.
//!
//! A render-request option (`director render --passes ...`, MCP
//! `render_scene passes`), never a scene key. Each requested pass writes
//! one extra image per frame next to the colour frame
//! (`frame_000012.depth.png`, ...) and is listed in a separate
//! `passes` block of `manifest.json`.
//!
//! Mechanism: the same scene is rendered AGAIN in its own App run (the
//! colour render has already finished and is never touched), with
//! * every mesh material replaced by [`AuxMaterial`] (one Bevy
//!   `Material`, so the stock mesh pipeline does the work: transforms,
//!   skinning, morph targets, instancing, depth test, back-face culling),
//! * the camera stripped of every post effect (bloom, AO, DOF, motion
//!   blur, AA, fog, volumetrics, SSR, transmission, grain / halftone /
//!   auto-exposure / post patch, prepasses), `Tonemapping::None`,
//!   `Msaa::Off`,
//! * an `Rgba8Unorm` capture target, so shader values reach the CPU
//!   bit-exact, read back through the same copy path as colour frames.
//!
//! One run covers `object_id` + `depth` (packed into one RGBA8 texel:
//! id in r/g, 16-bit depth in b/a); a second run covers `normal`. Frames
//! are a pure function of the frame index, so pass frame N matches
//! colour frame N regardless of range / stride.
//!
//! What a pass sees: every named scene object (entities incl. kit parts,
//! instanced rows and loop-10 particles under their expanded names,
//! heightmap terrains, glTF models with all their meshes, simulated
//! emitters, the water surface). Unnamed set dressing (sky dome, sun
//! disc, decals, outline shells, cookie occluders, the HUD) is hidden:
//! it is background. Alpha (mask / blend) is ignored: every drawn
//! triangle is opaque in a pass. Supported styles: pbr, toon, flat,
//! wire (the material swap is style-independent).

use bevy::prelude::*;
use bevy::{
    asset::Asset,
    pbr::{Material, MaterialPlugin},
    reflect::TypePath,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::frame_format::FrameFormat;
use crate::headless::{RenderConfig, RenderExtras, SceneKind};
use crate::scene_file::ParsedScene;

/// Passes that can be requested, in canonical order.
pub const PASS_NAMES: [&str; 3] = ["depth", "normal", "object_id"];

/// Legend file written next to the frames when `object_id` is rendered.
pub const LEGEND_FILE: &str = "object_id_legend.json";

/// One auxiliary pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PassKind {
    Depth,
    Normal,
    ObjectId,
}

impl PassKind {
    pub fn name(self) -> &'static str {
        match self {
            PassKind::Depth => "depth",
            PassKind::Normal => "normal",
            PassKind::ObjectId => "object_id",
        }
    }

    /// File name of this pass for one frame (the PNG name).
    pub fn file_name(self, frame: u32) -> String {
        format!("frame_{frame:06}.{}.png", self.name())
    }

    /// File extension of this pass in a render of `format`: `exr`
    /// for depth and normal in an EXR render, `png` otherwise
    /// (object_id is always an RGB8 PNG: ids are integers, and the
    /// legend-colour PNG holds them exactly).
    pub fn ext(self, format: FrameFormat) -> &'static str {
        match (self, format) {
            (PassKind::Depth | PassKind::Normal, FrameFormat::Exr) => "exr",
            _ => "png",
        }
    }

    /// File name of this pass for one frame in a render of `format`.
    pub fn file_for(self, frame: u32, format: FrameFormat) -> String {
        format!("frame_{frame:06}.{}.{}", self.name(), self.ext(format))
    }

    pub fn from_name(name: &str) -> Result<PassKind, String> {
        match name {
            "depth" => Ok(PassKind::Depth),
            "normal" => Ok(PassKind::Normal),
            "object_id" => Ok(PassKind::ObjectId),
            "motion" => Err(
                "pass \"motion\" is not supported: Bevy's motion-vector prepass derives the previous transform from the previously RENDERED frame, so a frame's motion would depend on which other frames were rendered (--frame-range / --stride), which breaks frame-index determinism; a deterministic version needs the scene evaluated at two ticks per frame. Supported passes: depth, normal, object_id".to_string(),
            ),
            other => Err(format!(
                "unknown pass {other:?}; supported passes: {}",
                PASS_NAMES.join(", ")
            )),
        }
    }
}

/// Parse a list of pass names (CLI `--passes a,b` split on commas, or
/// the MCP list). Empty names, duplicates and unknown names are hard
/// errors. Returns the passes in canonical order.
pub fn parse_pass_list<S: AsRef<str>>(items: &[S]) -> Result<Vec<PassKind>, String> {
    let mut out: Vec<PassKind> = Vec::new();
    if items.is_empty() {
        return Err(format!(
            "passes: give at least one of {}",
            PASS_NAMES.join(", ")
        ));
    }
    for item in items {
        let name = item.as_ref().trim();
        if name.is_empty() {
            return Err(format!(
                "passes: empty pass name; give a comma-separated list of {}",
                PASS_NAMES.join(", ")
            ));
        }
        let kind = PassKind::from_name(name)?;
        if out.contains(&kind) {
            return Err(format!("passes: {name:?} is listed twice"));
        }
        out.push(kind);
    }
    out.sort();
    Ok(out)
}

/// Parse the CLI form `depth,normal,object_id`.
pub fn parse_pass_spec(spec: &str) -> Result<Vec<PassKind>, String> {
    let items: Vec<&str> = spec.split(',').collect();
    parse_pass_list(&items)
}

/// Validate an explicit depth range (`near < far`, both finite, near >= 0).
pub fn validate_depth_range(near: f32, far: f32) -> Result<(f32, f32), String> {
    if !near.is_finite() || !far.is_finite() || near < 0.0 || far <= near {
        return Err(format!(
            "depth range must satisfy 0 <= NEAR < FAR (finite metres), got {near} {far}"
        ));
    }
    Ok((near, far))
}

/// The default depth range: the scene camera's own near / far. Without
/// `[[camera]]` that is Bevy's `PerspectiveProjection` defaults (0.1 /
/// 1000). With `[[camera]]` it is the smallest near and the largest far
/// over the scene's cameras (one range per pass directory covers every
/// shot), with near clamped to >= 0 (an orthographic near plane may sit
/// behind the camera; depth is measured from the camera plane).
pub fn default_depth_range(scene: &ParsedScene) -> (f32, f32) {
    if scene.cameras.is_empty() {
        let p = PerspectiveProjection::default();
        return (p.near, p.far);
    }
    let near = scene.cameras.iter().map(|c| c.near()).fold(f32::INFINITY, f32::min).max(0.0);
    let far = scene.cameras.iter().map(|c| c.far()).fold(f32::NEG_INFINITY, f32::max);
    (near, far)
}

// ---------------------------------------------------------------------------
// Object ids and the legend
// ---------------------------------------------------------------------------

/// The scene object a mesh belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Owner {
    /// A `TimelineTarget` name: entity, terrain or glTF model.
    Named(String),
    /// A simulated emitter (`[entity.emitter]`), by index.
    Emitter(usize),
    /// The `[water]` surface.
    Water,
}

/// One legend row.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct LegendEntry {
    pub id: u32,
    pub name: String,
    pub kind: &'static str,
    pub color: [u8; 3],
}

/// Id assignment for one scene: 0 is the background, then 1.. in scene
/// order — entities (incl. kit parts, instanced rows and particles, as
/// expanded at parse time), heightmap terrains, glTF models, simulated
/// emitters, the water surface. Stable across frames by construction
/// (it is a function of the parsed scene only).
#[derive(Clone, Debug)]
pub struct Legend {
    pub entries: Vec<LegendEntry>,
    by_name: HashMap<String, u32>,
    emitters: Vec<u32>,
    water: Option<u32>,
}

/// Largest id the 16-bit encoding carries.
pub const MAX_OBJECT_ID: u32 = 65535;

impl Legend {
    pub fn from_scene(scene: &ParsedScene) -> Result<Legend, String> {
        let mut rows: Vec<(String, &'static str)> = Vec::new();
        for e in &scene.entities {
            rows.push((e.name.clone(), "entity"));
        }
        for t in &scene.heightmaps {
            rows.push((t.name.clone(), "terrain"));
        }
        for m in &scene.models {
            rows.push((m.name.clone(), "model"));
        }
        let first_emitter = rows.len();
        for s in &scene.sim_emitters {
            rows.push((s.name.clone(), "emitter"));
        }
        let water_row = scene.water.as_ref().map(|_| {
            rows.push(("water".to_string(), "water"));
            rows.len() - 1
        });
        if rows.len() as u32 > MAX_OBJECT_ID {
            return Err(format!(
                "object_id: the scene has {} objects; the 16-bit id encoding carries at most {MAX_OBJECT_ID}",
                rows.len()
            ));
        }
        let mut entries = Vec::with_capacity(rows.len());
        let mut by_name = HashMap::new();
        let mut emitters = Vec::new();
        for (i, (name, kind)) in rows.into_iter().enumerate() {
            let id = i as u32 + 1;
            match kind {
                "entity" | "terrain" | "model" => {
                    by_name.entry(name.clone()).or_insert(id);
                }
                "emitter" => emitters.push(id),
                _ => {}
            }
            entries.push(LegendEntry {
                id,
                name,
                kind,
                color: id_color(id),
            });
        }
        let _ = first_emitter;
        Ok(Legend {
            entries,
            by_name,
            emitters,
            water: water_row.map(|r| r as u32 + 1),
        })
    }

    pub fn id_of(&self, owner: &Owner) -> Option<u32> {
        match owner {
            Owner::Named(n) => self.by_name.get(n).copied(),
            Owner::Emitter(i) => self.emitters.get(*i).copied(),
            Owner::Water => self.water,
        }
    }

    /// Legend file contents (stable JSON).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "background": {"id": 0, "color": [0, 0, 0]},
            "encoding": "frame_NNNNNN.object_id.png is RGB8; each pixel is the flat colour of the object drawn there (nearest surface), black = background or unnamed set dressing",
            "entries": self.entries,
        })
    }
}

/// Flat colour of an object id: a bijection on 24-bit values (odd
/// multiply, then an xor-shift), so distinct ids always get distinct
/// colours, neighbouring ids get very different ones, and 0 (the
/// background) stays black.
pub fn id_color(id: u32) -> [u8; 3] {
    let mut x = id.wrapping_mul(0x9E3779) & 0xFF_FFFF;
    x ^= x >> 12;
    x &= 0xFF_FFFF;
    [(x >> 16) as u8, (x >> 8) as u8, x as u8]
}

/// Resolve the scene object a mesh entity belongs to: the nearest
/// ancestor-or-self carrying a `TimelineTarget`, a simulated-emitter
/// mesh, or the water mesh. `None` = unnamed set dressing.
pub fn resolve_owner(
    entity: Entity,
    mesh: &Mesh3d,
    targets: &Query<&crate::timeline::TimelineTarget>,
    parents: &Query<&ChildOf>,
    emitters: &Query<&crate::particle_sim::SimEmitterMesh>,
    water: Option<&crate::water::WaterState>,
) -> Option<Owner> {
    if let Ok(em) = emitters.get(entity) {
        return Some(Owner::Emitter(em.0));
    }
    if let Some(w) = water {
        if w.mesh.id() == mesh.0.id() {
            return Some(Owner::Water);
        }
    }
    let mut cur = entity;
    // Bounded walk (hierarchies are shallow; the bound only guards a
    // malformed cycle).
    for _ in 0..256 {
        if let Ok(t) = targets.get(cur) {
            return Some(Owner::Named(t.0.clone()));
        }
        match parents.get(cur) {
            Ok(p) => cur = p.parent(),
            Err(_) => return None,
        }
    }
    None
}

// ---------------------------------------------------------------------------
// The pass material
// ---------------------------------------------------------------------------

/// The material every mesh wears on an aux run (`assets/shaders/
/// director_aux.wesl`). `params` = (mode, id, near, far).
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct AuxMaterial {
    #[uniform(0)]
    pub params: Vec4,
}

impl Material for AuxMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/director_aux.wesl".into()
    }

    // SSR scenes flip the global default to deferred; a pass is always
    // a plain forward draw of the unlit pass shader.
    fn opaque_render_method(&self) -> bevy_material::OpaqueRendererMethod {
        bevy_material::OpaqueRendererMethod::Forward
    }
}

/// Which aux run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuxMode {
    /// object id in r/g + 16-bit depth in b/a.
    IdDepth,
    /// world-space normal in rgb.
    Normal,
    /// WP-A2: `Rgba32Float` target, world-space unit normal in rgb and
    /// linear view-space depth (metres) in a, as f32. Background: all
    /// zero (a drawn surface always has a unit normal). Used for the
    /// EXR depth / normal passes and the png16 normal pass.
    Float,
}

impl AuxMode {
    /// Shader mode value (`params.x`).
    fn shader_mode(self) -> f32 {
        match self {
            AuxMode::IdDepth => 0.0,
            AuxMode::Normal => 1.0,
            AuxMode::Float => 2.0,
        }
    }
}

/// One written pass file.
#[derive(Clone, Debug, Serialize)]
pub struct PassFile {
    pub frame: u32,
    pub pass: &'static str,
    pub file: String,
    pub raw_hash: String,
}

#[derive(Default, Debug)]
pub struct AuxResults {
    pub files: Vec<PassFile>,
    /// object_id pixels whose decoded id is not in the legend (must be 0).
    pub unknown_id_pixels: u64,
    pub errors: Vec<String>,
}

/// The aux run's state (a resource of the aux App).
#[derive(Resource, Clone)]
pub struct AuxCapture {
    pub mode: AuxMode,
    pub want_depth: bool,
    pub want_id: bool,
    /// WP-A2: wanted from a `Float` run (an `IdDepth` / `Normal` run
    /// ignores it).
    pub want_normal: bool,
    /// The render's frame format: picks the pass file encodings.
    pub format: FrameFormat,
    pub depth_range: (f32, f32),
    pub legend: Arc<Legend>,
    pub out_dir: PathBuf,
    pub results: Arc<Mutex<AuxResults>>,
}

/// Marker: hidden for the aux run (unnamed set dressing, outline shells,
/// UI nodes).
#[derive(Component)]
pub struct AuxHidden;

/// SHA-256 of raw bytes, hex.
fn sha_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

/// Raw hash of a 16-bit greyscale image: SHA-256 of the samples as
/// big-endian u16 (the PNG sample order).
pub fn luma16_raw_hash(img: &image::ImageBuffer<image::Luma<u16>, Vec<u16>>) -> String {
    let mut bytes = Vec::with_capacity(img.as_raw().len() * 2);
    for v in img.as_raw() {
        bytes.extend_from_slice(&v.to_be_bytes());
    }
    sha_hex(&bytes)
}

/// Raw hash of an RGB8 image: SHA-256 of its RGB bytes.
pub fn rgb8_raw_hash(img: &image::RgbImage) -> String {
    sha_hex(img.as_raw())
}

impl AuxCapture {
    /// The render target of this run.
    pub fn target_format(&self) -> bevy::render::render_resource::TextureFormat {
        use bevy::render::render_resource::TextureFormat;
        match self.mode {
            AuxMode::IdDepth | AuxMode::Normal => TextureFormat::Rgba8Unorm,
            AuxMode::Float => TextureFormat::Rgba32Float,
        }
    }

    /// Decode one de-padded read-back buffer (RGBA8, or RGBA f32 for a
    /// `Float` run) into the pass image(s) of this run and write them
    /// (called from `save_captured_frames`).
    pub fn save_frame_raw(&self, frame: u32, w: u32, h: u32, raw: &[u8]) {
        if self.mode == AuxMode::Float {
            self.save_float_frame(frame, w, h, &crate::frame_format::f32_samples(raw));
            return;
        }
        let buf = image::RgbaImage::from_raw(w, h, raw.to_vec())
            .expect("pass buffer has the expected size");
        self.save_frame(frame, &buf);
    }

    /// A `Float` run: depth (EXR `Z`, f32 metres, background +inf) and
    /// normal (EXR R/G/B f32 unit vector, or 16-bit PNG
    /// round(65535 * (0.5 + 0.5 * n)); background 0).
    fn save_float_frame(&self, frame: u32, w: u32, h: u32, px: &[f32]) {
        let mut res = self.results.lock().expect("aux results lock");
        let n = (w * h) as usize;
        let is_bg = |i: usize| px[4 * i] == 0.0 && px[4 * i + 1] == 0.0 && px[4 * i + 2] == 0.0;
        if self.want_depth && self.format == FrameFormat::Exr {
            let z: Vec<f32> = (0..n)
                .map(|i| if is_bg(i) { f32::INFINITY } else { px[4 * i + 3] })
                .collect();
            let name = PassKind::Depth.file_for(frame, self.format);
            let hash = crate::frame_format::f32_channels_raw_hash(&[&z]);
            let written = crate::frame_format::encode_exr(
                w,
                h,
                vec![("Z", crate::frame_format::ExrChannel::F32(z))],
            )
            .and_then(|b| std::fs::write(self.out_dir.join(&name), b).map_err(|e| e.to_string()));
            match written {
                Ok(()) => res.files.push(PassFile { frame, pass: "depth", file: name, raw_hash: hash }),
                Err(e) => res.errors.push(format!("cannot write {name}: {e}")),
            }
        }
        if self.want_normal {
            let name = PassKind::Normal.file_for(frame, self.format);
            let written = if self.format == FrameFormat::Exr {
                let ch: Vec<Vec<f32>> =
                    (0..3).map(|c| (0..n).map(|i| px[4 * i + c]).collect()).collect();
                let hash = crate::frame_format::f32_channels_raw_hash(&[&ch[0], &ch[1], &ch[2]]);
                let mut it = ch.into_iter();
                let (r, g, b) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
                crate::frame_format::encode_exr(
                    w,
                    h,
                    vec![
                        ("R", crate::frame_format::ExrChannel::F32(r)),
                        ("G", crate::frame_format::ExrChannel::F32(g)),
                        ("B", crate::frame_format::ExrChannel::F32(b)),
                    ],
                )
                .and_then(|bytes| {
                    std::fs::write(self.out_dir.join(&name), bytes).map_err(|e| e.to_string())
                })
                .map(|()| hash)
            } else {
                let mut out: image::ImageBuffer<image::Rgb<u16>, Vec<u16>> = image::ImageBuffer::new(w, h);
                for (i, o) in out.pixels_mut().enumerate() {
                    if is_bg(i) {
                        continue;
                    }
                    let enc = |v: f32| ((0.5 + 0.5 * v as f64).clamp(0.0, 1.0) * 65535.0).round() as u16;
                    *o = image::Rgb([enc(px[4 * i]), enc(px[4 * i + 1]), enc(px[4 * i + 2])]);
                }
                let hash = crate::frame_format::u16_be_hash(out.as_raw());
                out.save(self.out_dir.join(&name)).map_err(|e| e.to_string()).map(|()| hash)
            };
            match written {
                Ok(hash) => res.files.push(PassFile { frame, pass: "normal", file: name, raw_hash: hash }),
                Err(e) => res.errors.push(format!("cannot write {name}: {e}")),
            }
        }
    }

    /// Decode one read-back RGBA8 buffer into the pass image(s) of this
    /// run and write them.
    pub fn save_frame(&self, frame: u32, buf: &image::RgbaImage) {
        let (w, h) = buf.dimensions();
        let mut res = self.results.lock().expect("aux results lock");
        match self.mode {
            AuxMode::IdDepth => {
                if self.want_id {
                    let mut out = image::RgbImage::new(w, h);
                    let mut unknown = 0u64;
                    for (px, o) in buf.pixels().zip(out.pixels_mut()) {
                        let id = ((px[0] as u32) << 8) | px[1] as u32;
                        if id == 0 {
                            continue;
                        }
                        if id as usize > self.legend.entries.len() {
                            unknown += 1;
                            continue;
                        }
                        *o = image::Rgb(id_color(id));
                    }
                    res.unknown_id_pixels += unknown;
                    let name = PassKind::ObjectId.file_name(frame);
                    match out.save(self.out_dir.join(&name)) {
                        Ok(()) => res.files.push(PassFile {
                            frame,
                            pass: "object_id",
                            file: name,
                            raw_hash: rgb8_raw_hash(&out),
                        }),
                        Err(e) => res.errors.push(format!("cannot write {name}: {e}")),
                    }
                }
                if self.want_depth {
                    let mut out: image::ImageBuffer<image::Luma<u16>, Vec<u16>> =
                        image::ImageBuffer::new(w, h);
                    for (px, o) in buf.pixels().zip(out.pixels_mut()) {
                        *o = image::Luma([((px[2] as u16) << 8) | px[3] as u16]);
                    }
                    let name = PassKind::Depth.file_name(frame);
                    match out.save(self.out_dir.join(&name)) {
                        Ok(()) => res.files.push(PassFile {
                            frame,
                            pass: "depth",
                            file: name,
                            raw_hash: luma16_raw_hash(&out),
                        }),
                        Err(e) => res.errors.push(format!("cannot write {name}: {e}")),
                    }
                }
            }
            AuxMode::Float => unreachable!("Float runs are decoded by save_float_frame"),
            AuxMode::Normal => {
                let mut out = image::RgbImage::new(w, h);
                for (px, o) in buf.pixels().zip(out.pixels_mut()) {
                    *o = image::Rgb([px[0], px[1], px[2]]);
                }
                let name = PassKind::Normal.file_name(frame);
                match out.save(self.out_dir.join(&name)) {
                    Ok(()) => res.files.push(PassFile {
                        frame,
                        pass: "normal",
                        file: name,
                        raw_hash: rgb8_raw_hash(&out),
                    }),
                    Err(e) => res.errors.push(format!("cannot write {name}: {e}")),
                }
            }
        }
    }
}

/// Wire an aux run into the App (called by `headless::run_unified_ext`).
pub fn install_aux(app: &mut App, aux: AuxCapture) {
    app.add_plugins(MaterialPlugin::<AuxMaterial>::default())
        .add_plugins(crate::asset_order::CanonicalMaterialOrderPlugin::<AuxMaterial>::default())
        .insert_resource(aux)
        .add_systems(PostStartup, aux_strip_camera)
        .add_systems(
            PostUpdate,
            aux_swap_materials
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
}

/// Strip the camera to a plain LDR forward view and set the pass clear
/// value (id 0 / depth 65535, or normal 0,0,0).
#[allow(clippy::type_complexity)]
fn aux_strip_camera(
    mut commands: Commands,
    cams: Query<Entity, With<Camera3d>>,
    mut clear: ResMut<ClearColor>,
    aux: Res<AuxCapture>,
) {
    use bevy::anti_alias::{fxaa::Fxaa, smaa::Smaa};
    use bevy::camera::Hdr;
    use bevy::core_pipeline::prepass::{
        DeferredPrepass, DepthPrepass, MotionVectorPrepass, NormalPrepass,
    };
    use bevy::core_pipeline::tonemapping::Tonemapping;
    use bevy::light::VolumetricFog;
    use bevy::pbr::{
        DistanceFog, ScreenSpaceAmbientOcclusion, ScreenSpaceReflections,
        ScreenSpaceTransmission,
    };
    use bevy::post_process::bloom::Bloom;
    use bevy::post_process::dof::DepthOfField;
    use bevy::post_process::effect_stack::{ChromaticAberration, Vignette};
    use bevy::post_process::motion_blur::MotionBlur;
    use bevy::render::occlusion_culling::OcclusionCulling;
    use bevy::render::view::{DebandDither, Msaa};
    use crate::post::{
        DirectorAutoExposure, DirectorFilmGrain, DirectorHalftone, DirectorShaderPatch,
    };
    for cam in &cams {
        commands
            .entity(cam)
            .remove::<(
                Bloom,
                Hdr,
                ScreenSpaceAmbientOcclusion,
                DepthOfField,
                MotionBlur,
                Fxaa,
                Smaa,
                Vignette,
                ChromaticAberration,
                DistanceFog,
                VolumetricFog,
                ScreenSpaceReflections,
                ScreenSpaceTransmission,
                bevy::core_pipeline::oit::OrderIndependentTransparencySettings,
            )>()
            .remove::<(
                DirectorFilmGrain,
                DirectorHalftone,
                DirectorAutoExposure,
                DirectorShaderPatch,
                OcclusionCulling,
                DepthPrepass,
                NormalPrepass,
                MotionVectorPrepass,
                DeferredPrepass,
            )>()
            .insert((Tonemapping::None, DebandDither::Disabled, Msaa::Off));
    }
    clear.0 = match aux.mode {
        AuxMode::IdDepth => Color::LinearRgba(LinearRgba::new(0.0, 0.0, 1.0, 1.0)),
        AuxMode::Normal => Color::LinearRgba(LinearRgba::new(0.0, 0.0, 0.0, 1.0)),
        AuxMode::Float => Color::LinearRgba(LinearRgba::new(0.0, 0.0, 0.0, 0.0)),
    };
}

/// Give every named mesh its pass material and hide everything else.
/// Waits for the glTF gate (the toon / flat re-materialing pass must
/// finish first; capture is frozen until then anyway). Idempotent:
/// handled entities drop out of the query.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn aux_swap_materials(
    mut commands: Commands,
    aux: Res<AuxCapture>,
    gate: Option<Res<crate::gltf_spike::GltfLoadGate>>,
    mut mats: ResMut<Assets<AuxMaterial>>,
    mut cache: Local<BTreeMap<u32, Handle<AuxMaterial>>>,
    meshes: Query<
        (Entity, &Mesh3d, Has<crate::gltf_spike::OutlineShell>),
        (Without<MeshMaterial3d<AuxMaterial>>, Without<AuxHidden>),
    >,
    targets: Query<&crate::timeline::TimelineTarget>,
    parents: Query<&ChildOf>,
    emitters: Query<&crate::particle_sim::SimEmitterMesh>,
    water: Option<Res<crate::water::WaterState>>,
    ui_nodes: Query<Entity, (With<bevy::ui::Node>, Without<AuxHidden>)>,
) {
    if gate.as_ref().is_some_and(|g| !g.ready) {
        return;
    }
    for node in &ui_nodes {
        commands.entity(node).insert((AuxHidden, Visibility::Hidden));
    }
    for (entity, mesh, is_shell) in &meshes {
        let owner = if is_shell {
            None
        } else {
            resolve_owner(entity, mesh, &targets, &parents, &emitters, water.as_deref())
        };
        let id = owner.as_ref().and_then(|o| aux.legend.id_of(o));
        let Some(id) = id else {
            commands.entity(entity).insert((AuxHidden, Visibility::Hidden));
            continue;
        };
        let (near, far) = aux.depth_range;
        let mode = aux.mode.shader_mode();
        let key = if aux.mode == AuxMode::IdDepth { id } else { 0 };
        let handle = cache
            .entry(key)
            .or_insert_with(|| {
                mats.add(AuxMaterial {
                    params: Vec4::new(mode, key as f32, near, far),
                })
            })
            .clone();
        commands
            .entity(entity)
            .remove::<(
                MeshMaterial3d<StandardMaterial>,
                MeshMaterial3d<crate::style::ToonMaterial>,
                MeshMaterial3d<crate::style::FlatMaterial>,
                MeshMaterial3d<
                    bevy::pbr::decal::ForwardDecalMaterial<StandardMaterial>,
                >,
                MeshMaterial3d<crate::particle_sim::SoftParticleMaterial>,
                bevy::pbr::wireframe::Wireframe,
            )>()
            .insert(MeshMaterial3d(handle));
    }
}

// ---------------------------------------------------------------------------
// Running the passes
// ---------------------------------------------------------------------------

/// What a pass render produced.
#[derive(Clone, Debug)]
pub struct PassReport {
    pub passes: Vec<PassKind>,
    pub depth_range: (f32, f32),
    pub files: Vec<PassFile>,
    /// Present when `object_id` was rendered.
    pub legend: Option<Arc<Legend>>,
    pub legend_hash: Option<String>,
    /// The render's frame format (pass encodings follow it).
    pub format: FrameFormat,
}

/// Render the requested passes for the frames `cfg` describes (same
/// frame count / range / stride / size / pre-roll as the colour render),
/// into `cfg.out_dir`. Scene-file renders only. Writes the legend file
/// when `object_id` is requested. Never writes colour frames or the
/// manifest (see [`merge_into_manifest`]).
pub fn run_passes(
    cfg: &RenderConfig,
    scene: &ParsedScene,
    passes: &[PassKind],
    depth_range: Option<(f32, f32)>,
) -> Result<PassReport, String> {
    if passes.is_empty() {
        return Err("no passes requested".to_string());
    }
    let format = scene.output.format;
    if format == FrameFormat::Exr && depth_range.is_some() {
        return Err("depth_range normalizes the 16-bit PNG depth pass; an EXR render writes depth as f32 metres (no range) — drop depth_range, or render png8 / png16".to_string());
    }
    let depth_range = match depth_range {
        Some((n, f)) => validate_depth_range(n, f)?,
        None => default_depth_range(scene),
    };
    let legend = Arc::new(Legend::from_scene(scene)?);
    let want_id = passes.contains(&PassKind::ObjectId);
    let want_depth = passes.contains(&PassKind::Depth);
    let want_normal = passes.contains(&PassKind::Normal);
    // Runs per format. png8: the original two (id + 16-bit depth
    // packed in RGBA8; RGB8 normal). png16: the same id / depth run,
    // the normal from a float run (16-bit PNG). exr: id from the RGBA8
    // run, depth and normal from one float run.
    let (depth_in_float, normal_in_float) = match format {
        FrameFormat::Png8 => (false, false),
        FrameFormat::Png16 => (false, true),
        FrameFormat::Exr => (true, true),
    };
    let mut modes = Vec::new();
    if want_id || (want_depth && !depth_in_float) {
        modes.push(AuxMode::IdDepth);
    }
    if want_normal && !normal_in_float {
        modes.push(AuxMode::Normal);
    }
    if (want_depth && depth_in_float) || (want_normal && normal_in_float) {
        modes.push(AuxMode::Float);
    }
    std::fs::create_dir_all(&cfg.out_dir)
        .map_err(|e| format!("{}: cannot create output dir: {e}", cfg.out_dir.display()))?;
    let mut files = Vec::new();
    for mode in modes {
        let mut c = cfg.clone();
        c.quiet = true;
        c.print_hash = false;
        c.print_manifest = false;
        c.trace_path = None;
        c.save_at = None;
        let results = Arc::new(Mutex::new(AuxResults::default()));
        let aux = AuxCapture {
            mode,
            want_depth: want_depth && (mode == AuxMode::Float) == depth_in_float,
            want_id,
            want_normal,
            format,
            depth_range,
            legend: legend.clone(),
            out_dir: cfg.out_dir.clone(),
            results: results.clone(),
        };
        let exit = crate::headless::run_unified_ext(
            c,
            SceneKind::SceneFile(scene.clone()),
            None,
            RenderExtras {
                aux: Some(aux),
                ..Default::default()
            },
        );
        let code = crate::headless::app_exit_code(exit);
        if code != 0 {
            return Err(format!("pass render exited with code {code}"));
        }
        let mut r = results.lock().expect("aux results lock");
        if !r.errors.is_empty() {
            return Err(r.errors.join("; "));
        }
        if r.unknown_id_pixels > 0 {
            return Err(format!(
                "object_id: {} pixels decoded to an id outside the legend (the id target is not bit-exact on this driver)",
                r.unknown_id_pixels
            ));
        }
        files.append(&mut r.files);
    }
    files.sort_by(|a, b| (a.frame, a.pass).cmp(&(b.frame, b.pass)));
    let mut legend_hash = None;
    if want_id {
        let text = serde_json::to_string_pretty(&legend.to_json())
            .map_err(|e| format!("cannot serialize legend: {e}"))?;
        let path = cfg.out_dir.join(LEGEND_FILE);
        std::fs::write(&path, &text)
            .map_err(|e| format!("{}: cannot write legend: {e}", path.display()))?;
        legend_hash = Some(sha_hex(text.as_bytes()));
    }
    Ok(PassReport {
        passes: passes.to_vec(),
        depth_range,
        files,
        legend: if want_id { Some(legend) } else { None },
        legend_hash,
        format,
    })
}

/// The manifest's `passes` block for a report.
pub fn passes_block(report: &PassReport) -> serde_json::Value {
    let mut block = serde_json::Map::new();
    block.insert("version".into(), 1.into());
    block.insert(
        "kinds".into(),
        report.passes.iter().map(|p| p.name()).collect::<Vec<_>>().into(),
    );
    // png8 keeps the original block byte for byte; png16 / exr add a
    // `format` key and their own encodings.
    let f = report.format;
    if f != FrameFormat::Png8 {
        block.insert("format".into(), f.name().into());
    }
    block.insert(
        "hash_kind".into(),
        match f {
            FrameFormat::Png8 => "raw-sample-sha256 (object_id / normal: RGB8 bytes; depth: big-endian u16 samples)",
            FrameFormat::Png16 => "raw-sample-sha256 (object_id: RGB8 bytes; depth: big-endian u16 samples; normal: big-endian u16 RGB samples)",
            FrameFormat::Exr => "raw-sample-sha256 (object_id: RGB8 bytes; depth: Z f32 little-endian; normal: R, G, B f32 little-endian, interleaved)",
        }
        .into(),
    );
    if report.passes.contains(&PassKind::Depth) {
        let depth = if f == FrameFormat::Exr {
            serde_json::json!({
                "encoding": "OpenEXR, one f32 channel Z = d, d = linear view-space depth (distance along the camera's forward axis, metres), not normalized; background (no geometry) = +inf",
            })
        } else {
            serde_json::json!({
                "encoding": "16-bit greyscale PNG; v = round(clamp((d - near) / (far - near), 0, 1) * 65535), d = linear view-space depth (distance along the camera's forward axis, metres); background (no geometry) = 65535",
                "near": crate::probe::round_to(report.depth_range.0, 6),
                "far": crate::probe::round_to(report.depth_range.1, 6),
            })
        };
        block.insert("depth".into(), depth);
    }
    if report.passes.contains(&PassKind::Normal) {
        let encoding = match f {
            FrameFormat::Png8 => "RGB8 PNG; rgb = round(255 * (0.5 + 0.5 * n)), n = interpolated mesh vertex normal, unit length, flipped toward the camera on back faces; background = 0,0,0",
            FrameFormat::Png16 => "16-bit RGB PNG; rgb = round(65535 * (0.5 + 0.5 * n)), n = interpolated mesh vertex normal (f32), unit length, flipped toward the camera on back faces; background = 0,0,0",
            FrameFormat::Exr => "OpenEXR, f32 channels R, G, B = n, n = interpolated mesh vertex normal, unit length, flipped toward the camera on back faces; background = 0,0,0",
        };
        block.insert(
            "normal".into(),
            serde_json::json!({
                "space": "world",
                "encoding": encoding,
            }),
        );
    }
    if let (Some(legend), Some(hash)) = (&report.legend, &report.legend_hash) {
        block.insert(
            "object_id".into(),
            serde_json::json!({
                "legend": LEGEND_FILE,
                "legend_hash": hash,
                "objects": legend.entries.len(),
                "background": [0, 0, 0],
            }),
        );
    }
    block.insert(
        "files".into(),
        serde_json::to_value(&report.files).unwrap_or_default(),
    );
    serde_json::Value::Object(block)
}

/// Write `manifest` into `out_dir` with a `passes` block appended. The
/// manifest's own fields are serialized through `RenderManifest`
/// (`serde(flatten)`), so their order and formatting stay exactly as
/// the renderer writes them.
pub fn write_manifest_with_passes(
    out_dir: &Path,
    manifest: &crate::manifest::RenderManifest,
    block: serde_json::Value,
) -> Result<PathBuf, String> {
    #[derive(Serialize)]
    struct WithPasses<'a> {
        #[serde(flatten)]
        manifest: &'a crate::manifest::RenderManifest,
        passes: serde_json::Value,
    }
    let text = serde_json::to_string_pretty(&WithPasses { manifest, passes: block })
        .map_err(|e| format!("cannot serialize manifest: {e}"))?;
    let path = out_dir.join("manifest.json");
    std::fs::write(&path, text)
        .map_err(|e| format!("{}: cannot write manifest: {e}", path.display()))?;
    Ok(path)
}

/// The `passes` block of the manifest in `dir`, if any.
pub fn existing_block(dir: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("passes").cloned()
}

fn block_depth(block: &serde_json::Value) -> Option<(f64, f64)> {
    let d = block.get("depth")?;
    Some((d.get("near")?.as_f64()?, d.get("far")?.as_f64()?))
}

/// Combine the `passes` block already in a directory with the block of
/// this call (multi-call renders: frame ranges, stride, resume). Kinds
/// are united, file entries are united by file name (this call's entry
/// wins). A depth range or object-id legend that differs from the one
/// the directory already lists is a hard error: one directory holds
/// one consistent set of pass images.
pub fn merge_blocks(old: &serde_json::Value, new: &serde_json::Value) -> Result<serde_json::Value, String> {
    if let (Some(a), Some(b)) = (block_depth(old), block_depth(new)) {
        if a != b {
            return Err(format!(
                "passes: the directory's depth pass uses near/far {} / {}, this call {} / {}; use the same depth_range, or a new output directory",
                a.0, a.1, b.0, b.1
            ));
        }
    }
    let legend_hash =
        |b: &serde_json::Value| b.get("object_id").and_then(|o| o.get("legend_hash")).cloned();
    if let (Some(a), Some(b)) = (legend_hash(old), legend_hash(new)) {
        if a != b {
            return Err(
                "passes: the directory's object_id legend differs from this scene's; use a new output directory"
                    .to_string(),
            );
        }
    }
    let mut out = new.as_object().cloned().unwrap_or_default();
    for key in ["depth", "normal", "object_id"] {
        if !out.contains_key(key) {
            if let Some(v) = old.get(key) {
                out.insert(key.into(), v.clone());
            }
        }
    }
    let has = |k: &str| {
        [old, new].iter().any(|b| {
            b.get("kinds")
                .and_then(|v| v.as_array())
                .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(k)))
        })
    };
    let kinds: Vec<&str> = PASS_NAMES.iter().copied().filter(|k| has(k)).collect();
    out.insert("kinds".into(), kinds.into());
    let mut files: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    for b in [old, new] {
        for f in b.get("files").and_then(|v| v.as_array()).into_iter().flatten() {
            if let Some(name) = f.get("file").and_then(|v| v.as_str()) {
                files.insert(name.to_string(), f.clone());
            }
        }
    }
    // File names sort by frame, then pass (frame_NNNNNN.<pass>.png).
    out.insert("files".into(), files.into_values().collect::<Vec<_>>().into());
    Ok(serde_json::Value::Object(out))
}

/// Add this call's `passes` block to `out_dir/manifest.json`, merged
/// with the block already there (see [`merge_blocks`]).
pub fn merge_into_manifest(out_dir: &Path, report: &PassReport) -> Result<PathBuf, String> {
    let manifest = crate::manifest::load_manifest(out_dir)?;
    let new = passes_block(report);
    let block = match existing_block(out_dir) {
        Some(old) => merge_blocks(&old, &new)?,
        None => new,
    };
    write_manifest_with_passes(out_dir, &manifest, block)
}

/// Before a colour render rewrites `dir/manifest.json`: the `passes`
/// block to carry into the new manifest, or None. The block survives
/// only a compatible multi-call merge (`manifest::incompatibility`
/// None), and only for frames whose colour hash this call left
/// unchanged; entries of frames re-rendered with a different hash are
/// dropped (their pass images may be stale). `new` is the manifest the
/// call built, before the merge.
pub fn carried_block(dir: &Path, new: &crate::manifest::RenderManifest) -> Option<serde_json::Value> {
    let mut block = existing_block(dir)?;
    let old = crate::manifest::load_manifest(dir).ok()?;
    if crate::manifest::incompatibility(&old, new).is_some() {
        return None;
    }
    let hash_of = |m: &crate::manifest::RenderManifest| -> BTreeMap<u32, String> {
        m.frames
            .iter()
            .filter_map(|f| crate::manifest::frame_number(&f.file).map(|n| (n, f.raw_hash.clone())))
            .collect()
    };
    let (old_h, new_h) = (hash_of(&old), hash_of(new));
    let files: Vec<serde_json::Value> = block
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| {
            let Some(n) = f.get("frame").and_then(|v| v.as_u64()).map(|n| n as u32) else {
                return false;
            };
            match new_h.get(&n) {
                None => old_h.contains_key(&n),
                Some(h) => old_h.get(&n) == Some(h),
            }
        })
        .collect();
    if files.is_empty() {
        return None;
    }
    block["files"] = files.into();
    Some(block)
}

/// Preflight for a render with passes into `dir`: the depth range must
/// match the one a compatible directory already lists (checked again,
/// exactly, when the blocks merge). Only checked when the directory's
/// manifest binds the same scene hash.
pub fn preflight_dir(dir: &Path, scene_hash: Option<&str>, depth: Option<(f32, f32)>) -> Result<(), String> {
    let (Some(block), Some(hash), Some((n, f))) = (existing_block(dir), scene_hash, depth) else {
        return Ok(());
    };
    let Ok(old) = crate::manifest::load_manifest(dir) else { return Ok(()) };
    if old.inputs.scene_hash.as_deref() != Some(hash) {
        return Ok(());
    }
    if let Some(a) = block_depth(&block) {
        let b = (crate::probe::round_to(n, 6), crate::probe::round_to(f, 6));
        if a != b {
            return Err(format!(
                "passes: {} already holds depth passes with near/far {} / {}, this call asks for {} / {}; use the same depth_range, or a new output directory",
                dir.display(),
                a.0,
                a.1,
                b.0,
                b.1
            ));
        }
    }
    Ok(())
}

/// Raw hash of a pass file on disk, by pass name and file type (see
/// the block's `hash_kind`).
pub fn pass_file_raw_hash(path: &Path, pass: &str) -> Result<String, String> {
    if crate::frame_format::is_exr(path) {
        let img = crate::frame_format::read_exr(path)?;
        return Ok(match pass {
            "depth" => crate::frame_format::f32_channels_raw_hash(&[&img.channel_f32("Z")?]),
            _ => {
                let (r, g, b) = (img.channel_f32("R")?, img.channel_f32("G")?, img.channel_f32("B")?);
                crate::frame_format::f32_channels_raw_hash(&[&r, &g, &b])
            }
        });
    }
    let img = image::open(path).map_err(|e| format!("cannot decode: {e}"))?;
    Ok(match (pass, &img) {
        ("depth", _) => luma16_raw_hash(&img.to_luma16()),
        (_, image::DynamicImage::ImageRgb16(b)) => crate::frame_format::u16_be_hash(b.as_raw()),
        _ => rgb8_raw_hash(&img.to_rgb8()),
    })
}

/// Verify the manifest's `passes` block (if any) against the files on
/// disk: every listed pass file exists and matches its raw hash, and the
/// legend matches its hash. A manifest without the block yields no
/// problems (old manifests verify exactly as before).
pub fn verify_pass_files(dir: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let Ok(text) = std::fs::read_to_string(dir.join("manifest.json")) else {
        return problems;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return problems;
    };
    let Some(block) = value.get("passes") else {
        return problems;
    };
    if let Some(files) = block.get("files").and_then(|f| f.as_array()) {
        for f in files {
            let (Some(file), Some(pass), Some(want)) = (
                f.get("file").and_then(|v| v.as_str()),
                f.get("pass").and_then(|v| v.as_str()),
                f.get("raw_hash").and_then(|v| v.as_str()),
            ) else {
                problems.push(format!("passes: malformed file entry {f}"));
                continue;
            };
            let path = dir.join(file);
            if !path.is_file() {
                problems.push(format!("{file}: missing"));
                continue;
            }
            match pass_file_raw_hash(&path, pass) {
                Ok(got) if got == want => {}
                Ok(got) => problems.push(format!(
                    "{file}: raw hash {got:.12}… != manifest {want:.12}…"
                )),
                Err(e) => problems.push(format!("{file}: {e}")),
            }
        }
    }
    if let Some(want) = block
        .get("object_id")
        .and_then(|o| o.get("legend_hash"))
        .and_then(|v| v.as_str())
    {
        match std::fs::read(dir.join(LEGEND_FILE)) {
            Ok(bytes) => {
                let got = sha_hex(&bytes);
                if got != want {
                    problems.push(format!(
                        "{LEGEND_FILE}: hash {got:.12}… != manifest {want:.12}…"
                    ));
                }
            }
            Err(e) => problems.push(format!("{LEGEND_FILE}: {e}")),
        }
    }
    problems
}

/// Read a legend file back: id -> (name, kind). Used by the probe's
/// visibility statistics and by `get_frames`.
pub fn load_legend(dir: &Path) -> Result<Vec<(u32, String, String, [u8; 3])>, String> {
    let path = dir.join(LEGEND_FILE);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{}: cannot read legend: {e}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("{}: invalid legend JSON: {e}", path.display()))?;
    let mut out = Vec::new();
    for e in v
        .get("entries")
        .and_then(|e| e.as_array())
        .ok_or_else(|| format!("{}: legend has no entries", path.display()))?
    {
        let id = e.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let name = e.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let kind = e.get("kind").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let c = e.get("color").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let color = [
            c.first().and_then(|v| v.as_u64()).unwrap_or(0) as u8,
            c.get(1).and_then(|v| v.as_u64()).unwrap_or(0) as u8,
            c.get(2).and_then(|v| v.as_u64()).unwrap_or(0) as u8,
        ];
        out.push((id, name, kind, color));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_colors_are_distinct_and_background_is_black() {
        assert_eq!(id_color(0), [0, 0, 0]);
        let mut seen = std::collections::HashSet::new();
        for id in 0..=MAX_OBJECT_ID {
            assert!(seen.insert(id_color(id)), "colour collision at id {id}");
        }
        // Neighbouring ids differ strongly (not a gradient).
        let a = id_color(1);
        let b = id_color(2);
        let d: i32 = a.iter().zip(b.iter()).map(|(x, y)| (*x as i32 - *y as i32).abs()).sum();
        assert!(d > 60, "ids 1 and 2 too similar: {a:?} {b:?}");
        // Deterministic.
        assert_eq!(id_color(17), id_color(17));
    }

    #[test]
    fn pass_files_follow_the_frame_format() {
        use crate::frame_format::FrameFormat;
        assert_eq!(PassKind::Depth.file_for(3, FrameFormat::Png8), "frame_000003.depth.png");
        assert_eq!(PassKind::Depth.file_for(3, FrameFormat::Png16), "frame_000003.depth.png");
        assert_eq!(PassKind::Depth.file_for(3, FrameFormat::Exr), "frame_000003.depth.exr");
        assert_eq!(PassKind::Normal.file_for(3, FrameFormat::Exr), "frame_000003.normal.exr");
        assert_eq!(PassKind::ObjectId.file_for(3, FrameFormat::Exr), "frame_000003.object_id.png");
        assert_eq!(PassKind::Depth.file_name(3), PassKind::Depth.file_for(3, FrameFormat::Png8));
    }

    #[test]
    fn pass_list_parsing() {
        assert_eq!(
            parse_pass_spec("object_id,depth").unwrap(),
            vec![PassKind::Depth, PassKind::ObjectId]
        );
        assert_eq!(
            parse_pass_spec("normal").unwrap(),
            vec![PassKind::Normal]
        );
        assert!(parse_pass_spec("depth,depth").unwrap_err().contains("twice"));
        assert!(parse_pass_spec("albedo").unwrap_err().contains("unknown pass"));
        assert!(parse_pass_spec("motion").unwrap_err().contains("not supported"));
        assert!(parse_pass_spec("depth,").unwrap_err().contains("empty"));
        assert!(parse_pass_list::<&str>(&[]).is_err());
        assert_eq!(PassKind::Depth.file_name(12), "frame_000012.depth.png");
    }

    #[test]
    fn depth_range_validation() {
        assert!(validate_depth_range(0.1, 50.0).is_ok());
        assert!(validate_depth_range(5.0, 5.0).is_err());
        assert!(validate_depth_range(-1.0, 5.0).is_err());
        assert!(validate_depth_range(0.0, f32::INFINITY).is_err());
    }

    #[test]
    fn default_depth_range_follows_the_scene_cameras() {
        let base = "name = \"d\"\nstyle = \"pbr\"\nduration_frames = 1\n[[entity]]\nname = \"a\"\nshape = \"cube\"\nsize = [1.0, 1.0, 1.0]\nposition = [0.0, 0.0, 0.0]\ncolor = [200, 200, 200]\n";
        let parse = |extra: &str| crate::scene_file::parse_scene_text(&format!("{base}{extra}"), "t").unwrap();
        // No [[camera]]: Bevy's perspective defaults, as before.
        assert_eq!(default_depth_range(&parse("")), (0.1, 1000.0));
        // One camera: its own near / far.
        assert_eq!(default_depth_range(&parse("[[camera]]\nnear = 0.5\nfar = 80.0\n")), (0.5, 80.0));
        // Orthographic defaults: near 0.
        assert_eq!(
            default_depth_range(&parse("[[camera]]\nprojection = \"orthographic\"\northo_height = 5.0\nfar = 40.0\n")),
            (0.0, 40.0)
        );
        // Several cameras: the union; a near plane behind the camera clamps to 0.
        let multi = "[[camera]]\nname = \"p\"\nnear = 0.2\nfar = 50.0\n[[camera]]\nname = \"o\"\nprojection = \"orthographic\"\northo_height = 5.0\nnear = -3.0\nfar = 90.0\n[[cut]]\nframe = 0\ncamera = \"o\"\n[[cut]]\nframe = 2\ncamera = \"p\"\n";
        let multi = crate::scene_file::parse_scene_text(&format!("{}{multi}", base.replace("duration_frames = 1", "duration_frames = 4")), "t").unwrap();
        assert_eq!(default_depth_range(&multi), (0.0, 90.0));
    }

    #[test]
    fn legend_ids_follow_scene_order() {
        let toml = r#"
name = "legend-test"
style = "pbr"
duration_frames = 1
[[entity]]
name = "a"
shape = "cube"
size = [1.0, 1.0, 1.0]
position = [0.0, 0.0, 0.0]
color = [255, 0, 0]
[[entity]]
name = "b"
shape = "sphere"
size = [0.5]
position = [1.0, 0.0, 0.0]
color = [0, 255, 0]
"#;
        let scene = crate::scene_file::parse_scene_text(toml, "legend test").unwrap();
        let legend = Legend::from_scene(&scene).unwrap();
        let names: Vec<_> = legend.entries.iter().map(|e| (e.id, e.name.as_str())).collect();
        assert_eq!(names, vec![(1, "a"), (2, "b")]);
        assert_eq!(legend.id_of(&Owner::Named("b".into())), Some(2));
        assert_eq!(legend.id_of(&Owner::Named("zzz".into())), None);
        assert_eq!(legend.id_of(&Owner::Water), None);
        assert_eq!(legend.entries[1].color, id_color(2));
    }
}
