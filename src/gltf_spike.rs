//! glTF spike (loop 4, Engineer B) — minimal loader behind the §4 load gate.
//!
//! Scope (the gating decision: no outline shells on imported meshes in
//! the spike): single-file `.glb`
//! models only; styles pbr/toon/flat (`wire` still gated — see
//! `scene_file.rs`); `alphaMode` OPAQUE only, no KHR extensions (any
//! `extensionsUsed` entry is a hard error at scene-parse time, naming the
//! extension). Models are the licensed set fetched by
//! `scripts/fetch-models.sh` (Box, Avocado, BoomBox, Fox, CesiumMan,
//! AnimatedMorphCube); see `ATTRIBUTION.md` and `docs/models.md`.
//! Outlines on glTF meshes (loop 7): in toon, each re-materialed mesh
//! gets an inverted-hull shell child (same parameters as the primitive
//! shells, `NotShadowCaster`, `outline = false` on the entity opts out).
//!
//! How it works:
//! * TOML: `[[entity]]` with `model = "models/Fox.glb"` (asset path under
//!   `assets/`) plus optional `animation = "Walk"`. Parse-time validation
//!   (in `scene_file.rs`) inspects the GLB JSON chunk on disk: the file
//!   must exist, parse as glTF 2.0, use no extensions, and use only OPAQUE
//!   materials; the named animation clip must exist (unnamed clips resolve
//!   by index — CesiumMan's single clip has no name, so it is clip 0).
//! * Load gate: `setup_scene_file` (Startup, before tick 0) issues
//!   `AssetServer::load` for each model's scene + clip handles and records
//!   them in [`GltfLoadGate`]. [`poll_gltf_gate`] (Update) polls
//!   `is_loaded_with_dependencies` on every handle; the `WorldAssetRoot`
//!   entities are spawned only once ALL handles report loaded. While the
//!   gate is pending, `save_captured_frames` discards render buffers
//!   without touching `pre_roll_left` — the same freeze pattern as
//!   pre-roll — so `FrameTick` stays frozen and no captured frame can show
//!   a half-loaded scene. No `AssetServer::load` happens after tick 0, and
//!   no network/filesystem reads happen during capture.
//! * Animation clock: [`drive_gltf_animation`] (Update) seeks each
//!   `AnimationPlayer` to `t = (tick / 24.0) mod clip_duration` seconds —
//!   the tick is the ONLY clock. The player is PAUSED (a playing player
//!   would advance on wall-clock `Time` between seeks, which is
//!   non-deterministic under lavapipe) and re-seeked every frame, so the
//!   pose is a pure function of the frame index. Fox clip: "Walk".
//!   CesiumMan clip: index 0 (unnamed in the file).
//!
//! Toon/flat on glTF meshes (loop 5, Engineer C) is done by
//! RE-MATERIALING, not by changing the loader: the loader still spawns
//! `MeshMaterial3d<StandardMaterial>` exactly as before, and
//! [`rematerialize_gltf`] (Update, chained right after
//! [`poll_gltf_gate`]) swaps each glTF mesh entity's material for a
//! [`crate::style::ToonMaterial`] / [`crate::style::FlatMaterial`] built
//! from the `StandardMaterial` (same base-color/emissive texture
//! handles, bands derived from the base color). The gate stays pending
//! until the swap is verified complete, so no frame can capture a
//! half-re-materialed scene. Skinning needs no special case: custom
//! materials use Bevy's default mesh vertex shader, and skinning is a
//! property of the mesh vertex layout (`SKINNED` def from
//! `setup_morph_and_skinning_defs`, driven by JOINT_INDEX/JOINT_WEIGHT
//! attributes), not of the material — the fragment shader only ever
//! sees the already-skinned `VertexOutput`.
//!
//! Outlines on glTF meshes (loop 7): in toon, `rematerialize_gltf`
//! also spawns one inverted-hull shell child per re-materialed mesh
//! entity (same `[outline]` parameters as the primitive shells,
//! `NotShadowCaster`, skinned meshes clone their `SkinnedMesh` onto the
//! shell so the silhouette follows the animation — with the inflation
//! in BIND space, because the skinned vertex shader ignores the shell's
//! `Transform` scale; see `spawn_gltf_outline_shell`).
//! `outline = false` on the model entity opts out. Flat
//! never gets shells (its edge treatment is the faceting, by design).
//! `wire` on glTF is still gated (see `scene_file.rs`).

use bevy::animation::prelude::{AnimationGraph, AnimationGraphHandle, AnimationNodeIndex};
use bevy::animation::{AnimationClip, AnimationPlayer};
use bevy::asset::LoadState;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::render::render_resource::Face;
use bevy::world_serialization::{WorldAsset, WorldAssetRoot};
use std::path::{Path, PathBuf};

// The animation clock: frame N shows clip time `(N / fps) mod
// duration` seconds, `fps` the scene's frame rate (default 24; see
// `scene_file::Fps::secs_f32`). It was the constant `GLTF_ANIM_FPS =
// 24.0` before `fps` became a scene property.

// ---------------------------------------------------------------------------
// Parse-time file inspection (no Bevy involved)
// ---------------------------------------------------------------------------

/// What the spike needs to know about one `.glb` file, read from its JSON
/// chunk at scene-parse time.
#[derive(Debug)]
pub struct GltfFileInfo {
    /// Animation names in file order; `None` = the clip has no name
    /// (CesiumMan's single clip).
    pub animation_names: Vec<Option<String>>,
    /// `extensionsUsed` entries, if any (must be empty for the spike).
    pub extensions_used: Vec<String>,
    /// Non-OPAQUE materials, as `"material[<i>]: <mode>"` (must be empty).
    pub non_opaque_materials: Vec<String>,
    /// WP-B2: texture fields of material extensions the file uses, as
    /// (extension, field, material index), in file order.
    pub extension_textures: Vec<(String, String, usize)>,
    /// WP-B2: some material has `KHR_materials_transmission`
    /// `transmissionFactor > 0` (the camera then needs
    /// `ScreenSpaceTransmission`, like a shape with `transmission > 0`).
    pub has_transmission: bool,
    /// WP-B2: some material has `KHR_materials_clearcoat`
    /// `clearcoatFactor > 0`.
    pub has_clearcoat: bool,
    /// WP-B2: some material has `KHR_materials_anisotropy`
    /// `anisotropyStrength > 0`.
    pub has_anisotropy: bool,
    /// WP-B2: some material emits (`emissiveFactor` non-zero, which the
    /// glTF default `[0, 0, 0]` is not).
    pub has_emission: bool,
    /// WP-B2: mesh primitives that get no tangents from the loader: no
    /// `TANGENT` attribute and a material without a normal texture
    /// (Bevy generates tangents only for normal-mapped materials), as
    /// `"mesh[<m>].primitive[<p>]"`. Anisotropy needs tangents.
    pub primitives_without_tangents: Vec<String>,
    /// WP-B2: the subset of `primitives_without_tangents` whose material
    /// has `KHR_materials_anisotropy` `anisotropyStrength > 0` (refused:
    /// Bevy's anisotropy path needs tangents).
    pub anisotropic_without_tangents: Vec<String>,
    /// WP-E: nodes, morph targets and clip contents (see [`GltfRig`]).
    pub rig: GltfRig,
    /// WP-I1: every material of the file, in file order (index = glTF
    /// material index), for `[entity.material.per_material]` targeting
    /// and `describe_scene`.
    pub materials: Vec<GltfMaterialInfo>,
    /// WP-I1: some mesh primitive has no `material` (Bevy's loader gives
    /// it the glTF default material, which has no index).
    pub uses_default_material: bool,
}

