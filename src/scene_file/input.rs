use super::*;

// ---------------------------------------------------------------------------
// Loop 12 (Team 1): input, behaviours, zones, templates, includes.
// ---------------------------------------------------------------------------

/// Loop 12 (§2): keyboard key names accepted in TOML `[input]` events
/// and `input_event` behaviour conditions. These are Bevy 0.20
/// `KeyCode` variant names (see `game::key_name_to_code`, which maps
/// every name here to a `KeyCode` — a unit test asserts the two stay
/// in sync). `Unidentified` is deliberately absent: a key the platform
/// cannot identify cannot be a deterministic input.
pub const VALID_KEY_NAMES: &[&str] = &[
    "Backquote", "Backslash", "BracketLeft", "BracketRight", "Comma", "Digit0", "Digit1",
    "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9", "Equal",
    "IntlBackslash", "IntlRo", "IntlYen", "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF",
    "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK", "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ",
    "KeyR", "KeyS", "KeyT", "KeyU", "KeyV", "KeyW", "KeyX", "KeyY", "KeyZ", "Minus", "Period",
    "Quote", "Semicolon", "Slash", "AltLeft", "AltRight", "Backspace", "CapsLock",
    "ContextMenu", "ControlLeft", "ControlRight", "Enter", "SuperLeft", "SuperRight",
    "ShiftLeft", "ShiftRight", "Space", "Tab", "Convert", "KanaMode", "Lang1", "Lang2",
    "Lang3", "Lang4", "Lang5", "NonConvert", "Delete", "End", "Help", "Home", "Insert",
    "PageDown", "PageUp", "ArrowDown", "ArrowLeft", "ArrowRight", "ArrowUp", "NumLock",
    "Numpad0", "Numpad1", "Numpad2", "Numpad3", "Numpad4", "Numpad5", "Numpad6", "Numpad7",
    "Numpad8", "Numpad9", "NumpadAdd", "NumpadBackspace", "NumpadClear", "NumpadClearEntry",
    "NumpadComma", "NumpadDecimal", "NumpadDivide", "NumpadEnter", "NumpadEqual",
    "NumpadHash", "NumpadMemoryAdd", "NumpadMemoryClear", "NumpadMemoryRecall",
    "NumpadMemoryStore", "NumpadMemorySubtract", "NumpadMultiply", "NumpadParenLeft",
    "NumpadParenRight", "NumpadStar", "NumpadSubtract", "Escape", "Fn", "FnLock",
];

/// Loop 12 (§2): mouse buttons accepted in TOML input events.
/// `Back` / `Forward` exist in Bevy but are not exposed: a scene that
/// needs them can say so in a future loop; the list stays small and
/// explicit on purpose.
pub const VALID_MOUSE_BUTTONS: &str = "Left, Right, Middle";
/// Loop 12 (§2): gamepad buttons accepted in TOML input events
/// (Bevy 0.20 `GamepadButton` variant names).
pub const VALID_GAMEPAD_BUTTONS: &[&str] = &[
    "South", "East", "North", "West", "C", "Z", "LeftTrigger", "LeftTrigger2",
    "RightTrigger", "RightTrigger2", "Select", "Start", "Mode", "LeftThumb",
    "RightThumb", "DPadUp", "DPadDown", "DPadLeft", "DPadRight",
];
/// Loop 12 (§2): gamepad axes accepted in TOML input events
/// (Bevy 0.20 `GamepadAxis` standard variants; `Other(n)` is not
/// exposed — it is platform-dependent).
pub const VALID_GAMEPAD_AXES: &str =
    "LeftStickX, LeftStickY, LeftZ, RightStickX, RightStickY, RightZ";

/// Loop 12 (§2): axis-curve names for `[input] axis_curve`.
pub const VALID_AXIS_CURVES: &str = "linear, smoothstep";

/// Loop 12 (§2/§6): key/button press actions.
pub const VALID_PRESS_ACTIONS: &str = "press, release";

/// Loop 13 (wave): the `[character]` table — the kinematic
/// character controller (gameplay logic, not physics). Absent = no
/// controller (the parabola jump + axis-offset motion from loop 12
/// run instead). Root-only: a fragment may not set it (see
/// `FragmentDto` — scene-level tables belong in the root file).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct CharacterDto {
    /// Entity the controller drives (default: `[input]` player).
    #[serde(default)]
    player: Option<String>,
    /// Player AABB half extents (default [0.5, 0.5, 0.5]).
    #[serde(default)]
    half_extents: Option<[FlexF32; 3]>,
    /// Gravity in world units/s^2 downward (default 20.0).
    #[serde(default)]
    gravity: Option<FlexF32>,
}

