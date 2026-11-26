use super::*;

/// Loop 12 (§9): one `[[include]]` table — a scene file to merge in.
/// Paths are relative to the INCLUDING file's directory, never CWD.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct IncludeDto {
    path: String,
}

/// Loop 12 (§9): one `[[template]]` table — a shared entity template.
/// Every field a `[[entity]]` can carry except `name` (the template's
/// own), `position` (instances always supply their own — a template
/// position would be dead authoring), `count` / `placement` / `seed` /
/// `spacing` / `area` (instancing is per-instance, not per-template).
/// An entity with `template = "x"` inherits each omitted field from
/// the template and overrides the ones it sets.
#[derive(Deserialize, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct TemplateDto {
    pub(super) name: String,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_SHAPES))))]
    pub(super) shape: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_KINDS))))]
    pub(super) kind: Option<String>,
    #[serde(default)]
    pub(super) model: Option<String>,
    #[serde(default)]
    animation: Option<String>,
    #[serde(default)]
    pub(super) size: Option<Vec<FlexF32>>,
    #[serde(default)]
    pub(super) color: Option<[u8; 3]>,
    #[serde(default)]
    pub(super) scale: Option<[FlexF32; 3]>,
    #[serde(default)]
    pub(super) rotation: Option<[FlexF32; 3]>,
    #[serde(default)]
    pub(super) outline: Option<bool>,
    #[serde(default)]
    pub(super) material: Option<MaterialDto>,
    #[serde(default)]
    particles: Option<ParticlesDto>,
    #[serde(default)]
    heightmap: Option<HeightmapDto>,
    #[serde(default)]
    geometry: Option<GeometryDto>,
}

/// Loop 12 (§9): the mergeable subset of a scene file — what an
/// included file may contain. Anything else (`style`, `duration`,
/// `[environment]`, `[gi]`, `[post]`, …) is an unknown field here and
/// therefore a hard error naming the field: scene-level tables belong
/// in the root file. `deny_unknown_fields` is what makes that a loud
/// error instead of a silently ignored table.
#[derive(Deserialize, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct FragmentDto {
    #[serde(default)]
    entity: Vec<EntityDto>,
    #[serde(default)]
    track: Vec<TrackDto>,
    #[serde(default)]
    cut: Vec<CutDto>,
    #[serde(default)]
    light: Vec<LightDto>,
    #[serde(default)]
    decal: Vec<DecalDto>,
    #[serde(default)]
    behaviour: Vec<BehaviourDto>,
    #[serde(default)]
    zone: Vec<ZoneDto>,
    #[serde(default)]
    template: Vec<TemplateDto>,
    #[serde(default)]
    include: Vec<IncludeDto>,
    #[serde(default)]
    input: Option<InputDto>,
    #[serde(default)]
    state: Option<StateDto>,
}

/// Loop 12 (§9): resolve every `[[include]]` in `dto` (in file order),
/// merging each fragment's tables into the root DTO. Returns the merged
/// DTO plus the resolved includes in order: (canonical path, SHA-256).
/// Paths resolve relative to the including file's directory (`base_dir`
/// for the root file; each fragment's own parent for nested includes).
/// A cycle — including a file already on the stack — is a parse-time
/// error naming the chain. A fragment may contribute only the
/// mergeable tables (see `FragmentDto`); a fragment that sets a scalar
/// `[input]` parameter is a hard error (the root scene owns them), and
/// a `[state]` key defined twice is a hard error naming the key.
pub(super) fn resolve_includes(
    mut dto: SceneFileDto,
    source: &str,
    base_dir: Option<&Path>,
    root_canonical: Option<PathBuf>,
) -> Result<(SceneFileDto, Vec<(String, String)>), String> {
    let mut stack: Vec<PathBuf> = root_canonical.into_iter().collect();
    let mut includes: Vec<(String, String)> = Vec::new();
    let include_list = std::mem::take(&mut dto.include);
    // WP8: image paths in a fragment are rebased from the fragment's
    // directory onto the root's (the directory `convert` resolves them
    // against). Canonical, to match the canonical fragment paths.
    let root_dir = if include_list.is_empty() {
        None
    } else {
        std::fs::canonicalize(base_dir.unwrap_or(Path::new("."))).ok()
    };
    resolve_include_list(
        &mut dto,
        include_list,
        base_dir,
        root_dir.as_deref(),
        source,
        &mut stack,
        &mut includes,
    )?;
    Ok((dto, includes))
}

/// The error an `[[include]]` returns on the web build. Same
/// testability pattern as M1 (W4).
#[cfg(any(target_arch = "wasm32", test))]
pub(super) fn wasm_no_includes_error(source: &str) -> String {
    format!(
        "{source}: [[include]] is not supported on the web build (no filesystem in a browser); inline the fragment into the scene text, or render this scene natively"
    )
}

