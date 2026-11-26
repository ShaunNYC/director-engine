use super::*;

/// Loop 12 (§6): a shape template resolved for runtime spawning —
/// the mesh + transform + color a `spawn` action needs, with the
/// same size/color requirements as a shape `[[entity]]` (both
/// required; the material is always the flat-color default).
#[derive(Clone, Debug)]
pub struct SpawnTemplate {
    pub shape: Shape,
    pub size: Vec<f32>,
    pub color: [u8; 3],
    pub scale: [f32; 3],
    pub rotation_euler_deg: [f32; 3],
    pub outline: Option<bool>,
}

/// Loop 12 (§6): comparison operators for `state_value` conditions.
pub const VALID_COMPARE_OPS: &str = "==, !=, <, <=, >, >=";

/// Loop 12 (§6): zone condition edges.
pub const VALID_ZONE_EDGES: &str = "enter, exit";

/// Loop 12 (§6): the `[state]` table — initial gameplay state values.
/// Keys are state names; values must be finite. Behaviours read and
/// mutate these at runtime (`set_state` / `set_state_random`).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct StateDto {
    #[serde(default)]
    pub(super) values: BTreeMap<String, FlexF32>,
}

/// Loop 12 (§6): one `[[behaviour]]` table — a named trigger
/// condition plus an action list, evaluated in file order in
/// `FixedUpdate`. The condition is an inline table tagged by `type`.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct BehaviourDto {
    name: String,
    condition: BehaviourConditionDto,
    #[serde(default)]
    action: Vec<BehaviourActionDto>,
}

/// Loop 12 (§6): behaviour condition vocabulary. Exactly the four
/// kinds the spike verdict allows; anything else is a parse-time
/// error naming this list.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum BehaviourConditionDto {
    /// `state_value`: `{ state = "health", op = "<", value = 50.0 }`.
    StateValue {
        state: String,
        #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_COMPARE_OPS))))]
        op: String,
        value: FlexF32,
    },
    /// `zone`: `{ zone = "gate", on = "enter" }` — fires on the
    /// enter/exit TRANSITION of the named zone, not while inside.
    Zone {
        zone: String,
        #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_ZONE_EDGES))))]
        on: String,
    },
    /// `timer`: exactly one of `at` (fires once, at that tick) or
    /// `every` (fires every N ticks). `at` must be >= 1: tick 0 is
    /// the setup tick and behaviours never evaluate there.
    Timer {
        #[serde(default)]
        at: Option<u32>,
        #[serde(default)]
        every: Option<u32>,
    },
    /// `input_event`: `{ key = "Space", action = "press" }`,
    /// `{ axis = "move_x" }` (fires while the axis is outside the
    /// dead zone), `{ button = "Left", action = "press" }`, or the
    /// loop-13 gamepad spellings `{ gamepad_button = "South",
    /// action = "press" }` / `{ gamepad_axis =
    /// "gamepad:LeftStickX" }` (fires while the named gamepad axis
    /// is outside the dead zone).
    InputEvent {
        #[serde(default)]
        #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = VALID_KEY_NAMES)))]
        key: Option<String>,
        #[serde(default)]
        #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("anyOf" = crate::scene_file::declared_or_gamepad_axis())))]
        axis: Option<String>,
        #[serde(default)]
        #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_MOUSE_BUTTONS))))]
        button: Option<String>,
        #[serde(default)]
        #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PRESS_ACTIONS))))]
        action: Option<String>,
        #[serde(default)]
        #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = VALID_GAMEPAD_BUTTONS)))]
        gamepad_button: Option<String>,
        #[serde(default)]
        #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::gamepad_axis_names())))]
        gamepad_axis: Option<String>,
    },
}