/// Loop 12 (§2): the `[input]` table. Scalar parameters are declared
/// here; events are `[[input.event]]` tables. All scalars are
/// `Option` so an included file can contribute events only — a
/// fragment that sets a scalar parameter is a hard error (the root
/// scene owns the parameters; see `resolve_includes`).
#[derive(Deserialize, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct InputDto {
    #[serde(default)]
    pub(super) player: Option<String>,
    #[serde(default)]
    pub(super) move_speed: Option<FlexF32>,
    #[serde(default)]
    pub(super) jump_height: Option<FlexF32>,
    #[serde(default)]
    pub(super) jump_ticks: Option<u32>,
    /// Declared axis that drives the player along world X (see
    /// `move_z_axis`). Absent = no axis motion on that axis.
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("anyOf" = crate::scene_file::declared_or_gamepad_axis())))]
    pub(super) move_x_axis: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("anyOf" = crate::scene_file::declared_or_gamepad_axis())))]
    pub(super) move_z_axis: Option<String>,
    /// Key that triggers a jump (default "Space"). Must be a known
    /// key (see `VALID_KEY_NAMES`).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = VALID_KEY_NAMES)))]
    pub(super) jump_key: Option<String>,
    /// Loop 13 (wave): gamepad button that triggers a jump, exactly
    /// like `jump_key` (both the parabola jump and the controller
    /// jump). Must be a known gamepad button (see
    /// `VALID_GAMEPAD_BUTTONS`).
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = VALID_GAMEPAD_BUTTONS)))]
    jump_button: Option<String>,
    /// Loop 13 (wave): mouse-look — per-tick mouse-position deltas
    /// accumulate into camera yaw/pitch (see `game::apply_mouse_look`).
    /// Default false (no mouse events = no movement, bit-identical).
    #[serde(default)]
    mouse_look: Option<bool>,
    /// Loop 13 (wave): mouse-look sensitivity, degrees of yaw per
    /// 1.0 of normalized mouse delta (default 180.0). Pitch uses the
    /// same value.
    #[serde(default)]
    mouse_look_sensitivity: Option<FlexF32>,
    #[serde(default)]
    pub(super) dead_zone: Option<FlexF32>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_AXIS_CURVES))))]
    pub(super) axis_curve: Option<String>,
    #[serde(default)]
    pub(super) key_repeat: Option<bool>,
    #[serde(default)]
    pub(super) axes: Option<Vec<String>>,
    #[serde(default)]
    pub(super) event: Vec<InputEventDto>,
}

/// Loop 12 (§2): one `[[input.event]]` table — exactly ONE of
/// `key` / `button` / `axis` / `mouse` / `gamepad_button` /
/// `gamepad_axis` must be present. `action` (press/release) is
/// required for key/button/gamepad_button and forbidden for the rest;
/// `value` is required for axis/gamepad_axis and forbidden for the
/// rest. `tick` must be < `duration_frames` (same dead-authoring rule
/// as track keyframes).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct InputEventDto {
    tick: u32,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = VALID_KEY_NAMES)))]
    key: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_MOUSE_BUTTONS))))]
    button: Option<String>,
    #[serde(default)]
    axis: Option<String>,
    #[serde(default)]
    mouse: Option<[FlexF32; 2]>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = VALID_GAMEPAD_BUTTONS)))]
    gamepad_button: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_GAMEPAD_AXES))))]
    gamepad_axis: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_PRESS_ACTIONS))))]
    action: Option<String>,
    #[serde(default)]
    value: Option<FlexF32>,
}

// --- Resolved (runtime) loop-12 types -------------------------------------
// These are plain data (no Bevy types) so the game module can own the
// runtime resources built from them.

/// Loop 12 (§2): axis-curve shaping applied after the dead zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisCurve {
    Linear,
    Smoothstep,
}

/// Loop 12 (§2/§6): a press or a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PressAction {
    Press,
    Release,
}