/// WP-I1: one glTF material as `[entity.material]` overrides see it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GltfMaterialInfo {
    /// The material's `name`, if the file gives one.
    pub name: Option<String>,
    /// `pbrMetallicRoughness.baseColorTexture` is set (Bevy multiplies
    /// `base_color` by it).
    pub base_color_texture: bool,
    /// `pbrMetallicRoughness.metallicRoughnessTexture` is set (Bevy
    /// multiplies `perceptual_roughness` by its G channel and `metallic`
    /// by its B channel).
    pub metallic_roughness_texture: bool,
    /// `normalTexture` is set.
    pub normal_texture: bool,
    /// `emissiveTexture` is set.
    pub emissive_texture: bool,
    /// `occlusionTexture` is set.
    pub occlusion_texture: bool,
}

/// WP-E: what a scene can address inside one `.glb`, read from its JSON
/// chunk at parse time: the nodes of the spawned scene (bones and mesh
/// nodes, by the name Bevy's loader gives them), the morph targets of
/// each mesh node, and each clip's duration and animated nodes. Feeds
/// the clip / morph / bone / attachment checks, their error messages
/// (which list the valid names) and `describe_scene`.
#[derive(Clone, Debug, Default)]
pub struct GltfRig {
    /// Every node of the file, in file order.
    pub nodes: Vec<RigNode>,
    /// One entry per node of the spawned scene whose mesh has morph
    /// targets, in node order.
    pub morph_meshes: Vec<MorphMesh>,
    /// One entry per clip, in file order (index = clip index).
    pub clips: Vec<RigClip>,
}

/// One glTF node.
#[derive(Clone, Debug)]
pub struct RigNode {
    /// The `Name` Bevy 0.20.1's loader gives the node entity
    /// (`bevy_gltf` `node_name`): the glTF name, or `GltfNode<index>`.
    pub name: String,
    /// Parent node index (None = a scene root or an orphan).
    pub parent: Option<usize>,
    /// The node is a joint of some skin (a bone).
    pub joint: bool,
    /// The node carries a mesh.
    pub mesh: Option<usize>,
    /// The node belongs to scene 0, the only scene the engine spawns.
    pub in_scene: bool,
}

/// The morph targets of one mesh node.
#[derive(Clone, Debug)]
pub struct MorphMesh {
    pub node: usize,
    pub node_name: String,
    /// Target count (the largest over the mesh's primitives, as Bevy
    /// sizes `MorphWeights`).
    pub count: usize,
    /// `mesh.extras.targetNames` (the convention Bevy reads into
    /// `Mesh::morph_target_names`); empty when the file names none.
    pub names: Vec<String>,
    /// `mesh.weights` padded with 0 (the rest weights Bevy spawns).
    pub default_weights: Vec<f32>,
}

/// One clip.
#[derive(Clone, Debug)]
pub struct RigClip {
    pub name: Option<String>,
    /// Largest keyframe time over the clip's channels (the input
    /// accessors' `max`), in seconds; 0 when the file gives none.
    pub duration: f32,
    /// Nodes the clip animates (translation / rotation / scale), sorted.
    pub transform_nodes: Vec<usize>,
    /// Nodes whose morph weights the clip animates, sorted.
    pub weight_nodes: Vec<usize>,
}

impl GltfRig {
    /// Node indices of scene 0 whose name is `name`.
    pub fn nodes_named(&self, name: &str) -> Vec<usize> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.in_scene && n.name == name)
            .map(|(i, _)| i)
            .collect()
    }

    /// The names of every node of scene 0, in file order.
    pub fn scene_node_names(&self) -> Vec<&str> {
        self.nodes.iter().filter(|n| n.in_scene).map(|n| n.name.as_str()).collect()
    }

    /// Resolve a node name to its single index, or an error naming the
    /// rule: an unknown name lists the valid ones; a name two nodes
    /// share is ambiguous.
    pub fn resolve_node(&self, name: &str) -> Result<usize, String> {
        let hits = self.nodes_named(name);
        match hits.len() {
            1 => Ok(hits[0]),
            0 => Err(format!(
                "no node named {name:?}; nodes: {}",
                list_or_none(&self.scene_node_names())
            )),
            n => Err(format!(
                "{n} nodes are named {name:?} (glTF names need not be unique) — that name cannot be addressed; rename the nodes in the file"
            )),
        }
    }

    /// `true` if `node` is `ancestor` or below it.
    pub fn is_under(&self, node: usize, ancestor: usize) -> bool {
        let mut cur = Some(node);
        let mut steps = 0;
        while let Some(c) = cur {
            if c == ancestor {
                return true;
            }
            steps += 1;
            if steps > self.nodes.len() {
                return false;
            }
            cur = self.nodes[c].parent;
        }
        false
    }

    /// The morph target names of one mesh, for error messages: the
    /// names when the file has them, else `0..count` indices.
    pub fn describe_targets(m: &MorphMesh) -> String {
        if m.names.is_empty() {
            format!("(unnamed; address by index 0..{})", m.count.saturating_sub(1))
        } else {
            m.names.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(", ")
        }
    }
}

fn list_or_none(v: &[&str]) -> String {
    if v.is_empty() {
        "(none)".to_string()
    } else {
        v.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(", ")
    }
}

/// WP-E: read the rig information out of a glTF JSON document.
pub fn inspect_rig(json: &serde_json::Value) -> GltfRig {
    let arr = |v: Option<&serde_json::Value>| -> Vec<serde_json::Value> {
        v.and_then(|a| a.as_array()).cloned().unwrap_or_default()
    };
    let nodes_json = arr(json.get("nodes"));
    let mut nodes: Vec<RigNode> = nodes_json
        .iter()
        .enumerate()
        .map(|(i, n)| RigNode {
            name: n
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("GltfNode{i}")),
            parent: None,
            joint: false,
            mesh: n.get("mesh").and_then(|v| v.as_u64()).map(|v| v as usize),
            in_scene: false,
        })
        .collect();
    let count = nodes.len();
    for (i, n) in nodes_json.iter().enumerate() {
        for c in arr(n.get("children")) {
            if let Some(c) = c.as_u64().map(|c| c as usize).filter(|c| *c < count) {
                nodes[c].parent = Some(i);
            }
        }
    }
    for skin in arr(json.get("skins")) {
        for j in arr(skin.get("joints")) {
            if let Some(j) = j.as_u64().map(|j| j as usize).filter(|j| *j < count) {
                nodes[j].joint = true;
            }
        }
    }
    // Scene 0 (the engine loads `GltfAssetLabel::Scene(0)`).
    if let Some(scene) = arr(json.get("scenes")).first() {
        let mut stack: Vec<usize> = arr(scene.get("nodes"))
            .iter()
            .filter_map(|v| v.as_u64().map(|v| v as usize))
            .filter(|v| *v < count)
            .collect();
        while let Some(i) = stack.pop() {
            if nodes[i].in_scene {
                continue;
            }
            nodes[i].in_scene = true;
            for c in arr(nodes_json[i].get("children")) {
                if let Some(c) = c.as_u64().map(|c| c as usize).filter(|c| *c < count) {
                    stack.push(c);
                }
            }
        }
    }
    let meshes = arr(json.get("meshes"));
    let mut morph_meshes = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let Some(m) = n.mesh.and_then(|m| meshes.get(m)) else {
            continue;
        };
        if !n.in_scene {
            continue;
        }
        let count = arr(m.get("primitives"))
            .iter()
            .map(|p| arr(p.get("targets")).len())
            .max()
            .unwrap_or(0);
        if count == 0 {
            continue;
        }
        let names: Vec<String> = m
            .get("extras")
            .and_then(|e| e.get("targetNames"))
            .and_then(|t| t.as_array())
            .map(|t| t.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let mut default_weights: Vec<f32> = arr(m.get("weights"))
            .iter()
            .map(|w| w.as_f64().unwrap_or(0.0) as f32)
            .collect();
        default_weights.resize(count.max(default_weights.len()), 0.0);
        morph_meshes.push(MorphMesh {
            node: i,
            node_name: n.name.clone(),
            count: count.max(default_weights.len()),
            // Bevy reads the names only when there is one per target.
            names: if names.len() == count { names } else { Vec::new() },
            default_weights,
        });
    }
    let accessors = arr(json.get("accessors"));
    let clips = arr(json.get("animations"))
        .iter()
        .map(|a| {
            let samplers = arr(a.get("samplers"));
            let mut duration = 0.0f32;
            let mut transform_nodes = Vec::new();
            let mut weight_nodes = Vec::new();
            for ch in arr(a.get("channels")) {
                if let Some(s) = ch
                    .get("sampler")
                    .and_then(|s| s.as_u64())
                    .and_then(|s| samplers.get(s as usize))
                {
                    if let Some(max) = s
                        .get("input")
                        .and_then(|i| i.as_u64())
                        .and_then(|i| accessors.get(i as usize))
                        .and_then(|acc| acc.get("max"))
                        .and_then(|m| m.as_array())
                        .and_then(|m| m.first())
                        .and_then(|m| m.as_f64())
                    {
                        duration = duration.max(max as f32);
                    }
                }
                let target = ch.get("target");
                let node = target.and_then(|t| t.get("node")).and_then(|n| n.as_u64());
                let path = target.and_then(|t| t.get("path")).and_then(|p| p.as_str());
                if let (Some(node), Some(path)) = (node, path) {
                    let list = if path == "weights" { &mut weight_nodes } else { &mut transform_nodes };
                    list.push(node as usize);
                }
            }
            transform_nodes.sort_unstable();
            transform_nodes.dedup();
            weight_nodes.sort_unstable();
            weight_nodes.dedup();
            RigClip {
                name: a.get("name").and_then(|n| n.as_str()).map(str::to_string),
                duration,
                transform_nodes,
                weight_nodes,
            }
        })
        .collect();
    GltfRig { nodes, morph_meshes, clips }
}

