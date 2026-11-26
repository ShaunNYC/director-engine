//! WP-J1: `[[spring]]` tables — secondary motion on glTF bone chains
//! (the VRM 1.0 spring bone model, see `crate::spring`). Parse-time
//! rules only; the solver and the run-time systems live in
//! `src/spring.rs`.

use super::*;
use crate::spring::{SpringCollider, SpringSpec};

/// The chain: the root node's name (the chain is the root and its
/// single-child descendants down to the leaf) or an explicit list of
/// node names, root first, each the child of the previous.
#[derive(Deserialize, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(untagged)]
pub(super) enum SpringChainDto {
    Root(String),
    List(Vec<String>),
}

/// WP-J1: one collider of a `[[spring]]`: a sphere (or a capsule with
/// `tail`) attached to a node.
#[derive(Deserialize, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct SpringColliderDto {
    /// A node of the spring's model, or `"<model>/<node>"` for a node of
    /// another model entity. Must not be a spring joint or lie below one.
    node: String,
    /// Sphere centre (or capsule start) in the node's local space (node
    /// units; default [0, 0, 0]).
    #[serde(default)]
    offset: Option<[FlexF32; 3]>,
    /// Radius in metres, (0, 4].
    radius: FlexF32,
    /// Capsule end in the node's local space; absent = a sphere.
    #[serde(default)]
    tail: Option<[FlexF32; 3]>,
}

/// WP-J1: one `[[spring]]` table — a spring-bone chain on a glTF model
/// (VRM 1.0 spring bone model, fixed 240 Hz sub-step, deterministic).
#[derive(Deserialize, Clone)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct SpringDto {
    /// The glTF model entity (`[[entity]]` with `model = "..."`).
    model: String,
    /// Root node name (the chain follows single children to the leaf),
    /// or a list of node names, root first. At least 2 nodes, at most 32;
    /// the last node is the tip and is not rotated.
    chain: SpringChainDto,
    /// Pull toward the animated pose, [0, 32] (VRM stiffness; default 1).
    #[serde(default)]
    stiffness: Option<FlexF32>,
    /// Share of the motion lost per 1/60 s, [0.01, 1] (VRM dragForce;
    /// default 0.4).
    #[serde(default)]
    damping: Option<FlexF32>,
    /// Gravity strength, [0, 32] (VRM gravityPower; default 0).
    #[serde(default)]
    gravity: Option<FlexF32>,
    /// Gravity direction in world axes, non-zero, normalized (default
    /// [0, -1, 0]); needs gravity > 0.
    #[serde(default)]
    gravity_dir: Option<[FlexF32; 3]>,
    /// Hit radius of the joints in metres, [0, 1] (VRM hitRadius;
    /// default 0); needs colliders.
    #[serde(default)]
    radius: Option<FlexF32>,
    /// Sphere / capsule colliders (at most 16).
    #[serde(default)]
    colliders: Option<Vec<SpringColliderDto>>,
    /// Constant wind in world axes, same units as gravity * gravity_dir;
    /// each component in [-32, 32] (default none).
    #[serde(default)]
    wind: Option<[FlexF32; 3]>,
    /// Gust strength of the deterministic wind noise, [0, 1] (default
    /// 0); needs wind.
    #[serde(default)]
    wind_turbulence: Option<FlexF32>,
    /// Gust frequency in Hz of scene time, (0, 10] (default 0.5); needs
    /// wind_turbulence > 0.
    #[serde(default)]
    wind_frequency: Option<FlexF32>,
    /// Seed of the wind noise (default 0); needs wind_turbulence > 0.
    #[serde(default)]
    wind_seed: Option<u32>,
}

pub(super) const MAX_SPRINGS: usize = 64;
pub(super) const MAX_SPRING_JOINTS: usize = 32;
pub(super) const MAX_SPRING_COLLIDERS: usize = 16;

fn ranged(who: &str, key: &str, v: Option<FlexF32>, lo: f32, hi: f32, default: f32) -> Result<f32, String> {
    let x = v.map(|v| v.0).unwrap_or(default);
    if !x.is_finite() || x < lo || x > hi {
        return Err(format!("{who}: {key} = {x} is out of range; valid: [{lo}, {hi}]"));
    }
    Ok(x)
}

fn vec3(v: &[FlexF32; 3]) -> Vec3 {
    Vec3::new(v[0].0, v[1].0, v[2].0)
}

/// Where an entity or model hangs, walking `parent` up to the top.
#[derive(Debug, Clone)]
enum Anc {
    Shape(String),
    Node(String, String),
}