/// Loop 12 (§2): one scripted input event — the runtime form of
/// `InputEventDto`, after validation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum InputEventKind {
    Key { key: String, action: PressAction },
    Button { button: String, action: PressAction },
    Axis { axis: String, value: f32 },
    /// Normalized mouse position (0..=1, 0..=1), never pixels.
    Mouse { x: f32, y: f32 },
    GamepadButton { button: String, action: PressAction },
    GamepadAxis { axis: String, value: f32 },
}

/// Loop 12 (§2): one scripted input event with its tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputEvent {
    pub tick: u32,
    pub kind: InputEventKind,
}

/// Loop 12 (§2): resolved `[input]` table.
#[derive(Clone, Debug, Resource)]
pub struct InputSettings {
    /// Entity the axis/jump motion drives (`None` = input exists
    /// only as behaviour conditions + log; no motion runs).
    pub player: Option<String>,
    /// Axis speed in world units per second (player only).
    pub move_speed: f32,
    /// Jump apex height in world units (player only).
    pub jump_height: f32,
    /// Jump duration in fixed ticks (player only).
    pub jump_ticks: u32,
    /// Declared axis driving the player along world X / Z
    /// (`None` = no motion on that axis).
    pub move_x_axis: Option<String>,
    pub move_z_axis: Option<String>,
    /// Key that triggers a jump (default "Space").
    pub jump_key: String,
    /// Loop 13 (wave): gamepad button that triggers a jump.
    pub jump_button: Option<String>,
    /// Loop 13 (wave): mouse-look enabled.
    pub mouse_look: bool,
    /// Loop 13 (wave): mouse-look sensitivity in degrees per 1.0
    /// of normalized mouse delta.
    pub mouse_look_sensitivity: f32,
    /// Dead zone: |axis| below this reads as 0. 0..=1.
    pub dead_zone: f32,
    /// Curve applied to axis values after the dead zone.
    pub axis_curve: AxisCurve,
    /// Live input only: re-emit a press event every tick a key is
    /// held. TOML events are explicit and ignore this.
    pub key_repeat: bool,
    /// Declared axis names (axis events must name one of these).
    pub axes: Vec<String>,
    /// Scripted events, stably sorted by tick.
    pub events: Vec<InputEvent>,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            player: None,
            move_speed: 2.0,
            jump_height: 1.0,
            jump_ticks: 12,
            move_x_axis: None,
            move_z_axis: None,
            jump_key: "Space".to_string(),
            jump_button: None,
            mouse_look: false,
            mouse_look_sensitivity: 180.0,
            dead_zone: 0.2,
            axis_curve: AxisCurve::Linear,
            key_repeat: false,
            axes: Vec::new(),
            events: Vec::new(),
        }
    }
}

/// Loop 13 (wave): the resolved `[character]` table — the kinematic
/// character controller. A resource; see `game::apply_character_controller`.
#[derive(Clone, Debug, Resource)]
pub struct CharacterSettings {
    /// Entity the controller drives.
    pub player: String,
    /// Player AABB half extents.
    pub half_extents: [f32; 3],
    /// Gravity in world units/s^2 downward.
    pub gravity: f32,
}

/// Loop 13 (wave): validate a `gamepad:<Axis>` name (the spelling a
/// motion axis or a behaviour condition uses to name a gamepad axis).
/// Returns the full name on success; errors name the valid axes.
pub(super) fn validate_gamepad_axis_name(name: &str, source: &str, what: &str) -> Result<(), String> {
    match name.strip_prefix("gamepad:") {
        Some(axis) if VALID_GAMEPAD_AXES.split(", ").any(|a| a == axis) => Ok(()),
        _ => Err(format!(
            "{source}: {what} {name:?} must be \"gamepad:<Axis>\" with <Axis> in {VALID_GAMEPAD_AXES}, got {name:?}"
        )),
    }
}

