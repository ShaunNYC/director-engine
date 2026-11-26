use super::*;

/// The `[entity.gameplay]` subtable (loop 12, ui-state): per-entity
/// gameplay state. The only key in loop 12 is `health` (max health;
/// current starts at max). An empty table is a hard error — it would
/// be a silent no-op — as is any unknown key.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct EntityGameplayDto {
    #[serde(default)]
    pub(super) health: Option<FlexF32>,
}

/// The `[gameplay]` table (loop 12, ui-state): scripted damage
/// (`[[gameplay.damage]]`), trigger zones (`[[gameplay.trigger]]`),
/// state machines (`[[gameplay.state-machine]]`). Unknown keys are a
/// hard error (`deny_unknown_fields`).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct GameplayDto {
    #[serde(default)]
    damage: Vec<DamageDto>,
    #[serde(default)]
    trigger: Vec<TriggerDto>,
    #[serde(default, rename = "state-machine")]
    state_machine: Vec<StateMachineDto>,
}

/// One `[[gameplay.damage]]` entry: at tick `tick`, entity `target`
/// loses `amount` health. `tick` must be < `duration_frames`;
/// `target` must be an entity with `[entity.gameplay] health`;
/// `amount` must be finite and > 0.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct DamageDto {
    tick: u32,
    target: String,
    amount: FlexF32,
}

/// One `[[gameplay.trigger]]` entry: a named zone tested against the
/// `Transform` of entity `target` every tick. `shape` is `aabb`
/// (needs `size = [x, y, z]`, full extents, each > 0) or `sphere`
/// (needs `radius > 0`). `center` defaults to the origin.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct TriggerDto {
    name: String,
    shape: String,
    #[serde(default)]
    center: Option<[FlexF32; 3]>,
    #[serde(default)]
    size: Option<[FlexF32; 3]>,
    #[serde(default)]
    radius: Option<FlexF32>,
    target: String,
}

/// One `[[gameplay.state-machine]]` entry: the transition table for
/// one entity. `initial` is the starting state; `transition` is the
/// (event, from-state) → to-state vocabulary. `on` must be
/// `damaged`, `died`, `enter:<zone>` or `exit:<zone>` for a declared
/// zone; a duplicate (`on`, `from`) pair is a hard error.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct StateMachineDto {
    entity: String,
    initial: String,
    #[serde(default)]
    transition: Vec<TransitionDto>,
}

/// One `[[gameplay.state-machine.transition]]` entry.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct TransitionDto {
    on: String,
    from: String,
    to: String,
}

/// The `[hud]` table (loop 12, ui-state): text elements
/// (`[[hud.text]]`), health bars (`[[hud.bar]]`), windowed-only
/// buttons (`[[hud.button]]`). `enabled = false` makes the whole
/// table inert (no HUD spawned). Unknown keys are a hard error.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct HudDto {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    text: Vec<HudTextDto>,
    #[serde(default)]
    bar: Vec<HudBarDto>,
    #[serde(default)]
    button: Vec<HudButtonDto>,
}

/// One `[[hud.text]]` entry: a template rendered every frame from
/// game state. Placeholders: `{health:<entity>}`,
/// `{max_health:<entity>}`, `{state:<entity>}`, `{tick}`.
/// `position` is pixels from the top-left corner.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct HudTextDto {
    id: String,
    template: String,
    position: [FlexF32; 2],
    font_size: FlexF32,
    color: [u8; 3],
}

/// One `[[hud.bar]]` entry: a health bar for `entity` (which must
/// have `[entity.gameplay] health`). `size` is [width, height] in
/// pixels; the fill width is the health fraction of the full width.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct HudBarDto {
    id: String,
    entity: String,
    position: [FlexF32; 2],
    size: [FlexF32; 2],
    color: [u8; 3],
    background: [u8; 3],
}

