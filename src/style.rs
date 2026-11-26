//! M3: pluggable style system.
//!
//! A [`StylePack`] is one "look" of the engine. It owns MATERIALS ONLY: the
//! scene (geometry, transforms, camera, lights) is built by
//! [`crate::scene::setup_styled_scene`], which hands each part's mesh handle
//! + spawn transform to the pack. The pack attaches its material (and any
//! extra meshes, e.g. an inverted-hull outline shell) and returns the
//! spawned entity.
//!
//! Adding a third look = implement [`StylePack`] + one line in
//! [`style_by_name`]. No changes to the renderer (`headless.rs`) or the
//! scene-driving code. One caveat: a look that needs a NEW material TYPE
//! (not just new parameters on `StandardMaterial` / [`ToonMaterial`]) also
//! needs its `MaterialPlugin` registered in `headless::run_unified` — the
//! plugin is what teaches the render world the new pipeline. That is an
//! engine-level change, not a style change, and it is the only place a new
//! material type is mentioned. (`MaterialPlugin<ToonMaterial>` and
//! `MaterialPlugin<FlatMaterial>` are registered unconditionally in the
//! unified builder.)
//!
//! Second caveat (found while adding the third look, `FlatStyle`): the
//! trait hands a pack only `&mut Assets<StandardMaterial>` and
//! `&mut Assets<ToonMaterial>`. A third material type's asset storage
//! (`Assets<FlatMaterial>`) cannot be threaded through those signatures
//! without changing the trait AND every call site — including
//! `scene_file::setup_scene_file`, which is frozen. `FlatStyle` therefore
//! reaches its asset storage through a queued world command
//! (`commands.queue(|world: &mut World| ...)`), a public, documented Bevy
//! API: the `MaterialPlugin` has already inserted `Assets<FlatMaterial>`
//! as a resource, and the closure runs at command-flush time, before any
//! frame renders. That keeps the trait, the call sites, and the renderer
//! untouched. A fourth style needing yet another material type hits the
//! same wall and would reuse the same pattern — see `FlatStyle`.
//!
//! Determinism: nothing here reads wall-clock time. The flat shader's key
//! light is a fixed uniform; animation is still driven by `FrameTick`.

use bevy::light::NotShadowCaster;
use bevy::pbr::wireframe::{Wireframe, WireframeColor};
use crate::material::{EntityMaterial, MaterialTextures};
use bevy::{
    asset::Asset,
    color::LinearRgba,
    pbr::Material,
    reflect::TypePath,
    render::render_resource::{AsBindGroup, Face, ShaderType},
    shader::ShaderRef,
};
use bevy::prelude::*;

// ---------------------------------------------------------------------------
// StylePack trait + registry
// ---------------------------------------------------------------------------

/// A visual style pack: everything that makes one "look" of the engine.
/// See the module docs for the extension contract.
pub trait StylePack {
    /// CLI / registry name, e.g. `"pbr"`, `"toon"`.
    fn name(&self) -> &'static str;

    /// Background clear color for the look.
    fn clear_color(&self) -> Color;