/// WP-B2: the glTF material extensions Bevy 0.20.1's loader turns into
/// `StandardMaterial` fields with the engine's feature set, verified
/// by reading `bevy_gltf` 0.20.1 (`loader/mod.rs` `load_material`,
/// `loader/extensions/*`, `bevy_pbr` `gltf.rs`) and rendering a sample
/// model per extension (see `docs/models.md`). Each entry lists the
/// extension's texture fields that are read only under a Bevy cargo
/// feature the engine does NOT enable: a file that uses one of those is
/// a hard error naming the field and the feature, because the texture
/// would be dropped silently. Every other extension stays a hard error.
/// Every texture of the listed extensions is read today: the engine
/// enables `pbr_multi_layer_material_textures`, `pbr_anisotropy_texture`,
/// `pbr_specular_textures` and `pbr_transmission_textures`, so the
/// gated lists are empty; they stay so that turning a feature off
/// re-arms the check instead of dropping textures silently.
pub const LOADED_MATERIAL_EXTENSIONS: &[(&str, &[(&str, &str)])] = &[
    ("KHR_materials_anisotropy", &[]),
    ("KHR_materials_clearcoat", &[]),
    ("KHR_materials_emissive_strength", &[]),
    ("KHR_materials_ior", &[]),
    ("KHR_materials_specular", &[]),
    ("KHR_materials_transmission", &[]),
    ("KHR_materials_volume", &[]),
];

/// WP-B2: the extensions of [`LOADED_MATERIAL_EXTENSIONS`] that the
/// toon and flat re-materialing keeps (it copies base colour, emissive
/// and their textures; every other StandardMaterial field is dropped,
/// so the other extensions are a hard error in those styles).
pub const TOON_FLAT_MATERIAL_EXTENSIONS: &[&str] = &["KHR_materials_emissive_strength"];

