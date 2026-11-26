//! WP-E: character rigs — bone and morph pose tracks, rest-pose reset and
//! attachments (`parent = "<model>/<node>"`).
//!
//! Bevy 0.20.1 owns the clip evaluation (`bevy_animation`
//! `animate_targets`, PostUpdate, `AnimationSystems`, before
//! `TransformSystems::Propagate`). The engine adds three things around
//! it, all a pure function of `FrameTick` and the scene:
//!
//! * **Rest-pose reset** ([`reset_rest_pose`], PostUpdate, before
//!   `AnimationSystems`). Bevy writes only the properties that some
//!   clip with a non-zero weight animates this frame; everything else
//!   keeps the value of the previous frame. With a constant set of
//!   weights (loop 12) that set never changes, but once a weight can
//!   reach 0 (fade, weight track) a bone or morph weight would keep
//!   whatever an earlier frame left there, so frame N would depend on
//!   the frames rendered before it (a `--frame-range` shard would differ
//!   from a full render). For those models every node transform and
//!   every `MorphWeights` is restored to the rest values captured when
//!   the model spawned, before Bevy evaluates the clips. An "add" pose
//!   track needs the same reset (it adds to what is there).
//! * **Pose tracks** ([`apply_pose_tracks`], PostUpdate, after
//!   `AnimationSystems`, before `TransformSystems::Propagate`):
//!   `entity.<model>.bone.<node>.rotation | translation | scale` and
//!   `entity.<model>.morph.<target>` param tracks, written over (mode
//!   `override`) or onto (mode `add`) what the clips produced this
//!   frame. Propagation runs after, so the skin and every attached
//!   object see the final pose of the same frame.
//! * **Attachments**: a shape entity or another model with
//!   `parent = "<model>/<node>"` gets Bevy's `ChildOf(<node entity>)`
//!   once the model's nodes exist ([`resolve_rigs`], Update, before the
//!   load gate opens). Transform propagation then composes the node's
//!   animated global transform with the child's local one in the same
//!   frame — no one-frame lag, on the first frame and on a shard's
//!   first frame alike (the gate keeps the tick frozen until every
//!   attachment is in place, and pre-roll renders the start frame).
//!
//! Node entities are found by the `Name` Bevy's glTF loader gives them
//! (`bevy_gltf` `node_name`: the glTF name or `GltfNode<index>`), among
//! the descendants of the model root that carry no `Mesh3d` (mesh
//! primitives are separate child entities with their own names).
//! `convert` has already refused unknown and duplicated names.

use bevy::mesh::morph::MorphWeights;
use bevy::prelude::*;
use std::collections::HashMap;

use crate::timeline::{Track, TrackValue};

/// What a pose track writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoneProp {
    Rotation,
    Translation,
    Scale,
}

/// One bone pose track.
#[derive(Clone, Debug)]
pub struct BoneTrack {
    pub node: String,
    pub prop: BoneProp,
    pub track: Track,
}

/// One morph weight track: (mesh node, target index).
#[derive(Clone, Debug)]
pub struct MorphTrack {
    pub node: String,
    pub index: usize,
    pub track: Track,
}

/// Per-model work for this module.
#[derive(Clone, Debug, Default)]
pub struct ModelRigPlan {
    pub model: String,
    /// Restore the rest pose before Bevy's animation pass every frame.
    pub reset: bool,
    /// `bone_mode = "add"` (else override).
    pub bone_add: bool,
    /// `morph_mode = "add"` (else override).
    pub morph_add: bool,
    pub bone_tracks: Vec<BoneTrack>,
    pub morph_tracks: Vec<MorphTrack>,
}

/// What hangs from a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachChild {
    /// A shape entity (its expanded name).
    Shape(String),
    /// A glTF model entity (its root).
    Model(String),
}

/// One `parent = "<model>/<node>"`.
#[derive(Clone, Debug)]
pub struct Attachment {
    pub child: AttachChild,
    pub model: String,
    pub node: String,
}

/// Everything WP-E needs at run time, resolved by `convert`. Empty =
/// the scene uses none of it (no resource, no system).
#[derive(Clone, Debug, Default)]
pub struct CharacterPlan {
    pub models: Vec<ModelRigPlan>,
    pub attachments: Vec<Attachment>,
    /// WP-J1: `[[spring]]` chains (empty = none; see `crate::spring`).
    pub springs: Vec<crate::spring::SpringSpec>,
}

impl CharacterPlan {
    pub fn is_empty(&self) -> bool {
        self.models.is_empty() && self.attachments.is_empty() && self.springs.is_empty()
    }

    /// The child entity names a bone attachment owns (setup skips them
    /// in the shape hierarchy pass).
    pub fn attached_shapes(&self) -> impl Iterator<Item = &str> {
        self.attachments.iter().filter_map(|a| match &a.child {
            AttachChild::Shape(n) => Some(n.as_str()),
            _ => None,
        })
    }
}

