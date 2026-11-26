use super::*;

/// Entity shape, from the TOML `shape` string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Cube,
    Sphere,
    Disc,
    Plane,
    /// Bevy `CylinderMeshBuilder`: size [radius, height], axis Y.
    Cylinder,
    /// Bevy `ConicalFrustumMeshBuilder`: size [radius, height] (top
    /// radius 0) or [bottom_radius, height, top_radius], axis Y.
    Cone,
    /// Bevy `Capsule3dMeshBuilder`: size [radius, length], axis Y.
    Capsule,
    /// Bevy `TorusMeshBuilder`: size [major_radius, minor_radius], in XZ.
    Torus,
    /// Generator: polygon outline extruded along Z (`[entity.geometry]`).
    Extrude,
    /// Generator: profile revolved about Y (`[entity.geometry]`).
    Lathe,
    /// Generator: circle swept along a path (`[entity.geometry]`).
    Tube,
    /// Inline triangle mesh (`[entity.geometry]`).
    Mesh,
}

impl Shape {
    /// The TOML `shape` string.
    pub fn name(self) -> &'static str {
        match self {
            Shape::Cube => "cube",
            Shape::Sphere => "sphere",
            Shape::Disc => "disc",
            Shape::Plane => "plane",
            Shape::Cylinder => "cylinder",
            Shape::Cone => "cone",
            Shape::Capsule => "capsule",
            Shape::Torus => "torus",
            Shape::Extrude => "extrude",
            Shape::Lathe => "lathe",
            Shape::Tube => "tube",
            Shape::Mesh => "mesh",
        }
    }

    /// Parse a TOML `shape` string (every value in `VALID_SHAPES`).
    pub fn from_name(s: &str) -> Option<Shape> {
        Some(match s {
            "cube" => Shape::Cube,
            "sphere" => Shape::Sphere,
            "disc" => Shape::Disc,
            "plane" => Shape::Plane,
            "cylinder" => Shape::Cylinder,
            "cone" => Shape::Cone,
            "capsule" => Shape::Capsule,
            "torus" => Shape::Torus,
            "extrude" => Shape::Extrude,
            "lathe" => Shape::Lathe,
            "tube" => Shape::Tube,
            "mesh" => Shape::Mesh,
            _ => return None,
        })
    }

    /// Generators take their dimensions from `[entity.geometry]` and
    /// have no `size`.
    pub fn is_generator(self) -> bool {
        matches!(self, Shape::Extrude | Shape::Lathe | Shape::Tube | Shape::Mesh)
    }
}

/// One `[[entity]]` after validation.
#[derive(Clone, Debug)]
pub struct SceneEntity {
    pub name: String,
    pub shape: Shape,
    /// Raw size values from the file (meaning depends on `shape`).
    pub size: Vec<f32>,
    pub position: [f32; 3],
    pub color: [u8; 3],
    /// Non-uniform scale applied to the spawn transform (default [1,1,1]).
    pub scale: [f32; 3],
    /// Euler rotation in degrees, applied on top of the shape's base
    /// rotation (default [0,0,0]).
    pub rotation_euler_deg: [f32; 3],
    /// Per-entity outline override (loop 7): `None` = the shape default
    /// (cube/sphere get a shell, disc/plane do not); `Some(false)` =
    /// no shell on this entity; `Some(true)` = shell (closed meshes
    /// only — `true` on a disc/plane is a parse-time hard error).
    /// Kit assemblies copy the `[[entity]]` value onto every part.
    pub outline: Option<bool>,
    /// Material / texture system (loop 9): the resolved
    /// `[entity.material]` table. `EntityMaterial::default()` = the
    /// flat-color material every existing scene has. Kit assemblies
    /// and instanced copies share the `[[entity]]` value (and the
    /// generated texture handles — see `setup_scene_file`).
    pub material: EntityMaterial,
    /// Physics (loop 12): the resolved `[entity.collider]` /
    /// `[entity.rigid-body]` tables, or `None` on both when the entity
    /// has no physics. The pairing is enforced in `convert` (one
    /// without the other is a hard error); particles and kit parts
    /// never carry physics (`None` on both).
    pub collider: Option<EntityCollider>,
    pub rigid_body: Option<EntityRigidBody>,
    /// Gameplay health (loop 12, ui-state): the resolved
    /// `[entity.gameplay] health` value (max health; current starts
    /// at max). `None` = no gameplay state on this entity. Only set
    /// on plain shape entities (see `convert`).
    pub gameplay_health: Option<f32>,
    /// The built mesh of a cylinder / cone / capsule / torus or a
    /// generator shape (`[entity.geometry]`), shared by all instances
    /// of one `[[entity]]`. `None` for cube / sphere / disc / plane,
    /// whose meshes `setup` builds from `size` exactly as before.
    pub geometry: Option<std::sync::Arc<EntityGeometry>>,
    /// Hierarchy: the expanded name of the parent shape entity. The
    /// entity's position / rotation / scale (and its tracks) are then
    /// relative to the parent, and the parent's tracks move it.
    pub parent: Option<String>,
}