/// One `[[hud.button]]` entry: a windowed-only interactive button.
/// Parsed + validated, but NEVER spawned by `director render` —
/// buttons consume live input and can never be pinned (see
/// `gameplay::spawn_interactive_hud`, team 1's `director run`).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct HudButtonDto {
    id: String,
    label: String,
    position: [FlexF32; 2],
    size: [FlexF32; 2],
}

/// Resolve the `[gameplay]` table (loop 12, ui-state) into the
/// runtime config. Every cross-reference is checked here, at parse
/// time, with a hard error naming the bad value — a damage entry for
/// an entity without health, a trigger for an unknown entity, or a
/// transition on an unknown event would otherwise be a silent no-op
/// at runtime (the loop-8 lesson).
pub(super) fn resolve_gameplay(
    dto: &GameplayDto,
    entity_names: &HashSet<String>,
    health_entities: &HashSet<String>,
    duration_frames: u32,
    source: &str,
) -> Result<crate::gameplay::GameplayConfig, String> {
    use crate::gameplay::{DamageDef, GameplayConfig, StateMachineDef, TransitionDef, TriggerDef, TriggerShape};
    let mut damage = Vec::new();
    for d in &dto.damage {
        if d.tick >= duration_frames {
            return Err(format!(
                "{source}: [gameplay.damage] for {:?}: tick {} is outside the scene (duration_frames = {}) — damage must land on a rendered tick",
                d.target, d.tick, duration_frames
            ));
        }
        if !health_entities.contains(&d.target) {
            if !entity_names.contains(&d.target) {
                return Err(format!(
                    "{source}: [gameplay.damage] targets unknown entity {:?} — no [[entity]] with that name exists",
                    d.target
                ));
            }
            return Err(format!(
                "{source}: [gameplay.damage] targets {:?}, which has no [entity.gameplay] health — damage needs a health pool to subtract from; add `[entity.gameplay] health = ...` to that entity",
                d.target
            ));
        }
        if !d.amount.0.is_finite() || d.amount.0 <= 0.0 {
            return Err(format!(
                "{source}: [gameplay.damage] for {:?}: amount must be finite and > 0, got {}",
                d.target, d.amount.0
            ));
        }
        damage.push(DamageDef {
            tick: d.tick,
            target: d.target.clone(),
            amount: d.amount.0,
        });
    }
    let mut triggers = Vec::new();
    let mut zone_names: HashSet<String> = HashSet::new();
    for z in &dto.trigger {
        if z.name.is_empty() {
            return Err(format!("{source}: [gameplay.trigger] has an empty name — zone names must be non-empty (transitions refer to them as enter:<name> / exit:<name>)"));
        }
        if !zone_names.insert(z.name.clone()) {
            return Err(format!(
                "{source}: [gameplay.trigger] name {:?} is declared twice — zone names must be unique",
                z.name
            ));
        }
        let shape = match z.shape.as_str() {
            "aabb" => TriggerShape::Aabb,
            "sphere" => TriggerShape::Sphere,
            other => {
                return Err(format!(
                    "{source}: [gameplay.trigger] {:?}: shape must be \"aabb\" or \"sphere\", got {other:?}",
                    z.name
                ));
            }
        };
        let center = z
            .center
            .map(|c| [c[0].0, c[1].0, c[2].0])
            .unwrap_or([0.0, 0.0, 0.0]);
        if center.iter().any(|v| !v.is_finite()) {
            return Err(format!(
                "{source}: [gameplay.trigger] {:?}: center values must be finite, got {:?}",
                z.name, center
            ));
        }
        let (size, radius) = match shape {
            TriggerShape::Aabb => {
                if z.radius.is_some() {
                    return Err(format!(
                        "{source}: [gameplay.trigger] {:?}: shape is \"aabb\" but `radius` is set — an AABB takes `size`, not `radius`; remove the radius",
                        z.name
                    ));
                }
                let Some(s) = z.size else {
                    return Err(format!(
                        "{source}: [gameplay.trigger] {:?}: shape is \"aabb\" but `size` is missing — an AABB needs size = [x, y, z] (full extents, each > 0)",
                        z.name
                    ));
                };
                let size = [s[0].0, s[1].0, s[2].0];
                if size.iter().any(|v| !v.is_finite() || *v <= 0.0) {
                    return Err(format!(
                        "{source}: [gameplay.trigger] {:?}: size values must be finite and > 0, got {:?}",
                        z.name, size
                    ));
                }
                (Some(size), None)
            }
            TriggerShape::Sphere => {
                if z.size.is_some() {
                    return Err(format!(
                        "{source}: [gameplay.trigger] {:?}: shape is \"sphere\" but `size` is set — a sphere takes `radius`, not `size`; remove the size",
                        z.name
                    ));
                }
                let Some(r) = z.radius else {
                    return Err(format!(
                        "{source}: [gameplay.trigger] {:?}: shape is \"sphere\" but `radius` is missing — a sphere needs radius > 0",
                        z.name
                    ));
                };
                if !r.0.is_finite() || r.0 <= 0.0 {
                    return Err(format!(
                        "{source}: [gameplay.trigger] {:?}: radius must be finite and > 0, got {}",
                        z.name, r.0
                    ));
                }
                (None, Some(r.0))
            }
        };
        if !entity_names.contains(&z.target) {
            return Err(format!(
                "{source}: [gameplay.trigger] {:?} targets unknown entity {:?} — no [[entity]] with that name exists (triggers test the target's Transform, so the target must be a spawned entity)",
                z.name, z.target
            ));
        }
        triggers.push(TriggerDef {
            name: z.name.clone(),
            shape,
            center,
            size,
            radius,
            target: z.target.clone(),
        });
    }
    let mut machines = Vec::new();
    for m in &dto.state_machine {
        if !entity_names.contains(&m.entity) {
            return Err(format!(
                "{source}: [gameplay.state-machine] for unknown entity {:?} — no [[entity]] with that name exists",
                m.entity
            ));
        }
        if m.initial.is_empty() {
            return Err(format!(
                "{source}: [gameplay.state-machine] for {:?}: initial state must be non-empty",
                m.entity
            ));
        }
        if m.transition.is_empty() {
            return Err(format!(
                "{source}: [gameplay.state-machine] for {:?}: no transitions declared — a machine with no transitions never changes state; remove the table or add a [[gameplay.state-machine.transition]]",
                m.entity
            ));
        }
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut transitions = Vec::new();
        for t in &m.transition {
            // The event vocabulary: damage / death, or zone enter/exit
            // for a DECLARED zone. Anything else can never fire.
            let valid_on = t.on == "damaged"
                || t.on == "died"
                || zone_names.iter().any(|z| {
                    t.on == format!("enter:{z}") || t.on == format!("exit:{z}")
                });
            if !valid_on {
                return Err(format!(
                    "{source}: [gameplay.state-machine] for {:?}: transition `on` must be \"damaged\", \"died\", or \"enter:<zone>\" / \"exit:<zone>\" for a declared zone, got {:?}",
                    m.entity, t.on
                ));
            }
            if t.from.is_empty() || t.to.is_empty() {
                return Err(format!(
                    "{source}: [gameplay.state-machine] for {:?}: transition on {:?} has an empty from/to state — states must be non-empty",
                    m.entity, t.on
                ));
            }
            if !seen.insert((t.on.clone(), t.from.clone())) {
                return Err(format!(
                    "{source}: [gameplay.state-machine] for {:?}: duplicate transition (on {:?}, from {:?}) — one (event, from-state) pair maps to exactly one to-state, or the transition is ambiguous",
                    m.entity, t.on, t.from
                ));
            }
            transitions.push(TransitionDef {
                on: t.on.clone(),
                from: t.from.clone(),
                to: t.to.clone(),
            });
        }
        machines.push(StateMachineDef {
            entity: m.entity.clone(),
            initial: m.initial.clone(),
            transitions,
        });
    }
    Ok(GameplayConfig {
        damage,
        triggers,
        machines,
    })
}