    /// Spawn the hero cube (1x1x1 mesh, spawn transform given) with this
    /// style's material. Returns the cube entity (the scene inserts
    /// `SpinningCube` on it afterwards, so it rotates with the frame tick).
    fn spawn_cube(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity;

    /// Spawn the ground disc (radius-4 circle mesh, spawn transform given)
    /// with this style's material. Returns the disc entity.
    fn spawn_ground(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity;

    /// Spawn an entity of any shape (M4: TOML scenes) with this style's
    /// material for the given sRGB color. `outline` attaches the style's
    /// outline shell (toon only; ignored by PBR) — intended for closed
    /// meshes (cube/sphere), not for flat ground. The existing
    /// `spawn_cube` / `spawn_ground` keep their exact hand-picked materials
    /// and do NOT delegate here, so the M3 demo hashes cannot shift.
    /// Loop 7: the toon shell is parameterised by the scene's
    /// [`OutlineConfig`] resource (scale/color/enabled; defaults 1.06 /
    /// black / on) and carries `NotShadowCaster`, so the shell never
    /// casts a shadow.
    fn spawn_entity(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
        outline: bool,
    ) -> Entity;

    /// Spawn an entity with a material (loop 9): same as
    /// `spawn_entity`, but the entity carries a resolved
    /// `[entity.material]` table and its generated textures. The
    /// default impl ignores the material and delegates to
    /// `spawn_entity` — packs that have no material model use it
    /// (wire: unreachable, since a `[entity.material]` table on a wire
    /// scene is a parse-time hard error). PBR takes the full material
    /// (all three maps + scalars); toon/flat take the albedo texture
    /// only (their shaders sample `base_color_texture` already, and
    /// have no roughness/normal model — see `docs/mechanisms.md` §8).
    /// A pack that ignores a map it cannot use must say so in its
    /// override, not silently drop it: the parse layer already
    /// rejects the combinations no pack can serve (wire, glTF).
    fn spawn_entity_with_material(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
        outline: bool,
        material: &EntityMaterial,
        textures: &MaterialTextures,
    ) -> Entity {
        let _ = (material, textures);
        self.spawn_entity(
            commands,
            mesh,
            std_materials,
            toon_materials,
            transform,
            color,
            outline,
        )
    }

    /// Spawn the environment sun/moon disc (an environment entity, not a
    /// scene entity) with this style's sun treatment. Default: the plain
    /// `spawn_entity` path, so packs without a sun treatment are
    /// byte-identical. `ToonStyle` overrides it with its emissive
    /// material (see [`ToonStyle::emissive_material`]); PBR has its own
    /// unlit branch at the call site. The call site is
    /// `scene_file::setup_scene_file` (environment disc spawn).
    fn spawn_sun_disc(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
    ) -> Entity {
        self.spawn_entity(
            commands,
            mesh,
            std_materials,
            toon_materials,
            transform,
            color,
            false,
        )
    }

    /// Spawn the procedural sky dome (loop 10, `[sky]`): an inward-facing
    /// sphere mesh carrying the generated sky texture. Every pack renders
    /// it UNLIT — the sky is a backdrop, not a shaded surface — through
    /// its own unlit treatment (PBR: `unlit: true` standard material;
    /// toon: `emissive.x = 1` with the texture; flat: the
    /// `FlatParams.emissive` field, same treatment). There is no
    /// sensible default: a pack that forgot its treatment would render
    /// a shaded dome, so the default panics and every pack that can
    /// render a sky overrides it. Wire never reaches this: `[sky]` on
    /// wire is a parse-time hard error. The call site is
    /// `scene_file::setup_scene_file` (sky dome spawn); the caller adds
    /// `NotShadowCaster` (a 40-metre sphere must never shadow the scene).
    fn spawn_sky_dome(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        texture: Handle<Image>,
    ) -> Entity {
        let _ = (
            commands,
            mesh,
            std_materials,
            toon_materials,
            transform,
            texture,
        );
        panic!("StylePack::spawn_sky_dome not implemented for this style pack");
    }
}

/// Look a style pack up by CLI name. `None` = unknown name.
pub fn style_by_name(name: &str) -> Option<Box<dyn StylePack>> {
    match name {
        "pbr" => Some(Box::new(PbrStyle)),
        "toon" => Some(Box::new(ToonStyle)),
        "flat" => Some(Box::new(FlatStyle)),
        "wire" => Some(Box::new(WireframeStyle)),
        _ => None,
    }
}

/// Names [`style_by_name`] accepts, for `--help` / error messages.
pub fn available_styles() -> &'static [&'static str] {
    &["pbr", "toon", "flat", "wire"]
}

/// Marker resource: present when the active scene has an `[environment]`
/// preset, i.e. when the scene carries ambient light from a preset
/// (`scene_file::setup_scene_file` inserts it, additively, inside the
/// `if let Some(env)` block). Absent for the demo/timeline scenes and
/// for scene files without `[environment]`.
///
/// Why a resource, and why only a gate: the toon/flat shaders read the
/// ambient VALUE live from Bevy's own `lights.ambient_color` uniform
/// (the same value PBR samples — it cannot drift from PBR), but no
/// shader-visible signal distinguishes "camera has an `AmbientLight`
/// override" from the global default (white × 80), so the shader cannot
/// tell an environment scene from a no-environment one. The one fact
/// Rust owns is "this scene has a preset", and it arrives here as
/// presence of this resource. The spawn methods read it inside a queued
/// world command (the `FlatStyle` pattern — the trait signatures hand
/// out no resources) and bake it into the material as `ambient.x`
/// (1.0 = sample live ambient, 0.0 = old behavior). Every render builds
/// a fresh `App`, so the marker cannot leak across renders.
#[derive(Resource)]
pub struct EnvironmentAmbient;

/// Marker resource: present when the active scene has a key light.
/// Carries the direction TOWARD the scene's key light (world space,
/// unit), i.e. the direction the toon/flat shaders' key-light uniform
/// points. `scene_file::setup_scene_file` inserts it before any entity
/// spawns (same queue-ordering rule as `EnvironmentAmbient`: the spawn
/// methods read it inside queued world commands) and resolves the
/// precedence there: the FIRST directional light wins when the scene
/// has one (the negation of the TOML travel direction); else the
/// FIRST point light (the normalized direction from the scene origin
/// to the light's position — a single uniform cannot be per-pixel,
/// and the origin is the scene centre); else no resource is inserted.
/// Absent = no lights at all: the packs keep their fixed (4, 8, 4)
/// key direction, bit-identical to before. The VALUE is scene data,
/// not a light value — the shaders keep sampling Bevy's own uniforms
/// for everything else (fog inscattering reads the live `lights`
/// uniform directly, so it needs no resource at all). A point light
/// at the origin (or with a non-finite position) has no direction
/// toward it, so it inserts nothing and the fixed direction stands.
/// (Loop 5 named this `DirectionalKeyLight`; loop 6 renamed it when
/// the point-light source was added — same shape, wider meaning.)
#[derive(Resource)]
pub struct SceneKeyLight(pub Vec3);

/// Direction TOWARD the scene's key light, if the scene has one —
/// the key-light direction the toon/flat materials should use instead
/// of their fixed (4, 8, 4). `None` = keep the fixed direction. Read
/// inside the queued spawn closures (the only place with `World`
/// access — same wall as `EnvironmentAmbient`).
fn scene_key_dir(world: &World) -> Option<Vec3> {
    world.get_resource::<SceneKeyLight>().map(|k| k.0)
}

/// Outline mechanism configuration (loop 7): the inverted-hull shell's
/// parameters, resolved once per scene. `setup_scene_file` inserts this
/// resource from the scene's `[outline]` table (defaults when the table
/// is absent); the toon spawn methods read it inside queued world
/// commands. Absent (demo/timeline paths, which never go through
/// `setup_scene_file`) = defaults, so the demo toon pin holds with zero
/// changes to `scene.rs`.
#[derive(Resource, Clone, Debug)]
pub struct OutlineConfig {
    /// Shell scale factor (the shell is the mesh scaled by this).
    /// Default 1.06 — the loop-3 value, kept so every non-shadow toon
    /// pin holds bit-for-bit.
    pub scale: f32,
    /// Shell color, sRGB [r, g, b]. Default black.
    pub color: [u8; 3],
    /// Master switch: false = no shells anywhere in the scene.
    /// Default true.
    pub enabled: bool,
}

/// Default outline-shell scale: 6% larger than the mesh (the loop-3
/// value; every toon pin was rendered with this).
pub const DEFAULT_OUTLINE_SCALE: f32 = 1.06;

/// Default outline-shell color: black.
pub const DEFAULT_OUTLINE_COLOR: [u8; 3] = [0, 0, 0];

impl Default for OutlineConfig {
    fn default() -> Self {
        OutlineConfig {
            scale: DEFAULT_OUTLINE_SCALE,
            color: DEFAULT_OUTLINE_COLOR,
            enabled: true,
        }
    }
}

/// Read the scene's outline configuration: the `OutlineConfig` resource
/// when present, else the defaults. Read inside the queued spawn
/// closures (the only place with `World` access — same wall as
/// `EnvironmentAmbient` / `SceneKeyLight`).
pub fn outline_config(world: &World) -> OutlineConfig {
    world
        .get_resource::<OutlineConfig>()
        .cloned()
        .unwrap_or_default()
}

/// The style the current render is using. Inserted by
/// `headless::run_unified`; read by `scene::setup_styled_scene` and
/// `scene_file::setup_scene_file`.
#[derive(Resource)]
pub struct ActiveStyle(pub &'static str);

// ---------------------------------------------------------------------------
// StyleParams: scalar knobs for the toon/flat shaders, from TOML
// ---------------------------------------------------------------------------

/// Defaults for the `[style-params]` knobs (loop 7, Engineer C).
/// Each is the value the corresponding hard-coded uniform had before
/// the table existed, so a scene without the table — or with the table
/// set to its defaults — renders bit-for-bit as before.
pub mod style_param_defaults {
    /// Toon NdotL shadow/mid boundary.
    pub const TOON_SHADOW_BOUNDARY: f32 = 0.05;
    /// Toon NdotL mid/lit boundary.
    pub const TOON_MID_BOUNDARY: f32 = 0.6;
    /// Toon specular-band threshold on NdotH.
    pub const TOON_SPEC_THRESHOLD: f32 = 0.92;
    /// Toon rim strength on cube/sphere/entities — and on every
    /// scene-file entity, including ground discs: the scene path
    /// (`StylePack::spawn_entity`) builds every entity from
    /// `material_for_color`, whose hard-coded rim is 0.5. The demo
    /// ground's 0.15 (`ToonStyle::ground_material`, reached only by
    /// the no-TOML demo path) is NOT a knob: the demo has no TOML, so
    /// no scene can ever set it. (An earlier draft had a second
    /// `toon_ground_rim_strength` knob; it was removed when the probe
    /// renders proved it could never fire in a scene file.)
    pub const TOON_RIM_STRENGTH: f32 = 0.5;
    /// Toon rim power (fresnel falloff).
    pub const TOON_RIM_POWER: f32 = 3.0;
    /// Toon emissive strength (0 = cel-shaded; the sun disc is 1.0 and
    /// keeps 1.0 — see `StyleParams::apply_toon`). NOTE: no const for
    /// this one — every construction site writes it as `Vec4::ZERO`
    /// (0.0), and the const would be dead code; the 0.0 default lives
    /// in the registry (`mechanisms.toml`) and `docs/mechanisms.md`.
    /// Flat ambient floor (darkest a face ever gets).
    pub const FLAT_AMBIENT_FLOOR: f32 = 0.35;
    /// Flat diffuse scale.
    pub const FLAT_DIFFUSE_SCALE: f32 = 1.0;
}

/// Scalar style knobs from the scene file's optional `[style-params]`
/// table, as a Bevy resource. Every field is `None` = "keep the
/// material's own hard-coded value" (the defaults above); `Some(v)` =
/// override every material of that style with `v` — except the sun
/// disc's emissive, which stays 1.0 (see [`StyleParams::apply_toon`]).
///
/// `scene_file::setup_scene_file` inserts this (from the parsed scene)
/// before any entity spawns, so the spawn closures below can read it
/// from `World` in queue order (same ordering rule as
/// `EnvironmentAmbient` / `SceneKeyLight`). The demo/timeline paths
/// never insert it, so they always render at the defaults. PBR and
/// wire never read it: the knobs are toon/flat only, and a
/// `[style-params]` table in a PBR/wire scene parses but changes
/// nothing.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct StyleParams {
    pub toon_shadow_boundary: Option<f32>,
    pub toon_mid_boundary: Option<f32>,
    pub toon_spec_threshold: Option<f32>,
    pub toon_rim_strength: Option<f32>,
    pub toon_rim_power: Option<f32>,
    pub toon_emissive_strength: Option<f32>,
    pub flat_ambient_floor: Option<f32>,
    pub flat_diffuse_scale: Option<f32>,
    /// WP9: shade toon / flat from every scene light through Bevy's
    /// clustered light loop (point, spot, directional, with their
    /// shadow maps and light cookies) instead of the single key-light
    /// direction. Resolved in `scene_file::convert`: true when the
    /// scene sets `[style-params] lights = "scene"`, or uses a light
    /// feature only the loop can serve (a spot light, a
    /// `[light.cookie]`, a per-light many-lights key, an animated
    /// light colour / position / direction / range / radius / cone).
    /// False everywhere else, so every pre-WP9 scene takes the old
    /// key-light shader path unchanged (the loop is a shader def,
    /// `DIRECTOR_LIGHT_LOOP`, compiled in only for these renders —
    /// see `set_light_loop`).
    pub light_loop: bool,
}

impl StyleParams {
    /// Override the toon fields of `params` with the set knobs.
    /// `keep_emissive` is true for the sun disc only: the disc's
    /// emissive is 1.0 by identity (it must glow like PBR's unlit
    /// disc), so a `toon_emissive_strength` override must not touch
    /// it.
    pub(crate) fn apply_toon(&self, params: &mut ToonParams, keep_emissive: bool) {
        if let Some(v) = self.toon_shadow_boundary {
            params.band_params.x = v;
        }
        if let Some(v) = self.toon_mid_boundary {
            params.band_params.y = v;
        }
        if let Some(v) = self.toon_spec_threshold {
            params.light_dir_and_spec.w = v;
        }
        if let Some(v) = self.toon_rim_strength {
            params.band_params.z = v;
        }
        if let Some(v) = self.toon_rim_power {
            params.band_params.w = v;
        }
        if !keep_emissive {
            if let Some(v) = self.toon_emissive_strength {
                params.emissive.x = v;
            }
        }
    }