/// Asset root for file checks: `CARGO_MANIFEST_DIR` (set by
/// `bootstrap_asset_root` / `cargo run`) else the working directory.
pub fn asset_root() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Inspect a `.glb` file on disk: header + JSON chunk. `Err` names the
/// problem; callers turn it into a scene-parse hard error.
pub fn inspect_gltf_file(path: &Path) -> Result<GltfFileInfo, String> {
    let data = std::fs::read(path)
        .map_err(|e| format!("{}: cannot read glTF file: {e}", path.display()))?;
    if data.len() < 20 || &data[0..4] != b"glTF" {
        return Err(format!(
            "{}: not a .glb file (missing glTF magic)",
            path.display()
        ));
    }
    let version = u32::from_le_bytes(data[4..8].try_into().unwrap());
    if version != 2 {
        return Err(format!(
            "{}: unsupported glTF version {version} (spike needs 2)",
            path.display()
        ));
    }
    let total_len = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    if total_len != data.len() {
        return Err(format!(
            "{}: glTF header length {total_len} != file length {}",
            path.display(),
            data.len()
        ));
    }
    let chunk_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
    let chunk_type = u32::from_le_bytes(data[16..20].try_into().unwrap());
    // "JSON" chunk type.
    if chunk_type != 0x4E4F_534A {
        return Err(format!(
            "{}: first glTF chunk is not JSON (type {chunk_type:#x})",
            path.display()
        ));
    }
    if 20 + chunk_len > data.len() {
        return Err(format!(
            "{}: JSON chunk length {chunk_len} overruns the file",
            path.display()
        ));
    }
    let json: serde_json::Value = serde_json::from_slice(&data[20..20 + chunk_len])
        .map_err(|e| format!("{}: invalid glTF JSON chunk: {e}", path.display()))?;
    let animations = json
        .get("animations")
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default();
    let animation_names = animations
        .iter()
        .map(|a| {
            a.get("name")
                .and_then(|n| n.as_str())
                .map(str::to_string)
        })
        .collect();
    let extensions_used = json
        .get("extensionsUsed")
        .and_then(|e| e.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut non_opaque_materials = Vec::new();
    let mut extension_textures = Vec::new();
    let (mut has_transmission, mut has_clearcoat, mut has_anisotropy, mut has_emission) =
        (false, false, false, false);
    let factor = |m: &serde_json::Value, ext: &str, key: &str| -> f64 {
        m.get("extensions")
            .and_then(|e| e.get(ext))
            .and_then(|e| e.get(key))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
    };
    let materials = json
        .get("materials")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    for (i, m) in materials.iter().enumerate() {
        let mode = m
            .get("alphaMode")
            .and_then(|v| v.as_str())
            .unwrap_or("OPAQUE");
        if mode != "OPAQUE" {
            non_opaque_materials.push(format!("material[{i}]: {mode}"));
        }
        if let Some(exts) = m.get("extensions").and_then(|e| e.as_object()) {
            for (ext, body) in exts {
                if let Some(fields) = body.as_object() {
                    for field in fields.keys().filter(|k| k.ends_with("Texture")) {
                        extension_textures.push((ext.clone(), field.clone(), i));
                    }
                }
            }
        }
        has_transmission |= factor(m, "KHR_materials_transmission", "transmissionFactor") > 0.0;
        has_clearcoat |= factor(m, "KHR_materials_clearcoat", "clearcoatFactor") > 0.0;
        has_anisotropy |= factor(m, "KHR_materials_anisotropy", "anisotropyStrength") > 0.0;
        has_emission |= m
            .get("emissiveFactor")
            .and_then(|v| v.as_array())
            .is_some_and(|c| c.iter().any(|x| x.as_f64().unwrap_or(0.0) > 0.0));
    }
    let material_infos: Vec<GltfMaterialInfo> = materials
        .iter()
        .map(|m| {
            let pbr = m.get("pbrMetallicRoughness");
            let has = |v: Option<&serde_json::Value>, key: &str| v.and_then(|v| v.get(key)).is_some();
            GltfMaterialInfo {
                name: m.get("name").and_then(|n| n.as_str()).map(str::to_string),
                base_color_texture: has(pbr, "baseColorTexture"),
                metallic_roughness_texture: has(pbr, "metallicRoughnessTexture"),
                normal_texture: has(Some(m), "normalTexture"),
                emissive_texture: has(Some(m), "emissiveTexture"),
                occlusion_texture: has(Some(m), "occlusionTexture"),
            }
        })
        .collect();
    let mut uses_default_material = false;
    let mut primitives_without_tangents = Vec::new();
    let mut anisotropic_without_tangents = Vec::new();
    if let Some(meshes) = json.get("meshes").and_then(|m| m.as_array()) {
        for (mi, mesh) in meshes.iter().enumerate() {
            let prims = mesh
                .get("primitives")
                .and_then(|p| p.as_array())
                .cloned()
                .unwrap_or_default();
            for (pi, prim) in prims.iter().enumerate() {
                let has_tangent = prim
                    .get("attributes")
                    .and_then(|a| a.get("TANGENT"))
                    .is_some();
                if prim.get("material").and_then(|v| v.as_u64()).is_none() {
                    uses_default_material = true;
                }
                let material = prim
                    .get("material")
                    .and_then(|v| v.as_u64())
                    .and_then(|i| materials.get(i as usize));
                // bevy_gltf 0.20.1 `needs_tangents`: a normal texture, or
                // (with pbr_multi_layer_material_textures, which the
                // engine enables) a clearcoat normal texture.
                let normal_mapped = material.is_some_and(|m| {
                    m.get("normalTexture").is_some()
                        || m.get("extensions")
                            .and_then(|e| e.get("KHR_materials_clearcoat"))
                            .and_then(|e| e.get("clearcoatNormalTexture"))
                            .is_some()
                });
                if !has_tangent && !normal_mapped {
                    let name = format!("mesh[{mi}].primitive[{pi}]");
                    if material.is_some_and(|m| {
                        factor(m, "KHR_materials_anisotropy", "anisotropyStrength") > 0.0
                    }) {
                        anisotropic_without_tangents.push(name.clone());
                    }
                    primitives_without_tangents.push(name);
                }
            }
        }
    }
    Ok(GltfFileInfo {
        animation_names,
        extensions_used,
        non_opaque_materials,
        extension_textures,
        has_transmission,
        has_clearcoat,
        has_anisotropy,
        has_emission,
        primitives_without_tangents,
        anisotropic_without_tangents,
        rig: inspect_rig(&json),
        materials: material_infos,
        uses_default_material,
    })
}

// ---------------------------------------------------------------------------
// Scene-side reference (filled in by scene_file.rs at parse time)
// ---------------------------------------------------------------------------

/// One `[[entity]]` that references a `.glb` model instead of a primitive
/// shape or a kit assembly.
#[derive(Clone, Debug)]
pub struct GltfModelRef {
    /// Asset path under `assets/`, e.g. `"models/Fox.glb"`.
    pub path: String,
    /// Clip index resolved at parse time (by name, or 0 by default).
    pub clip_index: usize,
    /// Number of clips in the file (0 = static model).
    pub clip_count: usize,
    /// WP-B2: the file's `extensionsUsed` (every entry is one of
    /// [`LOADED_MATERIAL_EXTENSIONS`]; anything else was refused).
    pub extensions: Vec<String>,
    /// WP-B2: see [`GltfFileInfo::has_transmission`].
    pub has_transmission: bool,
    /// WP-B2: see [`GltfFileInfo::has_clearcoat`].
    pub has_clearcoat: bool,
    /// WP-B2: see [`GltfFileInfo::has_anisotropy`].
    pub has_anisotropy: bool,
    /// WP-B2: see [`GltfFileInfo::has_emission`].
    pub has_emission: bool,
    /// WP-B2: see [`GltfFileInfo::primitives_without_tangents`].
    pub primitives_without_tangents: Vec<String>,
    /// WP-E: nodes, morph targets and clips of the file.
    pub rig: std::sync::Arc<GltfRig>,
    /// WP-I1: the file's materials (see [`GltfFileInfo::materials`]).
    pub materials: std::sync::Arc<Vec<GltfMaterialInfo>>,
    /// WP-I1: see [`GltfFileInfo::uses_default_material`].
    pub uses_default_material: bool,
}

/// One model entity in a parsed scene: its reference plus the spawn pose
/// (same fields as a shape entity's position/scale/rotation).
#[derive(Clone, Debug)]
pub struct GltfModelEntity {
    pub name: String,
    pub model: GltfModelRef,
    pub position: [f32; 3],
    pub scale: [f32; 3],
    pub rotation_euler_deg: [f32; 3],
    /// Outline shells on this model's meshes in toon (loop 7):
    /// resolved at parse time from the entity's `outline =` key
    /// (default true). Carried through `PendingGltf` to the spawned
    /// root as a `GltfOutline` component.
    pub outline: bool,
    /// WP-B2 / WP-I1: `[entity.material]` overrides on this model's
    /// materials (empty = the materials exactly as the loader built
    /// them).
    pub material: crate::material::ModelOverrides,
    /// WP-E3: `parent = "<model>/<node>"` (None = top level).
    pub parent: Option<String>,
    /// WP-E: `morph_mode` / `bone_mode` (None = not given = override).
    pub morph_add: Option<bool>,
    pub bone_add: Option<bool>,
    /// WP-G: the entity (and so its modes) came from an `[[include]]`
    /// fragment: an unused mode is the shared model's declaration, not
    /// a dead key in the scene being rendered.
    pub modes_from_fragment: bool,
}

// ---------------------------------------------------------------------------
// Load gate
// ---------------------------------------------------------------------------

/// One model whose loads were issued at Startup and whose root has not
/// been spawned yet.
pub struct PendingGltf {
    pub name: String,
    pub path: String,
    pub scene_handle: Handle<WorldAsset>,
    pub clip_handle: Option<Handle<AnimationClip>>,
    /// Loop 12: the legacy clip's index (the `GltfModelRef` one), so
    /// `[[animation]]` specs naming the same clip can reuse
    /// `clip_handle` instead of loading it twice.
    pub clip_index: usize,
    /// Loop 12: extra clip handles for `[[animation]]` entries on this
    /// model (clip index, handle) — every clip except the legacy one
    /// (which stays in `clip_handle`). The gate waits for these too.
    pub extra_clips: Vec<(usize, Handle<AnimationClip>)>,
    /// Loop 12: the resolved `[[animation]]` specs targeting this
    /// model, in file order (empty = legacy single-clip path).
    pub directed_specs: Vec<crate::animation::AnimSpec>,
    pub transform: Transform,
    /// Outline shells on this model's meshes in toon (loop 7), from
    /// `GltfModelEntity.outline`.
    pub outline: bool,
    /// WP-B2: from `GltfModelEntity.material`; inserted on the root as
    /// [`GltfMaterialOverrides`] when non-empty.
    pub material: crate::material::ModelOverrides,
}

/// WP-B2: StandardMaterial overrides for every mesh of one spawned glTF
/// root (pbr). Read by [`apply_gltf_material_overrides`].
#[derive(Component, Clone, Debug)]
pub struct GltfMaterialOverrides(pub crate::material::ModelOverrides);

/// WP-I1: on a spawned glTF root whose materials were copied for
/// overrides: every copy, in creation order, so `param` tracks on
/// `entity.<model>.color` / `.material.roughness|metalness` can write
/// them each frame.
#[derive(Component, Clone, Debug, Default)]
pub struct GltfOverrideCopies(pub Vec<Handle<StandardMaterial>>);

/// WP-I1: the glTF material index of a loader-built `StandardMaterial`,
/// read from its asset label (`bevy_pbr` `gltf.rs` `on_material` labels
/// it `"<material label>/std"`, and `bevy_gltf` `label.rs` writes the
/// material label as `Material<index>` or `Material<index> (inverted)`).
/// `None` for the glTF default material (`DefaultMaterial/std`) and for
/// materials that do not come from a glTF file (e.g. shapes attached to
/// a model's joints).
pub fn gltf_material_index(handle: &Handle<StandardMaterial>) -> Option<usize> {
    let label = handle.path()?.label()?;
    let rest = label.strip_prefix("Material")?.strip_suffix("/std")?;
    let digits = rest.strip_suffix(" (inverted)").unwrap_or(rest);
    digits.parse().ok()
}

/// WP-I1: the handle is a loader-built material of a glTF file (an
/// indexed material or the default material), not a runtime material of
/// an entity attached to the model.
pub fn is_gltf_loader_material(handle: &Handle<StandardMaterial>) -> bool {
    handle
        .path()
        .and_then(|p| p.label())
        .is_some_and(|l| l.ends_with("/std") && (l.starts_with("Material") || l.starts_with("DefaultMaterial")))
}

/// WP-B2: marker on a glTF mesh entity whose material has been replaced
/// by its overridden copy.
#[derive(Component, Clone, Copy, Debug)]
pub struct GltfMaterialOverridden;

/// Per-model outline flag for one spawned glTF root (loop 7): `true` =
/// this model's meshes get outline shells in toon. Inserted on the
/// root by `poll_gltf_gate` from `PendingGltf.outline`.
#[derive(Component, Clone, Copy, Debug)]
pub struct GltfOutline(pub bool);

/// Marker on a glTF outline shell entity (loop 7). The gate's
/// `std_mats` query excludes these (`Without<OutlineShell>`): a shell
/// carries a black `StandardMaterial`, and without the exclusion it
/// would count as an un-swapped mesh and the gate would never flip.
#[derive(Component, Clone, Copy, Debug)]
pub struct OutlineShell;

/// The §4 load gate. `ready == false` while any model is still loading;
/// `save_captured_frames` discards buffers (tick frozen) until it flips
/// true. Scenes without glTF models never insert this resource, so the
/// pre-existing paths are untouched.
///
/// For toon/flat scenes the gate ALSO waits for re-materialing (see
/// [`rematerialize_gltf`]): `poll_gltf_gate` spawns the roots but leaves
/// `ready == false` when `rematerial_style` is set, and the re-material
/// system flips `ready` only after every glTF mesh entity carries the
/// target material (verified on a frame after the swap, so a late-spawning
/// mesh cannot slip through as PBR).
#[derive(Resource, Default)]
pub struct GltfLoadGate {
    pub pending: Vec<PendingGltf>,
    pub ready: bool,
    /// Spawned model roots (one per model), in scene order. The
    /// re-material system walks their descendants to find mesh entities.
    pub roots: Vec<Entity>,
    /// `Some("toon" | "flat")` when glTF meshes must be re-materialed
    /// to that style; `None` = PBR (no re-materialing, gate flips ready
    /// as soon as the roots spawn, exactly as in the loop-4 spike).
    pub rematerial_style: Option<&'static str>,
    /// WP-B2: some model carries `[entity.material]` overrides (pbr). The
    /// gate then stays pending after the roots spawn until
    /// [`apply_gltf_material_overrides`] has verified every mesh of
    /// those models carries its overridden material. `false` = the
    /// loop-4 behaviour.
    pub material_overrides: bool,
    /// WP-E: the scene has a character plan (pose tracks, rest-pose
    /// resets, bone attachments). The gate then stays pending until
    /// `rig::resolve_rigs` has found the nodes and attached the
    /// children; that system flips `ready` once the re-materialing /
    /// override passes (if any) are done too. `false` = unchanged.
    pub rig_pending: bool,
    /// WP-E: `rematerialize_gltf` finished (used only while
    /// `rig_pending` holds the gate).
    pub rematerial_done: bool,
    /// WP-E: `apply_gltf_material_overrides` finished (same).
    pub overrides_done: bool,
}

/// Animation state for one spawned model root. The `AnimationPlayer`
/// lives on a descendant of the root (added by the glTF loader on the
/// animation-root node); [`attach_gltf_animations`] finds it one frame
/// after the root spawns and wires the graph + clip onto it.
pub struct GltfAnim {
    pub root: Entity,
    pub clip: Handle<AnimationClip>,
    pub duration: f32,
    pub node: Option<AnimationNodeIndex>,
    pub player: Option<Entity>,
    /// Loop 12: `[[animation]]` entries on this model (empty = the
    /// legacy single-clip path above). Each entry carries its own
    /// clip handle + resolved spec; the graph is built from all of
    /// them in file order (see `attach_gltf_animations`).
    pub directed: Vec<DirectedClip>,
}

/// One `[[animation]]` clip wired onto a model root (loop 12).
pub struct DirectedClip {
    /// Resolved `[[animation]]` spec (clip name/index, mode, speed,
    /// weight, start frame) — see `crate::animation::AnimSpec`.
    pub spec: crate::animation::AnimSpec,
    pub handle: Handle<AnimationClip>,
    pub duration: f32,
    pub node: Option<AnimationNodeIndex>,
}

#[derive(Resource, Default)]
pub struct GltfAnims(pub Vec<GltfAnim>);

/// Poll the load gate: when every scene + clip handle reports loaded
/// (with dependencies — textures included), spawn the `WorldAssetRoot`
/// entities and flip the gate ready. A failed load is a hard panic with
/// the file named — a partial scene must never render.
pub fn poll_gltf_gate(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut gate: ResMut<GltfLoadGate>,
    mut anims: ResMut<GltfAnims>,
    clips: Res<Assets<AnimationClip>>,
) {
    if gate.ready {
        return;
    }
    if gate.pending.is_empty() {
        // Roots already spawned. For PBR this is unreachable (ready is
        // set on drain, below); for toon/flat the re-material system
        // owns the ready flip from here — returning without touching
        // `ready` is what keeps the gate pending while it works.
        return;
    }
    for p in &gate.pending {
        if let Some(LoadState::Failed(err)) = asset_server.get_load_state(p.scene_handle.id()) {
            panic!(
                "gltf load gate: failed to load {} (scene): {err}",
                p.path
            );
        }
        if let Some(clip) = &p.clip_handle {
            if let Some(LoadState::Failed(err)) = asset_server.get_load_state(clip.id()) {
                panic!(
                    "gltf load gate: failed to load {} (animation clip): {err}",
                    p.path
                );
            }
        }
    }
    let all_loaded = gate.pending.iter().all(|p| {
        asset_server.is_loaded_with_dependencies(p.scene_handle.id())
            && p
                .clip_handle
                .as_ref()
                .is_none_or(|c| asset_server.is_loaded_with_dependencies(c.id()))
            && p.extra_clips
                .iter()
                .all(|(_, c)| asset_server.is_loaded_with_dependencies(c.id()))
    });
    if !all_loaded {
        return;
    }
    let count = gate.pending.len();
    // Take the pending list out first: the loop below pushes roots into
    // `gate.roots`, which would be a second mutable borrow of `gate`
    // while `gate.pending.drain(..)` still holds the first.
    let pending = std::mem::take(&mut gate.pending);
    for p in pending {
        let root = commands
            .spawn((
                WorldAssetRoot(p.scene_handle.clone()),
                p.transform,
                crate::timeline::TimelineTarget(p.name.clone()),
                GltfOutline(p.outline),
            ))
            .id();
        if !p.material.is_empty() {
            commands
                .entity(root)
                .insert(GltfMaterialOverrides(p.material.clone()));
        }
        gate.roots.push(root);
        if let Some(clip_handle) = p.clip_handle {
            // Duration is known now (the clip is loaded); the graph +
            // player wiring happens in attach_gltf_animations once the
            // loader has spawned the player descendant.
            let duration = clips
                .get(&clip_handle)
                .map(|c| c.duration())
                .unwrap_or(0.0);
            // Loop 12: directed clips — match each spec to its loaded
            // handle by clip index (a spec naming the legacy clip
            // reuses `clip_handle`; every other spec's handle is in
            // `extra_clips`). Durations come from the loaded assets.
            let mut directed = Vec::new();
            for spec in &p.directed_specs {
                let handle = if spec.clip_index == p.clip_index {
                    clip_handle.clone()
                } else {
                    // setup_scene_file loads every directed clip at
                    // Startup; a missing handle here is a programming
                    // error, never a scene error — panic, don't
                    // silently drop the clip.
                    p.extra_clips
                        .iter()
                        .find(|(i, _)| *i == spec.clip_index)
                        .unwrap_or_else(|| {
                            panic!(
                                "gltf load gate: no loaded handle for directed clip {} on {} (clip_index {})",
                                spec.clip_name, p.name, spec.clip_index
                            )
                        })
                        .1
                        .clone()
                };
                let clip_duration = clips.get(&handle).map(|c| c.duration()).unwrap_or(0.0);
                directed.push(DirectedClip {
                    spec: spec.clone(),
                    handle,
                    duration: clip_duration,
                    node: None,
                });
            }
            anims.0.push(GltfAnim {
                root,
                clip: clip_handle,
                duration,
                node: None,
                player: None,
                directed,
            });
        }
    }
    // PBR flips ready here, exactly as in the loop-4 spike. Toon/flat
    // leave the gate pending: rematerialize_gltf flips it only after
    // every glTF mesh entity carries the target material.
    // WP-B2: overrides leave it pending too (apply_gltf_material_overrides
    // flips it).
    if gate.rematerial_style.is_none() && !gate.material_overrides && !gate.rig_pending {
        gate.ready = true;
    }
    eprintln!("gltf load gate: {count} model(s) loaded with dependencies; tick unfreezing");
}

/// Re-material glTF meshes to toon/flat (loop 5, "sample then quantize").
///
/// Runs every frame while the gate is pending with `rematerial_style`
/// set. It walks each spawned root's descendants; every mesh entity
/// still carrying the loader's `MeshMaterial3d<StandardMaterial>` gets
/// that component removed and a `MeshMaterial3d<ToonMaterial>` /
/// `MeshMaterial3d<FlatMaterial>` built from the `StandardMaterial`
/// inserted instead (see `ToonStyle::material_from_standard` /
/// `FlatStyle::material_from_standard`: same texture handles, bands
/// derived from the base color). Nothing else on the entity is touched
/// — `Mesh3d`, `Transform`, `SkinnedMesh`, and the `AnimationPlayer`
/// wiring are all material-independent, so skinned meshes keep
/// animating under the new material (the vertex shader skins the
/// positions before the fragment shader ever sees them).
///
/// The gate flips `ready` only on a frame where the walk finds at least
/// one mesh entity already carrying the target material and ZERO still
/// carrying `StandardMaterial`. The swap itself is a queued command, so
/// it lands after this system runs; the next frame's walk is therefore
/// the verification pass — a frame where meshes have not spawned yet
/// (walk finds nothing) cannot flip the gate, and a mesh that spawns
/// late cannot slip through as PBR, because the gate stays pending
/// (tick frozen, no capture) until the verification frame. PBR scenes
/// and scenes without models return immediately: `rematerial_style` is
/// `None` / `roots` is empty.
pub fn rematerialize_gltf(
    mut commands: Commands,
    mut gate: ResMut<GltfLoadGate>,
    mut std_assets: ResMut<Assets<StandardMaterial>>,
    mut mesh_assets: ResMut<Assets<Mesh>>,
    mut toon_assets: ResMut<Assets<crate::style::ToonMaterial>>,
    mut flat_assets: ResMut<Assets<crate::style::FlatMaterial>>,
    outline_cfg: Option<Res<crate::style::OutlineConfig>>,
    // Loop 7: `[style-params]` overrides, if the scene file gave any.
    // `None` = the scene has no table (or the demo path) — the
    // hard-coded values stand. The resource is inserted by
    // `setup_scene_file` before the loads issue, so it is present here
    // whenever a scene file carries the table.
    params: Option<Res<crate::style::StyleParams>>,
    std_mats: Query<(Entity, &MeshMaterial3d<StandardMaterial>), Without<OutlineShell>>,
    toon_mats: Query<Entity, With<MeshMaterial3d<crate::style::ToonMaterial>>>,
    flat_mats: Query<Entity, With<MeshMaterial3d<crate::style::FlatMaterial>>>,
    meshes: Query<&Mesh3d>,
    skins: Query<&bevy::mesh::skinning::SkinnedMesh>,
    morphs: Query<&bevy::mesh::morph::MeshMorphWeights>,
    // Loop 7 outline flag and WP-I1 overrides, per root (one query:
    // the system is at Bevy's 16-parameter limit).
    root_info: Query<(Option<&GltfOutline>, Option<&GltfMaterialOverrides>)>,
    children: Query<&Children>,
) {
    let Some(style) = gate.rematerial_style else {
        return;
    };
    if gate.ready || gate.roots.is_empty() || gate.rematerial_done {
        return;
    }
    // Outline parameters for glTF shells (loop 7): the scene's
    // `[outline]` table when present, else the defaults (1.06 / black /
    // enabled). Flat never gets shells (its edge treatment is the
    // faceting, by design); toon gets one shell per mesh entity when
    // the scene switch AND the model entity's `outline` flag both say so.
    let outline_cfg = outline_cfg.map(|c| c.clone()).unwrap_or_default();
    let mut saw_standard = 0usize;
    let mut saw_target = 0usize;
    // Depth-first walk of every root's descendants (same pattern as
    // attach_gltf_animations), one root at a time so each subtree
    // knows its own model's outline flag.
    for root in gate.roots.clone() {
        let want_outline = style == "toon"
            && outline_cfg.enabled
            && root_info.get(root).ok().and_then(|(o, _)| o.map(|o| o.0)).unwrap_or(true);
        let mut stack = vec![root];
        while let Some(entity) = stack.pop() {
            if let Ok(kids) = children.get(entity) {
                // WP-K K3: a model attached to one of this model's
                // joints is its own root, walked with its own flags
                // and overrides.
                stack.extend(kids.iter().filter(|k| !gate.roots.contains(k)));
            }
            if let Ok((_, std_handle)) = std_mats.get(entity) {
                saw_standard += 1;
                let Some(std_mat) = std_assets.get(&std_handle.0) else {
                    continue;
                };
                // WP-I1: base-colour overrides (the only ones `convert`
                // accepts in toon / flat) are applied to a copy before
                // the toon / flat material is derived from it.
                let overridden;
                let std_mat = match root_info.get(root).ok().and_then(|(_, o)| o) {
                    Some(over) if is_gltf_loader_material(&std_handle.0) => {
                        let mut m = std_mat.clone();
                        over.0.apply(gltf_material_index(&std_handle.0), &mut m);
                        overridden = m;
                        &overridden
                    }
                    _ => std_mat,
                };
                match style {
                    "toon" => {
                        let mut mat =
                            crate::style::ToonStyle::material_from_standard(std_mat);
                        // Loop 7: same `[style-params]` knobs as the shape
                        // paths (a glTF mesh is never the sun disc, so
                        // keep_emissive = false).
                        if let Some(ov) = &params {
                            ov.apply_toon(&mut mat.params, false);
                        }
                        let handle = toon_assets.add(mat);
                        commands
                            .entity(entity)
                            .remove::<MeshMaterial3d<StandardMaterial>>()
                            .insert(MeshMaterial3d(handle));
                        if want_outline {
                            spawn_gltf_outline_shell(
                                &mut commands,
                                &mut std_assets,
                                &mut mesh_assets,
                                entity,
                                &meshes,
                                &skins,
                                &morphs,
                                &outline_cfg,
                            );
                        }
                    }
                    "flat" => {
                        let mut mat =
                            crate::style::FlatStyle::material_from_standard(std_mat);
                        // Loop 7: same `[style-params]` knobs as the shape
                        // paths.
                        if let Some(ov) = &params {
                            ov.apply_flat(&mut mat.params);
                        }
                        let handle = flat_assets.add(mat);
                        commands
                            .entity(entity)
                            .remove::<MeshMaterial3d<StandardMaterial>>()
                            .insert(MeshMaterial3d(handle));
                    }
                    _ => unreachable!("rematerial_style is only ever toon/flat"),
                }
            } else if toon_mats.get(entity).is_ok() || flat_mats.get(entity).is_ok() {
                saw_target += 1;

            }
        }
    }
    if saw_standard == 0 && saw_target > 0 {
        // WP-E: a pending character rig keeps the gate closed; it opens
        // it itself once its nodes and attachments are in place.
        gate.rematerial_done = true;
        gate.ready = !gate.rig_pending;
        eprintln!(
            "gltf rematerial: {saw_target} mesh(es) re-materialed to {style}; tick unfreezing"
        );
    }
}

/// WP-B2: apply `[entity.material]` overrides to glTF materials (pbr).
///
/// Runs every frame while the gate is pending with `material_overrides`
/// set (never in toon/flat: `convert` refuses overrides there). For each
/// spawned root that carries [`GltfMaterialOverrides`], every mesh
/// entity still carrying the loader's `StandardMaterial` gets a COPY of
/// it with the overrides written ([`crate::material::StandardKnobs::apply`])
/// and the [`GltfMaterialOverridden`] marker. A copy, not an in-place
/// edit: the loader's material assets are shared by every entity that
/// spawns the same file, and an override belongs to one entity. Meshes
/// of one root that share a source material share one copy (cached
/// per root by source id, created in walk order, so the asset ids
/// follow the deterministic spawn order).
///
/// Same verification rule as [`rematerialize_gltf`]: the gate flips
/// `ready` only on a frame whose walk finds at least one overridden
/// mesh and none left to do, so a frame where the meshes have not
/// spawned yet cannot flip it and no capture can show a loader
/// material.
pub fn apply_gltf_material_overrides(
    mut commands: Commands,
    mut gate: ResMut<GltfLoadGate>,
    mut std_assets: ResMut<Assets<StandardMaterial>>,
    std_mats: Query<&MeshMaterial3d<StandardMaterial>, Without<GltfMaterialOverridden>>,
    done: Query<(), With<GltfMaterialOverridden>>,
    overrides: Query<&GltfMaterialOverrides>,
    existing: Query<&GltfOverrideCopies>,
    children: Query<&Children>,
) {
    if gate.ready || !gate.material_overrides || gate.roots.is_empty() || gate.overrides_done {
        return;
    }
    let mut todo = 0usize;
    let mut finished = 0usize;
    for root in gate.roots.clone() {
        let Ok(over) = overrides.get(root) else {
            continue;
        };
        let mut copies: Vec<(AssetId<StandardMaterial>, Handle<StandardMaterial>)> = Vec::new();
        let mut stack = vec![root];
        while let Some(entity) = stack.pop() {
            if let Ok(kids) = children.get(entity) {
                // WP-K K3: a model attached to one of this model's
                // joints (`parent = "<model>/<node>"`) is its own root:
                // this model's overrides must not reach its meshes.
                stack.extend(kids.iter().filter(|k| !gate.roots.contains(k)));
            }
            if done.get(entity).is_ok() {
                finished += 1;
                continue;
            }
            let Ok(handle) = std_mats.get(entity) else {
                continue;
            };
            // WP-I1: only the model's own (loader-built) materials. A
            // shape attached to one of the model's joints is a
            // descendant too, and keeps its own material.
            if !is_gltf_loader_material(&handle.0) {
                continue;
            }
            todo += 1;
            let source = handle.0.id();
            let copy = match copies.iter().find(|(id, _)| *id == source) {
                Some((_, h)) => h.clone(),
                None => {
                    let Some(original) = std_assets.get(&handle.0) else {
                        continue;
                    };
                    let mut m = original.clone();
                    over.0.apply(gltf_material_index(&handle.0), &mut m);
                    let h = std_assets.add(m);
                    copies.push((source, h.clone()));
                    h
                }
            };
            commands
                .entity(entity)
                .insert((MeshMaterial3d(copy), GltfMaterialOverridden));
        }
        if !copies.is_empty() {
            let mut all = existing.get(root).map(|c| c.0.clone()).unwrap_or_default();
            all.extend(copies.into_iter().map(|(_, h)| h));
            commands.entity(root).insert(GltfOverrideCopies(all));
        }
    }
    if todo == 0 && finished > 0 {
        gate.overrides_done = true;
        gate.ready = !gate.rig_pending;
        eprintln!(
            "gltf material overrides: {finished} model mesh(es) carry their overridden material; tick unfreezing"
        );
    }
}

/// Spawn one inverted-hull outline shell as a child of a re-materialed
/// glTF mesh entity (loop 7): the same mechanism as the primitive
/// shells (`ToonStyle::attach_outline`) — same `[outline]` parameters
/// (scene scale/color; the master switch and the per-model flag are
/// already applied by the caller), same black-unlit front-culled
/// `StandardMaterial`, same `NotShadowCaster`. The shell carries the
/// `OutlineShell` marker so the gate's `std_mats` query
/// (`Without<OutlineShell>`) never counts it as an un-swapped mesh —
/// without that exclusion the gate would never flip, because the shell
/// itself carries a `StandardMaterial`. Runs only on the pass that
/// swaps a mesh (the entity carries `StandardMaterial` exactly once),
/// so no duplicates.
///
/// Skinned meshes need a different inflation than static ones, and
/// getting it wrong is silent: the skinned vertex shader REPLACES the
/// model matrix with the skin matrix (`mesh.wesl:45-54` — the joint
/// matrices already carry the world transform), so a `Transform` scale
/// on a skinned shell is ignored and the shell coincides with the body
/// exactly (invisible — verified live: a 1.5x shell changed nothing on
/// the Fox). The fix is to inflate in BIND space instead: a scaled
/// COPY of the mesh (POSITION × scale about the bind origin), skinned
/// by the same joints (the `SkinnedMesh` is still cloned, so the
/// silhouette follows the animation). Inflating about each influencing
/// joint is what an outline is — the flesh expands away from the
/// bones. Static meshes keep the cheap path (same mesh handle,
/// `Transform` scale), where the model matrix DOES apply.
///
/// Morph targets (WP-A1): a mesh with morph targets deforms only when
/// its entity carries `MeshMorphWeights`; without it the shell would
/// keep the undeformed shape and show through as a black block once the
/// mesh morphs (seen on AnimatedMorphCube in toon). The glTF loader
/// gives each primitive `MeshMorphWeights::Reference(<node>)`, so the
/// shell gets a clone of it and reads the same animated weights. Known
/// gap: on a mesh that is skinned AND morphed, the bind-space copy
/// scales the base positions but not the morph deltas.
fn spawn_gltf_outline_shell(
    commands: &mut Commands,
    std_assets: &mut Assets<StandardMaterial>,
    mesh_assets: &mut Assets<Mesh>,
    mesh_entity: Entity,
    meshes: &Query<&Mesh3d>,
    skins: &Query<&bevy::mesh::skinning::SkinnedMesh>,
    morphs: &Query<&bevy::mesh::morph::MeshMorphWeights>,
    outline_cfg: &crate::style::OutlineConfig,
) {
    let Ok(mesh_handle) = meshes.get(mesh_entity) else {
        return;
    };
    let skin = skins.get(mesh_entity).ok().cloned();
    // Mesh handle + shell transform: skinned = inflated mesh copy with
    // an identity transform (the scale lives in the positions, § above);
    // static = the same handle with a scaled transform (the model
    // matrix applies there, as for the primitive shells).
    let (shell_mesh, shell_transform) = match &skin {
        Some(_) => {
            let Some(mesh_asset) = mesh_assets.get(&mesh_handle.0) else {
                return;
            };
            let mut scaled = mesh_asset.clone();
            if let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) =
                scaled.attribute_mut(Mesh::ATTRIBUTE_POSITION)
            {
                for p in positions.iter_mut() {
                    p[0] *= outline_cfg.scale;
                    p[1] *= outline_cfg.scale;
                    p[2] *= outline_cfg.scale;
                }
            }
            (mesh_assets.add(scaled), Transform::IDENTITY)
        }
        None => (
            mesh_handle.0.clone(),
            Transform::from_scale(Vec3::splat(outline_cfg.scale)),
        ),
    };
    let handle = std_assets.add(StandardMaterial {
        base_color: Color::srgb_u8(
            outline_cfg.color[0],
            outline_cfg.color[1],
            outline_cfg.color[2],
        ),
        unlit: true,
        cull_mode: Some(Face::Front),
        ..default()
    });
    let mut shell = commands.spawn((
        Mesh3d(shell_mesh),
        MeshMaterial3d(handle),
        shell_transform,
        ChildOf(mesh_entity),
        OutlineShell,
        NotShadowCaster,
    ));
    if let Some(skin) = skin {
        shell.insert(skin);
    }
    if let Ok(weights) = morphs.get(mesh_entity) {
        shell.insert(weights.clone());
    }
}