/// Loop 12 (§6): behaviour action vocabulary. Exactly the eight
/// actions the spike verdict allows; anything else is a parse-time
/// error naming this list. If a behaviour needs a loop or a variable,
/// that is out of scope — say so, do not build it.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum BehaviourActionDto {
    /// Set a declared state value: `{ state = "gate", value = 1.0 }`.
    SetState { state: String, value: FlexF32 },
    /// Set a declared state value to a seeded random draw in
    /// `[min, max]`: the ONLY action that consumes the scene seed.
    SetStateRandom {
        state: String,
        min: FlexF32,
        max: FlexF32,
    },
    /// Override a timeline track's sampled value from now on:
    /// `{ track = "cube_translation", value = [1.0, 0.5, 0.0] }`
    /// (Vec3) or `{ track = "key_light_intensity", value = 900.0 }`
    /// (scalar). The value variant must match the track's kind.
    SetTrackValue { track: String, value: ValueDto },
    /// Spawn an entity from a template:
    /// `{ template = "crate", name = "crate-2", position = [2.0, 0.5, 0.0] }`.
    /// The spawned entity appears in the SAME frame as the tick that
    /// fires it (the `Commands` flush lands after `FixedMain`, before
    /// the frame capture — loop 13, A2 corrected the loop-12 "NEXT
    /// tick" note, which a no-spawn control render disproved).
    Spawn {
        template: String,
        name: String,
        position: [FlexF32; 3],
    },
    /// Despawn a named entity: `{ entity = "crate-2" }`.
    Despawn { entity: String },
    /// Append to the deterministic audio trigger log (the trigger is
    /// what is pinned; playback is team 4's windowed work):
    /// `{ clip = "jump", volume = 0.8, pan = 0.0 }`.
    FireAudio {
        clip: String,
        #[serde(default)]
        volume: Option<FlexF32>,
        #[serde(default)]
        pan: Option<FlexF32>,
    },
    /// Append a named event to the event log / state trace:
    /// `{ event = "gate_opened" }`.
    EmitEvent { event: String },
}

/// Loop 12 (§6): one `[[zone]]` table — a trigger zone. Exactly one
/// of `size` (AABB full extents, centred on `center`) or `radius`
/// (sphere) must be present. `entity` names the entity whose position
/// is tested (default: the `[input]` player; an error when neither
/// exists — a zone that tests nothing is a silent no-op).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ZoneDto {
    name: String,
    #[serde(default)]
    entity: Option<String>,
    center: [FlexF32; 3],
    #[serde(default)]
    size: Option<[FlexF32; 3]>,
    #[serde(default)]
    radius: Option<FlexF32>,
}

/// Loop 12 (§6): a comparison operator for `state_value` conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CompareOp {
    pub fn apply(self, a: f32, b: f32) -> bool {
        match self {
            CompareOp::Eq => a == b,
            CompareOp::Ne => a != b,
            CompareOp::Lt => a < b,
            CompareOp::Le => a <= b,
            CompareOp::Gt => a > b,
            CompareOp::Ge => a >= b,
        }
    }
}

/// Loop 12 (§6): which zone transition a condition fires on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneEdge {
    Enter,
    Exit,
}

/// Loop 12 (§6): the input half of an `input_event` condition.
#[derive(Clone, Debug, PartialEq)]
pub enum InputCondition {
    Key { key: String, action: PressAction },
    Axis { axis: String },
    Button { button: String, action: PressAction },
    /// Loop 13 (wave): a gamepad button event.
    GamepadButton { button: String, action: PressAction },
    /// Loop 13 (wave): a gamepad axis held outside the dead zone.
    /// The axis is named `gamepad:<Axis>`, exactly as it appears
    /// in the input log.
    GamepadAxis { axis: String },
}

/// Loop 12 (§6): resolved behaviour condition.
#[derive(Clone, Debug, PartialEq)]
pub enum BehaviourCondition {
    StateValue {
        state: String,
        op: CompareOp,
        value: f32,
    },
    Zone {
        zone: String,
        on: ZoneEdge,
    },
    Timer {
        at: Option<u32>,
        every: Option<u32>,
    },
    InputEvent(InputCondition),
}

/// Loop 12 (§6): resolved behaviour action.
#[derive(Clone, Debug, PartialEq)]
pub enum BehaviourAction {
    SetState { state: String, value: f32 },
    SetStateRandom { state: String, min: f32, max: f32 },
    SetTrackValue {
        track: String,
        value: TrackValue,
    },
    Spawn {
        template: String,
        name: String,
        position: [f32; 3],
    },
    Despawn { entity: String },
    FireAudio {
        clip: String,
        volume: f32,
        pan: f32,
    },
    EmitEvent { event: String },
}

