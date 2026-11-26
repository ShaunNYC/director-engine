use super::*;

/// Loop 12: one `[[animation]]` table — a named glTF clip played on
/// a model entity with declared playback parameters. Unknown keys are
/// a hard error (`deny_unknown_fields` — a typo'd `weigth` falling
/// back to 1.0 would be a silently wrong blend).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct AnimationDto {
    target: String,
    clip: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    speed: Option<FlexF32>,
    #[serde(default)]
    weight: Option<FlexF32>,
    #[serde(default)]
    start_frame: Option<u32>,
    /// WP-E1: clip time in seconds added to the clock before the mode
    /// wraps it; finite, in [0, clip duration] (default 0).
    #[serde(default)]
    time_offset: Option<FlexF32>,
    /// WP-E1: frames over which the weight ramps from 0 up to `weight`,
    /// starting at `start_frame`. Giving it (0 included) also makes the
    /// clip weightless before `start_frame`.
    #[serde(default)]
    fade_in: Option<u32>,
    /// WP-E1: the frame at which the clip starts fading out (over
    /// `fade_out` frames, default 0 = a cut); weight 0 from
    /// `stop_frame + fade_out` on. Must be >= `start_frame + fade_in`
    /// and < `duration_frames`.
    #[serde(default)]
    stop_frame: Option<u32>,
    /// WP-E1: frames over which the weight ramps down to 0 from
    /// `stop_frame`; needs `stop_frame`.
    #[serde(default)]
    fade_out: Option<u32>,
    /// WP-E1 bone mask: node names of the model; the clip animates only
    /// these nodes and their descendants (default: the whole model).
    #[serde(default)]
    bones: Option<Vec<String>>,
    /// WP-E1 bone mask: node names whose subtrees the clip never
    /// animates.
    #[serde(default)]
    exclude_bones: Option<Vec<String>>,
}

/// Loop 12: one `[[ik]]` table — an inverse-kinematics chain over
/// named shape entities. Unknown keys are a hard error (same reason
/// as `AnimationDto`: a typo'd `iteration` falling back to 10 would
/// silently change the solve).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct IkDto {
    name: String,
    kind: String,
    joints: Vec<String>,
    #[serde(default)]
    target: Option<[FlexF32; 3]>,
    #[serde(default)]
    target_entity: Option<String>,
    #[serde(default)]
    iterations: Option<u32>,
    #[serde(default)]
    epsilon: Option<FlexF32>,
    #[serde(default)]
    pole: Option<[FlexF32; 3]>,
}