    /// Override the flat fields of `params` with the set knobs.
    pub(crate) fn apply_flat(&self, params: &mut FlatParams) {
        if let Some(v) = self.flat_ambient_floor {
            params.light_dir_and_ambient.w = v;
        }
        if let Some(v) = self.flat_diffuse_scale {
            params.shade_params.x = v;
        }
    }
}

/// The `[style-params]` overrides for this render, if the scene file
/// gave any — `StyleParams::default()` (all `None`) when the resource
/// is absent (demo/timeline paths) or the scene has no table.
fn style_params_from(world: &World) -> StyleParams {
    world.get_resource::<StyleParams>().copied().unwrap_or_default()
}

// ---------------------------------------------------------------------------
// ToonMaterial: cel-shaded custom material (WESL shader)
// ---------------------------------------------------------------------------

/// Uniform block for [`ToonMaterial`]. All fields are 16-byte (`vec4`)
/// sized on purpose: the WESL struct in `assets/shaders/toon.wesl` mirrors
/// this layout field-for-field, and vec4-only fields have no padding
/// surprises between Rust (`ShaderType`) and WGSL.
#[derive(Clone, Copy, Debug, ShaderType)]
pub struct ToonParams {
    /// Fully lit band color (linear RGBA).
    pub base_color: LinearRgba,
    /// Middle band color.
    pub mid_color: LinearRgba,
    /// Shadow band color.
    pub shadow_color: LinearRgba,
    /// Fresnel rim color.
    pub rim_color: LinearRgba,
    /// xyz: normalized direction TOWARD the key light (world space).
    /// w: specular-band threshold on NdotH (0..1, higher = smaller glint).
    pub light_dir_and_spec: Vec4,
    /// x: shadow/mid NdotL boundary, y: mid/lit NdotL boundary,
    /// z: rim strength (0..1), w: rim power (fresnel falloff).
    pub band_params: Vec4,
    /// x: emissive strength (0..1). 0 = cel-shaded as before; 1 = unlit
    /// base color, no bands/specular/rim — the sun-disc treatment
    /// (general material property, not a per-scene hack). y/z/w:
    /// reserved, keep 0. Fog still applies on top of emissive output,
    /// exactly as PBR fogs its unlit sun disc.
    pub emissive: Vec4,
    /// x: sample the scene ambient light (1.0) or not (0.0). 1.0 exactly
    /// when the scene has an `[environment]` preset; 0.0 keeps the old
    /// fixed-key-light look bit-identical (that is what pins the
    /// no-environment renders). The VALUE sampled is the live
    /// `lights.ambient_color` uniform in the shader, not this field —
    /// this field is only the gate, set at spawn time from the
    /// [`EnvironmentAmbient`] resource (see `ToonStyle` spawn methods).
    /// The emissive sun disc always keeps this at 0: PBR's disc is unlit
    /// (no ambient), so the toon disc must skip ambient too. y/z/w:
    /// reserved, keep 0.
    pub ambient: Vec4,
    /// Emissive color for a sampled emissive texture (linear RGB; alpha
    /// unused): the shader adds `emissive_color.rgb *
    /// emissive_texture texel` after shading, like PBR adds its emissive
    /// term after lighting. BLACK (the default for every non-glTF
    /// material) makes the term exactly zero, so existing toon renders
    /// are bit-identical. Set from the glTF material's `emissive`
    /// (BoomBox: white, so its blue FM display survives in toon).
    pub emissive_color: LinearRgba,
    /// Shader-patch inputs (loop 11): `patch_a.x` is the frame index
    /// (f32); the rest are the patch's declared uniforms in TOML order
    /// (u0..u7), 0 when undeclared. Appended last so the uniform layout
    /// of every existing field is unchanged, and the base shader (no
    /// patch) never declares them — so a scene without a patch renders
    /// bit-identically. Written once per frame by
    /// `shader_patch::apply_patch_frame` (a pure function of
    /// `FrameTick` + the fixed uniform values). All three are
    /// `Vec4::ZERO` at every construction site.
    pub patch_a: Vec4,
    pub patch_b: Vec4,
    pub patch_c: Vec4,
}

/// Cel-shaded material: 3-band diffuse + hard specular band + fresnel rim,
/// implemented by the custom shader in `assets/shaders/toon.wesl`.
///
/// The shader is deliberately self-contained: diffuse lighting comes from
/// the `light_dir_and_spec` uniform (a fixed artistic key light, pointed
/// at the scene's point light at (4, 8, 4)) instead of Bevy's clustered-light
/// bindings, which keeps it simple and robust on lavapipe. The scene's
/// actual point light still exists (same light entity as the PBR scene) so
/// geometry/lighting stay identical; the toon shader just does not sample
/// it. That is a documented artistic choice, not an oversight.
///
/// Textures ("sample then quantize", loop 5): `base_color_texture` /
/// `emissive_texture` are the glTF material's textures, copied verbatim
/// by the re-materialing pass (`gltf_spike::rematerialize_gltf`). The
/// shader samples the base-color texel (UV0) and multiplies all three cel
/// bands by it, so a textured model keeps its texture under cel
/// quantization; the emissive texel is added after shading, scaled by
/// `params.emissive_color`. Both fields are `None` for every non-glTF
/// material, and a `None` texture binds Bevy's white `FallbackImage`, so
/// the untextured path is exactly the old computation.
///
/// Fog IS sampled, unlike the light: the shader reads Bevy's `DistanceFog`
/// view uniform (`DISTANCE_FOG` def, same falloff as PBR) and hazes the
/// cel result after shading, so a foggy scene hazes in toon exactly as it
/// does in PBR. The `emissive` uniform (0 = cel, 1 = unlit base color) is
/// the sun-disc treatment — see [`ToonStyle::emissive_material`].
/// Ambient light IS sampled too, when the material's `ambient` gate is
/// set (scenes with an `[environment]` preset only): the shader adds
/// PBR's diffuse ambient term (`lights.ambient_color` × `view.exposure`,
/// factor 0.4524 — the closed form of Bevy's `F_AB(1.0, NdotV)`), so an
/// environment-preset scene lifts toon exactly the way it lifts PBR.
/// Without a preset the gate is 0 and the shader is the old computation.
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct ToonMaterial {
    #[uniform(0)]
    pub params: ToonParams,
    /// glTF base-color texture (UV0). Same binding indices as
    /// `StandardMaterial` (texture 1, sampler 2); `None` binds the white
    /// fallback image. Only set by the glTF re-materialing pass.
    #[texture(1)]
    #[sampler(2)]
    #[dependency]
    pub base_color_texture: Option<Handle<Image>>,
    /// glTF emissive texture (UV0), same binding pattern as
    /// `StandardMaterial` (texture 3, sampler 4). `None` binds white;
    /// the term is zero anyway unless `params.emissive_color` is nonzero.
    #[texture(3)]
    #[sampler(4)]
    #[dependency]
    pub emissive_texture: Option<Handle<Image>>,
}

/// WP9: whether this render's toon / flat pipelines compile the general
/// light loop (the `DIRECTOR_LIGHT_LOOP` shader def). One switch per
/// render, not per material: it is the scene's
/// [`StyleParams::light_loop`], armed by `headless::run_unified` before
/// the App is built (and reset there for every render, so it cannot
/// leak across the MCP server's renders), the same process-wide pattern
/// as the shader-patch statics. Deliberately NOT a material pipeline
/// key: a `bind_group_data` key on the materials was tried first and
/// moved single pixels in existing scenes (it changes how Bevy keys
/// and orders the material pipelines), so the key-light renders keep
/// exactly the pre-WP9 material type and pipeline key.
static LIGHT_LOOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Arm (or clear) the light loop for the next render. See [`LIGHT_LOOP`].
pub fn set_light_loop(on: bool) {
    LIGHT_LOOP.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// Push the `DIRECTOR_LIGHT_LOOP` shader def onto the fragment stage
/// when this render uses the light loop; a no-op otherwise (the
/// descriptor is then exactly Bevy's default for the material).
fn specialize_light_loop(descriptor: &mut bevy::render::render_resource::RenderPipelineDescriptor) {
    if !LIGHT_LOOP.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    if let Some(fragment) = descriptor.fragment.as_mut() {
        fragment.shader_defs.push("DIRECTOR_LIGHT_LOOP".into());
    }
}

impl Material for ToonMaterial {
    fn specialize(
        _pipeline: &bevy::pbr::MaterialPipeline,
        descriptor: &mut bevy::render::render_resource::RenderPipelineDescriptor,
        _layout: &bevy::mesh::MeshVertexBufferLayoutRef,
        key: bevy::pbr::MaterialPipelineKey<Self>,
    ) -> Result<(), bevy::render::render_resource::SpecializedMeshPipelineError> {
        let _ = key;
        specialize_light_loop(descriptor);
        Ok(())
    }

    fn fragment_shader() -> ShaderRef {
        // Loop 11 (shader-patch): a patched render names its generated
        // shader here; every other render takes the base shader. The
        // static is set in `shader_patch::prepare_patch` before the App
        // is built and cleared at the top of every `run_unified`.
        match crate::shader_patch::patched_toon_shader() {
            Some(path) => ShaderRef::Path(path.into()),
            None => "shaders/toon.wesl".into(),
        }
    }
}

// ---------------------------------------------------------------------------
// PbrStyle: the M1 look, as a pack
// ---------------------------------------------------------------------------

/// The M1 look, as a pack: PBR `StandardMaterial`, dark background.
/// Bit-for-bit the demo scene's materials; `run_unified` with this
/// pack must reproduce the M1 frame hashes (verified when the pack landed).
pub struct PbrStyle;

impl StylePack for PbrStyle {
    fn name(&self) -> &'static str {
        "pbr"
    }

    fn clear_color(&self) -> Color {
        Color::srgb_u8(24, 24, 32)
    }

    fn spawn_cube(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity {
        commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(std_materials.add(Color::srgb_u8(124, 144, 255))),
                transform,
            ))
            .id()
    }