/// Loop 12 (§6): resolved behaviour (condition → actions).
#[derive(Clone, Debug)]
pub struct Behaviour {
    pub name: String,
    pub condition: BehaviourCondition,
    pub actions: Vec<BehaviourAction>,
}

/// Loop 12 (§6): resolved trigger zone.
#[derive(Clone, Debug)]
pub struct Zone {
    pub name: String,
    /// Entity whose position is tested.
    pub entity: String,
    pub center: [f32; 3],
    /// AABB full extents (`Some`) or sphere radius (`None` + `radius`).
    pub size: Option<[f32; 3]>,
    pub radius: Option<f32>,
}

/// Loop 12 (§6): build the runtime spawn-template map from the
/// merged `[[template]]` tables. A template is spawnable iff it is a
/// shape template (`shape` set, no `kind` / `model`): it needs `size`
/// (valid length for the shape) and `color` (both required for shape
/// entities, same rule) and must carry no `[entity.material]` (runtime
/// spawn uses the flat-color default material). Non-shape templates
/// are skipped silently HERE — the `spawn` validation rejects them
/// loudly by name (see `resolve_action`), so no spawn can ever
/// reference a template this map does not contain.
pub(super) fn build_spawn_templates(
    templates: &[TemplateDto],
    source: &str,
) -> Result<BTreeMap<String, SpawnTemplate>, String> {
    let mut out: BTreeMap<String, SpawnTemplate> = BTreeMap::new();
    for t in templates {
        let Some(shape_name) = &t.shape else {
            continue;
        };
        if t.kind.is_some() || t.model.is_some() {
            continue;
        }
        let shape = match shape_name.as_str() {
            "cube" => Shape::Cube,
            "sphere" => Shape::Sphere,
            "disc" => Shape::Disc,
            "plane" => Shape::Plane,
            // The newer shapes build their mesh at parse time from
            // [entity.geometry]; runtime spawn builds the four original
            // shapes only, so these templates are not spawnable (the
            // `spawn` check below names the rule).
            other if Shape::from_name(other).is_some() => continue,
            other => {
                return Err(format!(
                    "{source}: [[template]] {:?}: unknown shape {other:?}; valid shapes: {VALID_SHAPES}",
                    t.name
                ));
            }
        };
        let size = match &t.size {
            None => {
                return Err(format!(
                    "{source}: [[template]] {:?} (shape {:?}): size is required — a spawn template is a shape entity, and shape entities need size",
                    t.name, shape_name
                ));
            }
            Some(s) => s.iter().map(|v| v.0).collect::<Vec<f32>>(),
        };
        let (want, ok_len) = size_rule(shape, size.len());
        if !ok_len {
            return Err(format!(
                "{source}: [[template]] {:?} (shape {:?}): size needs {want}, got {:?}",
                t.name, shape_name, size
            ));
        }
        if size.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(format!(
                "{source}: [[template]] {:?} (shape {:?}): size values must be finite and > 0, got {:?}",
                t.name, shape_name, size
            ));
        }
        let color = match t.color {
            None => {
                return Err(format!(
                    "{source}: [[template]] {:?} (shape {:?}): color is required — a spawn template is a shape entity, and shape entities need color",
                    t.name, shape_name
                ));
            }
            Some(c) => c,
        };
        if t.material.is_some() {
            return Err(format!(
                "{source}: [[template]] {:?} (shape {:?}): [entity.material] is not supported on spawn templates — runtime spawn uses the flat-color default material; remove the [entity.material] table or do not spawn this template",
                t.name, shape_name
            ));
        }
        if t.outline == Some(true) && matches!(shape, Shape::Disc | Shape::Plane) {
            return Err(format!(
                "{source}: [[template]] {:?} (shape {:?}): `outline = true` is only valid on closed meshes (cube, sphere)",
                t.name, shape_name
            ));
        }
        let scale = t
            .scale
            .map(|s| [s[0].0, s[1].0, s[2].0])
            .unwrap_or([1.0, 1.0, 1.0]);
        if scale.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(format!(
                "{source}: [[template]] {:?}: scale values must be finite and > 0, got {scale:?}",
                t.name
            ));
        }
        let rotation = t
            .rotation
            .map(|r| [r[0].0, r[1].0, r[2].0])
            .unwrap_or([0.0, 0.0, 0.0]);
        if rotation.iter().any(|v| !v.is_finite()) {
            return Err(format!(
                "{source}: [[template]] {:?}: rotation values must be finite, got {rotation:?}",
                t.name
            ));
        }
        out.insert(
            t.name.clone(),
            SpawnTemplate {
                shape,
                size,
                color,
                scale,
                rotation_euler_deg: rotation,
                outline: t.outline,
            },
        );
    }
    Ok(out)
}