/// Recursive worker for [`resolve_includes`]: resolves a list of
/// `[[include]]` tables into `dto` (depth-first, in file order).
/// A nested include's tables land in `dto` BEFORE the tables of the
/// fragment that included it, so file order is preserved down the
/// tree. `stack` holds the canonical paths of the files currently
/// being resolved (root first), for cycle detection.
fn resolve_include_list(
    dto: &mut SceneFileDto,
    include_list: Vec<IncludeDto>,
    base_dir: Option<&Path>,
    root_dir: Option<&Path>,
    source: &str,
    stack: &mut Vec<PathBuf>,
    includes: &mut Vec<(String, String)>,
) -> Result<(), String> {
    #[cfg(target_arch = "wasm32")]
    if !include_list.is_empty() {
        return Err(wasm_no_includes_error(source));
    }
    for inc in include_list {
        let joined = match base_dir {
            Some(base) => base.join(&inc.path),
            None => PathBuf::from(&inc.path),
        };
        let canonical = std::fs::canonicalize(&joined).map_err(|e| {
            format!(
                "{source}: [[include]] {:?}: cannot read {}: {e} (includes resolve relative to the including file's directory, never CWD)",
                inc.path,
                joined.display()
            )
        })?;
        if stack.contains(&canonical) {
            let mut chain: Vec<String> = stack
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            chain.push(canonical.display().to_string());
            return Err(format!(
                "{source}: include cycle: {}",
                chain.join(" -> ")
            ));
        }
        let bytes = std::fs::read(&canonical).map_err(|e| {
            format!(
                "{source}: [[include]] {:?}: cannot read {}: {e}",
                inc.path,
                canonical.display()
            )
        })?;
        let hash = crate::manifest::sha256_hex(&bytes);
        let text = String::from_utf8(bytes).map_err(|e| {
            format!(
                "{source}: [[include]] {:?}: {} is not valid UTF-8: {e}",
                inc.path,
                canonical.display()
            )
        })?;
        let mut fragment: FragmentDto = super::strict_de::from_str(&text).map_err(|e| {
            format!(
                "{source}: [[include]] {:?}: invalid TOML in {}: {e}{}",
                inc.path,
                canonical.display(),
                unknown_key_table(&text, &e)
            )
        })?;
        // Nested includes first (depth-first, in file order), with
        // the fragment's directory as the new base and the fragment
        // on the stack.
        let frag_dir = canonical
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        stack.push(canonical.clone());
        let nested = std::mem::take(&mut fragment.include);
        resolve_include_list(dto, nested, Some(&frag_dir), root_dir, source, stack, includes)?;
        stack.pop();
        // The fragment itself, after its nested includes.
        includes.push((canonical.display().to_string(), hash));
        rebase_fragment_paths(&mut fragment, &frag_dir, root_dir);
        merge_fragment(dto, fragment, source)?;
    }
    Ok(())
}

/// WP8: make a fragment's relative image paths (`[entity.material.maps.*]
/// path` on entities and templates, `[light.cookie] path`) relative to
/// the fragment's own directory, like its `[[include]]` paths, instead
/// of the root scene's. `convert` joins every image path onto the root
/// directory, so each relative path is prefixed with the fragment
/// directory expressed relative to the root directory (absolute when
/// the fragment lives outside it). A fragment next to the root file has
/// an empty prefix: its paths stay byte-identical.
fn rebase_fragment_paths(fragment: &mut FragmentDto, frag_dir: &Path, root_dir: Option<&Path>) {
    let prefix: PathBuf = match root_dir.and_then(|r| frag_dir.strip_prefix(r).ok()) {
        Some(rel) => rel.to_path_buf(),
        None => frag_dir.to_path_buf(),
    };
    if prefix.as_os_str().is_empty() {
        return;
    }
    let rebase = |p: &mut String| {
        if Path::new(p.as_str()).is_relative() {
            *p = prefix.join(p.as_str()).to_string_lossy().into_owned();
        }
    };
    let mut materials: Vec<&mut MaterialDto> = Vec::new();
    materials.extend(fragment.entity.iter_mut().filter_map(|e| e.material.as_mut()));
    materials.extend(fragment.template.iter_mut().filter_map(|t| t.material.as_mut()));
    for m in materials {
        m.for_each_image_path(&mut |p| rebase(p));
    }
    for l in &mut fragment.light {
        if let Some(p) = l.cookie.as_mut().and_then(|c| c.path.as_mut()) {
            rebase(p);
        }
    }
    // WP8: simulated-emitter textures follow the same rule.
    for e in &mut fragment.entity {
        if let Some(p) = e.emitter.as_mut().and_then(|m| m.texture.as_mut()) {
            rebase(p);
        }
    }
}