    fn spawn_ground(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity {
        commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(std_materials.add(Color::WHITE)),
                transform,
            ))
            .id()
    }

    fn spawn_entity(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
        _outline: bool,
    ) -> Entity {
        commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(std_materials.add(Color::srgb_u8(color[0], color[1], color[2]))),
                transform,
            ))
            .id()
    }

    fn spawn_entity_with_material(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
        _outline: bool,
        material: &EntityMaterial,
        textures: &MaterialTextures,
    ) -> Entity {
        // The flat-color default takes the exact old path (one
        // `From<Color>` material, no textures) — a scene without the
        // table, or with a table that sets nothing, spawns
        // bit-identically to before this system existed.
        if material.is_default() {
            return self.spawn_entity(
                commands,
                mesh,
                std_materials,
                _toon_materials,
                transform,
                color,
                _outline,
            );
        }
        // `StandardMaterial::from(Color)` is exactly what the old path
        // builds (roughness 0.5, metallic 0.0); the material then
        // applies its maps/scalars on top of it (see
        // `EntityMaterial::apply_to_standard` for the scalar/map rule).
        let mut std_mat =
            StandardMaterial::from(Color::srgb_u8(color[0], color[1], color[2]));
        material.apply_to_standard(&mut std_mat, textures);
        commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(std_materials.add(std_mat)),
                transform,
            ))
            .id()
    }

    fn spawn_sky_dome(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        texture: Handle<Image>,
    ) -> Entity {
        // Unlit white + the sky texture: the texture IS the colour
        // (the same treatment as the sun disc's unlit branch at the
        // call site). Fog still applies on top, like the disc.
        commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(std_materials.add(StandardMaterial {
                    base_color: Color::WHITE,
                    base_color_texture: Some(texture),
                    unlit: true,
                    ..default()
                })),
                transform,
            ))
            .id()
    }
}

// ---------------------------------------------------------------------------
// ToonStyle: cel-shaded look
// ---------------------------------------------------------------------------

/// Cel-shaded look: flat 3-band toon cube + ground in [`ToonMaterial`],
/// parameterised inverted-hull outline shell on closed meshes (loop 7:
/// scale/color/enabled from [`OutlineConfig`], defaults 1.06 / black /
/// on; the shell is `NotShadowCaster`), warm paper background.
pub struct ToonStyle;

impl ToonStyle {
    /// Default key-light direction: toward the scene's point light at
    /// (4, 8, 4). Matches the `light_dir_and_spec` uniform in the toon
    /// shader. A scene light overrides it at spawn time (see
    /// `scene_key_dir`: first directional, else first point); this
    /// stays the default when no key light resolves, which is what
    /// pins the demo render (orbit's point light sits at exactly
    /// (4, 8, 4), so it resolves to this same direction).
    fn key_light_dir() -> Vec3 {
        Vec3::new(4.0, 8.0, 4.0).normalize()
    }

    fn cube_material() -> ToonMaterial {
        let dir = Self::key_light_dir();
        ToonMaterial {
            params: ToonParams {
                base_color: Color::srgb_u8(255, 92, 48).to_linear(),
                mid_color: Color::srgb_u8(214, 58, 32).to_linear(),
                shadow_color: Color::srgb_u8(146, 32, 24).to_linear(),
                rim_color: Color::srgb_u8(255, 220, 180).to_linear(),
                light_dir_and_spec: Vec4::new(
                    dir.x,
                    dir.y,
                    dir.z,
                    style_param_defaults::TOON_SPEC_THRESHOLD,
                ),
                // NdotL < 0.05 -> shadow band; < 0.6 -> mid band; else lit.
                // Cube faces see 0.873 (top, lit), +/-0.436 (sides, mid),
                // -0.873 (bottom, shadow): all three bands show at once.
                band_params: Vec4::new(
                    style_param_defaults::TOON_SHADOW_BOUNDARY,
                    style_param_defaults::TOON_MID_BOUNDARY,
                    style_param_defaults::TOON_RIM_STRENGTH,
                    style_param_defaults::TOON_RIM_POWER,
                ),
                emissive: Vec4::ZERO,
                // No `[environment]` in the demo scene: gate stays 0.
                ambient: Vec4::ZERO,
                emissive_color: LinearRgba::BLACK,
                patch_a: Vec4::ZERO,
                patch_b: Vec4::ZERO,
                patch_c: Vec4::ZERO,
            },
            base_color_texture: None,
            emissive_texture: None,
        }
    }

    fn ground_material() -> ToonMaterial {
        let dir = Self::key_light_dir();
        ToonMaterial {
            params: ToonParams {
                base_color: Color::srgb_u8(238, 228, 205).to_linear(),
                mid_color: Color::srgb_u8(224, 212, 185).to_linear(),
                shadow_color: Color::srgb_u8(210, 196, 165).to_linear(),
                rim_color: Color::srgb_u8(255, 255, 255).to_linear(),
                light_dir_and_spec: Vec4::new(
                    dir.x,
                    dir.y,
                    dir.z,
                    style_param_defaults::TOON_SPEC_THRESHOLD,
                ),
                // Disc normal is +Y, NdotL is a constant 0.873 -> flat lit
                // band; rim kept faint so the ground stays a flat backdrop.
                band_params: Vec4::new(
                    style_param_defaults::TOON_SHADOW_BOUNDARY,
                    style_param_defaults::TOON_MID_BOUNDARY,
                    // 0.15, NOT the 0.5 rim knob: the demo ground keeps
                    // its faint rim (see the TOON_RIM_STRENGTH const
                    // docs — this material is demo-path only).
                    0.15,
                    style_param_defaults::TOON_RIM_POWER,
                ),
                emissive: Vec4::ZERO,
                // No `[environment]` in the demo scene: gate stays 0.
                ambient: Vec4::ZERO,
                emissive_color: LinearRgba::BLACK,
                patch_a: Vec4::ZERO,
                patch_b: Vec4::ZERO,
                patch_c: Vec4::ZERO,
            },
            base_color_texture: None,
            emissive_texture: None,
        }
    }

    /// Toon material for an arbitrary TOML entity color: the three cel
    /// bands are derived from the base color (mid = 0.8x, shadow = 0.5x in
    /// sRGB u8), with the same key-light uniform and band params as the
    /// hand-picked cube material. Deliberately NOT used by `spawn_cube` /
    /// `spawn_ground`, whose materials are hand-picked and hash-pinned.
    fn material_for_color(color: [u8; 3]) -> ToonMaterial {
        let scale = |c: u8, f: f32| ((c as f32) * f).round().clamp(0.0, 255.0) as u8;
        let dir = Self::key_light_dir();
        ToonMaterial {
            params: ToonParams {
                base_color: Color::srgb_u8(color[0], color[1], color[2]).to_linear(),
                mid_color: Color::srgb_u8(
                    scale(color[0], 0.8),
                    scale(color[1], 0.8),
                    scale(color[2], 0.8),
                )
                .to_linear(),
                shadow_color: Color::srgb_u8(
                    scale(color[0], 0.5),
                    scale(color[1], 0.5),
                    scale(color[2], 0.5),
                )
                .to_linear(),
                rim_color: Color::srgb_u8(255, 220, 180).to_linear(),
                light_dir_and_spec: Vec4::new(
                    dir.x,
                    dir.y,
                    dir.z,
                    style_param_defaults::TOON_SPEC_THRESHOLD,
                ),
                band_params: Vec4::new(
                    style_param_defaults::TOON_SHADOW_BOUNDARY,
                    style_param_defaults::TOON_MID_BOUNDARY,
                    style_param_defaults::TOON_RIM_STRENGTH,
                    style_param_defaults::TOON_RIM_POWER,
                ),
                emissive: Vec4::ZERO,
                // Default: no ambient. The spawn methods overwrite this
                // with the `EnvironmentAmbient` gate (1.0 in environment
                // scenes, 0.0 otherwise) — see `ToonStyle::spawn_entity`.
                ambient: Vec4::ZERO,
                emissive_color: LinearRgba::BLACK,
                patch_a: Vec4::ZERO,
                patch_b: Vec4::ZERO,
                patch_c: Vec4::ZERO,
            },
            base_color_texture: None,
            emissive_texture: None,
        }
    }

