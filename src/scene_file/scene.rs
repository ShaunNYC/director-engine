use super::*;

// ---------------------------------------------------------------------------
// Converted scene (what the renderer consumes)
// ---------------------------------------------------------------------------

/// A fully validated scene file: style name (already checked against the
/// registry), dimensions, entities, lights, and the M2 timeline.
#[derive(Debug, Clone)]
pub struct ParsedScene {
    pub name: String,
    pub style_name: String,
    pub duration_frames: u32,
    pub width: u32,
    pub height: u32,
    /// Frame rate (`fps`, default 24 / 1). See [`Fps`].
    pub fps: Fps,
    /// The resolved `[output]` table (default: opaque 8-bit PNG, no
    /// encode settings). See [`OutputSettings`].
    pub output: OutputSettings,
    /// Outline mechanism configuration, resolved from the `[outline]`
    /// table (loop 7) or the defaults (1.06 / black / enabled) when the
    /// table is absent. `setup_scene_file` inserts it as the
    /// `OutlineConfig` resource before any entity spawns.
    pub outline: crate::style::OutlineConfig,
    pub entities: Vec<SceneEntity>,
    /// glTF model entities (`[[entity]]` with `model = "..."`); rendered
    /// in PBR through the §4 load gate (see `gltf_spike.rs`).
    pub models: Vec<GltfModelEntity>,
    /// Loop 12 animation: the resolved `[[animation]]` entries
    /// (empty = no directed animation; models then use their legacy
    /// `animation = "..."` single clip, if any). See
    /// `crate::animation::AnimSpec`.
    pub animations: Vec<AnimSpec>,
    /// WP-E: pose tracks, rest-pose resets and node attachments
    /// (empty = none; see `crate::character`).
    pub rig: crate::rig::CharacterPlan,
    /// Loop 12 IK: the resolved `[[ik]]` entries (empty = no IK).
    /// See `crate::animation::IkSpec`.
    pub ik: Vec<IkSpec>,
    pub lights: Vec<SceneLight>,
    pub timeline: Timeline,
    /// `None` = no `[environment]` table: the style pack's own clear
    /// color / lights apply, exactly as M4 behaved.
    pub environment: Option<Environment>,
    /// Global illumination (loop 9): `None` = no `[gi]` table, the
    /// flat-`AmbientLight` path, bit-identical to before.
    pub gi: Option<GiSettings>,
    /// Procedural sky (loop 10): `None` = no `[sky]` table, the flat
    /// preset clear colour, bit-identical to before.
    pub sky: Option<SkySettings>,
    /// Particle emitters (loop 10): one per `[[entity]]
    /// kind = "particles"` instance, in spawn order. Empty = no
    /// particles.
    pub particles: Vec<ParticleEmitter>,
    /// Simulated particle emitters: one per `[[entity]]
    /// kind = "particles"` with an `[entity.emitter]` table, in file
    /// order. Empty = none (no resource, no system work).
    pub sim_emitters: Vec<crate::particle_sim::SimEmitter>,
    /// Resolved `[lighting]` table; `None` = absent (Bevy defaults).
    pub lighting: Option<crate::many_lights::LightingSettings>,
    /// Heightmap terrains (loop 10): one per `[[entity]]
    /// kind = "heightmap"` entry. Empty = no heightmap.
    pub heightmaps: Vec<HeightmapTerrain>,
    /// Volumetric fog / light shafts (loop 9): the `[volumetrics]`
    /// table, resolved. `None` = absent or `enabled = false`.
    pub volumetrics: Option<Volumetrics>,
    /// Water surface (loop 10): the `[water]` table, resolved.
    /// `None` = absent or `enabled = false` (no mesh, no `WaterState`,
    /// no transmission from water — bit-identical to before).
    pub water: Option<WaterSettings>,
    /// Post-processing (loop 7): the `[post]` table. Default is
    /// `Linear` tonemapping with no bloom — the exact pre-loop-7
    /// pipeline, so a scene without `[post]` renders bit-identically
    /// to before.
    pub post: PostSettings,
    /// Ambient occlusion (loop 9): the `[ao]` table. Default is off —
    /// a scene without `[ao]` renders bit-identically to before (the
    /// camera keeps Bevy's default MSAA 4x). See [`AoSettings`].
    pub ao: AoSettings,
    /// Depth of field (loop 10): the `[dof]` table. Default is off —
    /// a scene without `[dof]` renders bit-identically to before.
    /// See [`DofSettings`].
    pub dof: DofSettings,
    /// Motion blur (loop 10): the `[motion-blur]` table. Default is
    /// off — a scene without it renders bit-identically to before.
    /// See [`MotionBlurSettings`].
    pub motion_blur: MotionBlurSettings,
    /// Anti-aliasing (loop 10): the `[aa]` table. Default is off in
    /// the sense that nothing is inserted — the camera keeps Bevy's
    /// default MSAA 4x, bit-identical to before. See [`AaSettings`].
    pub aa: AaSettings,
    /// Forward decals (loop 10): the `[[decal]]` tables, resolved.
    /// Empty = no decals, bit-identical to before.
    pub decals: Vec<SceneDecal>,
    /// Occlusion culling (loop 10): the `[culling]` table. `None` =
    /// absent, bit-identical to before.
    pub culling: Option<CullingSettings>,
    /// Reflections (loop 10, wave 2): the `[reflections]` table.
    /// Default is off — a scene without `[reflections]` renders
    /// bit-identically to before (no SSR component, no probe entity).
    /// See [`ReflectionsSettings`].
    pub reflections: ReflectionsSettings,
    /// Scalar style knobs from the optional `[style-params]` table
    /// (loop 7): `None` fields = the packs' hard-coded values, so a
    /// scene without the table renders bit-for-bit as before. The
    /// values are resolved (range- + ordering-validated) in `convert`.
    pub style_params: StyleParams,
    /// Shader patch (loop 11): the resolved `[shader-patch]` table.
    /// `None` = no patch: no generated shader, no changed pipeline,
    /// bit-identical to before. Validated in `convert` (see
    /// `resolve_shader_patch`).
    pub shader_patch: Option<crate::shader_patch::ShaderPatch>,
    /// Loop 12 (§1): the scene's declared RNG seed (`None` = no seed;
    /// the engine's only RNG is SplitMix64 seeded from this value —
    /// see `game.rs`). Recorded in the render manifest.
    pub seed: Option<u64>,
    /// Loop 12 (§2): deterministic input — TOML `[input]` table.
    /// `None` = no input table (live input still works in windowed
    /// `director run`, but there is no scripted input to replay).
    pub input: Option<InputSettings>,
    /// Loop 13 (wave): the kinematic character controller — TOML
    /// `[character]` table. `None` = no controller (the loop-12
    /// parabola jump + axis-offset motion run instead).
    pub character: Option<CharacterSettings>,
    /// Loop 12 (§6): declarative behaviours, in file (evaluation)
    /// order. Empty = none. Only evaluated in `director run`.
    pub behaviours: Vec<Behaviour>,
    /// Loop 12 (§6): trigger zones (AABB or sphere), in file order.
    /// Empty = none. Only evaluated in `director run`.
    pub zones: Vec<Zone>,
    /// Loop 12 (§6): declared gameplay state values (`[state]
    /// values = {...}`). The initial values; behaviours mutate them
    /// at runtime. Empty = no declared state.
    pub state_values: std::collections::BTreeMap<String, f32>,
    /// Loop 12 (§9): `[[include]]` files the scene resolved, in
    /// include order: (canonical path, SHA-256 of bytes). Empty =
    /// no includes. Recorded in the render manifest.
    pub includes: Vec<(String, String)>,
    /// Loop 14: image files the scene references, in
    /// canonical-path order: (canonical path, SHA-256 of bytes).
    /// Empty = no image files. Recorded in the render manifest.
    /// Collected at the end of `convert` by `collect_image_hashes`.
    pub images: Vec<(String, String)>,
    /// Loop 12 (§6): shape templates that a `spawn` behaviour action
    /// may instantiate at runtime, by template name. Only shape
    /// templates with `size` + `color` and no `[entity.material]`
    /// land here (see `build_spawn_templates`); kit / model /
    /// particle / heightmap templates cannot be spawned at runtime
    /// and are rejected by the `spawn` validation, naming the rule.
    pub spawn_templates: BTreeMap<String, SpawnTemplate>,
    /// Physics (loop 12): the resolved `[physics]` table.
    /// `None` = no `[physics]` table: no physics plugin, no physics
    /// systems, bit-identical to before.
    pub physics: Option<PhysicsSettings>,
    /// Audio (loop 12, Team 4): the resolved `[audio]` table.
    /// `None` = no table: no clips, no triggers, no trigger log,
    /// bit-identical to before. Validated in `convert` (see
    /// `resolve_audio` in this file and `crate::audio`).
    pub audio: Option<crate::audio::AudioSettings>,
    /// Gameplay logic (loop 12, ui-state): the resolved `[gameplay]`
    /// table. `None` = no gameplay in this scene.
    pub gameplay: Option<crate::gameplay::GameplayConfig>,
    /// HUD (loop 12, ui-state): the resolved `[hud]` table. `None` =
    /// no HUD in this scene (or `enabled = false`, which resolves
    /// to `None` — inert is inert).
    pub hud: Option<crate::gameplay::HudConfig>,
    /// Generic parameter animation: one binding per `kind = "param"`
    /// track, in track order. Empty = no param tracks, no system
    /// work, bit-identical to before.
    pub params: Vec<ParamBinding>,
    /// Resolved cameras (`[[camera]]`, plus an implicit default one
    /// when only a camera-only knob such as `camera.roll` is
    /// animated). Empty = no camera system: the legacy single
    /// perspective camera, bit-identical to before.
    pub cameras: Vec<crate::scene_camera::CameraSpec>,
    /// WP-B3 `[shadows]`: camera shadow filter + contact shadows.
    /// Default = absent, nothing inserted.
    pub shadows: ShadowSettings,
    /// WP-B3 `[skybox]`: `None` = no skybox.
    pub skybox: Option<SkyboxSettings>,
    /// WP-B3 `[atmosphere]`: `None` = no atmosphere.
    pub atmosphere: Option<AtmosphereKnobs>,
    /// WP-D1 `[entity.reflector]` tables, in entity order. Empty = no
    /// reflector: nothing registered or spawned.
    pub reflectors: Vec<crate::reflector::ReflectorSpec>,
    /// WP-C1 / C2 `[[probe]]`, in file order. Empty = none (nothing
    /// spawned, nothing baked).
    pub probes: Vec<SceneProbe>,
    /// WP-B4 `[transparency]`: OIT and screen-space transmission
    /// settings. Default = absent, nothing inserted.
    pub transparency: TransparencySettings,
    /// WP-H2 `[entity.light]`: one entry per carrying entity instance,
    /// in spawn order (entity declaration order, then instance order).
    /// Empty = nothing spawned.
    pub entity_lights: Vec<AttachedLight>,
}

