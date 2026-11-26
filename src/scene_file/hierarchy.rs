//! Entity hierarchy: `parent = "<entity name>"` on a shape entity.
//!
//! The runtime is Bevy's own: `setup` inserts `ChildOf(parent)` on the
//! child, and Bevy's transform propagation composes the parent's
//! `GlobalTransform` with the child's local `Transform`. So the child's
//! `position` / `rotation` / `scale` and any translation / rotation /
//! param track on it are local to the parent, and a track on the parent
//! moves the whole group.
//!
//! Several engine systems read an entity's `Transform` by name as if it
//! were world space (zones, gameplay triggers, the input / character
//! player, IK, audio trigger sources, particle `collide_with`, physics
//! bodies). For a child that local transform is
//! not where the entity is, so those combinations are refused here with
//! a hard error instead of running silently wrong. A PARENT may be
//! referenced by all of them: its own transform is world space (a
//! parent that is itself a child is a child, and is refused).
//!
//! Particle `follow` is the exception since WP8: it composes the
//! target's world transform from the whole chain (target and parents,
//! their spawn transforms and tracks) with Bevy's
//! `GlobalTransform::mul_transform`, so a child may be followed (see
//! `particle_sim::FollowPath::chain`).

use super::*;

/// Parse-time checks on `parent` keys, after the entity loop:
/// the parent must be a plain shape entity (an expanded name such as
/// `post#2` is fine), not the entity itself, not part of a cycle, and
/// neither side may be a physics body (the solver writes world-space
/// transforms and does not know about the hierarchy).
/// WP-E3: split `parent = "<model>/<node>"`: the longest model name
/// followed by `/`. `None` = not a model node reference.
pub(super) fn split_node_parent<'a>(p: &'a str, models: &'a [GltfModelEntity]) -> Option<(&'a GltfModelEntity, &'a str)> {
    models
        .iter()
        .filter_map(|m| p.strip_prefix(m.name.as_str()).and_then(|r| r.strip_prefix('/')).map(|node| (m, node)))
        .max_by_key(|(m, _)| m.name.len())
}

/// WP-E3: validate a `parent = "<model>/<node>"` reference: the node
/// must exist in the model's scene and be unique (the error lists the
/// valid node names). `Ok(None)` = not a node reference.
pub(super) fn resolve_node_parent(
    who: &str,
    p: &str,
    models: &[GltfModelEntity],
    source: &str,
) -> Result<Option<(String, String)>, String> {
    let Some((m, node)) = split_node_parent(p, models) else {
        return Ok(None);
    };
    m.model
        .rig
        .resolve_node(node)
        .map_err(|e| format!("{source}: {who}: parent = {p:?}: model {:?} ({}): {e}", m.name, m.model.path))?;
    Ok(Some((m.name.clone(), node.to_string())))
}

/// `morph_mode` / `bone_mode` on a model entity: `Some(true)` = add,
/// `Some(false)` = override, `None` = not given.
/// The values of `morph_mode` / `bone_mode` (WP-E), as the schema lists
/// them.
pub(super) const VALID_POSE_MODES: &str = "override, add";

pub(super) fn pose_mode(v: Option<&str>, key: &str, entity: &str, source: &str) -> Result<Option<bool>, String> {
    match v {
        None => Ok(None),
        Some("override") => Ok(Some(false)),
        Some("add") => Ok(Some(true)),
        Some(other) => Err(format!(
            "{source}: entity {entity:?}: {key} = {other:?} is not a mode; valid: {VALID_POSE_MODES}"
        )),
    }
}