    /// Emissive toon material for an environment sun/moon disc: the same
    /// base color as `material_for_color`, but `emissive.x = 1`, so the
    /// shader outputs the unlit base color (no cel bands, no specular,
    /// no rim) — the disc glows instead of landing in a mid/shadow band
    /// like a grey moon. Fog still applies on top. This is a general
    /// material property: any entity can be emissive; the sun disc is
    /// just its first user. Reached via [`StylePack::spawn_sun_disc`].
    fn emissive_material(color: [u8; 3]) -> ToonMaterial {
        let dir = Self::key_light_dir();
        ToonMaterial {
            params: ToonParams {
                base_color: Color::srgb_u8(color[0], color[1], color[2]).to_linear(),
                mid_color: Color::srgb_u8(color[0], color[1], color[2]).to_linear(),
                shadow_color: Color::srgb_u8(color[0], color[1], color[2]).to_linear(),
                rim_color: Color::srgb_u8(255, 220, 180).to_linear(),
                light_dir_and_spec: Vec4::new(
                    dir.x,
                    dir.y,
                    dir.z,
                    style_param_defaults::TOON_SPEC_THRESHOLD,
                ),
                band_params: Vec4::new(
                    style_param_defaults::TOON_SHADOW_BOUNDARY,
                    style_param_defaults::TOON_MID_BOUNDARY,
                    style_param_defaults::TOON_RIM_STRENGTH,
                    style_param_defaults::TOON_RIM_POWER,
                ),
                emissive: Vec4::new(1.0, 0.0, 0.0, 0.0),
                // Always 0, even in environment scenes: PBR's disc is
                // unlit (no ambient — see `ToonParams::ambient`), so the
                // toon disc skips ambient too. Fog still applies on top.
                ambient: Vec4::ZERO,
                emissive_color: LinearRgba::BLACK,
                patch_a: Vec4::ZERO,
                patch_b: Vec4::ZERO,
                patch_c: Vec4::ZERO,
            },
            base_color_texture: None,
            emissive_texture: None,
        }
    }

    /// Toon material for one glTF `StandardMaterial` (loop 5, "sample
    /// then quantize"): the cel bands are derived from the glTF base
    /// color exactly as `material_for_color` derives them from a TOML
    /// color (mid = 0.8x, shadow = 0.5x in sRGB u8), and the shader
    /// multiplies all three bands by the sampled base-color texel, so
    /// the texture survives quantization. Textures are the glTF
    /// material's own handles (same `Handle<Image>`, so the glTF
    /// sampler rides along); `emissive_color` is the glTF emissive
    /// color. A model with no textures (Box) gets `None` on both and
    /// renders from its base color alone. Called only by
    /// `gltf_spike::rematerialize_gltf`, never by the shape paths.
    pub(crate) fn material_from_standard(std: &StandardMaterial) -> ToonMaterial {
        let srgb = std.base_color.to_srgba().to_u8_array();
        let color = [srgb[0], srgb[1], srgb[2]];
        let scale = |c: u8, f: f32| ((c as f32) * f).round().clamp(0.0, 255.0) as u8;
        let dir = Self::key_light_dir();
        ToonMaterial {
            params: ToonParams {
                base_color: std.base_color.to_linear(),
                mid_color: Color::srgb_u8(
                    scale(color[0], 0.8),
                    scale(color[1], 0.8),
                    scale(color[2], 0.8),
                )
                .to_linear(),
                shadow_color: Color::srgb_u8(
                    scale(color[0], 0.5),
                    scale(color[1], 0.5),
                    scale(color[2], 0.5),
                )
                .to_linear(),
                rim_color: Color::srgb_u8(255, 220, 180).to_linear(),
                light_dir_and_spec: Vec4::new(
                    dir.x,
                    dir.y,
                    dir.z,
                    style_param_defaults::TOON_SPEC_THRESHOLD,
                ),
                band_params: Vec4::new(
                    style_param_defaults::TOON_SHADOW_BOUNDARY,
                    style_param_defaults::TOON_MID_BOUNDARY,
                    style_param_defaults::TOON_RIM_STRENGTH,
                    style_param_defaults::TOON_RIM_POWER,
                ),
                emissive: Vec4::ZERO,
                // No `[environment]` in glTF scenes: gate stays 0 (the
                // re-materialing pass never sets it — same as flat).
                ambient: Vec4::ZERO,
                emissive_color: std.emissive,
                patch_a: Vec4::ZERO,
                patch_b: Vec4::ZERO,
                patch_c: Vec4::ZERO,
            },
            base_color_texture: std.base_color_texture.clone(),
            emissive_texture: std.emissive_texture.clone(),
        }
    }

    /// Ambient gate for one material: 1.0 when the active scene has an
    /// `[environment]` preset (`EnvironmentAmbient` resource present),
    /// else 0.0. Read inside the queued spawn closures below — the only
    /// place with `World` access, since the `StylePack` spawn signatures
    /// hand out no resources (same wall `FlatStyle` hits; same
    /// `commands.queue` pattern as its `spawn_flat`).
    fn ambient_gate(world: &World) -> f32 {
        if world.get_resource::<EnvironmentAmbient>().is_some() {
            1.0
        } else {
            0.0
        }
    }

    /// Attach a [`ToonMaterial`] to a reserved entity through a queued
    /// world command, applying the ambient gate at build time. The
    /// closure runs at command-flush time — after the entity exists,
    /// before any frame renders — so the caller's later
    /// `commands.entity(id).insert(...)` calls still land on the same
    /// entity. `skip_ambient` forces the gate to 0 (the emissive sun
    /// disc, which is unlit like PBR's disc) and also keeps the disc's
    /// emissive at 1.0 against a `[style-params]` override (see
    /// `StyleParams::apply_toon`). `base_color_texture` is the loop-9
    /// albedo-noise texture (or `None`): the toon shader multiplies
    /// all three cel bands by the sampled texel, so a noise texture
    /// survives cel quantization exactly like a glTF base-color
    /// texture does — the normal / roughness / metalness maps have no
    /// toon equivalent and are never passed here (see
    /// `docs/mechanisms.md` §8).
    fn attach_material(
        commands: &mut Commands,
        entity: Entity,
        mesh: Handle<Mesh>,
        transform: Transform,
        material: ToonMaterial,
        skip_ambient: bool,
        base_color_texture: Option<Handle<Image>>,
    ) {
        commands.queue(move |world: &mut World| {
            let mut material = material;
            material.base_color_texture = base_color_texture;
            if !skip_ambient {
                material.params.ambient.x = Self::ambient_gate(world);
            }
            // A scene key light re-points the key light: the cel
            // bands (and the specular half-vector) follow the scene's
            // sun instead of the fixed (4, 8, 4) direction. The spec
            // threshold in `.w` is untouched. No key light =
            // no resource = the fixed direction, bit-identical.
            if let Some(dir) = scene_key_dir(world) {
                let w = material.params.light_dir_and_spec.w;
                material.params.light_dir_and_spec = Vec4::new(dir.x, dir.y, dir.z, w);
            }
            // `[style-params]` overrides, if the scene file gave any
            // (absent = the hard-coded values above, bit-identical).
            // Applied last so the knob value is final.
            style_params_from(world).apply_toon(&mut material.params, skip_ambient);
            let mut materials = world.resource_mut::<Assets<ToonMaterial>>();
            let handle = materials.add(material);
            world.entity_mut(entity).insert((
                Mesh3d(mesh),
                MeshMaterial3d(handle),
                transform,
            ));
        });
    }