/// Merge one resolved fragment's tables into the root DTO (in file
/// order: entities, tracks, cuts, lights, decals, behaviours, zones,
/// templates append; input contributes events only; state values
/// merge with duplicate keys rejected).
fn merge_fragment(
    dto: &mut SceneFileDto,
    fragment: FragmentDto,
    source: &str,
) -> Result<(), String> {
    dto.entity.extend(fragment.entity.into_iter().map(|mut e| {
        e.from_fragment = true;
        e
    }));
    dto.track.extend(fragment.track);
    dto.cut.extend(fragment.cut);
    dto.light.extend(fragment.light);
    dto.decal.extend(fragment.decal);
    dto.behaviour.extend(fragment.behaviour);
    dto.zone.extend(fragment.zone);
    dto.template.extend(fragment.template);
    if let Some(input) = fragment.input {
        if input.player.is_some()
            || input.move_speed.is_some()
            || input.jump_height.is_some()
            || input.jump_ticks.is_some()
            || input.move_x_axis.is_some()
            || input.move_z_axis.is_some()
            || input.jump_key.is_some()
            || input.dead_zone.is_some()
            || input.axis_curve.is_some()
            || input.key_repeat.is_some()
            || input.axes.is_some()
        {
            return Err(format!(
                "{source}: an included file sets [input] parameters (player / move_speed / jump_height / jump_ticks / move_x_axis / move_z_axis / jump_key / dead_zone / axis_curve / key_repeat / axes) — only [[input.event]] tables may come from includes; the root scene file owns the parameters"
            ));
        }
        match &mut dto.input {
            Some(root) => root.event.extend(input.event),
            None => {
                dto.input = Some(input);
            }
        }
    }
    if let Some(state) = fragment.state {
        match &mut dto.state {
            Some(root) => {
                for (k, v) in state.values {
                    if root.values.contains_key(&k) {
                        return Err(format!(
                            "{source}: [state] value {k:?} is defined twice (root scene and an included file) — state keys must be unique across the whole level"
                        ));
                    }
                    root.values.insert(k, v);
                }
            }
            None => {
                dto.state = Some(state);
            }
        }
    }
    Ok(())
}

/// Loop 12 (§9): expand `template = "…"` on entities. For each entity
/// that names a template, every omitted field is inherited from the
/// template (the template's fields are all `Option`, so "omitted"
/// is exact); the entity's own `name` / `position` / `count` /
/// `placement` / `seed` / `spacing` / `area` always win (those are
/// per-instance). Unknown template → hard error naming the available
/// templates. Duplicate template names → hard error naming the name.
pub(super) fn expand_templates(dto: &mut SceneFileDto, source: &str) -> Result<(), String> {
    if dto.template.is_empty() && dto.entity.iter().all(|e| e.template.is_none()) {
        return Ok(());
    }
    let mut by_name: BTreeMap<&str, &TemplateDto> = BTreeMap::new();
    for t in &dto.template {
        if by_name.insert(t.name.as_str(), t).is_some() {
            return Err(format!(
                "{source}: [[template]] {:?} is defined twice — template names must be unique",
                t.name
            ));
        }
    }
    let available: Vec<&str> = by_name.keys().copied().collect();
    let mut expanded: Vec<EntityDto> = Vec::with_capacity(dto.entity.len());
    for e in std::mem::take(&mut dto.entity) {
        let Some(template_name) = &e.template else {
            expanded.push(e);
            continue;
        };
        let t = by_name.get(template_name.as_str()).ok_or_else(|| {
            format!(
                "{source}: entity {:?} uses unknown template {template_name:?}; available templates: {}",
                e.name,
                if available.is_empty() {
                    "(none)".to_string()
                } else {
                    available.join(", ")
                }
            )
        })?;
        expanded.push(EntityDto {
            name: e.name,
            template: None,
            shape: e.shape.or_else(|| t.shape.clone()),
            kind: e.kind.or_else(|| t.kind.clone()),
            model: e.model.or_else(|| t.model.clone()),
            animation: e.animation.or_else(|| t.animation.clone()),
            size: e.size.or_else(|| t.size.clone()),
            position: e.position,
            color: e.color.or(t.color),
            scale: e.scale.or(t.scale),
            rotation: e.rotation.or(t.rotation),
            outline: e.outline.or(t.outline),
            material: e.material.or_else(|| t.material.clone()),
            particles: e.particles.or_else(|| t.particles.clone()),
            // Simulated emitters are not template fields.
            emitter: e.emitter,
            // Reflectors are per entity, not template fields.
            reflector: e.reflector,
            heightmap: e.heightmap.or_else(|| t.heightmap.clone()),
            geometry: e.geometry.or_else(|| t.geometry.clone()),
            // The hierarchy is per instance, not a template field.
            parent: e.parent,
            // WP-E pose-track modes are per entity, not template fields.
            morph_mode: e.morph_mode,
            bone_mode: e.bone_mode,
            from_fragment: e.from_fragment,
            // Loop 12 physics + ui-state: templates cannot declare
            // physics / gameplay (TemplateDto has no such fields), so
            // these move through from the entity untouched.
            collider: e.collider,
            rigid_body: e.rigid_body,
            gameplay: e.gameplay,
            count: e.count,
            placement: e.placement,
            seed: e.seed,
            spacing: e.spacing,
            area: e.area,
            step: e.step,
            columns: e.columns,
            grid_spacing: e.grid_spacing,
            ring_radius: e.ring_radius,
            ring_start_deg: e.ring_start_deg,
            ring_align: e.ring_align,
            scatter_size: e.scatter_size,
            scale_variation: e.scale_variation,
            yaw_variation: e.yaw_variation,
            // WP-H2: a carried light is per entity, not a template field.
            light: e.light,
        });
    }
    dto.entity = expanded;
    Ok(())
}