impl ParsedScene {
    /// Point + spot + rect lights: exactly the objects Bevy uploads to
    /// the cluster light buffer. Point and spot lights share one
    /// `extract_lights` loop (`.add` at
    /// `bevy_pbr-0.20.1/src/render/light.rs:1374`); the second `.add`
    /// site (`:1415`, in the rect-light loop starting at `:1409`) is
    /// rect lights (WP-B3 `kind = "rect"`).
    /// Directional lights are never in that buffer, decals use the
    /// separate index lists, and light probes are not clustered on
    /// the uniform path — so none of them are counted here. See the
    /// M4 design note.
    pub fn clusterable_light_count(&self) -> usize {
        self.lights
            .iter()
            .filter(|l| matches!(l.kind, LightKind::Point | LightKind::Spot | LightKind::Rect))
            .count()
    }

    /// `Some(warning)` when this scene would lose lights on WebGL2
    /// (more than 204 clusterable lights — Bevy
    /// `MAX_UNIFORM_BUFFER_CLUSTERABLE_OBJECTS`), else `None`.
    /// The warning is a diagnostic only; it never fails a parse.
    pub fn webgl2_cluster_warning(&self) -> Option<String> {
        let n = self.clusterable_light_count();
        if n <= 204 {
            return None;
        }
        Some(format!(
            "web preview: this scene has {n} point/spot lights; on WebGL2 only the first 204 are uploaded (Bevy MAX_UNIFORM_BUFFER_CLUSTERABLE_OBJECTS) and the rest do not light the scene — use WebGPU, or reduce the light count"
        ))
    }
}