/// Loop 12 (§6): resolve the `[[zone]]` tables. Exactly one of
/// `size` / `radius`; the tested entity defaults to the `[input]`
/// player and must name an existing single entity.
pub(super) fn resolve_zones(
    zones: &[ZoneDto],
    entity_names: &[&str],
    entity_single: &dyn Fn(&str) -> bool,
    player: Option<&str>,
    source: &str,
) -> Result<Vec<Zone>, String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(zones.len());
    for z in zones {
        if !seen.insert(z.name.as_str()) {
            return Err(format!(
                "{source}: [[zone]] {:?} is defined twice — zone names must be unique",
                z.name
            ));
        }
        let entity = match &z.entity {
            Some(e) => e.clone(),
            None => match player {
                Some(p) => p.to_string(),
                None => {
                    return Err(format!(
                        "{source}: [[zone]] {:?} names no entity and the scene has no [input] player — set zone entity = \"...\" or declare an [input] player",
                        z.name
                    ));
                }
            },
        };
        if !entity_names.contains(&entity.as_str()) {
            return Err(format!(
                "{source}: [[zone]] {:?}: entity {entity:?} is not an entity in this scene; entities: {}",
                z.name,
                entity_names.join(", ")
            ));
        }
        if !entity_single(&entity) {
            return Err(format!(
                "{source}: [[zone]] {:?}: entity {entity:?} must be a single entity (count = 1) — an instanced entity has no one position to test",
                z.name
            ));
        }
        let (size, radius) = match (z.size, z.radius) {
            (Some(s), None) => {
                let s = [s[0].0, s[1].0, s[2].0];
                if s.iter().any(|v| !v.is_finite() || *v <= 0.0) {
                    return Err(format!(
                        "{source}: [[zone]] {:?}: size must be finite and > 0 on every axis, got {s:?}",
                        z.name
                    ));
                }
                (Some(s), None)
            }
            (None, Some(r)) => {
                let r = r.0;
                if !r.is_finite() || r <= 0.0 {
                    return Err(format!(
                        "{source}: [[zone]] {:?}: radius must be finite and > 0, got {r}",
                        z.name
                    ));
                }
                (None, Some(r))
            }
            (Some(_), Some(_)) => {
                return Err(format!(
                    "{source}: [[zone]] {:?}: exactly one of size (AABB) or radius (sphere) must be present, got both",
                    z.name
                ));
            }
            (None, None) => {
                return Err(format!(
                    "{source}: [[zone]] {:?}: exactly one of size (AABB) or radius (sphere) must be present, got neither",
                    z.name
                ));
            }
        };
        let center = [z.center[0].0, z.center[1].0, z.center[2].0];
        if center.iter().any(|v| !v.is_finite()) {
            return Err(format!(
                "{source}: [[zone]] {:?}: center must be finite, got {center:?}",
                z.name
            ));
        }
        out.push(Zone {
            name: z.name.clone(),
            entity,
            center,
            size,
            radius,
        });
    }
    Ok(out)
}