impl SceneEntity {
    /// Max health from `[entity.gameplay]`, if this entity has any.
    pub fn gameplay_health(&self) -> Option<f32> {
        self.gameplay_health
    }

    /// Whether the toon outline shell is on when `outline` is omitted:
    /// cube / sphere yes, disc / plane no, the new shapes when their
    /// mesh is closed.
    pub fn default_outline(&self) -> bool {
        match self.shape {
            Shape::Cube | Shape::Sphere => true,
            Shape::Disc | Shape::Plane => false,
            _ => self.geometry.as_ref().is_some_and(|g| g.closed),
        }
    }
}

/// Procedural kit kind, from the TOML `kind` string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KitKind {
    Terrain,
    Tree,
    House,
    Character,
}

/// A resolved `[[decal]]` entry (loop 10): one forward decal quad.
/// The `decals` vec on `ParsedScene` is empty when the scene has no
/// decals — the pre-loop-10 pipeline, bit-identical.
#[derive(Clone, Debug)]
pub struct SceneDecal {
    pub name: String,
    pub kind: DecalKind,
    pub position: [f32; 3],
    pub rotation_euler_deg: [f32; 3],
    pub size: [f32; 2],
    pub color: [u8; 3],
    pub seed: u64,
    pub depth_fade_factor: f32,
}

/// Resolved `[culling]` settings (loop 10). `None` on `ParsedScene`
/// = no `[culling]` table: no prepass, no culling component, the
/// pre-loop-10 pipeline, bit-identical.
#[derive(Clone, Debug)]
pub struct CullingSettings {
    /// `OcclusionCulling` on the camera (+ `DepthPrepass`, which the
    /// mechanism requires) and on directional lights (so their shadow
    /// cascades are culled). Point-light shadow views never get it.
    pub occlusion: bool,
}

/// The `[[decal]]` table (loop 10): a forward decal. `kind` selects
/// the generated texture (`"stain"` = seeded noise blotch,
/// `"poster"` = opaque rect with a darker border frame);
/// `position` / `rotation` / `size` place the 1x1 quad;
/// `color` is the decal colour (sRGB). Unknown keys are a hard error
/// (`deny_unknown_fields`, like `[style-params]` — a typo'd knob
/// silently falling back would be a silently misplaced decal).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct DecalDto {
    pub(super) name: String,
    pub(super) kind: String,
    pub(super) position: [FlexF32; 3],
    #[serde(default)]
    pub(super) rotation: Option<[FlexF32; 3]>,
    pub(super) size: [FlexF32; 2],
    pub(super) color: [u8; 3],
    #[serde(default)]
    pub(super) seed: u64,
    #[serde(default)]
    pub(super) depth_fade_factor: Option<FlexF32>,
}

/// The `[culling]` table (loop 10): occlusion culling. The table
/// itself is the opt-in (`occlusion` defaults true when the table is
/// present), like `[ao]`'s `enabled`. Unknown keys are a hard error.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct CullingDto {
    #[serde(default)]
    pub(super) occlusion: Option<bool>,
}