fn ancestors(
    mut parent: Option<String>,
    models: &[GltfModelEntity],
    entities: &[SceneEntity],
) -> Vec<Anc> {
    let mut out = Vec::new();
    let mut guard = 0;
    while let Some(p) = parent {
        guard += 1;
        if guard > 4096 {
            break;
        }
        if let Some((m, node)) = crate::scene_file::hierarchy::split_node_parent(&p, models) {
            out.push(Anc::Node(m.name.clone(), node.to_string()));
            parent = m.parent.clone();
        } else {
            parent = entities.iter().find(|e| e.name == p).and_then(|e| e.parent.clone());
            out.push(Anc::Shape(p));
        }
    }
    out
}

/// Resolve the `[[spring]]` tables. Scene-level refusals (physics,
/// gameplay, behaviours, a character controller) are passed in as the
/// name of the first table present.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_springs(
    dtos: &[SpringDto],
    models: &[GltfModelEntity],
    entities: &[SceneEntity],
    params: &[crate::scene_file::params::ParamBinding],
    ik: &[IkSpec],
    blocking_table: Option<&str>,
    source: &str,
) -> Result<Vec<SpringSpec>, String> {
    use crate::scene_file::params::{ParamProp, ParamTarget};
    if dtos.is_empty() {
        return Ok(Vec::new());
    }
    if let Some(t) = blocking_table {
        return Err(format!(
            "{source}: [[spring]] cannot be combined with {t}: a spring chain re-simulates skipped frames (--frame-range, --stride, --preview) from frame 0 by re-evaluating the frame-pure pose drivers (timeline, param tracks, clips, bone tracks); {t} carries state those drivers do not reproduce, so a shard would not equal the full render"
        ));
    }
    if dtos.len() > MAX_SPRINGS {
        return Err(format!("{source}: {} [[spring]] tables; at most {MAX_SPRINGS}", dtos.len()));
    }
    let model_names = || models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ");
    let mut specs: Vec<SpringSpec> = Vec::new();
    // (model, node index) of every simulated joint so far.
    let mut simulated: Vec<(String, usize, usize)> = Vec::new();
    for (si, d) in dtos.iter().enumerate() {
        let who = format!("{source}: [[spring]] #{si} (model {:?})", d.model);
        let Some(m) = models.iter().find(|m| m.name == d.model) else {
            return Err(format!(
                "{who}: model is not a glTF model entity; model entities: {}",
                if models.is_empty() { "(none)".to_string() } else { model_names() }
            ));
        };
        let rig = &m.model.rig;
        let resolve = |n: &str| rig.resolve_node(n).map_err(|e| format!("{who}: chain: model {:?} ({}): {e}", m.name, m.model.path));
        let children = |i: usize| -> Vec<usize> {
            rig.nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.parent == Some(i) && n.in_scene)
                .map(|(c, _)| c)
                .collect()
        };
        let idx: Vec<usize> = match &d.chain {
            SpringChainDto::Root(root) => {
                let mut v = vec![resolve(root)?];
                loop {
                    let kids = children(*v.last().unwrap());
                    match kids.len() {
                        0 => break,
                        1 => v.push(kids[0]),
                        _ => {
                            let names: Vec<String> = kids.iter().map(|k| format!("{:?}", rig.nodes[*k].name)).collect();
                            return Err(format!(
                                "{who}: chain {root:?}: node {:?} has {} child nodes ({}); a chain is a single line of nodes — list the joints explicitly: chain = [\"{root}\", ...]",
                                rig.nodes[*v.last().unwrap()].name,
                                kids.len(),
                                names.join(", ")
                            ));
                        }
                    }
                    if v.len() > MAX_SPRING_JOINTS {
                        break;
                    }
                }
                v
            }
            SpringChainDto::List(list) => {
                let mut v = Vec::new();
                for n in list {
                    let i = resolve(n)?;
                    if v.contains(&i) {
                        return Err(format!("{who}: chain lists node {n:?} twice"));
                    }
                    if let Some(prev) = v.last() {
                        if rig.nodes[i].parent != Some(*prev) {
                            return Err(format!(
                                "{who}: chain: node {n:?} is not a child of {:?}; each listed node must be the child of the one before it",
                                rig.nodes[*prev].name
                            ));
                        }
                    }
                    v.push(i);
                }
                v
            }
        };
        if idx.len() < 2 {
            return Err(format!(
                "{who}: the chain has {} node(s); it needs at least 2 (a joint and its tail: the last node is the tip, which is not rotated)",
                idx.len()
            ));
        }
        if idx.len() > MAX_SPRING_JOINTS {
            return Err(format!("{who}: the chain has more than {MAX_SPRING_JOINTS} nodes; at most {MAX_SPRING_JOINTS}"));
        }
        if rig.nodes[idx[0]].parent.is_none() {
            return Err(format!(
                "{who}: chain root {:?} is a scene root node; the chain needs a parent node to hang from",
                rig.nodes[idx[0]].name
            ));
        }
        let joints: Vec<String> = idx.iter().map(|i| rig.nodes[*i].name.clone()).collect();
        let sim = &idx[..idx.len() - 1];
        for &j in sim {
            if let Some((_, _, other)) = simulated.iter().find(|(mm, jj, _)| *mm == m.name && *jj == j) {
                return Err(format!(
                    "{who}: joint {:?} is already simulated by [[spring]] #{other}; one driver per joint",
                    rig.nodes[j].name
                ));
            }
        }
        // One driver per value: a bone rotation track on a simulated joint.
        for b in params {
            if let ParamTarget::Bone { model, node } = &b.target {
                if model == &m.name && matches!(b.prop, ParamProp::BoneRotation) && sim.iter().any(|j| rig.nodes[*j].name == *node) {
                    return Err(format!(
                        "{who}: joint {node:?} is driven by the spring and by the rotation track {:?}; one driver per value — remove the track or take the joint out of the chain",
                        b.track
                    ));
                }
            }
        }
        let stiffness = ranged(&who, "stiffness", d.stiffness, 0.0, 32.0, 1.0)?;
        let damping = ranged(&who, "damping", d.damping, 0.01, 1.0, 0.4)?;
        let gravity = ranged(&who, "gravity", d.gravity, 0.0, 32.0, 0.0)?;
        let gravity_dir = match &d.gravity_dir {
            None => Vec3::NEG_Y,
            Some(v) => {
                if gravity == 0.0 {
                    return Err(format!("{who}: gravity_dir is set but gravity is 0, so it would do nothing; set gravity > 0 or remove gravity_dir"));
                }
                let g = vec3(v);
                if !g.is_finite() || g.length() < 1e-6 {
                    return Err(format!("{who}: gravity_dir = {g} must be finite and non-zero"));
                }
                g.normalize()
            }
        };
        let radius = ranged(&who, "radius", d.radius, 0.0, 1.0, 0.0)?;
        let mut colliders = Vec::new();
        let cdtos = d.colliders.clone().unwrap_or_default();
        if d.colliders.is_some() && cdtos.is_empty() {
            return Err(format!("{who}: colliders = [] does nothing; remove it or add a collider"));
        }
        if cdtos.len() > MAX_SPRING_COLLIDERS {
            return Err(format!("{who}: {} colliders; at most {MAX_SPRING_COLLIDERS}", cdtos.len()));
        }
        if radius > 0.0 && cdtos.is_empty() {
            return Err(format!("{who}: radius = {radius} is the joints' hit radius against colliders; without colliders it does nothing — add colliders or remove radius"));
        }
        for (ci, c) in cdtos.iter().enumerate() {
            let cwho = format!("{who}: collider #{ci}");
            // A node of the spring's own model, else "<model>/<node>".
            let (cm, cnode) = if rig.resolve_node(&c.node).is_ok() {
                (m, c.node.clone())
            } else if let Some((cm, n)) = crate::scene_file::hierarchy::split_node_parent(&c.node, models) {
                (cm, n.to_string())
            } else {
                (m, c.node.clone())
            };
            cm.model.rig.resolve_node(&cnode).map_err(|e| format!("{cwho}: node {:?}: model {:?} ({}): {e}", c.node, cm.name, cm.model.path))?;
            let r = c.radius.0;
            if !r.is_finite() || r <= 0.0 || r > 4.0 {
                return Err(format!("{cwho}: radius = {r} is out of range; valid: (0, 4] metres"));
            }
            let offset = c.offset.as_ref().map(vec3).unwrap_or(Vec3::ZERO);
            let tail = c.tail.as_ref().map(vec3);
            if !offset.is_finite() || tail.is_some_and(|t| !t.is_finite()) {
                return Err(format!("{cwho}: offset / tail must be finite"));
            }
            colliders.push(SpringCollider { model: cm.name.clone(), node: cnode, offset, radius: r, tail });
        }
        let wind = match &d.wind {
            None => Vec3::ZERO,
            Some(w) => {
                let w = vec3(w);
                if !w.is_finite() || w.abs().max_element() > 32.0 {
                    return Err(format!("{who}: wind = {w}: each component must be finite and in [-32, 32]"));
                }
                if w == Vec3::ZERO {
                    return Err(format!("{who}: wind = [0, 0, 0] does nothing; remove it"));
                }
                w
            }
        };
        if wind == Vec3::ZERO && (d.wind_turbulence.is_some() || d.wind_frequency.is_some() || d.wind_seed.is_some()) {
            return Err(format!("{who}: wind_turbulence / wind_frequency / wind_seed shape the wind; without wind they do nothing — add wind = [x, y, z] or remove them"));
        }
        let wind_turbulence = ranged(&who, "wind_turbulence", d.wind_turbulence, 0.0, 1.0, 0.0)?;
        if wind_turbulence == 0.0 && (d.wind_frequency.is_some() || d.wind_seed.is_some()) {
            return Err(format!("{who}: wind_frequency / wind_seed shape the gusts; with wind_turbulence 0 they do nothing — set wind_turbulence > 0 or remove them"));
        }
        let wind_frequency = ranged(&who, "wind_frequency", d.wind_frequency, 0.0, 10.0, 0.5)?;
        if wind_frequency == 0.0 {
            return Err(format!("{who}: wind_frequency must be > 0 (valid: (0, 10] Hz)"));
        }
        for &j in sim {
            simulated.push((m.name.clone(), j, si));
        }
        specs.push(SpringSpec {
            model: m.name.clone(),
            joints,
            stiffness,
            damping,
            gravity,
            gravity_dir,
            radius,
            colliders,
            wind,
            wind_turbulence,
            wind_frequency,
            wind_seed: d.wind_seed.unwrap_or(0),
        });
    }
    // Ordering rules, now that every simulated joint is known.
    let under_spring = |model: &str, node: &str| -> Option<(String, usize)> {
        let m = models.iter().find(|m| m.name == model)?;
        let n = m.model.rig.resolve_node(node).ok()?;
        simulated
            .iter()
            .find(|(mm, j, _)| mm == model && m.model.rig.is_under(n, *j))
            .map(|(_, j, si)| (m.model.rig.nodes[*j].name.clone(), *si))
    };
    let ik_joints: HashSet<&str> = ik.iter().flat_map(|k| k.joints.iter().map(|s| s.as_str())).collect();
    for (si, s) in specs.iter().enumerate() {
        let who = format!("{source}: [[spring]] #{si} (model {:?})", s.model);
        // The chain root's parent must be kinematic.
        let m = models.iter().find(|m| m.name == s.model).expect("resolved");
        let root = m.model.rig.resolve_node(&s.joints[0]).expect("resolved");
        let parent = m.model.rig.nodes[root].parent.expect("checked");
        if let Some((j, other)) = under_spring(&s.model, &m.model.rig.nodes[parent].name) {
            return Err(format!(
                "{who}: the chain hangs below joint {j:?} of [[spring]] #{other}; nested chains are not supported — make them one chain"
            ));
        }
        let check_model = |model: &str, what: &str| -> Result<(), String> {
            let mm = models.iter().find(|x| x.name == model).expect("resolved");
            for a in ancestors(mm.parent.clone(), models, entities) {
                match a {
                    Anc::Node(am, an) => {
                        if let Some((j, other)) = under_spring(&am, &an) {
                            return Err(format!(
                                "{who}: {what} model {model:?} hangs below joint {j:?} of [[spring]] #{other} (through {am}/{an}); a spring chain or collider must hang from kinematic nodes"
                            ));
                        }
                    }
                    Anc::Shape(sh) => {
                        if ik_joints.contains(sh.as_str()) {
                            return Err(format!(
                                "{who}: {what} model {model:?} hangs from the [[ik]] joint {sh:?}; IK is solved after the pose the spring re-simulates, so a shard would not equal the full render"
                            ));
                        }
                    }
                }
            }
            Ok(())
        };
        check_model(&s.model, "the spring's")?;
        for (ci, c) in s.colliders.iter().enumerate() {
            if let Some((j, other)) = under_spring(&c.model, &c.node) {
                return Err(format!(
                    "{who}: collider #{ci} node {:?} is joint {j:?} of [[spring]] #{other} or lies below it; colliders must sit on kinematic nodes",
                    c.node
                ));
            }
            check_model(&c.model, "the collider's")?;
        }
    }
    Ok(specs)
}

/// The model entities the spring systems need resolved: every spring's
/// model (with a rest-pose reset) and every collider's model.
pub(super) fn add_spring_models(plan: &mut crate::rig::CharacterPlan) {
    let mut need: Vec<(String, bool)> = Vec::new();
    for s in &plan.springs {
        need.push((s.model.clone(), true));
        for c in &s.colliders {
            need.push((c.model.clone(), false));
        }
    }
    for (model, reset) in need {
        match plan.models.iter_mut().find(|p| p.model == model) {
            Some(p) => p.reset |= reset,
            None => plan.models.push(crate::rig::ModelRigPlan { model, reset, ..Default::default() }),
        }
    }
}