/// Resolve the `[hud]` table (loop 12, ui-state). `enabled = false`
/// resolves to `None` (inert is inert). Every cross-reference is
/// checked here: template placeholders, bar entities (must have
/// health), duplicate element ids.
pub(super) fn resolve_hud(
    dto: &HudDto,
    entity_names: &HashSet<String>,
    health_entities: &HashSet<String>,
    source: &str,
) -> Result<Option<crate::gameplay::HudConfig>, String> {
    use crate::gameplay::{HudBarDef, HudButtonDef, HudConfig, HudTextDef};
    if !dto.enabled {
        return Ok(None);
    }
    let mut ids: HashSet<String> = HashSet::new();
    let mut check_id = |id: &str, kind: &str| -> Result<(), String> {
        if id.is_empty() {
            return Err(format!(
                "{source}: [hud.{kind}] has an empty id — HUD element ids must be non-empty and unique"
            ));
        }
        if !ids.insert(id.to_string()) {
            return Err(format!(
                "{source}: [hud] id {:?} is declared twice — HUD element ids must be unique across text, bar and button elements",
                id
            ));
        }
        Ok(())
    };
    let mut texts = Vec::new();
    for t in &dto.text {
        check_id(&t.id, "text")?;
        crate::gameplay::validate_hud_template(&t.template, entity_names)
            .map_err(|e| format!("{source}: [hud.text] {:?}: {e}", t.id))?;
        let position = [t.position[0].0, t.position[1].0];
        if position.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(format!(
                "{source}: [hud.text] {:?}: position must be finite and >= 0 (pixels from the top-left corner), got {:?}",
                t.id, position
            ));
        }
        if !t.font_size.0.is_finite() || t.font_size.0 <= 0.0 {
            return Err(format!(
                "{source}: [hud.text] {:?}: font_size must be finite and > 0, got {}",
                t.id, t.font_size.0
            ));
        }
        texts.push(HudTextDef {
            id: t.id.clone(),
            template: t.template.clone(),
            position,
            font_size: t.font_size.0,
            color: t.color,
        });
    }
    let mut bars = Vec::new();
    for b in &dto.bar {
        check_id(&b.id, "bar")?;
        if !health_entities.contains(&b.entity) {
            if !entity_names.contains(&b.entity) {
                return Err(format!(
                    "{source}: [hud.bar] {:?} targets unknown entity {:?} — no [[entity]] with that name exists",
                    b.id, b.entity
                ));
            }
            return Err(format!(
                "{source}: [hud.bar] {:?} targets {:?}, which has no [entity.gameplay] health — a health bar needs a health pool to show; add `[entity.gameplay] health = ...` to that entity",
                b.id, b.entity
            ));
        }
        let position = [b.position[0].0, b.position[1].0];
        let size = [b.size[0].0, b.size[1].0];
        if position.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(format!(
                "{source}: [hud.bar] {:?}: position must be finite and >= 0, got {:?}",
                b.id, position
            ));
        }
        if size.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(format!(
                "{source}: [hud.bar] {:?}: size values must be finite and > 0, got {:?}",
                b.id, size
            ));
        }
        bars.push(HudBarDef {
            id: b.id.clone(),
            entity: b.entity.clone(),
            position,
            size,
            color: b.color,
            background: b.background,
        });
    }
    let mut buttons = Vec::new();
    for b in &dto.button {
        check_id(&b.id, "button")?;
        if b.label.is_empty() {
            return Err(format!(
                "{source}: [hud.button] {:?}: label must be non-empty",
                b.id
            ));
        }
        let position = [b.position[0].0, b.position[1].0];
        let size = [b.size[0].0, b.size[1].0];
        if position.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(format!(
                "{source}: [hud.button] {:?}: position must be finite and >= 0, got {:?}",
                b.id, position
            ));
        }
        if size.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(format!(
                "{source}: [hud.button] {:?}: size values must be finite and > 0, got {:?}",
                b.id, size
            ));
        }
        buttons.push(HudButtonDef {
            id: b.id.clone(),
            label: b.label.clone(),
            position,
            size,
        });
    }
    Ok(Some(HudConfig {
        enabled: true,
        texts,
        bars,
        buttons,
    }))
}