/// Find the `AnimationPlayer` descendant of each spawned model root and
/// wire the clip onto it: build a one-clip `AnimationGraph`, insert its
/// handle on the player entity, and `play` the clip. Runs every frame
/// until every animated model is wired (the loader spawns the player a
/// frame after the root).
pub fn attach_gltf_animations(
    mut commands: Commands,
    mut anims: ResMut<GltfAnims>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut players: Query<&mut AnimationPlayer>,
    children: Query<&Children>,
    // WP-E1 bone masks: node names and animation target ids.
    node_ids: Query<(&Name, &bevy::animation::AnimationTargetId), Without<Mesh3d>>,
) {
    for anim in anims.0.iter_mut() {
        if anim.player.is_some() {
            continue;
        }
        // Depth-first walk of the root's descendants.
        let mut stack = vec![anim.root];
        let mut found = None;
        while let Some(entity) = stack.pop() {
            if players.get(entity).is_ok() {
                found = Some(entity);
                break;
            }
            if let Ok(kids) = children.get(entity) {
                stack.extend(kids.iter());
            }
        }
        let Some(player_entity) = found else {
            continue;
        };
        // Loop 12: directed models build ONE graph from ALL their
        // [[animation]] clips, in file order, and play each node
        // paused with its declared weight. The seek clock is
        // `drive_directed_animations` (animation.rs), not the legacy
        // driver below. A graph with two nodes of the same clip is
        // legal (the same handle twice) — the nodes are distinct.
        if !anim.directed.is_empty() {
            let handles: Vec<Handle<AnimationClip>> =
                anim.directed.iter().map(|d| d.handle.clone()).collect();
            let masked = anim
                .directed
                .iter()
                .any(|d| !d.spec.bones.is_empty() || !d.spec.exclude_bones.is_empty());
            let (graph, nodes) = if masked {
                masked_graph(anim.root, &anim.directed, handles, &children, &node_ids)
            } else {
                AnimationGraph::from_clips(handles)
            };
            let graph_handle = graphs.add(graph);
            commands
                .entity(player_entity)
                .insert(AnimationGraphHandle(graph_handle));
            if let Ok(mut player) = players.get_mut(player_entity) {
                for (d, node) in anim.directed.iter_mut().zip(nodes.into_iter()) {
                    player.play(node).pause().set_weight(d.spec.weight);
                    d.node = Some(node);
                }
            }
            anim.node = None;
            anim.player = Some(player_entity);
            continue;
        }
        let (graph, node) = AnimationGraph::from_clip(anim.clip.clone());
        let graph_handle = graphs.add(graph);
        commands
            .entity(player_entity)
            .insert(AnimationGraphHandle(graph_handle));
        if let Ok(mut player) = players.get_mut(player_entity) {
            // `play` (not `start`): returns the existing entry if the
            // clip is already playing, so re-running this is harmless.
            // Paused here; drive_gltf_animation re-seeks every frame.
            player.play(node).pause();
        }
        anim.node = Some(node);
        anim.player = Some(player_entity);
    }
}