/// Loop 12 (§6): resolve the `[[behaviour]]` tables. Every reference
/// is checked at parse time: states must be declared in `[state]`,
/// zones must be declared, tracks must exist, templates must exist,
/// despawn targets must be entities. A behaviour with no actions is
/// a silent no-op and is rejected.
#[allow(clippy::too_many_arguments)]
/// (behaviour name, track name) of every `set_track_value` action, in
/// file order — `params` refuses one that names a `param` track (the
/// override path only knows the legacy track kinds).
pub(super) fn set_track_value_targets(behaviours: &[BehaviourDto]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for b in behaviours {
        for a in &b.action {
            if let BehaviourActionDto::SetTrackValue { track, .. } = a {
                out.push((b.name.clone(), track.clone()));
            }
        }
    }
    out
}

pub(super) fn resolve_behaviours(
    behaviours: &[BehaviourDto],
    state_names: &[&str],
    zone_names: &[&str],
    track_names: &[&str],
    track_is_scalar: &dyn Fn(&str) -> bool,
    template_names: &[&str],
    entity_names: &[&str],
    input_axes: &[String],
    seed: Option<u64>,
    source: &str,
) -> Result<Vec<Behaviour>, String> {
    let mut seen = std::collections::HashSet::new();
    // Loop 13 (A2): spawn names must be unique across the WHOLE scene
    // — authored entities (checked in `resolve_action`) AND every
    // other spawn action. Two spawns sharing a name would create two
    // entities with one `TimelineTarget`, and zone/behaviour lookups
    // would silently find only the first; the old code checked only
    // against authored entities, so the "must be unique" error text
    // was a promise the validation did not keep.
    let mut spawn_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(behaviours.len());
    for b in behaviours {
        if b.name.is_empty() {
            return Err(format!(
                "{source}: a [[behaviour]] has an empty name — behaviour names must be non-empty"
            ));
        }
        if !seen.insert(b.name.as_str()) {
            return Err(format!(
                "{source}: [[behaviour]] {:?} is defined twice — behaviour names must be unique",
                b.name
            ));
        }
        if b.action.is_empty() {
            return Err(format!(
                "{source}: [[behaviour]] {:?} has no actions — a behaviour with no actions can never do anything; add at least one [[behaviour.action]] or remove it",
                b.name
            ));
        }
        let condition = resolve_condition(&b.condition, state_names, zone_names, input_axes, source, &b.name)?;
        let mut actions = Vec::with_capacity(b.action.len());
        for a in &b.action {
            let resolved = resolve_action(
                a,
                state_names,
                track_names,
                track_is_scalar,
                template_names,
                entity_names,
                seed,
                source,
                &b.name,
            )?;
            if let BehaviourAction::Spawn { name, .. } = &resolved {
                if !spawn_names.insert(name.clone()) {
                    return Err(format!(
                        "{source}: [[behaviour]] {:?}: spawn name {name:?} is already used by another spawn action — spawn names must be unique across the whole scene (authored entities AND every other spawn); give this spawn a different name",
                        b.name
                    ));
                }
            }
            actions.push(resolved);
        }
        out.push(Behaviour {
            name: b.name.clone(),
            condition,
            actions,
        });
    }
    Ok(out)
}