/// Loop 12: resolve the `[[animation]]` tables into `AnimSpec`s.
///
/// Rules (all hard errors, loop-8 idiom — nothing silently ignored):
/// * `target` must name a `[[entity]]` with `model = "..."`; the
///   error lists the available model names.
/// * `clip` must name a clip in that model's .glb (resolved via
///   `validate_gltf_model`, whose error already names the available
///   clips); a model with no clips at all errors the same way.
/// * A model with BOTH a legacy `animation = "..."` key and
///   `[[animation]]` entries errors: two drivers for one player.
/// * The same (target, clip) twice errors (two seeks for one node
///   would fight each frame).
/// * `mode` is `loop` | `once` | `pingpong` (default `loop`); `speed`
///   is finite and > 0 (default 1.0); `weight` is finite and in
///   [0, 1] (default 1.0); `start_frame` < `duration_frames`.
/// * Several entries on one target must not all have weight 0 (the
///   blend would contribute nothing — a dead entry, not a blend).
pub(super) fn resolve_animations(
    dtos: &[AnimationDto],
    models: &[GltfModelEntity],
    legacy_animated: &std::collections::HashSet<String>,
    duration_frames: u32,
    source: &str,
) -> Result<Vec<AnimSpec>, String> {
    let mut specs = Vec::with_capacity(dtos.len());
    for a in dtos {
        let Some(model) = models.iter().find(|m| m.name == a.target) else {
            let avail: Vec<&str> = models.iter().map(|m| m.name.as_str()).collect();
            return Err(format!(
                "{source}: [[animation]] target {:?} is not a glTF model entity; model entities: {}",
                a.target,
                if avail.is_empty() {
                    "(none — this scene has no model entities)".to_string()
                } else {
                    avail.join(", ")
                }
            ));
        };
        if legacy_animated.contains(&a.target) {
            return Err(format!(
                "{source}: [[animation]] target {:?} also uses the legacy `animation = \"...\"` key on its [[entity]] — use [[animation]] only (one driver per player); remove the `animation` key from the entity",
                a.target
            ));
        }
        if specs
            .iter()
            .any(|s: &AnimSpec| s.target == a.target && s.clip_name == a.clip)
        {
            return Err(format!(
                "{source}: [[animation]] target {:?} names clip {:?} twice — one entry per (target, clip); use two different clips to blend",
                a.target, a.clip
            ));
        }
        let clip_index =
            validate_gltf_model(&model.model.path, Some(&a.clip), source)?.clip_index;
        let mode = match a.mode.as_deref().unwrap_or("loop") {
            "loop" => AnimMode::Loop,
            "once" => AnimMode::Once,
            "pingpong" => AnimMode::PingPong,
            other => {
                return Err(format!(
                    "{source}: [[animation]] target {:?} clip {:?}: unknown mode {other:?}; valid modes: loop, once, pingpong",
                    a.target, a.clip
                ));
            }
        };
        let speed = a.speed.map(|v| v.0).unwrap_or(1.0);
        if !speed.is_finite() || speed <= 0.0 {
            return Err(format!(
                "{source}: [[animation]] target {:?} clip {:?}: speed must be finite and > 0, got {speed}",
                a.target, a.clip
            ));
        }
        let weight = a.weight.map(|v| v.0).unwrap_or(1.0);
        if !weight.is_finite() || !(0.0..=1.0).contains(&weight) {
            return Err(format!(
                "{source}: [[animation]] target {:?} clip {:?}: weight must be finite and in [0, 1], got {weight}",
                a.target, a.clip
            ));
        }
        let start_frame = a.start_frame.unwrap_or(0);
        if start_frame >= duration_frames {
            return Err(format!(
                "{source}: [[animation]] target {:?} clip {:?}: start_frame {start_frame} is outside duration_frames {duration_frames} (frames 0..{}) — the clip would never play",
                a.target,
                a.clip,
                duration_frames - 1
            ));
        }
        let what = format!("{source}: [[animation]] target {:?} clip {:?}", a.target, a.clip);
        let rig = &model.model.rig;
        let clip_duration = rig.clips.get(clip_index).map(|c| c.duration).unwrap_or(0.0);
        let time_offset = a.time_offset.map(|v| v.0).unwrap_or(0.0);
        if !time_offset.is_finite() || time_offset < 0.0 || time_offset > clip_duration {
            return Err(format!(
                "{what}: time_offset must be finite and in [0, {clip_duration}] (seconds of clip time; the clip is {clip_duration} s long), got {time_offset}"
            ));
        }
        if a.fade_out.is_some() && a.stop_frame.is_none() {
            return Err(format!(
                "{what}: fade_out needs stop_frame (the frame the fade-out starts at); add stop_frame or remove fade_out"
            ));
        }
        let window = if a.fade_in.is_some() || a.stop_frame.is_some() {
            let fade_in = a.fade_in.unwrap_or(0);
            if let Some(stop) = a.stop_frame {
                if stop >= duration_frames {
                    return Err(format!(
                        "{what}: stop_frame {stop} is outside duration_frames {duration_frames} (frames 0..{}) — the clip would never stop",
                        duration_frames - 1
                    ));
                }
                if stop < start_frame.saturating_add(fade_in) {
                    return Err(format!(
                        "{what}: stop_frame {stop} is before start_frame + fade_in = {} — the fade-out would start before the fade-in ends; move stop_frame to {} or later",
                        start_frame + fade_in,
                        start_frame + fade_in
                    ));
                }
            }
            Some(crate::animation::ClipWindow {
                start: start_frame,
                fade_in,
                stop: a.stop_frame,
                fade_out: a.fade_out.unwrap_or(0),
            })
        } else {
            None
        };
        let check_nodes = |key: &str, names: &Option<Vec<String>>| -> Result<Vec<String>, String> {
            let names = names.clone().unwrap_or_default();
            if names.is_empty() && a.bones.is_some() && key == "bones" {
                return Err(format!(
                    "{what}: bones = [] masks out every node — the clip would animate nothing; list node names or remove the key"
                ));
            }
            let mut seen = std::collections::HashSet::new();
            for n in &names {
                rig.resolve_node(n).map_err(|e| format!("{what}: {key}: {e}"))?;
                if !seen.insert(n.clone()) {
                    return Err(format!("{what}: {key}: node {n:?} is listed twice"));
                }
            }
            Ok(names)
        };
        let bones = check_nodes("bones", &a.bones)?;
        let exclude_bones = check_nodes("exclude_bones", &a.exclude_bones)?;
        for e in &exclude_bones {
            if bones.contains(e) {
                return Err(format!(
                    "{what}: node {e:?} is in both bones and exclude_bones — the two keys contradict; keep it in one"
                ));
            }
        }
        if !bones.is_empty() && !exclude_bones.is_empty() {
            // An exclusion outside every included subtree changes nothing.
            for e in &exclude_bones {
                let ei = rig.resolve_node(e).expect("checked above");
                let inside = bones
                    .iter()
                    .any(|b| rig.is_under(ei, rig.resolve_node(b).expect("checked above")));
                if !inside {
                    return Err(format!(
                        "{what}: exclude_bones names {e:?}, which is not under any node in bones ({}) — the clip does not animate it anyway, so the exclusion would do nothing",
                        bones.join(", ")
                    ));
                }
            }
        }
        specs.push(AnimSpec {
            target: a.target.clone(),
            clip_name: a.clip.clone(),
            clip_index,
            mode,
            speed,
            weight,
            start_frame,
            time_offset,
            window,
            bones,
            exclude_bones,
            weight_track: None,
            speed_clock: None,
            time_track: None,
        });
    }
    // WP-E1: Bevy 0.20.1 evaluates a mask as one bit of a u64 per node.
    for target in specs.iter().map(|s| s.target.clone()).collect::<std::collections::BTreeSet<_>>() {
        let masked = specs
            .iter()
            .filter(|s| s.target == target && (!s.bones.is_empty() || !s.exclude_bones.is_empty()))
            .count();
        if masked > 64 {
            return Err(format!(
                "{source}: [[animation]] target {target:?}: {masked} entries carry a bone mask; Bevy's AnimationGraph has 64 mask groups (one per masked entry) — use at most 64"
            ));
        }
    }
    // A target whose entries are all weight 0 contributes nothing.
    // (Entries with an envelope are weightless on some frames by
    // design; the check covers the static weights only.)
    for target in specs.iter().map(|s| s.target.clone()).collect::<Vec<_>>() {
        if specs.iter().any(|s| s.target == target && s.window.is_some()) {
            continue;
        }
        let total: f32 = specs
            .iter()
            .filter(|s| s.target == target)
            .map(|s| s.weight)
            .sum();
        if total <= 0.0 {
            return Err(format!(
                "{source}: [[animation]] target {target:?}: all entries have weight 0 — the blend would contribute nothing; give at least one entry a weight > 0"
            ));
        }
    }
    Ok(specs)
}