/// The parsed scene, as a Bevy resource for `setup_scene_file`.
#[derive(Resource)]
pub struct SceneFileData(pub ParsedScene);

// ---------------------------------------------------------------------------
// TOML DTOs (serde only; no Bevy types)
// ---------------------------------------------------------------------------

fn default_width() -> u32 {
    640
}

fn default_height() -> u32 {
    360
}

pub(super) fn default_easing() -> EasingDto {
    EasingDto(toml::Value::String("linear".to_string()))
}

pub(super) fn default_count() -> u32 {
    1
}

pub(super) fn default_spacing() -> FlexF32 {
    FlexF32(2.0)
}

/// A float that also accepts a TOML integer (`intensity = 600` parses
/// exactly like `intensity = 600.0`). Item 2 settlement: toml 0.8 already
/// coerces int -> f32, but relying on that silently would make the
/// acceptance an accident of the toml version — the DTO layer states it
/// explicitly, and a non-number fails with "expected a number (integer or
/// float)" on the offending line (the TOML error quotes the source line,
/// so the field is named in the message).
#[derive(Clone, Copy, Debug)]
pub struct FlexF32(pub f32);

struct FlexF32Visitor;

impl Visitor<'_> for FlexF32Visitor {
    type Value = FlexF32;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a number (integer or float)")
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<FlexF32, E> {
        Ok(FlexF32(v as f32))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<FlexF32, E> {
        Ok(FlexF32(v as f32))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<FlexF32, E> {
        Ok(FlexF32(v as f32))
    }
}

impl<'de> Deserialize<'de> for FlexF32 {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<FlexF32, D::Error> {
        d.deserialize_any(FlexF32Visitor)
    }
}

/// Hand-written to match the hand-written `Deserialize` above: any
/// number, integer or float (JSON Schema `number` covers both).
#[cfg(not(target_arch = "wasm32"))]
impl schemars::JsonSchema for FlexF32 {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "FlexF32".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "number" })
    }
}