/// Loop 12 (§2): resolve the `[input]` table. Scalar defaults:
/// `move_speed` 2.0, `jump_height` 1.0, `jump_ticks` 12, `dead_zone`
/// 0.2, `axis_curve` linear, `key_repeat` false, `mouse_look`
/// false, `mouse_look_sensitivity` 180.0. Every event is validated
/// (exactly one input kind, known names, tick in range, axis
/// declared, mouse normalized) and the events come out stably
/// sorted by tick.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_input(
    input: &InputDto,
    duration_frames: u32,
    entity_names: &[&str],
    entity_single: &dyn Fn(&str) -> bool,
    source: &str,
) -> Result<InputSettings, String> {
    let mut settings = InputSettings::default();
    if let Some(player) = &input.player {
        if !entity_names.contains(&player.as_str()) {
            return Err(format!(
                "{source}: [input] player {player:?} is not an entity in this scene; entities: {}",
                entity_names.join(", ")
            ));
        }
        if !entity_single(player) {
            return Err(format!(
                "{source}: [input] player {player:?} must name a single entity (count = 1) — an instanced entity has no one transform to drive"
            ));
        }
        settings.player = Some(player.clone());
    }
    if let Some(v) = input.move_speed.map(|f| f.0) {
        if !v.is_finite() || v < 0.0 {
            return Err(format!(
                "{source}: [input] move_speed must be finite and >= 0, got {v}"
            ));
        }
        settings.move_speed = v;
    }
    if let Some(v) = input.jump_height.map(|f| f.0) {
        if !v.is_finite() || v < 0.0 {
            return Err(format!(
                "{source}: [input] jump_height must be finite and >= 0, got {v}"
            ));
        }
        settings.jump_height = v;
    }
    if let Some(v) = input.jump_ticks {
        if v == 0 {
            return Err(format!(
                "{source}: [input] jump_ticks must be >= 1, got 0"
            ));
        }
        settings.jump_ticks = v;
    }
    if let Some(v) = input.dead_zone.map(|f| f.0) {
        if !v.is_finite() || !(0.0..1.0).contains(&v) {
            return Err(format!(
                "{source}: [input] dead_zone must be finite and in [0, 1), got {v}"
            ));
        }
        settings.dead_zone = v;
    }
    if let Some(curve) = &input.axis_curve {
        settings.axis_curve = match curve.as_str() {
            "linear" => AxisCurve::Linear,
            "smoothstep" => AxisCurve::Smoothstep,
            other => {
                return Err(format!(
                    "{source}: [input] axis_curve must be one of {VALID_AXIS_CURVES}, got {other:?}"
                ));
            }
        };
    }
    if let Some(repeat) = input.key_repeat {
        settings.key_repeat = repeat;
    }
    if let Some(axes) = &input.axes {
        let mut seen = std::collections::HashSet::new();
        for a in axes {
            if a.is_empty() {
                return Err(format!(
                    "{source}: [input] axes must be non-empty names, got an empty string"
                ));
            }
            if !seen.insert(a.as_str()) {
                return Err(format!(
                    "{source}: [input] axis {a:?} is declared twice"
                ));
            }
        }
        settings.axes = axes.clone();
    }
    // Motion axes must name declared axes — or, loop 13 (wave), a
    // gamepad axis spelled `gamepad:<Axis>` (the name the gamepad
    // axis events are logged under; no declaration needed). (Checked
    // after `axes` so the declared list exists.)
    if let Some(axis) = &input.move_x_axis {
        if axis.starts_with("gamepad:") {
            validate_gamepad_axis_name(axis, source, "[input] move_x_axis")?;
        } else if !settings.axes.iter().any(|a| a == axis) {
            return Err(format!(
                "{source}: [input] move_x_axis {axis:?} is not a declared axis; declared axes: {}",
                if settings.axes.is_empty() {
                    "(none — declare them in [input] axes)".to_string()
                } else {
                    settings.axes.join(", ")
                }
            ));
        }
        settings.move_x_axis = Some(axis.clone());
    }
    if let Some(axis) = &input.move_z_axis {
        if axis.starts_with("gamepad:") {
            validate_gamepad_axis_name(axis, source, "[input] move_z_axis")?;
        } else if !settings.axes.iter().any(|a| a == axis) {
            return Err(format!(
                "{source}: [input] move_z_axis {axis:?} is not a declared axis; declared axes: {}",
                if settings.axes.is_empty() {
                    "(none — declare them in [input] axes)".to_string()
                } else {
                    settings.axes.join(", ")
                }
            ));
        }
        settings.move_z_axis = Some(axis.clone());
    }
    if let Some(key) = &input.jump_key {
        if !VALID_KEY_NAMES.contains(&key.as_str()) {
            return Err(format!(
                "{source}: [input] jump_key {key:?} is unknown; valid keys: {}",
                VALID_KEY_NAMES.join(", ")
            ));
        }
        settings.jump_key = key.clone();
    }
    // Loop 13 (wave): a gamepad button that jumps, exactly like
    // `jump_key`; and mouse-look (camera-only — it needs no player).
    if let Some(button) = &input.jump_button {
        if !VALID_GAMEPAD_BUTTONS.contains(&button.as_str()) {
            return Err(format!(
                "{source}: [input] jump_button {button:?} is unknown; valid gamepad buttons: {}",
                VALID_GAMEPAD_BUTTONS.join(", ")
            ));
        }
        settings.jump_button = Some(button.clone());
    }
    if let Some(look) = input.mouse_look {
        settings.mouse_look = look;
    }
    if let Some(v) = input.mouse_look_sensitivity.map(|f| f.0) {
        if !v.is_finite() || v <= 0.0 {
            return Err(format!(
                "{source}: [input] mouse_look_sensitivity must be finite and > 0, got {v}"
            ));
        }
        settings.mouse_look_sensitivity = v;
    }
    if settings.player.is_none()
        && (input.move_speed.is_some()
            || input.jump_height.is_some()
            || input.jump_ticks.is_some()
            || input.move_x_axis.is_some()
            || input.move_z_axis.is_some()
            || input.jump_key.is_some()
            || input.jump_button.is_some())
    {
        return Err(format!(
            "{source}: [input] move_speed / jump_height / jump_ticks / move_x_axis / move_z_axis / jump_key / jump_button are motion parameters for a player — set [input] player to name the entity they drive, or remove them"
        ));
    }
    for (i, e) in input.event.iter().enumerate() {
        if e.tick >= duration_frames {
            return Err(format!(
                "{source}: [[input.event]] #{i} (tick {}): tick is past the scene — rendered ticks are 0..{}, got tick {}",
                e.tick,
                duration_frames,
                e.tick
            ));
        }
        let kind = resolve_input_event_kind(e, &settings.axes, source, i)?;
        settings.events.push(InputEvent {
            tick: e.tick,
            kind,
        });
    }
    // Stable sort by tick: same-tick events keep file order, so the
    // log order is deterministic and replay reproduces it exactly.
    settings.events.sort_by_key(|e| e.tick);
    Ok(settings)
}