/// Rest values of one model, captured when its nodes first exist.
#[derive(Clone, Debug, Default)]
struct RestPose {
    transforms: Vec<(Entity, Transform)>,
    morphs: Vec<(Entity, Vec<f32>)>,
}

/// One model at run time.
#[derive(Debug, Default)]
struct RigModel {
    plan: ModelRigPlan,
    /// Node name -> entity (nodes only; filled once).
    nodes: HashMap<String, Entity>,
    rest: Option<RestPose>,
    resolved: bool,
}

/// The run-time state (inserted by `setup_scene_file` when the plan is
/// not empty).
#[derive(Resource, Debug, Default)]
pub struct CharacterRig {
    models: Vec<RigModel>,
    attachments: Vec<Attachment>,
    attached: bool,
}

impl CharacterRig {
    pub fn from_plan(plan: &CharacterPlan) -> Self {
        CharacterRig {
            models: plan
                .models
                .iter()
                .map(|p| RigModel { plan: p.clone(), ..Default::default() })
                .collect(),
            attachments: plan.attachments.clone(),
            attached: plan.attachments.is_empty(),
        }
    }

    /// WP-J1: the entity of `node` under `model`, once that model's
    /// nodes are resolved.
    pub fn node(&self, model: &str, node: &str) -> Option<Entity> {
        self.models
            .iter()
            .find(|m| m.plan.model == model && m.resolved)
            .and_then(|m| m.nodes.get(node).copied())
    }
}

/// Every named node entity below `root` (entities without `Mesh3d`).
fn collect_nodes(
    root: Entity,
    children: &Query<&Children>,
    names: &Query<&Name, Without<Mesh3d>>,
) -> HashMap<String, Entity> {
    let mut out = HashMap::new();
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        if let Ok(kids) = children.get(e) {
            stack.extend(kids.iter());
        }
        if e == root {
            continue;
        }
        if let Ok(n) = names.get(e) {
            out.entry(n.as_str().to_string()).or_insert(e);
        }
    }
    out
}

/// Find each model's node entities, capture its rest pose, and attach
/// the children of `parent = "<model>/<node>"`. Runs in Update right
/// after `attach_gltf_animations` until everything is resolved, then
/// opens the load gate (when nothing else holds it). The rest pose is
/// captured on the frame the nodes first exist, which is the frame the
/// animation player is wired (the player sits on one of these nodes),
/// before Bevy's animation pass has ever run on them.
#[allow(clippy::too_many_arguments)]
pub fn resolve_rigs(
    mut commands: Commands,
    mut rig: ResMut<CharacterRig>,
    mut gate: ResMut<crate::gltf_spike::GltfLoadGate>,
    roots: Query<(Entity, &crate::timeline::TimelineTarget), With<bevy::world_serialization::WorldAssetRoot>>,
    shapes: Query<(Entity, &crate::timeline::TimelineTarget), Without<bevy::world_serialization::WorldAssetRoot>>,
    children: Query<&Children>,
    names: Query<&Name, Without<Mesh3d>>,
    transforms: Query<&Transform>,
    morphs: Query<&MorphWeights>,
) {
    if !gate.rig_pending {
        return;
    }
    let root_of = |model: &str| roots.iter().find(|(_, t)| t.0 == model).map(|(e, _)| e);
    // Attachments need the nodes of their parent models, so every model
    // named by an attachment is resolved too (an attachment-only model
    // has an empty plan).
    let needed: Vec<String> = rig.attachments.iter().map(|a| a.model.clone()).collect();
    for m in needed {
        if !rig.models.iter().any(|r| r.plan.model == m) {
            rig.models.push(RigModel {
                plan: ModelRigPlan { model: m, ..Default::default() },
                ..Default::default()
            });
        }
    }
    let mut all = true;
    for model in rig.models.iter_mut() {
        if model.resolved {
            continue;
        }
        let Some(root) = root_of(&model.plan.model) else {
            all = false;
            continue;
        };
        let nodes = collect_nodes(root, &children, &names);
        if nodes.is_empty() {
            all = false;
            continue;
        }
        if model.plan.reset {
            let mut rest = RestPose::default();
            let mut list: Vec<(&String, &Entity)> = nodes.iter().collect();
            list.sort();
            for (_, e) in list {
                if let Ok(t) = transforms.get(*e) {
                    rest.transforms.push((*e, *t));
                }
                if let Ok(w) = morphs.get(*e) {
                    rest.morphs.push((*e, w.weights().to_vec()));
                }
            }
            model.rest = Some(rest);
        }
        model.nodes = nodes;
        model.resolved = true;
    }
    if !all {
        return;
    }
    if !rig.attached {
        let lookup: Vec<(Attachment, Option<Entity>, Option<Entity>)> = rig
            .attachments
            .iter()
            .map(|a| {
                let node = rig
                    .models
                    .iter()
                    .find(|m| m.plan.model == a.model)
                    .and_then(|m| m.nodes.get(&a.node).copied());
                let child = match &a.child {
                    AttachChild::Shape(n) => shapes.iter().find(|(_, t)| &t.0 == n).map(|(e, _)| e),
                    AttachChild::Model(n) => root_of(n),
                };
                (a.clone(), node, child)
            })
            .collect();
        for (a, node, child) in lookup {
            let (Some(node), Some(child)) = (node, child) else {
                panic!(
                    "character rig: attachment {:?} -> {}/{} could not be resolved at run time (convert validates node names)",
                    a.child, a.model, a.node
                );
            };
            commands.entity(child).insert(ChildOf(node));
        }
        rig.attached = true;
        // The ChildOf inserts land after this system; the next frame's
        // pass is the verification, like the other gate holders.
        return;
    }
    gate.rig_pending = false;
    if gate.pending.is_empty()
        && (gate.rematerial_style.is_none() || gate.rematerial_done)
        && (!gate.material_overrides || gate.overrides_done)
    {
        gate.ready = true;
        eprintln!("character rig: nodes resolved, attachments in place; tick unfreezing");
    }
}