#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct SceneFileDto {
    #[serde(default)]
    pub(super) name: String,
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::style::available_styles())))]
    pub(super) style: String,
    pub(super) duration_frames: u32,
    #[serde(default = "default_width")]
    pub(super) width: u32,
    #[serde(default = "default_height")]
    pub(super) height: u32,
    /// Frame rate: an integer (`fps = 30`) or an exact
    /// `[numerator, denominator]` pair (`fps = [30000, 1001]` for
    /// 29.97). Default 24. Converts frames to seconds for the knobs
    /// written in seconds (simulated particle `rate` / `lifetime`,
    /// fog noise `scroll`, glTF clip time) and is the playback rate
    /// `director finish` uses. Timeline keyframes stay frame numbers.
    #[serde(default)]
    pub(super) fps: Option<FpsDto>,
    /// Output (frames + encode): the optional `[output]` table.
    /// Absent = opaque 8-bit PNG frames, legacy H.264 finish.
    #[serde(default)]
    pub(super) output: Option<OutputDto>,
    /// Outline mechanism (loop 7): scene-level shell parameters.
    /// Absent = defaults (1.06 / black / enabled). Only valid with
    /// style `"toon"` (see `convert`).
    #[serde(default)]
    pub(super) outline: Option<OutlineDto>,
    #[serde(default)]
    pub(super) environment: Option<EnvironmentDto>,
    /// Global illumination (loop 9): the optional `[gi]` table.
    /// Absent = no GI (the flat `AmbientLight` path, bit-identical
    /// to before). Only valid with style `"pbr"` and an
    /// `[environment]` preset (see `convert`).
    #[serde(default)]
    pub(super) gi: Option<GiDto>,
    /// Procedural sky (loop 10): the optional `[sky]` table. Absent
    /// = the flat preset clear colour, bit-identical to before. Only
    /// valid with an `[environment]` preset and style `"pbr"` /
    /// `"toon"` / `"flat"` (see `convert`).
    #[serde(default)]
    pub(super) sky: Option<SkyDto>,
    /// Volumetric fog / light shafts (loop 9): the `[volumetrics]`
    /// table. Absent = no volumetric pass (see `Volumetrics`).
    #[serde(default)]
    pub(super) volumetrics: Option<VolumetricsDto>,
    /// Water surface (loop 10): the `[water]` table. Absent = no
    /// water (see `WaterSettings` / `resolve_water`).
    #[serde(default)]
    pub(super) water: Option<WaterDto>,
    /// Post-processing (loop 7): `[post]` tonemapping + bloom.
    #[serde(default)]
    pub(super) post: Option<PostDto>,
    /// Ambient occlusion (loop 9): the optional `[ao]` table.
    /// Absent = off (the camera keeps Bevy's default MSAA 4x and no
    /// SSAO component is inserted, so the render is bit-identical to
    /// before). See `AoDto` / `resolve_ao`.
    #[serde(default)]
    pub(super) ao: Option<AoDto>,
    /// Depth of field (loop 10): the optional `[dof]` table.
    /// Absent = off (no DepthOfField component, bit-identical to
    /// before). See `DofDto` / `resolve_dof`.
    #[serde(default)]
    pub(super) dof: Option<DofDto>,
    /// Motion blur (loop 10): the optional `[motion-blur]` table.
    /// Absent = off (no MotionBlur component, bit-identical to
    /// before). NOTE the rename: the TOML key is hyphenated
    /// (`motion-blur`) while the Rust field is `motion_blur` —
    /// without it serde never matches the table, which is then an
    /// unknown key (before the top level rejected unknown keys, the
    /// whole table was silently ignored: the `style-params` trap).
    #[serde(default, rename = "motion-blur")]
    pub(super) motion_blur: Option<MotionBlurDto>,
    /// Anti-aliasing (loop 10): the optional `[aa]` table. Absent =
    /// off (nothing inserted; the camera keeps Bevy's default MSAA
    /// 4x, bit-identical to before). See `AaDto` / `resolve_aa`.
    #[serde(default)]
    pub(super) aa: Option<AaDto>,
    /// Colour grading (WP-B1): the optional `[color-grading]` table,
    /// Bevy's `ColorGrading`. Absent = nothing inserted (the camera
    /// keeps Bevy's default, identity grading), bit-identical to
    /// before. See `ColorGradingDto` / `resolve_color_grading`.
    #[serde(default, rename = "color-grading")]
    pub(super) color_grading: Option<ColorGradingDto>,
    /// Forward decals (loop 10): the optional `[[decal]]` tables.
    /// Absent = no decals, bit-identical to before.
    #[serde(default)]
    pub(super) decal: Vec<DecalDto>,
    /// Occlusion culling (loop 10): the optional `[culling]` table.
    /// Absent = no culling, bit-identical to before.
    #[serde(default)]
    pub(super) culling: Option<CullingDto>,
    /// Reflections (loop 10, wave 2): the optional `[reflections]`
    /// table. Absent = off (no SSR component, no probe entity, so
    /// the render is bit-identical to before). See `ReflectionsDto` /
    /// `resolve_reflections`.
    #[serde(default)]
    pub(super) reflections: Option<ReflectionsDto>,
    /// Optional `[style-params]` table (loop 7): scalar toon/flat
    /// knobs. Absent = every knob at its default (the packs'
    /// hard-coded values). Unknown keys are a hard error
    /// (`deny_unknown_fields`, as in every table: a silently ignored
    /// knob would be a silently ignored style decision). NOTE the
    /// rename: the TOML key is hyphenated (`style-params`) while the
    /// Rust field is `style_params` — without it serde never matches
    /// the table, which is then an unknown key (before the top level
    /// rejected unknown keys, the whole table was silently ignored,
    /// found by the probe renders: every knob moved, every hash
    /// unchanged).
    #[serde(default, rename = "style-params")]
    pub(super) style_params: Option<StyleParamsDto>,
    /// Shader patch (loop 11): the optional `[shader-patch]` table —
    /// one hook + WGSL snippet + declared uniforms, resolved in
    /// `convert` via `shader_patch::validate_patch` (unknown hooks,
    /// banned words, undeclared uniforms and bad WGSL are all hard
    /// errors naming the problem). Absent = no patch: no generated
    /// shader, no changed pipeline, bit-identical to before. NOTE the
    /// rename: the TOML key is hyphenated (`shader-patch`) while the
    /// Rust field is `shader_patch` — without it serde never matches
    /// the table, which is then an unknown key (the `style-params`
    /// trap, same cause, no longer silent).
    #[serde(default, rename = "shader-patch")]
    pub(super) shader_patch: Option<ShaderPatchDto>,
    /// Loop 12 (§1): declared RNG seed. `None` = no seed (the engine
    /// has no other randomness; the manifest records `null`).
    #[serde(default)]
    pub(super) seed: Option<u64>,
    /// Loop 12 (§9): `[[include]]` — other scene files to merge in,
    /// in file order. Paths are relative to THIS file's directory.
    #[serde(default)]
    pub(super) include: Vec<IncludeDto>,
    /// Loop 12 (§9): `[[template]]` — shared entity templates.
    #[serde(default)]
    pub(super) template: Vec<TemplateDto>,
    /// Loop 12 (§2): the `[input]` table (scripted input events +
    /// sampling parameters). Absent = no scripted input.
    #[serde(default)]
    pub(super) input: Option<InputDto>,
    /// Loop 13 (wave): the `[character]` table — the kinematic
    /// character controller (gameplay logic, not physics). Absent =
    /// no controller. Root-only (a fragment may not set it).
    #[serde(default)]
    pub(super) character: Option<CharacterDto>,
    /// Loop 12 (§6): `[[behaviour]]` — declarative trigger → action
    /// tables, evaluated in file order in `director run`.
    #[serde(default)]
    pub(super) behaviour: Vec<BehaviourDto>,
    /// Loop 12 (§6): `[[zone]]` — trigger zones (AABB or sphere).
    #[serde(default)]
    pub(super) zone: Vec<ZoneDto>,
    /// Loop 12 (§6): the `[state]` table (initial gameplay state
    /// values). Absent = no declared state.
    #[serde(default)]
    pub(super) state: Option<StateDto>,
    /// Physics (loop 12): the optional `[physics]` table — scene-level
    /// gravity and solver parameters. Absent = no physics: no plugin,
    /// no systems, bit-identical to before. A `[physics]` table with
    /// no physics entity is a hard error (see `convert`), and so is a
    /// collider/rigid-body without a `[physics]` table — EXCEPT a
    /// static, non-sensor collider, which the loop-13 kinematic
    /// controller resolves as plain data (see `resolve_entity_physics`).
    #[serde(default)]
    pub(super) physics: Option<PhysicsDto>,
    /// Audio (loop 12, Team 4): the optional `[audio]` table —
    /// named clips + tick triggers, resolved in `convert` via
    /// `resolve_audio` (unknown clips, out-of-range ticks, bad
    /// modes, non-wav/ogg files, missing files, pan/source
    /// conflicts and untriggered clips are all hard errors naming
    /// the problem). Absent = no clips, no triggers, no trigger
    /// log: bit-identical to before.
    #[serde(default)]
    pub(super) audio: Option<AudioDto>,
    /// Gameplay logic (loop 12, ui-state): the optional `[gameplay]`
    /// table — scripted damage, trigger zones, state machines. Absent
    /// = no gameplay (no Health / GameState components, no event log,
    /// no trace). See `GameplayDto` / `resolve_gameplay`.
    #[serde(default)]
    pub(super) gameplay: Option<GameplayDto>,
    /// HUD (loop 12, ui-state): the optional `[hud]` table — text
    /// elements bound to game state, health bars, windowed-only
    /// buttons. Absent = no HUD. See `HudDto` / `resolve_hud`.
    #[serde(default)]
    pub(super) hud: Option<HudDto>,
    /// The optional `[lighting]` table: point-light shadow budget,
    /// point shadow map size, clustering (see `many_lights`).
    #[serde(default)]
    pub(super) lighting: Option<crate::many_lights::LightingDto>,
    /// WP-B3: the optional `[shadows]` table — the camera's shadow
    /// filter and Bevy contact shadows. Absent = nothing inserted.
    /// See `lights_sky`.
    #[serde(default)]
    pub(super) shadows: Option<ShadowsDto>,
    /// WP-B3: the optional `[skybox]` table — Bevy's `Skybox` from an
    /// image file, optionally lighting the scene. Absent = none.
    #[serde(default)]
    pub(super) skybox: Option<SkyboxDto>,
    /// WP-B3: the optional `[atmosphere]` table — Bevy's physically
    /// based atmosphere lit by the directional lights. Absent = none.
    #[serde(default)]
    pub(super) atmosphere: Option<AtmosphereDto>,
    /// WP-B4: the optional `[transparency]` table — Bevy's
    /// order-independent transparency and screen-space transmission
    /// settings on the camera. Absent = none. See `transparency`.
    #[serde(default)]
    pub(super) transparency: Option<TransparencyDto>,
    /// WP-C1 / C2: `[[probe]]` tables — Bevy light probes (reflection
    /// probes and irradiance volumes) from files or baked by the
    /// engine. Absent = none. Root-only. See `scene_file::probes`.
    #[serde(default)]
    pub(super) probe: Vec<LightProbeDto>,
    #[serde(default)]
    pub(super) light: Vec<LightDto>,
    #[serde(default)]
    pub(super) entity: Vec<EntityDto>,
    /// Loop 12 animation: the `[[animation]]` tables (empty = no
    /// directed animation; see `resolve_animations`).
    #[serde(default)]
    pub(super) animation: Vec<AnimationDto>,
    /// Loop 12 IK: the `[[ik]]` tables (empty = no IK; see
    /// `resolve_ik`).
    #[serde(default)]
    pub(super) ik: Vec<IkDto>,
    /// WP-J1: `[[spring]]` tables — spring-bone chains on glTF models
    /// (empty = none; see `resolve_springs`). Root-only.
    #[serde(default)]
    pub(super) spring: Vec<SpringDto>,
    #[serde(default)]
    pub(super) track: Vec<TrackDto>,
    #[serde(default)]
    pub(super) cut: Vec<CutDto>,
    /// `[[camera]]`: projection (perspective / orthographic), near /
    /// far, lens form (fov or focal_length + sensor_height), roll,
    /// static pose; with names, several cameras selected by
    /// `[[cut]]`. Absent = one default perspective camera, exactly as
    /// before. Root-only (an included fragment may not declare one).
    /// See `scene_file::camera`.
    #[serde(default)]
    pub(super) camera: Vec<CameraDto>,
}

pub(super) fn default_true() -> bool {
    true
}