fn resolve_condition(
    c: &BehaviourConditionDto,
    state_names: &[&str],
    zone_names: &[&str],
    input_axes: &[String],
    source: &str,
    behaviour: &str,
) -> Result<BehaviourCondition, String> {
    match c {
        BehaviourConditionDto::StateValue { state, op, value } => {
            if !state_names.contains(&state.as_str()) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: condition state {state:?} is not declared in [state] values; declared states: {}",
                    if state_names.is_empty() {
                        "(none)".to_string()
                    } else {
                        state_names.join(", ")
                    }
                ));
            }
            let op = match op.as_str() {
                "==" => CompareOp::Eq,
                "!=" => CompareOp::Ne,
                "<" => CompareOp::Lt,
                "<=" => CompareOp::Le,
                ">" => CompareOp::Gt,
                ">=" => CompareOp::Ge,
                other => {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: condition op must be one of {VALID_COMPARE_OPS}, got {other:?}"
                    ));
                }
            };
            let value = value.0;
            if !value.is_finite() {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: condition value must be finite, got {value}"
                ));
            }
            Ok(BehaviourCondition::StateValue {
                state: state.clone(),
                op,
                value,
            })
        }
        BehaviourConditionDto::Zone { zone, on } => {
            if !zone_names.contains(&zone.as_str()) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: condition zone {zone:?} is not a declared [[zone]]; declared zones: {}",
                    if zone_names.is_empty() {
                        "(none)".to_string()
                    } else {
                        zone_names.join(", ")
                    }
                ));
            }
            let on = match on.as_str() {
                "enter" => ZoneEdge::Enter,
                "exit" => ZoneEdge::Exit,
                other => {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: condition on must be one of {VALID_ZONE_EDGES}, got {other:?}"
                    ));
                }
            };
            Ok(BehaviourCondition::Zone {
                zone: zone.clone(),
                on,
            })
        }
        BehaviourConditionDto::Timer { at, every } => match (at, every) {
            (Some(at), None) => {
                if *at == 0 {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: timer at must be >= 1 (tick 0 is the setup tick — behaviours never evaluate there)"
                    ));
                }
                Ok(BehaviourCondition::Timer {
                    at: Some(*at),
                    every: None,
                })
            }
            (None, Some(every)) => {
                if *every == 0 {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: timer every must be >= 1, got 0"
                    ));
                }
                Ok(BehaviourCondition::Timer {
                    at: None,
                    every: Some(*every),
                })
            }
            (Some(_), Some(_)) => Err(format!(
                "{source}: [[behaviour]] {behaviour:?}: timer takes exactly one of at / every, got both"
            )),
            (None, None) => Err(format!(
                "{source}: [[behaviour]] {behaviour:?}: timer takes exactly one of at / every, got neither"
            )),
        },
        BehaviourConditionDto::InputEvent {
            key,
            axis,
            button,
            action,
            gamepad_button,
            gamepad_axis,
        } => {
            let mut present = 0;
            if key.is_some() {
                present += 1;
            }
            if axis.is_some() {
                present += 1;
            }
            if button.is_some() {
                present += 1;
            }
            if gamepad_button.is_some() {
                present += 1;
            }
            if gamepad_axis.is_some() {
                present += 1;
            }
            if present != 1 {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: input_event condition takes exactly one of key / axis / button / gamepad_button / gamepad_axis, got {present}"
                ));
            }
            if let Some(key) = key {
                if !VALID_KEY_NAMES.contains(&key.as_str()) {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: input_event key {key:?} is unknown; valid keys: {}",
                        VALID_KEY_NAMES.join(", ")
                    ));
                }
                let action = match action.as_deref() {
                    Some("press") => PressAction::Press,
                    Some("release") => PressAction::Release,
                    Some(other) => {
                        return Err(format!(
                            "{source}: [[behaviour]] {behaviour:?}: input_event action must be one of {VALID_PRESS_ACTIONS}, got {other:?}"
                        ));
                    }
                    None => {
                        return Err(format!(
                            "{source}: [[behaviour]] {behaviour:?}: input_event key condition requires action (one of {VALID_PRESS_ACTIONS})"
                        ));
                    }
                };
                return Ok(BehaviourCondition::InputEvent(InputCondition::Key {
                    key: key.clone(),
                    action,
                }));
            }
            if let Some(axis) = axis {
                if action.is_some() {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: input_event axis condition takes no action (it fires while the axis is outside the dead zone)"
                    ));
                }
                // Loop 13 (wave): a `gamepad:<Axis>` name is a
                // gamepad axis (no declaration needed); anything else
                // must be a declared `[input]` axis.
                if axis.starts_with("gamepad:") {
                    validate_gamepad_axis_name(
                        axis,
                        source,
                        &format!(
                            "[[behaviour]] {behaviour:?}: input_event axis"
                        ),
                    )?;
                } else if !input_axes.iter().any(|a| a == axis) {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: input_event axis {axis:?} is not declared in [input] axes; declared axes: {}",
                        if input_axes.is_empty() {
                            "(none)".to_string()
                        } else {
                            input_axes.join(", ")
                        }
                    ));
                }
                return Ok(BehaviourCondition::InputEvent(InputCondition::Axis {
                    axis: axis.clone(),
                }));
            }
            // Loop 13 (wave): a gamepad button condition, exactly
            // like the mouse-button condition below.
            if let Some(button) = gamepad_button {
                if !VALID_GAMEPAD_BUTTONS.contains(&button.as_str()) {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: input_event gamepad_button {button:?} is unknown; valid gamepad buttons: {}",
                        VALID_GAMEPAD_BUTTONS.join(", ")
                    ));
                }
                let action = match action.as_deref() {
                    Some("press") => PressAction::Press,
                    Some("release") => PressAction::Release,
                    Some(other) => {
                        return Err(format!(
                            "{source}: [[behaviour]] {behaviour:?}: input_event action must be one of {VALID_PRESS_ACTIONS}, got {other:?}"
                        ));
                    }
                    None => {
                        return Err(format!(
                            "{source}: [[behaviour]] {behaviour:?}: input_event gamepad_button condition requires action (one of {VALID_PRESS_ACTIONS})"
                        ));
                    }
                };
                return Ok(BehaviourCondition::InputEvent(
                    InputCondition::GamepadButton {
                        button: button.clone(),
                        action,
                    },
                ));
            }
            // Loop 13 (wave): a gamepad axis condition — the value
            // is the axis named `gamepad:<Axis>`, like the input log.
            if let Some(axis) = gamepad_axis {
                if action.is_some() {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: input_event gamepad_axis condition takes no action (it fires while the axis is outside the dead zone)"
                    ));
                }
                validate_gamepad_axis_name(
                    axis,
                    source,
                    &format!(
                        "[[behaviour]] {behaviour:?}: input_event gamepad_axis"
                    ),
                )?;
                return Ok(BehaviourCondition::InputEvent(
                    InputCondition::GamepadAxis {
                        axis: axis.clone(),
                    },
                ));
            }
            let button = button.as_ref().unwrap();
            if !VALID_MOUSE_BUTTONS.split(", ").any(|b| b == button) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: input_event button {button:?} is unknown; valid buttons: {VALID_MOUSE_BUTTONS}"
                ));
            }
            let action = match action.as_deref() {
                Some("press") => PressAction::Press,
                Some("release") => PressAction::Release,
                Some(other) => {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: input_event action must be one of {VALID_PRESS_ACTIONS}, got {other:?}"
                    ));
                }
                None => {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: input_event button condition requires action (one of {VALID_PRESS_ACTIONS})"
                    ));
                }
            };
            Ok(BehaviourCondition::InputEvent(InputCondition::Button {
                button: button.clone(),
                action,
            }))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_action(
    a: &BehaviourActionDto,
    state_names: &[&str],
    track_names: &[&str],
    track_is_scalar: &dyn Fn(&str) -> bool,
    template_names: &[&str],
    entity_names: &[&str],
    seed: Option<u64>,
    source: &str,
    behaviour: &str,
) -> Result<BehaviourAction, String> {
    match a {
        BehaviourActionDto::SetState { state, value } => {
            if !state_names.contains(&state.as_str()) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: set_state state {state:?} is not declared in [state] values; declared states: {}",
                    if state_names.is_empty() {
                        "(none)".to_string()
                    } else {
                        state_names.join(", ")
                    }
                ));
            }
            let value = value.0;
            if !value.is_finite() {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: set_state value must be finite, got {value}"
                ));
            }
            Ok(BehaviourAction::SetState {
                state: state.clone(),
                value,
            })
        }
        BehaviourActionDto::SetStateRandom { state, min, max } => {
            if seed.is_none() {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: set_state_random needs a declared seed — a random draw with no seed would be unseeded randomness; add `seed = <u64>` to the scene"
                ));
            }
            if !state_names.contains(&state.as_str()) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: set_state_random state {state:?} is not declared in [state] values; declared states: {}",
                    if state_names.is_empty() {
                        "(none)".to_string()
                    } else {
                        state_names.join(", ")
                    }
                ));
            }
            let (min, max) = (min.0, max.0);
            if !min.is_finite() || !max.is_finite() || min > max {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: set_state_random needs finite min <= max, got [{min}, {max}]"
                ));
            }
            Ok(BehaviourAction::SetStateRandom {
                state: state.clone(),
                min,
                max,
            })
        }
        BehaviourActionDto::SetTrackValue { track, value } => {
            if !track_names.contains(&track.as_str()) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: set_track_value track {track:?} does not exist; tracks: {}",
                    if track_names.is_empty() {
                        "(none)".to_string()
                    } else {
                        track_names.join(", ")
                    }
                ));
            }
            let value = match value {
                ValueDto::Vec3(v) => {
                    if track_is_scalar(track) {
                        return Err(format!(
                            "{source}: [[behaviour]] {behaviour:?}: set_track_value track {track:?} is a scalar track, but the value is a [x, y, z] vector — give a single number"
                        ));
                    }
                    TrackValue::Vec3(Vec3::new(v[0].0, v[1].0, v[2].0))
                }
                ValueDto::Scalar(v) => {
                    if !track_is_scalar(track) {
                        return Err(format!(
                            "{source}: [[behaviour]] {behaviour:?}: set_track_value track {track:?} is a Vec3 track, but the value is a single number — give [x, y, z]"
                        ));
                    }
                    TrackValue::Scalar(v.0)
                }
                ValueDto::Bool(b) => {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: set_track_value value {b} is a bool; set_track_value takes a number (scalar tracks) or [x, y, z] (Vec3 tracks)"
                    ));
                }
            };
            if let TrackValue::Vec3(v) = value {
                if !v.is_finite() {
                    return Err(format!(
                        "{source}: [[behaviour]] {behaviour:?}: set_track_value value must be finite, got {v:?}"
                    ));
                }
            }
            Ok(BehaviourAction::SetTrackValue {
                track: track.clone(),
                value,
            })
        }
        BehaviourActionDto::Spawn {
            template,
            name,
            position,
        } => {
            if !template_names.contains(&template.as_str()) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: spawn template {template:?} is not a spawnable [[template]] — only cube / sphere / disc / plane templates with size + color and no [entity.material] can be spawned at runtime; spawnable templates: {}",
                    if template_names.is_empty() {
                        "(none)".to_string()
                    } else {
                        template_names.join(", ")
                    }
                ));
            }
            if name.is_empty() {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: spawn name must be non-empty"
                ));
            }
            if entity_names.contains(&name.as_str()) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: spawn name {name:?} already names an entity in this scene — spawn names must be unique"
                ));
            }
            let position = [position[0].0, position[1].0, position[2].0];
            if position.iter().any(|v| !v.is_finite()) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: spawn position must be finite, got {position:?}"
                ));
            }
            Ok(BehaviourAction::Spawn {
                template: template.clone(),
                name: name.clone(),
                position,
            })
        }
        BehaviourActionDto::Despawn { entity } => {
            if !entity_names.contains(&entity.as_str()) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: despawn entity {entity:?} is not an entity in this scene; entities: {}",
                    entity_names.join(", ")
                ));
            }
            Ok(BehaviourAction::Despawn {
                entity: entity.clone(),
            })
        }
        BehaviourActionDto::FireAudio { clip, volume, pan } => {
            if clip.is_empty() {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: fire_audio clip must be non-empty"
                ));
            }
            let volume = volume.map(|f| f.0).unwrap_or(1.0);
            let pan = pan.map(|f| f.0).unwrap_or(0.0);
            if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: fire_audio volume must be in [0, 1], got {volume}"
                ));
            }
            if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: fire_audio pan must be in [-1, 1], got {pan}"
                ));
            }
            Ok(BehaviourAction::FireAudio {
                clip: clip.clone(),
                volume,
                pan,
            })
        }
        BehaviourActionDto::EmitEvent { event } => {
            if event.is_empty() {
                return Err(format!(
                    "{source}: [[behaviour]] {behaviour:?}: emit_event event must be non-empty"
                ));
            }
            Ok(BehaviourAction::EmitEvent {
                event: event.clone(),
            })
        }
    }
}