/// Loop 12: resolve the `[[ik]]` tables into `IkSpec`s.
///
/// Rules (all hard errors):
/// * `kind` is `two-bone` (exactly 3 joints) or `fabrik` (2..=16
///   joints); joint names must be declared shape-entity names
///   (expanded names included) with no duplicates in a chain.
/// * Exactly one of `target` / `target_entity`; `target` components
///   must be finite; `target_entity` must name a declared entity
///   and must not be one of the chain's own joints.
/// * `iterations` is FABRIK-only (default 10, 1..=64); on a
///   two-bone entry it errors (the solve is closed-form — there is
///   nothing to iterate). `epsilon` is finite, > 0 and < 1 (default
///   0.001); `epsilon` on a two-bone entry errors (nothing to
///   converge toward). `pole` is finite and non-zero (default
///   [0, 0, 1]), normalized here; `pole` on a FABRIK entry errors
///   (FABRIK has no bend direction). A joint in two chains errors:
///   all chains solve from one tick-start snapshot, so a shared
///   joint would be written by two solves.
/// * Bone lengths come from the joints' authored positions (the
///   distance between consecutive joints at parse time). A zero
///   bone (two joints at the same position) errors — it has no
///   direction to solve along.
/// * A timeline track targeting a non-root IK joint errors: IK
///   overwrites that joint's translation every frame, so the track
///   would be a silent no-op. (A track on the ROOT joint or on a
///   `target_entity` is fine — IK solves from those positions.)
pub(super) fn resolve_ik(
    dtos: &[IkDto],
    entities: &[SceneEntity],
    timeline: &Timeline,
    source: &str,
) -> Result<Vec<IkSpec>, String> {
    let mut specs = Vec::with_capacity(dtos.len());
    let mut names: std::collections::HashSet<&str> = std::collections::HashSet::new();
    // Joints already claimed by an earlier chain: all chains solve
    // from the same tick-start snapshot (see solve_ik), so a joint
    // in two chains would be written by two solves — a parse-time
    // error, not a last-chain-wins surprise.
    let mut claimed_joints: std::collections::HashSet<&str> =
        std::collections::HashSet::new();
    for d in dtos {
        if d.name.is_empty() {
            return Err(format!("{source}: [[ik]] with an empty name — name every chain"));
        }
        if !names.insert(d.name.as_str()) {
            return Err(format!(
                "{source}: [[ik]] duplicate chain name {:?}",
                d.name
            ));
        }
        let kind = match d.kind.as_str() {
            "two-bone" => IkKind::TwoBone,
            "fabrik" => IkKind::Fabrik,
            other => {
                return Err(format!(
                    "{source}: [[ik]] {:?}: unknown kind {other:?}; valid kinds: two-bone, fabrik",
                    d.name
                ));
            }
        };
        let want_joints = match kind {
            IkKind::TwoBone => "exactly 3 joints".to_string(),
            IkKind::Fabrik => "2..=16 joints".to_string(),
        };
        let joints_ok = match kind {
            IkKind::TwoBone => d.joints.len() == 3,
            IkKind::Fabrik => (2..=16).contains(&d.joints.len()),
        };
        if !joints_ok {
            return Err(format!(
                "{source}: [[ik]] {:?} ({:?}): needs {want_joints}, got {} joint(s)",
                d.name,
                d.kind,
                d.joints.len()
            ));
        }
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        let mut positions: Vec<[f32; 3]> = Vec::with_capacity(d.joints.len());
        for joint in &d.joints {
            if !seen.insert(joint.as_str()) {
                return Err(format!(
                    "{source}: [[ik]] {:?}: joint {joint:?} appears twice in the chain",
                    d.name
                ));
            }
            if !claimed_joints.insert(joint.as_str()) {
                return Err(format!(
                    "{source}: [[ik]] {:?}: joint {joint:?} is already in another [[ik]] chain — all chains solve from the same tick-start snapshot, so a shared joint would be written by two solves (last chain wins) while the other chain's joints were computed from the pre-solve position; give each chain its own joints",
                    d.name
                ));
            }
            let Some(entity) = entities.iter().find(|e| &e.name == joint) else {
                let avail: Vec<&str> =
                    entities.iter().map(|e| e.name.as_str()).collect();
                return Err(format!(
                    "{source}: [[ik]] {:?}: joint {joint:?} is not a declared entity; entities: {}",
                    d.name,
                    if avail.is_empty() {
                        "(none)".to_string()
                    } else {
                        avail.join(", ")
                    }
                ));
            };
            positions.push(entity.position);
        }
        let mut bone_lengths = Vec::with_capacity(d.joints.len() - 1);
        for w in positions.windows(2) {
            let dx = w[1][0] - w[0][0];
            let dy = w[1][1] - w[0][1];
            let dz = w[1][2] - w[0][2];
            let len = (dx * dx + dy * dy + dz * dz).sqrt();
            if len < 1e-6 {
                return Err(format!(
                    "{source}: [[ik]] {:?}: zero-length bone between joints {:?} and {:?} (same authored position) — joints must be spaced apart",
                    d.name,
                    d.joints[bone_lengths.len()],
                    d.joints[bone_lengths.len() + 1]
                ));
            }
            bone_lengths.push(len);
        }
        let (target, target_entity) = match (&d.target, &d.target_entity) {
            (Some(t), None) => {
                let v = [t[0].0, t[1].0, t[2].0];
                if v.iter().any(|c| !c.is_finite()) {
                    return Err(format!(
                        "{source}: [[ik]] {:?}: target components must be finite, got {v:?}",
                        d.name
                    ));
                }
                (Some(v), None)
            }
            (None, Some(name)) => {
                if !entities.iter().any(|e| &e.name == name) {
                    return Err(format!(
                        "{source}: [[ik]] {:?}: target_entity {name:?} is not a declared entity",
                        d.name
                    ));
                }
                if d.joints.iter().any(|j| j == name) {
                    return Err(format!(
                        "{source}: [[ik]] {:?}: target_entity {name:?} is one of the chain's own joints — the target must be a separate entity",
                        d.name
                    ));
                }
                (None, Some(name.clone()))
            }
            (Some(_), Some(_)) => {
                return Err(format!(
                    "{source}: [[ik]] {:?}: give exactly one of `target` / `target_entity`, not both",
                    d.name
                ));
            }
            (None, None) => {
                return Err(format!(
                    "{source}: [[ik]] {:?}: give exactly one of `target = [x, y, z]` / `target_entity = \"...\"` — a chain with no target solves nowhere",
                    d.name
                ));
            }
        };
        let iterations = match kind {
            IkKind::TwoBone => {
                if let Some(n) = d.iterations {
                    return Err(format!(
                        "{source}: [[ik]] {:?} (two-bone): `iterations = {n}` is meaningless — the two-bone solve is closed-form, there is nothing to iterate; remove the key",
                        d.name
                    ));
                }
                0
            }
            IkKind::Fabrik => {
                let n = d.iterations.unwrap_or(10);
                if !(1..=64).contains(&n) {
                    return Err(format!(
                        "{source}: [[ik]] {:?} (fabrik): iterations must be in 1..=64, got {n} (the count is pinned in the scene — convergence depends on it)",
                        d.name
                    ));
                }
                n
            }
        };
        // `epsilon` is a FABRIK knob and `pole` is a two-bone knob:
        // the closed-form two-bone solve has nothing to converge
        // toward, and FABRIK has no bend direction. Either key on
        // the wrong kind would be silently ignored — the loop-8 rule
        // says hard-error instead (same as `iterations` on two-bone
        // above).
        if kind == IkKind::TwoBone {
            if let Some(e) = d.epsilon {
                return Err(format!(
                    "{source}: [[ik]] {:?} (two-bone): `epsilon = {}` is meaningless — the two-bone solve is closed-form, there is nothing to converge toward; remove the key",
                    d.name,
                    e.0
                ));
            }
        }
        if kind == IkKind::Fabrik {
            if let Some(p) = d.pole {
                return Err(format!(
                    "{source}: [[ik]] {:?} (fabrik): `pole = [{}, {}, {}]` is meaningless — FABRIK has no bend direction; remove the key",
                    d.name,
                    p[0].0,
                    p[1].0,
                    p[2].0
                ));
            }
        }
        let epsilon = d.epsilon.map(|v| v.0).unwrap_or(0.001);
        if !epsilon.is_finite() || epsilon <= 0.0 || epsilon >= 1.0 {
            return Err(format!(
                "{source}: [[ik]] {:?}: epsilon must be finite and in (0, 1), got {epsilon}",
                d.name
            ));
        }
        let pole_raw = d.pole.map(|p| [p[0].0, p[1].0, p[2].0]).unwrap_or([0.0, 0.0, 1.0]);
        if pole_raw.iter().any(|c| !c.is_finite()) {
            return Err(format!(
                "{source}: [[ik]] {:?}: pole components must be finite, got {pole_raw:?}",
                d.name
            ));
        }
        let pole_len =
            (pole_raw[0] * pole_raw[0] + pole_raw[1] * pole_raw[1] + pole_raw[2] * pole_raw[2])
                .sqrt();
        if pole_len < 1e-6 {
            return Err(format!(
                "{source}: [[ik]] {:?}: pole must be non-zero, got {pole_raw:?}",
                d.name
            ));
        }
        let pole = [
            pole_raw[0] / pole_len,
            pole_raw[1] / pole_len,
            pole_raw[2] / pole_len,
        ];
        // Tracks on non-root joints would be overwritten by IK.
        for (i, joint) in d.joints.iter().enumerate().skip(1) {
            if let Some(track) = timeline.tracks.iter().find(|t| &t.target == joint) {
                return Err(format!(
                    "{source}: [[ik]] {:?}: timeline track {:?} targets non-root joint {joint:?} (joint {i} of {}) — IK overwrites that joint's translation every frame, so the track would change nothing; move the track to the root joint {:?} or the target entity instead",
                    d.name,
                    track.name,
                    d.joints.len(),
                    d.joints[0]
                ));
            }
        }
        specs.push(IkSpec {
            name: d.name.clone(),
            kind,
            joints: d.joints.clone(),
            bone_lengths,
            rest: positions.clone(),
            target,
            target_entity,
            iterations,
            epsilon,
            pole,
        });
    }
    Ok(specs)
}