/// Restore the captured rest pose of every model whose plan asks for
/// it, before Bevy's animation pass (see the module docs).
pub fn reset_rest_pose(
    rig: Option<Res<CharacterRig>>,
    mut transforms: Query<&mut Transform>,
    mut morphs: Query<&mut MorphWeights>,
) {
    let Some(rig) = rig else {
        return;
    };
    for model in &rig.models {
        let Some(rest) = &model.rest else {
            continue;
        };
        for (e, t) in &rest.transforms {
            if let Ok(mut cur) = transforms.get_mut(*e) {
                if *cur != *t {
                    *cur = *t;
                }
            }
        }
        for (e, w) in &rest.morphs {
            if let Ok(mut cur) = morphs.get_mut(*e) {
                if cur.weights() != w.as_slice() {
                    cur.weights_mut().copy_from_slice(w);
                }
            }
        }
    }
}

fn euler_deg(v: Vec3) -> Quat {
    Quat::from_euler(
        EulerRot::XYZ,
        v.x.to_radians(),
        v.y.to_radians(),
        v.z.to_radians(),
    )
}

/// Write the bone and morph pose tracks of this tick over (or onto)
/// what the clips produced (see the module docs).
pub fn apply_pose_tracks(
    tick: Res<crate::headless::FrameTick>,
    rig: Option<Res<CharacterRig>>,
    mut transforms: Query<&mut Transform>,
    mut morphs: Query<&mut MorphWeights>,
) {
    let Some(rig) = rig else {
        return;
    };
    let frame = tick.0;
    for model in &rig.models {
        if !model.resolved {
            continue;
        }
        let add = model.plan.bone_add;
        for bt in &model.plan.bone_tracks {
            let Some(e) = model.nodes.get(&bt.node) else {
                continue;
            };
            let Ok(mut t) = transforms.get_mut(*e) else {
                continue;
            };
            let TrackValue::Vec3(v) = bt.track.sample(frame) else {
                continue;
            };
            match (bt.prop, add) {
                (BoneProp::Rotation, false) => t.rotation = euler_deg(v),
                (BoneProp::Rotation, true) => t.rotation *= euler_deg(v),
                (BoneProp::Translation, false) => t.translation = v,
                (BoneProp::Translation, true) => t.translation += v,
                (BoneProp::Scale, false) => t.scale = v,
                (BoneProp::Scale, true) => t.scale *= v,
            }
        }
        for mt in &model.plan.morph_tracks {
            let Some(e) = model.nodes.get(&mt.node) else {
                continue;
            };
            let Ok(mut w) = morphs.get_mut(*e) else {
                continue;
            };
            let Some(v) = mt.track.sample_scalar(frame) else {
                continue;
            };
            if let Some(slot) = w.weights_mut().get_mut(mt.index) {
                if model.plan.morph_add {
                    *slot += v;
                } else {
                    *slot = v;
                }
            }
        }
    }
}

/// Register the systems (only for scenes whose plan is not empty, so no
/// other scene's schedule changes).
pub fn install(app: &mut App) {
    app.add_systems(
        Update,
        resolve_rigs
            .after(crate::gltf_spike::attach_gltf_animations)
            .before(crate::timeline::apply_timeline),
    );
    app.add_systems(
        PostUpdate,
        (
            reset_rest_pose.before(bevy::app::AnimationSystems),
            apply_pose_tracks
                .after(bevy::app::AnimationSystems)
                .before(bevy::transform::TransformSystems::Propagate),
        )
            // `save_captured_frames` (PostUpdate) advances `FrameTick`
            // once a frame is captured. Unordered, it could run first
            // and the pose tracks would sample the NEXT frame's value
            // (one frame ahead of the clips and the timeline, which run
            // in Update): measured before this ordering existed.
            .before(crate::headless::save_captured_frames),
    );
}