    /// Attach an inverted-hull outline shell as a child of `entity`
    /// (loop 7: parameterised mechanism — before this loop the shell
    /// was a hardcoded 1.06x black child mesh). Queued, like
    /// `attach_material`: reads the scene's [`OutlineConfig`]
    /// (scale/color/enabled) from `World` at flush time; absent =
    /// defaults (1.06 / black / enabled). `outline` is the per-entity
    /// decision (shape default or the author's `outline =` key); the
    /// scene-level `enabled` is the master switch. The shell is
    /// `NotShadowCaster` (loop-7 director decision): the outline is a
    /// stylistic screen effect, its shadow is not part of the visible
    /// geometry — without this the shell stretches the toon shadow
    /// ~6 px at the far tip (loop-6 B §6). The shell itself is a plain
    /// unlit `StandardMaterial`, front-face culled, exactly as before —
    /// only the parameters and the shadow exclusion are new.
    fn attach_outline(commands: &mut Commands, entity: Entity, mesh: Handle<Mesh>, outline: bool) {
        if !outline {
            return;
        }
        commands.queue(move |world: &mut World| {
            let config = outline_config(world);
            if !config.enabled {
                return;
            }
            let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
            let handle = materials.add(StandardMaterial {
                base_color: Color::srgb_u8(config.color[0], config.color[1], config.color[2]),
                unlit: true,
                cull_mode: Some(Face::Front),
                ..default()
            });
            // A mesh registered in `OutlinePivots` (the shapes whose
            // mesh is not centred on its origin: lathe, tube, mesh, ...)
            // scales about its bounding-box centre; every other mesh
            // keeps the plain scale about the origin, exactly as before.
            let pivot = world
                .get_resource::<OutlinePivots>()
                .and_then(|p| p.0.get(&mesh.id()).copied());
            let transform = match pivot {
                Some(c) => Transform::from_translation(c * (1.0 - config.scale))
                    .with_scale(Vec3::splat(config.scale)),
                None => Transform::from_scale(Vec3::splat(config.scale)),
            };
            world.spawn((
                Mesh3d(mesh),
                MeshMaterial3d(handle),
                transform,
                ChildOf(entity),
                NotShadowCaster,
                // Marker only (no render effect): feedback passes and
                // probes skip outline shells, the same marker glTF
                // shells carry.
                crate::gltf_spike::OutlineShell,
            ));
        });
    }
}

/// Outline-shell pivots: mesh id -> bounding-box centre, for meshes
/// whose shell should scale about their centre instead of the entity
/// origin (the `[entity.geometry]` shapes, which need not be centred).
/// Absent in every scene without such shapes, so their shells are
/// unchanged.
#[derive(Resource, Default)]
pub struct OutlinePivots(pub std::collections::HashMap<AssetId<Mesh>, Vec3>);