/// Loop 13 (wave): resolve the `[character]` table into the
/// kinematic controller settings. The player defaults to the
/// `[input]` player (an error when neither names one, and an error
/// when they disagree — two drivers of one entity would fight).
/// The controller owns the player transform, so a translation track
/// on the player and an explicit `[input] jump_ticks` (the parabola
/// jump) are both hard errors, as is a collider/rigid-body on the
/// player itself. Static, non-sensor colliders are the controller's
/// collision set: a rotated one, or a ball collider on an entity
/// with non-uniform scale, is a hard error — the AABB resolver
/// cannot represent either (see `game::apply_character_controller`).
pub(super) fn resolve_character(
    dto: Option<&CharacterDto>,
    input: Option<&InputSettings>,
    jump_ticks_explicit: bool,
    entities: &[SceneEntity],
    timeline: &Timeline,
    entity_names: &[&str],
    entity_single: &dyn Fn(&str) -> bool,
    source: &str,
) -> Result<Option<CharacterSettings>, String> {
    let Some(dto) = dto else {
        return Ok(None);
    };
    let player = match (&dto.player, input.and_then(|i| i.player.as_ref())) {
        (Some(p), Some(i)) if p != i => {
            return Err(format!(
                "{source}: [character] player {p:?} disagrees with [input] player {i:?} — the controller and the input motion must drive the same entity"
            ));
        }
        (Some(p), _) => p.clone(),
        (None, Some(i)) => i.clone(),
        (None, None) => {
            return Err(format!(
                "{source}: [character] needs a player — set [character] player or [input] player"
            ));
        }
    };
    if !entity_names.contains(&player.as_str()) {
        return Err(format!(
            "{source}: [character] player {player:?} is not an entity in this scene; entities: {}",
            entity_names.join(", ")
        ));
    }
    if !entity_single(&player) {
        return Err(format!(
            "{source}: [character] player {player:?} must name a single entity (count = 1) — an instanced entity has no one transform to drive"
        ));
    }
    if jump_ticks_explicit {
        return Err(format!(
            "{source}: [character] and an explicit [input] jump_ticks are incompatible — jump_ticks is the loop-12 parabola jump, and the controller jumps with gravity + jump_height instead; remove jump_ticks"
        ));
    }
    if timeline
        .tracks
        .iter()
        .any(|t| t.kind == TrackKind::Translation && t.target == player)
    {
        return Err(format!(
            "{source}: [character] player {player:?} has a translation track — the controller owns the player position, so a track would fight it; remove the track"
        ));
    }
    if entities
        .iter()
        .any(|e| e.name == player && (e.collider.is_some() || e.rigid_body.is_some()))
    {
        return Err(format!(
            "{source}: [character] player {player:?} has a collider/rigid-body — the controller owns the player position, so physics on the player would fight it; remove the collider/rigid-body"
        ));
    }
    // The controller's collision set: static, non-sensor colliders.
    for e in entities {
        let Some(collider) = &e.collider else {
            continue;
        };
        let Some(body) = &e.rigid_body else {
            continue;
        };
        if body.kind != RigidBodyKind::Static || collider.sensor {
            continue;
        }
        if e.rotation_euler_deg.iter().any(|r| *r != 0.0) {
            return Err(format!(
                "{source}: [character] static collider on entity {:?} is rotated (rotation_euler_deg = {:?}) — the controller resolves axis-aligned boxes only; unrotate it or remove the collider",
                e.name, e.rotation_euler_deg
            ));
        }
        if collider.shape == ColliderShape::Ball
            && !(e.scale[0] == e.scale[1] && e.scale[1] == e.scale[2])
        {
            return Err(format!(
                "{source}: [character] ball collider on entity {:?} has non-uniform scale {:?} — the controller needs one radius; make the scale uniform or remove the collider",
                e.name, e.scale
            ));
        }
    }
    let half_extents = match dto.half_extents {
        Some([FlexF32(hx), FlexF32(hy), FlexF32(hz)]) => {
            if ![hx, hy, hz].iter().all(|v| v.is_finite() && *v > 0.0) {
                return Err(format!(
                    "{source}: [character] half_extents must be finite and > 0 on every axis, got [{hx}, {hy}, {hz}]"
                ));
            }
            [hx, hy, hz]
        }
        None => [0.5, 0.5, 0.5],
    };
    let gravity = match dto.gravity {
        Some(FlexF32(g)) => {
            if !g.is_finite() || g <= 0.0 {
                return Err(format!(
                    "{source}: [character] gravity must be finite and > 0, got {g}"
                ));
            }
            g
        }
        None => 20.0,
    };
    Ok(Some(CharacterSettings {
        player,
        half_extents,
        gravity,
    }))
}