/// The `[entity.particles]` table (loop 10): per-emitter particle
/// knobs for a `[[entity]] kind = "particles"` entry. Every field is
/// optional; each defaults independently (see
/// [`crate::particles`]). Unknown keys are a hard error
/// (`deny_unknown_fields`, like `[entity.material]` — a silently
/// ignored knob would be a silently different swarm).
#[derive(Deserialize, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ParticlesDto {
    /// Effect: `rain` | `snow` | `smoke` | `fire` | `dust` |
    /// `speedlines`. Default `"rain"`.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(crate::particles::VALID_EFFECTS))))]
    pub(super) effect: Option<String>,
    /// Particles per emitter (1..=200). Default 80. The entity
    /// `count` is the emitter count (instancing); total particles =
    /// count x this number.
    #[serde(default)]
    pub(super) particles: Option<u32>,
    /// Column height in metres (fall/rise extent). Default 6.0.
    /// Must be finite and > 0.
    #[serde(default)]
    pub(super) height: Option<FlexF32>,
    /// Global speed multiplier (0..=10). Default 1.0. 0 freezes the
    /// vertical motion (the steady-state swarm, held).
    #[serde(default)]
    pub(super) speed: Option<FlexF32>,
    /// Streak length = thickness * stretch. Per-effect default
    /// (rain 5.0, speedlines 12.0); hard error on non-streak effects
    /// (snow/smoke/fire/dust). Finite and > 0 when set.
    #[serde(default)]
    pub(super) stretch: Option<FlexF32>,
}

/// The `[entity.heightmap]` table (loop 10): per-terrain knobs for a
/// `[[entity]] kind = "heightmap"` entry. Every field is optional;
/// each defaults independently (see [`crate::terrain`]). Unknown keys
/// are a hard error (`deny_unknown_fields`, like `[entity.material]`).
#[derive(Deserialize, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct HeightmapDto {
    /// Height amplitude in metres (heights span
    /// [-amplitude, +amplitude]). Default 1.0. Must be finite and
    /// >= 0 (0 = flat).
    #[serde(default)]
    pub(super) amplitude: Option<FlexF32>,
    /// Grid segments per side (8..=128). Default 48.
    #[serde(default)]
    pub(super) resolution: Option<u32>,
    /// Noise cells across the terrain (1..=32, integer — the field
    /// tiles, so opposite edges meet exactly). Default 4.
    #[serde(default)]
    pub(super) noise_scale: Option<u32>,
    /// fBm octaves (1..=8). Default 3.
    #[serde(default)]
    pub(super) noise_octaves: Option<u32>,
}