/// WP-E1: the directed graph with bone masks. Same shape as
/// `AnimationGraph::from_clips` (every clip a child of the root, weight
/// 1, file order); each entry that names `bones` / `exclude_bones` gets
/// its own mask group (Bevy 0.20.1: a node with bit `g` set does not
/// animate targets in group `g`), and every animation target the entry
/// must not touch joins that group: the targets outside the subtrees of
/// `bones` (when given) and the targets inside the subtrees of
/// `exclude_bones`. Node subtrees are walked from the model root by the
/// loader's `Name`s (`convert` refused unknown and duplicated names).
fn masked_graph(
    root: Entity,
    directed: &[DirectedClip],
    handles: Vec<Handle<AnimationClip>>,
    children: &Query<&Children>,
    node_ids: &Query<(&Name, &bevy::animation::AnimationTargetId), Without<Mesh3d>>,
) -> (AnimationGraph, Vec<AnimationNodeIndex>) {
    // (entity, name, target id, parent index) for every animated node.
    let mut all: Vec<(Entity, String, bevy::animation::AnimationTargetId, Option<usize>)> = Vec::new();
    let mut stack: Vec<(Entity, Option<usize>)> = vec![(root, None)];
    while let Some((e, parent)) = stack.pop() {
        let mut here = parent;
        if let Ok((name, id)) = node_ids.get(e) {
            all.push((e, name.as_str().to_string(), *id, parent));
            here = Some(all.len() - 1);
        }
        if let Ok(kids) = children.get(e) {
            for k in kids.iter() {
                stack.push((k, here));
            }
        }
    }
    let under = |i: usize, name: &str| -> bool {
        let mut cur = Some(i);
        while let Some(c) = cur {
            if all[c].1 == name {
                return true;
            }
            cur = all[c].3;
        }
        false
    };
    let mut graph = AnimationGraph::new();
    let graph_root = graph.root;
    let mut nodes = Vec::with_capacity(handles.len());
    let mut group = 0u32;
    for (d, handle) in directed.iter().zip(handles) {
        let spec = &d.spec;
        if spec.bones.is_empty() && spec.exclude_bones.is_empty() {
            nodes.push(graph.add_clip(handle, 1.0, graph_root));
            continue;
        }
        for (i, (_, _, id, _)) in all.iter().enumerate() {
            let included = spec.bones.is_empty() || spec.bones.iter().any(|b| under(i, b));
            let excluded = spec.exclude_bones.iter().any(|b| under(i, b));
            if !included || excluded {
                graph.add_target_to_mask_group(*id, group);
            }
        }
        nodes.push(graph.add_clip_with_mask(handle, 1u64 << group, 1.0, graph_root));
        group += 1;
    }
    (graph, nodes)
}