impl StylePack for ToonStyle {
    fn name(&self) -> &'static str {
        "toon"
    }

    fn clear_color(&self) -> Color {
        // Warm paper, vs PBR's dark slate: the background alone tells the
        // two looks apart before any material is even considered.
        Color::srgb_u8(250, 244, 230)
    }

    fn spawn_cube(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity {
        // Reserve the id up front; the material attaches through a queued
        // world command (see `ToonStyle::attach_material`) so the ambient
        // gate can be read from the `EnvironmentAmbient` resource. The
        // outline shell and the caller's later inserts land on the same
        // reserved entity.
        let cube = commands.spawn_empty().id();
        Self::attach_material(
            commands,
            cube,
            mesh.clone(),
            transform,
            Self::cube_material(),
            false,
            None,
        );
        // Inverted-hull outline shell (loop 7: parameterised via
        // `OutlineConfig`, `NotShadowCaster` — see `attach_outline`).
        // The demo cube always gets one: the shell is the visible
        // silhouette in toon, and the defaults equal the old hardcoded
        // 1.06x black shell, so the demo toon pin holds.
        Self::attach_outline(commands, cube, mesh, true);
        cube
    }

    fn spawn_ground(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity {
        let ground = commands.spawn_empty().id();
        Self::attach_material(
            commands,
            ground,
            mesh,
            transform,
            Self::ground_material(),
            false,
            None,
        );
        ground
    }

    fn spawn_entity(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
        outline: bool,
    ) -> Entity {
        let entity = commands.spawn_empty().id();
        Self::attach_material(
            commands,
            entity,
            mesh.clone(),
            transform,
            Self::material_for_color(color),
            false,
            None,
        );
        // Same inverted-hull shell as `spawn_cube`, parameterised
        // (loop 7) — see `attach_outline`.
        Self::attach_outline(commands, entity, mesh, outline);
        entity
    }

    fn spawn_entity_with_material(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
        outline: bool,
        material: &EntityMaterial,
        textures: &MaterialTextures,
    ) -> Entity {
        // The flat-color default takes the exact old path (no texture).
        // Otherwise the albedo-noise texture rides along — the toon
        // shader multiplies all three cel bands by the sampled texel,
        // so the noise survives quantization. The normal / roughness /
        // metalness maps have no toon equivalent: the cel shader has
        // no roughness or normal model, so they are not passed here —
        // and a scene that needs them visibly is a PBR scene (see
        // `docs/mechanisms.md` §8). `material` itself is unused beyond
        // the texture set, which already encodes which maps are on.
        let _ = material;
        let entity = commands.spawn_empty().id();
        Self::attach_material(
            commands,
            entity,
            mesh.clone(),
            transform,
            Self::material_for_color(color),
            false,
            textures.albedo.clone(),
        );
        Self::attach_outline(commands, entity, mesh, outline);
        entity
    }

    fn spawn_sun_disc(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
    ) -> Entity {
        // Emissive sun disc: unlit base color, fogged like PBR's unlit
        // disc. No outline shell (a sun has no silhouette edge).
        // `skip_ambient` is true: the disc is unlit, so it never samples
        // ambient even in environment scenes.
        let disc = commands.spawn_empty().id();
        Self::attach_material(
            commands,
            disc,
            mesh,
            transform,
            Self::emissive_material(color),
            true,
            None,
        );
        disc
    }

    fn spawn_sky_dome(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        texture: Handle<Image>,
    ) -> Entity {
        // Emissive dome, white base (the texture carries the colour):
        // the same sun-disc treatment (`skip_ambient` true, emissive
        // kept at 1.0 against a `[style-params]` override), but with
        // the sky texture attached — the shader's emissive mix outputs
        // `base_color * texel` (see `toon.wesl`), so the gradient,
        // glow and clouds show unlit. No outline shell (a sky has no
        // silhouette edge). Fog still applies on top, like the disc.
        let dome = commands.spawn_empty().id();
        Self::attach_material(
            commands,
            dome,
            mesh,
            transform,
            Self::emissive_material([255, 255, 255]),
            true,
            Some(texture),
        );
        dome
    }
}

// ---------------------------------------------------------------------------
// M4: the styled render entry point lived here (mirroring
// `headless::run_render`); it is deleted now that `headless::run_unified`
// builds the App once for every scene kind. `MaterialPlugin<ToonMaterial>`
// is registered unconditionally in that unified builder, so both packs keep
// working on every path.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// FlatMaterial: low-poly faceted material (WESL shader)
// ---------------------------------------------------------------------------

/// Uniform block for [`FlatMaterial`]. All fields are 16-byte (`vec4`)
/// sized on purpose: the WESL struct in `assets/shaders/flat.wesl` mirrors
/// this layout field-for-field, and vec4-only fields have no padding
/// surprises between Rust (`ShaderType`) and WGSL.
#[derive(Clone, Copy, Debug, ShaderType)]
pub struct FlatParams {
    /// Face color at full light (linear RGBA).
    pub base_color: LinearRgba,
    /// xyz: normalized direction TOWARD the key light (world space).
    /// w: ambient floor (0..1) — the darkest a face ever gets.
    pub light_dir_and_ambient: Vec4,
    /// x: diffuse scale (1.0). y/z/w: unused, kept 0.
    pub shade_params: Vec4,
    /// x: sample the scene ambient light (1.0) or not (0.0). 1.0 exactly
    /// when the scene has an `[environment]` preset; 0.0 keeps the old
    /// fixed-key-light look bit-identical (that is what pins the
    /// no-environment renders). The VALUE sampled is the live
    /// `lights.ambient_color` uniform in the shader, not this field —
    /// this field is only the gate, set at spawn time from the
    /// [`EnvironmentAmbient`] resource. Separate from the fixed ambient
    /// FLOOR in `light_dir_and_ambient.w` (the style's own 0.35 floor
    /// stays). y/z/w: reserved, keep 0.
    pub ambient: Vec4,
    /// Emissive color for a sampled emissive texture (linear RGB; alpha
    /// unused): the shader adds `emissive_color.rgb *
    /// emissive_texture texel` after shading, like PBR adds its emissive
    /// term after lighting. BLACK (the default for every non-glTF
    /// material) makes the term exactly zero, so existing flat renders
    /// are bit-identical. Set from the glTF material's `emissive`.
    pub emissive_color: LinearRgba,
    /// x: unlit strength (0..1) — the sky-dome treatment (loop 10),
    /// mirroring `ToonParams.emissive`: 0 = faceted shading as before;
    /// 1 = unlit base color times the sampled texel, no Lambert, no
    /// ambient, no SSAO (the shader mixes AFTER the SSAO multiply, so
    /// the dome is SSAO-immune exactly like toon's sun disc). y/z/w:
    /// reserved, keep 0. Always 0 except the sky dome (the
    /// `FlatStyle::spawn_sky_dome` path); the field is appended last
    /// so the uniform layout of every existing material is unchanged.
    pub emissive: Vec4,
    /// Shader-patch inputs (loop 11) — same contract as
    /// `ToonParams::patch_a/b/c` above (frame index + up to 8 declared
    /// uniforms, `Vec4::ZERO` at every construction site, base shader
    /// never declares them).
    pub patch_a: Vec4,
    pub patch_b: Vec4,
    pub patch_c: Vec4,
}

/// Low-poly material: derivative-based flat normals + ambient + Lambert
/// diffuse, implemented by the custom shader in `assets/shaders/flat.wesl`.
///
/// Deliberately NOT a recolor of PBR or toon: the normal comes from
/// `dpdx`/`dpdy` of the world position, so it is constant across each
/// triangle — a sphere shades as flat polygonal facets, a cube as three
/// flat faces. No specular, no rim, no cel bands: the facets carry the
/// whole look. Lighting comes from the `light_dir_and_ambient` uniform (a
/// fixed artistic key light, pointed at the scene's point light at
/// (4, 8, 4)) instead of Bevy's clustered-light bindings, exactly like
/// the toon shader — same robustness reason on lavapipe.
///
/// Fog IS sampled (same `DistanceFog` uniform and falloff as PBR), and
/// ambient light IS sampled too, when the material's `ambient` gate is
/// set (scenes with an `[environment]` preset only): the shader adds
/// PBR's diffuse ambient term (`lights.ambient_color` × `view.exposure`,
/// factor 0.4524). Without a preset the gate is 0 and the shader is the
/// old computation.
///
/// Textures ("sample then quantize", loop 5): same mechanism as
/// [`ToonMaterial`] — `base_color_texture` / `emissive_texture` are the
/// glTF material's textures, copied verbatim by the re-materialing pass
/// (`gltf_spike::rematerialize_gltf`); the shader multiplies the faceted
/// color by the sampled base-color texel (UV0) and adds the emissive
/// texel after shading, scaled by `params.emissive_color`. Both are
/// `None` for every non-glTF material, and a `None` texture binds Bevy's
/// white `FallbackImage`, so the untextured path is exactly the old
/// computation.
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct FlatMaterial {
    #[uniform(0)]
    pub params: FlatParams,
    /// glTF base-color texture (UV0). Same binding indices as
    /// `StandardMaterial` (texture 1, sampler 2); `None` binds the white
    /// fallback image. Only set by the glTF re-materialing pass.
    #[texture(1)]
    #[sampler(2)]
    #[dependency]
    pub base_color_texture: Option<Handle<Image>>,
    /// glTF emissive texture (UV0), same binding pattern as
    /// `StandardMaterial` (texture 3, sampler 4). `None` binds white;
    /// the term is zero anyway unless `params.emissive_color` is nonzero.
    #[texture(3)]
    #[sampler(4)]
    #[dependency]
    pub emissive_texture: Option<Handle<Image>>,
}

impl Material for FlatMaterial {
    fn specialize(
        _pipeline: &bevy::pbr::MaterialPipeline,
        descriptor: &mut bevy::render::render_resource::RenderPipelineDescriptor,
        _layout: &bevy::mesh::MeshVertexBufferLayoutRef,
        key: bevy::pbr::MaterialPipelineKey<Self>,
    ) -> Result<(), bevy::render::render_resource::SpecializedMeshPipelineError> {
        let _ = key;
        specialize_light_loop(descriptor);
        Ok(())
    }

    fn fragment_shader() -> ShaderRef {
        // Loop 11 (shader-patch): see `ToonMaterial::fragment_shader`
        // above — a patched render names its generated shader here.
        match crate::shader_patch::patched_flat_shader() {
            Some(path) => ShaderRef::Path(path.into()),
            None => "shaders/flat.wesl".into(),
        }
    }
}

// ---------------------------------------------------------------------------
// FlatStyle: low-poly look
// ---------------------------------------------------------------------------

/// Low-poly look: faceted [`FlatMaterial`] on every shape, pale cool-grey
/// background.
///
/// # Edge treatment (decided, all four shapes — cube, sphere, disc, plane)
/// Flat uses NO inverted-hull outline shells on ANY shape. This is an
/// explicit decision, not an omission, and it differs from toon on
/// purpose:
///
/// 1. Faceted shading makes edges visible by construction. Each face is
///    one flat color; adjacent faces differ in brightness, so every face
///    boundary is a crisp color step, and the silhouette reads against the
///    background. An outline shell would add nothing the shading does not
///    already say.
/// 2. Inverted-hull shells are only well-defined for closed volumes
///    (cube/sphere). On flat ground (disc/plane) the 1.06x shell is
///    coplanar with the surface: it z-fights, or draws a spurious black
///    ring around the ground. That is exactly why toon's outline is
///    shape-gated to cube/sphere (`scene_file.rs:534`) — and why gating
///    flat's outline the same way would silently repeat that gating.
/// 3. The uniform rule for flat is therefore: no shells anywhere, edges
///    from shading, on all four shapes alike. Verified visually on a
///    four-shape scene.
///
/// # Plumbing note
/// `FlatStyle` needs `Assets<FlatMaterial>`, which the `StylePack` trait
/// does not hand out (it passes only `Assets<StandardMaterial>` and
/// `Assets<ToonMaterial>`; see the module docs). Each spawn reserves the
/// entity with `commands.spawn_empty()`, then queues a world command that
/// adds the flat material and inserts the mesh/material/transform. The
/// queued closure runs in command order — after the entity exists, before
/// any frame renders — so the caller's later `commands.entity(id).insert`
/// calls (e.g. `SpinningCube`, `TimelineTarget`) still land on the same
/// entity. No trait change, no call-site change, no renderer change.
pub struct FlatStyle;

impl FlatStyle {
    /// Default key-light direction: toward the scene's point light at
    /// (4, 8, 4). Matches the `light_dir_and_ambient` uniform in the
    /// flat shader. A scene light overrides it at spawn time (see
    /// `scene_key_dir`: first directional, else first point); this
    /// stays the default when no key light resolves, which is what
    /// pins the demo render (orbit's point light sits at exactly
    /// (4, 8, 4), so it resolves to this same direction).
    fn key_light_dir() -> Vec3 {
        Vec3::new(4.0, 8.0, 4.0).normalize()
    }

    /// Flat params for one sRGB base color. Ambient floor 0.35 keeps
    /// back faces readable instead of black; diffuse scale 1.0.
    /// `ambient` defaults to 0; `spawn_flat` overwrites it with the
    /// `EnvironmentAmbient` gate (1.0 in environment scenes, 0.0
    /// otherwise). `emissive` defaults to 0 (faceted shading — the
    /// sky dome sets it to 1.0 through its own spawn path).
    fn params_for_color(color: [u8; 3]) -> FlatParams {
        let dir = Self::key_light_dir();
        FlatParams {
            base_color: Color::srgb_u8(color[0], color[1], color[2]).to_linear(),
            light_dir_and_ambient: Vec4::new(
                dir.x,
                dir.y,
                dir.z,
                style_param_defaults::FLAT_AMBIENT_FLOOR,
            ),
            shade_params: Vec4::new(
                style_param_defaults::FLAT_DIFFUSE_SCALE,
                0.0,
                0.0,
                0.0,
            ),
            ambient: Vec4::ZERO,
            emissive_color: LinearRgba::BLACK,
            emissive: Vec4::ZERO,
            patch_a: Vec4::ZERO,
            patch_b: Vec4::ZERO,
            patch_c: Vec4::ZERO,
        }
    }

    /// Flat material for one glTF `StandardMaterial` (loop 5, "sample
    /// then quantize"): the faceted color is the glTF base color, the
    /// shader multiplies it by the sampled base-color texel, and the
    /// emissive texel is added after shading, scaled by the glTF
    /// emissive color. Textures are the glTF material's own handles. A
    /// model with no textures (Box) gets `None` on both and renders from
    /// its base color alone. Called only by
    /// `gltf_spike::rematerialize_gltf`, never by the shape paths.
    pub(crate) fn material_from_standard(std: &StandardMaterial) -> FlatMaterial {
        let dir = Self::key_light_dir();
        FlatMaterial {
            params: FlatParams {
                base_color: std.base_color.to_linear(),
                light_dir_and_ambient: Vec4::new(
                    dir.x,
                    dir.y,
                    dir.z,
                    style_param_defaults::FLAT_AMBIENT_FLOOR,
                ),
                shade_params: Vec4::new(
                    style_param_defaults::FLAT_DIFFUSE_SCALE,
                    0.0,
                    0.0,
                    0.0,
                ),
                // No `[environment]` in glTF scenes: gate stays 0 (the
                // re-materialing pass never sets it — same as toon).
                ambient: Vec4::ZERO,
                emissive_color: std.emissive,
                // glTF models are never unlit (the sky dome is the
                // only emissive.x = 1 user).
                emissive: Vec4::ZERO,
            patch_a: Vec4::ZERO,
            patch_b: Vec4::ZERO,
            patch_c: Vec4::ZERO,
            },
            base_color_texture: std.base_color_texture.clone(),
            emissive_texture: std.emissive_texture.clone(),
        }
    }

    /// Spawn one entity with a [`FlatMaterial`] of the given color. See the
    /// `FlatStyle` docs for why this goes through a queued world command.
    /// `outline` is accepted (trait signature) and deliberately ignored:
    /// flat has no outline shells on any shape — see the edge-treatment
    /// decision above. `base_color_texture` is the loop-9 albedo-noise
    /// texture (or `None`): the flat shader multiplies the faceted color
    /// by the sampled texel, so the noise survives faceting exactly like
    /// a glTF base-color texture does. The normal / roughness / metalness
    /// maps have no flat equivalent and are never passed here (see
    /// `docs/mechanisms.md` §8).
    fn spawn_flat(
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        transform: Transform,
        color: [u8; 3],
        base_color_texture: Option<Handle<Image>>,
    ) -> Entity {
        let entity = commands.spawn_empty().id();
        commands.queue(move |world: &mut World| {
            // The gate lives in the `EnvironmentAmbient` resource, readable
            // only from `World` — same wall as the material storage, same
            // queued pattern. 1.0 in environment scenes, 0.0 otherwise.
            let mut params = Self::params_for_color(color);
            if world.get_resource::<EnvironmentAmbient>().is_some() {
                params.ambient.x = 1.0;
            }
            // A scene key light re-points the key light: the
            // Lambert shading follows the scene's sun instead of the
            // fixed (4, 8, 4) direction. The ambient floor in `.w` is
            // untouched. No key light = no resource = the fixed
            // direction, bit-identical.
            if let Some(dir) = scene_key_dir(world) {
                let w = params.light_dir_and_ambient.w;
                params.light_dir_and_ambient = Vec4::new(dir.x, dir.y, dir.z, w);
            }
            // `[style-params]` overrides, if the scene file gave any
            // (absent = the hard-coded values above, bit-identical).
            // Applied last so the knob value is final.
            style_params_from(world).apply_flat(&mut params);
            let mut materials = world.resource_mut::<Assets<FlatMaterial>>();
            let handle = materials.add(FlatMaterial {
                params,
                base_color_texture,
                emissive_texture: None,
            });
            world.entity_mut(entity).insert((
                Mesh3d(mesh),
                MeshMaterial3d(handle),
                transform,
            ));
        });
        entity
    }

    /// Spawn the procedural sky dome (loop 10): an unlit dome, white
    /// base (the texture carries the colour), `emissive.x = 1` so the
    /// shader outputs `base_color * texel` with no Lambert, no
    /// ambient, no SSAO — the flat analogue of toon's sun-disc
    /// treatment. Deliberately NOT routed through `spawn_flat`: the
    /// dome must not take the scene-ambient gate (it is unlit, like
    /// PBR's disc) and must not take `[style-params]` overrides (the
    /// ambient-floor / diffuse-scale knobs are surface knobs, not sky
    /// knobs). Same queued-world-command pattern as `spawn_flat`
    /// (the trait does not thread `Assets<FlatMaterial>`).
    fn spawn_flat_dome(
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        transform: Transform,
        texture: Handle<Image>,
    ) -> Entity {
        let entity = commands.spawn_empty().id();
        commands.queue(move |world: &mut World| {
            let mut params = Self::params_for_color([255, 255, 255]);
            params.ambient.x = 0.0;
            params.emissive = Vec4::new(1.0, 0.0, 0.0, 0.0);
            let mut materials = world.resource_mut::<Assets<FlatMaterial>>();
            let handle = materials.add(FlatMaterial {
                params,
                base_color_texture: Some(texture),
                emissive_texture: None,
            });
            world.entity_mut(entity).insert((
                Mesh3d(mesh),
                MeshMaterial3d(handle),
                transform,
            ));
        });
        entity
    }
}

impl StylePack for FlatStyle {
    fn name(&self) -> &'static str {
        "flat"
    }

    fn clear_color(&self) -> Color {
        // Pale cool grey-blue: distinct from PBR's dark slate (24, 24, 32)
        // and toon's warm paper (250, 244, 230) before any material is
        // even considered.
        Color::srgb_u8(222, 230, 238)
    }

    fn spawn_cube(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity {
        // Green, vs PBR's blue cube and toon's red-orange cube.
        Self::spawn_flat(commands, mesh, transform, [64, 190, 120], None)
    }

    fn spawn_ground(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity {
        Self::spawn_flat(commands, mesh, transform, [240, 240, 235], None)
    }

    fn spawn_entity(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
        _outline: bool,
    ) -> Entity {
        // `outline` ignored by design: flat has no outline shells on any
        // shape (see the edge-treatment decision on `FlatStyle`).
        Self::spawn_flat(commands, mesh, transform, color, None)
    }

    fn spawn_entity_with_material(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
        _outline: bool,
        material: &EntityMaterial,
        textures: &MaterialTextures,
    ) -> Entity {
        // Same rule as toon (see `ToonStyle::spawn_entity_with_material`):
        // the albedo-noise texture rides along; the normal / roughness /
        // metalness maps have no flat equivalent. `material` is unused
        // beyond the texture set, which already encodes which maps are on.
        let _ = material;
        Self::spawn_flat(commands, mesh, transform, color, textures.albedo.clone())
    }

    fn spawn_sky_dome(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        _std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        texture: Handle<Image>,
    ) -> Entity {
        Self::spawn_flat_dome(commands, mesh, transform, texture)
    }
}

// ---------------------------------------------------------------------------
// WireframeStyle: 4th style (stretch proof) — blueprint / wireframe look
// ---------------------------------------------------------------------------

/// Wireframe look: dark unlit faces + bright triangle edges on every shape.
///
/// This is the 4th style, built as a STRETCH PROOF that the `StylePack`
/// interface is real: it landed with trait + registry changes alone, plus
/// one `WireframePlugin` line in `headless::run_unified` (the same
/// documented-exception category as `MaterialPlugin<ToonMaterial>` /
/// `MaterialPlugin<FlatMaterial>`). It needs NO new material type — it
/// uses only `StandardMaterial`, which the trait already threads through —
/// so it also shows the easy path: a style that reuses an existing
/// material type costs one struct + one registry line and nothing else.
///
/// # Edge treatment (decided, all four shapes — cube, sphere, disc, plane)
/// The wireframe IS the edge treatment, uniformly on all four shapes:
/// every triangle edge is drawn in the entity's line color, on dark
/// faces, with no outline shells anywhere. A sphere shows its
/// triangulation; a disc/plane shows its rim + interior diagonals. Same
/// rule everywhere, nothing shape-gated.
pub struct WireframeStyle;

impl WireframeStyle {
    /// Spawn one entity: dark unlit faces + bright edges in `line_color`.
    fn spawn_wire(
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        transform: Transform,
        line_color: [u8; 3],
    ) -> Entity {
        commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(std_materials.add(StandardMaterial {
                    // Dark unlit faces: the lines carry the shape, the
                    // faces stay subdued and identical on every shape.
                    base_color: Color::srgb_u8(24, 28, 40),
                    unlit: true,
                    ..default()
                })),
                Wireframe,
                WireframeColor {
                    color: Color::srgb_u8(line_color[0], line_color[1], line_color[2]),
                },
                transform,
            ))
            .id()
    }
}

impl StylePack for WireframeStyle {
    fn name(&self) -> &'static str {
        "wire"
    }

    fn clear_color(&self) -> Color {
        // Near-black blue: darker than PBR's slate, so the bright lines
        // pop; distinct from all three other backgrounds.
        Color::srgb_u8(10, 12, 18)
    }

    fn spawn_cube(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity {
        Self::spawn_wire(commands, mesh, std_materials, transform, [0, 230, 255])
    }

    fn spawn_ground(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
    ) -> Entity {
        Self::spawn_wire(commands, mesh, std_materials, transform, [150, 170, 200])
    }

    fn spawn_entity(
        &self,
        commands: &mut Commands,
        mesh: Handle<Mesh>,
        std_materials: &mut Assets<StandardMaterial>,
        _toon_materials: &mut Assets<ToonMaterial>,
        transform: Transform,
        color: [u8; 3],
        _outline: bool,
    ) -> Entity {
        // The TOML color becomes the line color; faces stay dark.
        // `outline` ignored by design: the wireframe is the edge
        // treatment on every shape (see `WireframeStyle` docs).
        Self::spawn_wire(commands, mesh, std_materials, transform, color)
    }
}