/// Parse-time checks on `parent` keys. Returns the names of the shape
/// entities whose parent is a glTF node (`"<model>/<node>"`, WP-E3).
pub(super) fn check_parents(
    entities: &[SceneEntity],
    plain_shapes: &[String],
    models: &[GltfModelEntity],
    source: &str,
) -> Result<HashSet<String>, String> {
    let mut bone_parented = HashSet::new();
    // WP-E3: model entities with `parent`.
    for m in models.iter().filter(|m| m.parent.is_some()) {
        let p = m.parent.as_deref().expect("filtered");
        let who = format!("entity {:?} (model {:?})", m.name, m.model.path);
        let node = resolve_node_parent(&who, p, models, source)?;
        if node.is_none() {
            let shapes = if plain_shapes.is_empty() { "(none)".to_string() } else { plain_shapes.join(", ") };
            let model_list = models.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
            return Err(format!(
                "{source}: {who}: parent = {p:?} names neither a glTF node (\"<model>/<node>\"; models: {model_list}) nor a shape entity; a model can hang from another model's node only (shape entities: {shapes})"
            ));
        }
        if node.as_ref().is_some_and(|(owner, _)| *owner == m.name) {
            return Err(format!(
                "{source}: {who}: parent = {p:?} is a node of the model itself — a model cannot hang from its own skeleton"
            ));
        }
    }
    // Cycles through models: model -> owning model of its parent node.
    for m in models.iter().filter(|m| m.parent.is_some()) {
        let mut chain = vec![m.name.as_str()];
        let mut cur = m;
        while let Some((owner, _)) = cur.parent.as_deref().and_then(|p| split_node_parent(p, models)) {
            chain.push(owner.name.as_str());
            if owner.name == m.name {
                return Err(format!(
                    "{source}: entity {:?}: parent chain loops: {} — a hierarchy must be a tree; remove one parent key",
                    m.name,
                    chain.join(" -> ")
                ));
            }
            if chain.len() > models.len() + 1 {
                break;
            }
            cur = owner;
        }
    }
    if entities.iter().all(|e| e.parent.is_none()) {
        return Ok(bone_parented);
    }
    let by_name: HashMap<&str, &SceneEntity> = entities.iter().map(|e| (e.name.as_str(), e)).collect();
    for e in entities.iter().filter(|e| e.parent.is_some()) {
        let p = e.parent.as_deref().expect("filtered");
        if p == e.name {
            return Err(format!(
                "{source}: entity {:?}: parent = {p:?} is the entity itself; a parent must be another entity",
                e.name
            ));
        }
        // WP-E3: a glTF node of a model entity.
        if let Some(_node) = resolve_node_parent(&format!("entity {:?}", e.name), p, models, source)? {
            if plain_shapes.iter().any(|n| n == p) {
                return Err(format!(
                    "{source}: entity {:?}: parent = {p:?} is ambiguous: it is both a shape entity and a glTF node reference — rename the shape",
                    e.name
                ));
            }
            if e.collider.is_some() || e.rigid_body.is_some() {
                return Err(format!(
                    "{source}: entity {:?}: a child (parent = {p:?}) cannot be a physics body — the solver writes world-space transforms and does not follow the hierarchy; remove parent or the [entity.collider] / [entity.rigid-body] tables",
                    e.name
                ));
            }
            bone_parented.insert(e.name.clone());
            continue;
        }
        if !plain_shapes.iter().any(|n| n == p) {
            let hint = if by_name.contains_key(p) {
                " (it is a kit part or particle; only plain shape entities can be parents)".to_string()
            } else if entities.iter().any(|x| x.name.starts_with(&format!("{p}#"))) {
                format!(" (it is instanced: name one instance, e.g. \"{p}#0\")")
            } else {
                String::new()
            };
            return Err(format!(
                "{source}: entity {:?}: parent = {p:?} is not a shape entity in this scene{hint}; shape entities: {}",
                e.name,
                if plain_shapes.is_empty() { "(none)".to_string() } else { plain_shapes.join(", ") }
            ));
        }
        let parent = by_name[p];
        if e.collider.is_some() || e.rigid_body.is_some() {
            return Err(format!(
                "{source}: entity {:?}: a child (parent = {p:?}) cannot be a physics body — the solver writes world-space transforms and does not follow the hierarchy; remove parent or the [entity.collider] / [entity.rigid-body] tables",
                e.name
            ));
        }
        if parent.collider.is_some() || parent.rigid_body.is_some() {
            return Err(format!(
                "{source}: entity {:?}: parent {p:?} is a physics body — physics bodies cannot have children in this round (the solver does not move a hierarchy); remove parent or the parent's physics tables",
                e.name
            ));
        }
    }
    // Cycles: walk up from every entity; more steps than entities, or
    // returning to the start, is a loop.
    for e in entities.iter().filter(|e| e.parent.is_some()) {
        let mut chain = vec![e.name.as_str()];
        let mut cur = e;
        while let Some(p) = cur.parent.as_deref() {
            if bone_parented.contains(&cur.name) {
                // WP-E3: the chain leaves the shapes at a glTF node. A
                // model attached under one of these shapes cannot exist
                // (models hang from nodes only), so no cycle passes here.
                break;
            }
            if chain.contains(&p) {
                chain.push(p);
                return Err(format!(
                    "{source}: entity {:?}: parent chain loops: {} — a hierarchy must be a tree; remove one parent key",
                    e.name,
                    chain.join(" -> ")
                ));
            }
            chain.push(p);
            cur = by_name[p];
        }
    }
    Ok(bone_parented)
}

/// Hard errors for features that read a child's transform as world
/// space (see the module docs). `refs` is (feature description,
/// referenced entity name).
pub(super) fn check_child_references(
    entities: &[SceneEntity],
    refs: &[(String, String)],
    source: &str,
) -> Result<(), String> {
    for (what, name) in refs {
        if let Some(e) = entities.iter().find(|e| &e.name == name && e.parent.is_some()) {
            return Err(format!(
                "{source}: {what} names {name:?}, which is a child (parent = {:?}); this feature reads the entity's transform as world space, and a child's transform is relative to its parent — point it at the top of the hierarchy, or remove `parent` and give the entity a world position",
                e.parent.as_deref().unwrap_or_default()
            ));
        }
    }
    Ok(())
}