/// Drive every wired animation from `FrameTick` alone: seek the playing
/// clip to `(tick / fps) mod duration` seconds (`fps` = the scene's,
/// default 24), paused. A playing player
/// would advance on wall-clock `Time` between seeks — non-deterministic
/// under lavapipe — so the pause + per-frame seek is the whole clock.
pub fn drive_gltf_animation(
    tick: Res<crate::headless::FrameTick>,
    fps: Option<Res<crate::scene_file::SceneFps>>,
    anims: Res<GltfAnims>,
    mut players: Query<&mut AnimationPlayer>,
) {
    for anim in anims.0.iter() {
        // Loop 12: directed models are driven by
        // `drive_directed_animations` (per-clip mode/speed/start),
        // not by this legacy single-clip seek.
        if !anim.directed.is_empty() {
            continue;
        }
        let Some(player_entity) = anim.player else {
            continue;
        };
        let Ok(mut player) = players.get_mut(player_entity) else {
            continue;
        };
        let t = if anim.duration > 0.0 {
            crate::scene_file::fps_of(fps.as_deref()).secs_f32(tick.0 as f32) % anim.duration
        } else {
            0.0
        };
        for (_, active) in player.playing_animations_mut() {
            active.pause();
            active.set_seek_time(t);
        }
    }
}