/// WP-E1: fold the `entity.<model>.clip.<clip>.weight | speed | time`
/// param tracks into their `[[animation]]` specs. Rules (hard errors):
/// * the (model, clip) pair must have an `[[animation]]` entry (the
///   track drives that entry);
/// * a weight track replaces the static `weight` and the envelope:
///   with `weight`, `fade_in` or `stop_frame` on the entry it errors;
/// * a speed track replaces the static `speed` (both = error) and is
///   integrated over the frames into the clip clock here, so the clip
///   time at frame N is a pure function of N;
/// * a time track (scrub) replaces the clock: `speed`, a speed track,
///   `time_offset` and `mode` on the entry are errors, and
///   `start_frame` only makes sense as the start of a fade-in.
pub(super) fn bind_clip_tracks(
    specs: &mut [AnimSpec],
    dtos: &[AnimationDto],
    params: &[crate::scene_file::params::ParamBinding],
    timeline: &Timeline,
    fps: Fps,
    duration_frames: u32,
    source: &str,
) -> Result<(), String> {
    use crate::scene_file::params::{ParamProp, ParamTarget};
    for b in params {
        let ParamTarget::Clip { model, clip } = &b.target else {
            continue;
        };
        let what = format!("{source}: track {:?} ({})", b.track, b.address);
        let Some(i) = specs.iter().position(|s| &s.target == model && &s.clip_name == clip) else {
            let entries: Vec<String> = specs
                .iter()
                .filter(|s| &s.target == model)
                .map(|s| s.clip_name.clone())
                .collect();
            return Err(format!(
                "{what}: no [[animation]] entry plays clip {clip:?} on model {model:?} — a clip track drives an entry; add [[animation]] target = {model:?}, clip = {clip:?} (entries on this model: {})",
                if entries.is_empty() { "(none)".to_string() } else { entries.join(", ") }
            ));
        };
        let d = &dtos[i];
        let track = timeline
            .track(&b.track)
            .expect("param binding names a timeline track")
            .clone();
        let spec = &mut specs[i];
        match b.prop {
            ParamProp::ClipWeight => {
                if d.weight.is_some() {
                    return Err(format!("{what}: the [[animation]] entry also gives a static weight — one driver per weight; remove `weight` from the entry"));
                }
                if spec.window.is_some() {
                    return Err(format!("{what}: the [[animation]] entry also has fade_in / stop_frame, which shape the same weight — use the weight track or the fade keys, not both"));
                }
                spec.weight_track = Some(track);
            }
            ParamProp::ClipSpeed => {
                if d.speed.is_some() {
                    return Err(format!("{what}: the [[animation]] entry also gives a static speed — one driver per speed; remove `speed` from the entry"));
                }
                if spec.time_track.is_some() {
                    return Err(format!("{what}: the clip is scrubbed by a time track, which replaces the clock — a speed track would do nothing; remove one of them"));
                }
                spec.speed_clock = Some(std::sync::Arc::new(crate::animation::integrate_speed(
                    &track,
                    spec.start_frame,
                    duration_frames,
                    fps,
                )));
            }
            ParamProp::ClipTime => {
                if spec.speed_clock.is_some() {
                    return Err(format!("{what}: the clip also has a speed track — a time track replaces the clock, so the speed track would do nothing; remove one of them"));
                }
                for (key, given) in [
                    ("speed", d.speed.is_some()),
                    ("time_offset", d.time_offset.is_some()),
                    ("mode", d.mode.is_some()),
                ] {
                    if given {
                        return Err(format!("{what}: a time track gives the clip time directly, so `{key}` on the [[animation]] entry would do nothing; remove it"));
                    }
                }
                if d.start_frame.is_some() && spec.window.is_none() {
                    return Err(format!("{what}: a time track gives the clip time directly, so `start_frame` would do nothing (it only starts a fade_in for a scrubbed clip); remove it or add fade_in"));
                }
                spec.time_track = Some(track);
            }
            _ => {}
        }
    }
    Ok(())
}