/// Validate one `[[input.event]]` table into its runtime kind.
fn resolve_input_event_kind(
    e: &InputEventDto,
    axes: &[String],
    source: &str,
    index: usize,
) -> Result<InputEventKind, String> {
    let mut present = Vec::new();
    if e.key.is_some() {
        present.push("key");
    }
    if e.button.is_some() {
        present.push("button");
    }
    if e.axis.is_some() {
        present.push("axis");
    }
    if e.mouse.is_some() {
        present.push("mouse");
    }
    if e.gamepad_button.is_some() {
        present.push("gamepad_button");
    }
    if e.gamepad_axis.is_some() {
        present.push("gamepad_axis");
    }
    if present.len() != 1 {
        return Err(format!(
            "{source}: [[input.event]] #{index}: exactly one of key / button / axis / mouse / gamepad_button / gamepad_axis must be present, got {} ({})",
            present.len(),
            present.join(", ")
        ));
    }
    let action = |e: &InputEventDto| -> Result<PressAction, String> {
        match e.action.as_deref() {
            Some("press") => Ok(PressAction::Press),
            Some("release") => Ok(PressAction::Release),
            Some(other) => Err(format!(
                "{source}: [[input.event]] #{index}: action must be one of {VALID_PRESS_ACTIONS}, got {other:?}"
            )),
            None => Err(format!(
                "{source}: [[input.event]] #{index}: action is required for key / button / gamepad_button events (one of {VALID_PRESS_ACTIONS})"
            )),
        }
    };
    let no_action = |e: &InputEventDto| -> Result<(), String> {
        if let Some(a) = &e.action {
            return Err(format!(
                "{source}: [[input.event]] #{index}: action is not allowed for axis / mouse / gamepad_axis events (got {a:?} — those events carry a value, not a press)"
            ));
        }
        Ok(())
    };
    let no_value = |e: &InputEventDto| -> Result<(), String> {
        if let Some(v) = &e.value {
            return Err(format!(
                "{source}: [[input.event]] #{index}: value is not allowed for key / button / mouse / gamepad_button events (got {} — those events carry no value)",
                v.0
            ));
        }
        Ok(())
    };
    if let Some(key) = &e.key {
        let a = action(e)?;
        no_value(e)?;
        if !VALID_KEY_NAMES.contains(&key.as_str()) {
            return Err(format!(
                "{source}: [[input.event]] #{index}: unknown key {key:?}; valid keys: {}",
                VALID_KEY_NAMES.join(", ")
            ));
        }
        return Ok(InputEventKind::Key {
            key: key.clone(),
            action: a,
        });
    }
    if let Some(button) = &e.button {
        let a = action(e)?;
        no_value(e)?;
        if !VALID_MOUSE_BUTTONS.split(", ").any(|b| b == button) {
            return Err(format!(
                "{source}: [[input.event]] #{index}: unknown mouse button {button:?}; valid buttons: {VALID_MOUSE_BUTTONS}"
            ));
        }
        return Ok(InputEventKind::Button {
            button: button.clone(),
            action: a,
        });
    }
    if let Some(axis) = &e.axis {
        no_action(e)?;
        let v = e.value.map(|f| f.0).ok_or_else(|| {
            format!(
                "{source}: [[input.event]] #{index}: value is required for axis events (in [-1, 1])"
            )
        })?;
        if !v.is_finite() || !(-1.0..=1.0).contains(&v) {
            return Err(format!(
                "{source}: [[input.event]] #{index}: axis value must be finite and in [-1, 1], got {v}"
            ));
        }
        if !axes.iter().any(|a| a == axis) {
            return Err(format!(
                "{source}: [[input.event]] #{index}: unknown axis {axis:?}; declared axes: {}",
                if axes.is_empty() {
                    "(none — declare them in [input] axes)".to_string()
                } else {
                    axes.join(", ")
                }
            ));
        }
        return Ok(InputEventKind::Axis {
            axis: axis.clone(),
            value: v,
        });
    }
    if let Some(mouse) = &e.mouse {
        no_action(e)?;
        no_value(e)?;
        let (x, y) = (mouse[0].0, mouse[1].0);
        if !x.is_finite() || !(0.0..=1.0).contains(&x) || !y.is_finite() || !(0.0..=1.0).contains(&y)
        {
            return Err(format!(
                "{source}: [[input.event]] #{index}: mouse position must be normalized in [0, 1] x [0, 1] (never pixels), got [{x}, {y}]"
            ));
        }
        return Ok(InputEventKind::Mouse { x, y });
    }
    if let Some(button) = &e.gamepad_button {
        let a = action(e)?;
        no_value(e)?;
        if !VALID_GAMEPAD_BUTTONS.contains(&button.as_str()) {
            return Err(format!(
                "{source}: [[input.event]] #{index}: unknown gamepad button {button:?}; valid buttons: {}",
                VALID_GAMEPAD_BUTTONS.join(", ")
            ));
        }
        return Ok(InputEventKind::GamepadButton {
            button: button.clone(),
            action: a,
        });
    }
    if let Some(axis) = &e.gamepad_axis {
        no_action(e)?;
        let v = e.value.map(|f| f.0).ok_or_else(|| {
            format!(
                "{source}: [[input.event]] #{index}: value is required for gamepad_axis events (in [-1, 1])"
            )
        })?;
        if !v.is_finite() || !(-1.0..=1.0).contains(&v) {
            return Err(format!(
                "{source}: [[input.event]] #{index}: gamepad axis value must be finite and in [-1, 1], got {v}"
            ));
        }
        if !VALID_GAMEPAD_AXES.split(", ").any(|a| a == axis) {
            return Err(format!(
                "{source}: [[input.event]] #{index}: unknown gamepad axis {axis:?}; valid axes: {VALID_GAMEPAD_AXES}"
            ));
        }
        return Ok(InputEventKind::GamepadAxis {
            axis: axis.clone(),
            value: v,
        });
    }
    unreachable!("exactly-one check above guarantees a kind is present")
}