#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct EntityDto {
    pub(super) name: String,
    /// Loop 12 (§9): entity template to instantiate (`[[template]]
    /// name = ...` in this file or an included file). When set, every
    /// other field below falls back to the template's value when
    /// omitted here; `count` / `placement` / `seed` / `spacing` /
    /// `area` are NOT template fields (instancing is per-instance —
    /// see `TemplateDto`) and keep their own defaults.
    #[serde(default)]
    pub(super) template: Option<String>,
    /// Plain primitive: exactly one of `shape` / `kind` / `model` must be
    /// given.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_SHAPES))))]
    pub(super) shape: Option<String>,
    /// Procedural kit assembly: exactly one of `shape` / `kind` / `model`
    /// must be given.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_KINDS))))]
    pub(super) kind: Option<String>,
    /// glTF model (loop-4 spike): asset path under `assets/`, e.g.
    /// `"models/Fox.glb"`. Exactly one of `shape` / `kind` / `model`.
    #[serde(default)]
    pub(super) model: Option<String>,
    /// Animation clip name for a glTF model (e.g. `"Walk"` for Fox).
    /// Omit for a static pose / default clip 0 (CesiumMan's single clip
    /// is unnamed, so it is clip 0).
    #[serde(default)]
    pub(super) animation: Option<String>,
    /// Required for `shape`; optional overall scale for `kind`
    /// (terrain: [width] or [width, depth]).
    #[serde(default)]
    pub(super) size: Option<Vec<FlexF32>>,
    pub(super) position: [FlexF32; 3],
    /// Required for `shape`; per-kind default for `kind` when omitted.
    #[serde(default)]
    pub(super) color: Option<[u8; 3]>,
    /// Optional non-uniform scale, default [1, 1, 1].
    #[serde(default)]
    pub(super) scale: Option<[FlexF32; 3]>,
    /// Optional Euler rotation in degrees, default [0, 0, 0].
    #[serde(default)]
    pub(super) rotation: Option<[FlexF32; 3]>,
    /// Per-entity outline override (loop 7): `true` = shell on this
    /// entity (closed meshes only), `false` = no shell. Omitted =
    /// the shape default (cube/sphere yes, disc/plane no) for shapes,
    /// and `true` for glTF models.
    #[serde(default)]
    pub(super) outline: Option<bool>,
    /// Material / texture system (loop 9): the `[entity.material]`
    /// subtable of this `[[entity]]` entry. A hard error on a glTF
    /// model (materials come from the .glb) and on style `"wire"`
    /// (see `convert`).
    #[serde(default)]
    pub(super) material: Option<MaterialDto>,
    /// Collision (loop 12): the `[entity.collider]` subtable of this
    /// `[[entity]]` entry. Only for plain `shape` entities, and only
    /// together with `[entity.rigid-body]` (see `convert`).
    #[serde(default)]
    pub(super) collider: Option<ColliderDto>,
    /// Rigid body (loop 12): the `[entity.rigid-body]` subtable of
    /// this `[[entity]]` entry. Only for plain `shape` entities, and
    /// only together with `[entity.collider]` (see `convert`).
    #[serde(default, rename = "rigid-body")]
    pub(super) rigid_body: Option<RigidBodyDto>,
    /// Gameplay (loop 12, ui-state): the `[entity.gameplay]`
    /// subtable of this `[[entity]]` entry. Only valid on a plain
    /// shape entity (see `convert`); a kit / model / heightmap /
    /// particles entity has no single body to damage.
    #[serde(default)]
    pub(super) gameplay: Option<EntityGameplayDto>,
    /// Particle system (loop 10): the `[entity.particles]` subtable
    /// of this `[[entity]]` entry. Only for `kind = "particles"`
    /// (see `convert`).
    #[serde(default)]
    pub(super) particles: Option<ParticlesDto>,
    /// Simulated emitter: the `[entity.emitter]` subtable — the
    /// generic, knob-driven particle model (`particle_sim.rs`). Only
    /// for `kind = "particles"`, and never together with
    /// `[entity.particles]` (the preset model) — see `convert`.
    #[serde(default)]
    pub(super) emitter: Option<crate::particle_sim::EmitterDto>,
    /// WP-D1 planar reflection: the `[entity.reflector]` subtable. Only
    /// on a `shape = "plane"` / `"disc"` entity with count = 1, style
    /// pbr (see `reflector.rs`). Absent = no reflection.
    #[serde(default)]
    pub(super) reflector: Option<ReflectorDto>,
    /// Heightmap terrain (loop 10): the `[entity.heightmap]`
    /// subtable of this `[[entity]]` entry. Only for
    /// `kind = "heightmap"` (see `convert`).
    #[serde(default)]
    pub(super) heightmap: Option<HeightmapDto>,
    /// Geometry knobs (`[entity.geometry]`): segment counts of
    /// cylinder / cone / capsule / torus, and the inputs of the
    /// generators extrude / lathe / tube / mesh. Only on `shape`
    /// entities; keys the shape does not take are hard errors.
    #[serde(default)]
    pub(super) geometry: Option<GeometryDto>,
    /// Hierarchy: the name of another plain `shape` entity (count = 1,
    /// or one expanded instance such as "post#2") to attach this
    /// entity to. Position / rotation / scale and tracks on this entity
    /// become relative to the parent; tracks on the parent move the
    /// whole group. Only on `shape` entities; an unknown parent, a
    /// self-parent, a cycle and physics on either side are hard errors.
    #[serde(default)]
    pub(super) parent: Option<String>,
    /// WP-E2, glTF models only: how `entity.<model>.morph.<target>`
    /// param tracks combine with the clip-driven weight: `"override"`
    /// (default: the track's value replaces it) or `"add"` (the track's
    /// value is added to it). Needs a morph track on this model.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(crate::scene_file::hierarchy::VALID_POSE_MODES))))]
    pub(super) morph_mode: Option<String>,
    /// WP-E, glTF models only: how `entity.<model>.bone.<node>.*` param
    /// tracks combine with the clip pose: `"override"` (default: the
    /// track replaces the clip's rotation / translation / scale) or
    /// `"add"` (rotation composed after the clip's, translation added,
    /// scale multiplied). Needs a bone track on this model.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(crate::scene_file::hierarchy::VALID_POSE_MODES))))]
    pub(super) bone_mode: Option<String>,
    /// WP-H2: a point or spot light carried by this entity (every
    /// instance of a `count` row carries one), at a local offset,
    /// following the entity's transform each frame. Shape and glTF
    /// model entities only.
    #[serde(default)]
    pub(super) light: Option<super::entity_light::EntityLightDto>,
    /// WP-G: set by the include merge (never by the author) when this
    /// entity comes from an `[[include]]` fragment. A fragment's
    /// `bone_mode` / `morph_mode` describe the shared model and may go
    /// unused by a scene that does not animate it (see `anim.rs`).
    #[serde(skip)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(skip))]
    pub(super) from_fragment: bool,
    /// Instancing: how many copies of this definition to spawn.
    #[serde(default = "default_count")]
    pub(super) count: u32,
    /// Placement for count > 1: "grid" | "line" | "ring" | "scatter".
    /// With `spacing` / `area` (or none of the layout keys below) the
    /// original entity layouts; with the light-row layout keys (`step`,
    /// `columns` + `grid_spacing`, `ring_radius`, `scatter_size`) the
    /// light-row layouts (WP-H1).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PLACEMENTS))))]
    pub(super) placement: Option<String>,
    /// Scatter seed; same seed -> same scene.
    #[serde(default)]
    pub(super) seed: u64,
    /// Original layout: grid / line spacing (default 2.0).
    #[serde(default)]
    pub(super) spacing: Option<FlexF32>,
    /// Original layout: scatter rectangle [x, z] (default [20, 20]).
    #[serde(default)]
    pub(super) area: Option<Vec<FlexF32>>,
    /// WP-H1, line: offset between consecutive instances [x, y, z].
    #[serde(default)]
    pub(super) step: Option<Vec<FlexF32>>,
    /// WP-H1, grid: instances per row (along X).
    #[serde(default)]
    pub(super) columns: Option<u32>,
    /// WP-H1, grid: [x, z] spacing between columns / rows.
    #[serde(default)]
    pub(super) grid_spacing: Option<Vec<FlexF32>>,
    /// WP-H1, ring: radius in the XZ plane, > 0.
    #[serde(default)]
    pub(super) ring_radius: Option<FlexF32>,
    /// WP-H1, ring: angle of instance 0 in degrees (from +X towards +Z).
    #[serde(default)]
    pub(super) ring_start_deg: Option<FlexF32>,
    /// WP-H1, ring: `true` yaws each instance so its local +X points
    /// away from the ring centre.
    #[serde(default)]
    pub(super) ring_align: Option<bool>,
    /// WP-H1, scatter: full extents [x, y, z] of the box instances are
    /// scattered in (uniform, centred on `position`; no random yaw or
    /// scale unless asked for).
    #[serde(default)]
    pub(super) scatter_size: Option<Vec<FlexF32>>,
    /// WP-H1: 0..=1, each instance's scale is multiplied by a uniform
    /// draw in [1 - v, 1 + v] (light-row layouts only).
    #[serde(default)]
    pub(super) scale_variation: Option<FlexF32>,
    /// WP-H1: 0..=180 degrees, each instance's yaw is turned by a
    /// uniform draw in [-v, +v] (light-row layouts only).
    #[serde(default)]
    pub(super) yaw_variation: Option<FlexF32>,
}

pub(super) const VALID_SHAPES: &str =
    "cube, sphere, disc, plane, cylinder, cone, capsule, torus, extrude, lathe, tube, mesh";
pub(super) const VALID_KINDS: &str = "terrain, tree, house, character, particles, heightmap";
pub(super) const VALID_PLACEMENTS: &str = "grid, line, ring, scatter";

/// `[[entity]] scale`: every component > 0. Shared by `convert` and by
/// `param` tracks on `entity.<name>.scale` (`scene_file::params`).
pub(super) fn entity_scale_check(source: &str, name: &str, scale: [f32; 3]) -> Result<[f32; 3], String> {
    if scale.iter().any(|v| *v <= 0.0) {
        return Err(format!(
            "{source}: entity {:?}: scale values must be > 0, got {:?}",
            name, scale
        ));
    }
    Ok(scale)
}