/// WP-E: the run-time plan (pose tracks, rest-pose resets, node
/// attachments) and the `morph_mode` / `bone_mode` inert-key rule.
pub(super) fn build_character_plan(
    models: &[GltfModelEntity],
    entities: &[SceneEntity],
    bone_parented: &std::collections::HashSet<String>,
    specs: &[AnimSpec],
    params: &[crate::scene_file::params::ParamBinding],
    timeline: &Timeline,
    source: &str,
) -> Result<crate::rig::CharacterPlan, String> {
    use crate::rig::{AttachChild, Attachment, BoneProp, BoneTrack, ModelRigPlan, MorphTrack};
    use crate::scene_file::params::{ParamProp, ParamTarget};
    let mut plan = crate::rig::CharacterPlan::default();
    for m in models {
        let mut p = ModelRigPlan {
            model: m.name.clone(),
            bone_add: m.bone_add.unwrap_or(false),
            morph_add: m.morph_add.unwrap_or(false),
            ..Default::default()
        };
        for b in params {
            let track = || timeline.track(&b.track).expect("param binding names a timeline track").clone();
            match &b.target {
                ParamTarget::Bone { model, node } if *model == m.name => {
                    let prop = match b.prop {
                        ParamProp::BoneRotation => BoneProp::Rotation,
                        ParamProp::BoneTranslation => BoneProp::Translation,
                        _ => BoneProp::Scale,
                    };
                    p.bone_tracks.push(BoneTrack { node: node.clone(), prop, track: track() });
                }
                ParamTarget::Morph { model, targets } if *model == m.name => {
                    for (node, index) in targets {
                        p.morph_tracks.push(MorphTrack { node: node.clone(), index: *index, track: track() });
                    }
                }
                _ => {}
            }
        }
        // WP-G: a mode declared in an included fragment describes the
        // shared model; a scene that includes it without animating that
        // model is not writing a dead key, so the rule applies only to
        // modes written in the root scene file.
        if m.bone_add.is_some() && p.bone_tracks.is_empty() && !m.modes_from_fragment {
            return Err(format!(
                "{source}: entity {:?}: bone_mode is set but no param track addresses entity.{}.bone.<node>.* — the key would do nothing; remove it or add a bone track",
                m.name, m.name
            ));
        }
        if m.morph_add.is_some() && p.morph_tracks.is_empty() && !m.modes_from_fragment {
            return Err(format!(
                "{source}: entity {:?}: morph_mode is set but no param track addresses entity.{}.morph.<target> — the key would do nothing; remove it or add a morph track",
                m.name, m.name
            ));
        }
        // Frame N must not see values left by frame N - 1: varying clip
        // weights, and "add" tracks, need the rest pose restored first.
        p.reset = specs.iter().any(|s| s.target == m.name && s.weight_varies())
            || (p.bone_add && !p.bone_tracks.is_empty())
            || (p.morph_add && !p.morph_tracks.is_empty());
        if p.reset || !p.bone_tracks.is_empty() || !p.morph_tracks.is_empty() {
            plan.models.push(p);
        }
    }
    for e in entities.iter().filter(|e| bone_parented.contains(&e.name)) {
        let p = e.parent.as_deref().expect("bone-parented entities have a parent");
        let (m, node) = crate::scene_file::hierarchy::split_node_parent(p, models).expect("validated by check_parents");
        plan.attachments.push(Attachment { child: AttachChild::Shape(e.name.clone()), model: m.name.clone(), node: node.to_string() });
    }
    for c in models.iter().filter(|m| m.parent.is_some()) {
        let p = c.parent.as_deref().expect("filtered");
        let (m, node) = crate::scene_file::hierarchy::split_node_parent(p, models).expect("validated by check_parents");
        plan.attachments.push(Attachment { child: AttachChild::Model(c.name.clone()), model: m.name.clone(), node: node.to_string() });
    }
    Ok(plan)
}
