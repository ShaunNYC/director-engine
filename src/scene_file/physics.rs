use super::*;

/// Collider shape, from the TOML `[entity.collider] shape` string
/// (loop 12). Distinct from [`Shape`]: a disc/plane entity has no
/// natural collider volume, so its collider shape must be declared
/// explicitly (see `resolve_entity_physics`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColliderShape {
    Cuboid,
    Ball,
    Capsule,
    Cylinder,
}

/// One `[entity.collider]` table after validation (loop 12).
#[derive(Clone, Debug)]
pub struct EntityCollider {
    pub shape: ColliderShape,
    /// Full extents: cuboid `[x, y, z]`, ball `[radius]`, capsule
    /// `[radius, length]` (length = the cylinder section between the
    /// hemispheres), cylinder `[radius, height]`. Avian's constructor
    /// conventions, in the entity's LOCAL units (the entity scale
    /// applies to the collider through the transform, like the mesh).
    pub size: Vec<f32>,
    /// A sensor collider detects overlaps and emits trigger events
    /// but never produces a contact response (no push, no bounce).
    pub sensor: bool,
    /// Dynamic/static friction coefficient (Avian default 0.5).
    pub friction: f32,
    /// Coefficient of restitution (Avian default 0.0 = inelastic).
    pub restitution: f32,
}

/// Rigid-body kind, from the TOML `[entity.rigid-body] kind` string
/// (loop 12). Mapped to Avian's `RigidBody` in `physics.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigidBodyKind {
    Dynamic,
    Static,
    Kinematic,
}

/// One `[entity.rigid-body]` table after validation (loop 12).
#[derive(Clone, Debug)]
pub struct EntityRigidBody {
    pub kind: RigidBodyKind,
    /// Explicit mass in kg. `None` = computed from the collider
    /// volume and `density` (Avian's default density is 1.0).
    /// Mutually exclusive with `density` (hard error if both).
    pub mass: Option<f32>,
    /// Mass density in kg/m^3. `None` = Avian's default (1.0).
    pub density: Option<f32>,
    /// Multiplier on the scene gravity for this body (Avian
    /// `GravityScale`; 0.0 = unaffected by gravity).
    pub gravity_scale: f32,
    /// Initial linear velocity in m/s (a declared spawn impulse, not
    /// a track — tracks on physics entities are hard errors).
    pub velocity: [f32; 3],
    /// Initial angular velocity in rad/s.
    pub angular_velocity: [f32; 3],
    /// Linear / angular damping (Avian defaults 0.0).
    pub linear_damping: f32,
    pub angular_damping: f32,
    /// `false` inserts Avian's `SleepingDisabled` on this body.
    pub sleeping: bool,
    /// Per-body sleep thresholds (defaults = the scene `[physics]`
    /// values — see `resolve_entity_physics`).
    pub sleep_threshold_linear: f32,
    pub sleep_threshold_angular: f32,
}

/// The resolved `[physics]` table (loop 12): every
/// determinism-relevant solver parameter is a declared value, never
/// a machine default. `None` on `ParsedScene` = no `[physics]`
/// table: no physics plugin, no physics systems, bit-identical to
/// before.
#[derive(Clone, Debug)]
pub struct PhysicsSettings {
    /// Gravity acceleration in m/s^2 (Avian default (0, -9.81, 0)).
    pub gravity: [f32; 3],
    /// Avian `SubstepCount` (default 6): XPBD runs one constraint
    /// pass per substep, so substeps ARE the solver iteration count.
    pub substeps: u32,
    /// Avian `SolverConfig::restitution_iterations` (default 1).
    pub restitution_iterations: u32,
    /// Scene-default sleep thresholds (Avian defaults 0.15 / 0.15).
    pub sleep_threshold_linear: f32,
    pub sleep_threshold_angular: f32,
    /// Avian `TimeToSleep` in seconds (default 0.5).
    pub time_to_sleep: f32,
    /// Master sleeping switch: `false` inserts `SleepingDisabled` on
    /// every body (the per-body `sleeping` key wins per body).
    pub sleeping: bool,
}

/// The `[physics]` table (loop 12): scene-level gravity and solver
/// parameters. Unknown keys are a hard error (`deny_unknown_fields`,
/// like `[environment]` — a silently ignored solver knob would be a
/// silently different simulation). Every value has a documented
/// default (Avian's); see `PhysicsSettings` / `resolve_physics`.
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct PhysicsDto {
    #[serde(default)]
    gravity: Option<[FlexF32; 3]>,
    #[serde(default)]
    substeps: Option<u32>,
    #[serde(default)]
    restitution_iterations: Option<u32>,
    #[serde(default)]
    sleep_threshold_linear: Option<FlexF32>,
    #[serde(default)]
    sleep_threshold_angular: Option<FlexF32>,
    #[serde(default)]
    time_to_sleep: Option<FlexF32>,
    #[serde(default)]
    sleeping: Option<bool>,
}

/// The `[entity.collider]` subtable (loop 12). Unknown keys are a
/// hard error. `shape`/`size` default from the entity shape (cube ->
/// cuboid, sphere -> ball); a disc/plane MUST declare both
/// explicitly (see `resolve_entity_physics`).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct ColliderDto {
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_COLLIDER_SHAPES))))]
    shape: Option<String>,
    #[serde(default)]
    size: Option<Vec<FlexF32>>,
    #[serde(default)]
    sensor: Option<bool>,
    #[serde(default)]
    friction: Option<FlexF32>,
    #[serde(default)]
    restitution: Option<FlexF32>,
}

/// The `[entity.rigid-body]` subtable (loop 12). Unknown keys are a
/// hard error. NOTE the rename: the TOML key is hyphenated
/// (`rigid-body`) while the Rust field is `rigid_body` — without it
/// serde never matches the table and the whole table is silently
/// ignored (the `style-params` trap).
#[derive(Deserialize)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct RigidBodyDto {
    #[serde(default)]
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_RIGID_BODY_KINDS))))]
    kind: Option<String>,
    #[serde(default)]
    mass: Option<FlexF32>,
    #[serde(default)]
    density: Option<FlexF32>,
    #[serde(default)]
    gravity_scale: Option<FlexF32>,
    #[serde(default)]
    velocity: Option<[FlexF32; 3]>,
    #[serde(default)]
    angular_velocity: Option<[FlexF32; 3]>,
    #[serde(default)]
    linear_damping: Option<FlexF32>,
    #[serde(default)]
    angular_damping: Option<FlexF32>,
    #[serde(default)]
    sleeping: Option<bool>,
    #[serde(default)]
    sleep_threshold_linear: Option<FlexF32>,
    #[serde(default)]
    sleep_threshold_angular: Option<FlexF32>,
}

/// Loop 12 `[entity.collider]`: the four collider shapes (see
/// `resolve_entity_physics` — keep in sync).
pub(super) const VALID_COLLIDER_SHAPES: &str = "cuboid, ball, capsule, cylinder";
/// Loop 12 `[entity.rigid-body]`: the three body kinds.
pub(super) const VALID_RIGID_BODY_KINDS: &str = "dynamic, static, kinematic";

/// Resolve the scene-level `[physics]` table (loop 12) into
/// [`PhysicsSettings`]. Every knob has Avian's documented default;
/// every range is a hard error naming the knob and the rule.
/// `None` = no `[physics]` table (no physics at all).
pub(super) fn resolve_physics(dto: Option<&PhysicsDto>, source: &str) -> Result<Option<PhysicsSettings>, String> {
    let Some(d) = dto else { return Ok(None) };
    let gravity = d
        .gravity
        .map(|g| [g[0].0, g[1].0, g[2].0])
        .unwrap_or([0.0, -9.81, 0.0]);
    if gravity.iter().any(|v| !v.is_finite()) {
        return Err(format!(
            "{source}: [physics] gravity values must be finite, got {gravity:?}"
        ));
    }
    let substeps = d.substeps.unwrap_or(6);
    if substeps < 1 {
        return Err(format!(
            "{source}: [physics] substeps must be >= 1 (0 substeps integrates nothing), got {substeps}"
        ));
    }
    let restitution_iterations = d.restitution_iterations.unwrap_or(1);
    let sleep_threshold_linear = d.sleep_threshold_linear.map(|f| f.0).unwrap_or(0.15);
    let sleep_threshold_angular = d.sleep_threshold_angular.map(|f| f.0).unwrap_or(0.15);
    for (name, v) in [
        ("sleep_threshold_linear", sleep_threshold_linear),
        ("sleep_threshold_angular", sleep_threshold_angular),
    ] {
        if !v.is_finite() || v < 0.0 {
            return Err(format!(
                "{source}: [physics] {name} must be finite and >= 0, got {v}"
            ));
        }
    }
    let time_to_sleep = d.time_to_sleep.map(|f| f.0).unwrap_or(0.5);
    if !time_to_sleep.is_finite() || time_to_sleep < 0.0 {
        return Err(format!(
            "{source}: [physics] time_to_sleep must be finite and >= 0, got {time_to_sleep}"
        ));
    }
    Ok(Some(PhysicsSettings {
        gravity,
        substeps,
        restitution_iterations,
        sleep_threshold_linear,
        sleep_threshold_angular,
        time_to_sleep,
        sleeping: d.sleeping.unwrap_or(true),
    }))
}

/// Resolve one entity's `[entity.collider]` / `[entity.rigid-body]`
/// tables (loop 12). Only called for plain `shape` entities — a
/// collider/rigid-body on a `kind`/`model` entity is rejected before
/// this (see `convert`). `scene_physics` is the resolved `[physics]`
/// table (`None` = no table): a collider without one is a hard error
/// EXCEPT a static, non-sensor collider (loop 13: the kinematic
/// controller reads it as plain data). Pairing: collider <=>
/// rigid-body, neither alone. Shape/size defaults: the collider
/// shape defaults from the entity shape (cube -> cuboid, sphere ->
/// ball) and the size defaults to the entity size in that case; a
/// disc/plane MUST declare both explicitly (it has no volume to
/// derive them from), and a collider shape that differs from the
/// entity shape needs an explicit size.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_entity_physics(
    e: &EntityDto,
    shape: Shape,
    size: &[f32],
    scene_physics: Option<&PhysicsSettings>,
    source: &str,
) -> Result<(Option<EntityCollider>, Option<EntityRigidBody>), String> {
    let has_collider = e.collider.is_some();
    let has_body = e.rigid_body.is_some();
    if !has_collider && !has_body {
        return Ok((None, None));
    }
    if has_collider != has_body {
        let missing = if has_collider { "[entity.rigid-body]" } else { "[entity.collider]" };
        let present = if has_collider { "[entity.collider]" } else { "[entity.rigid-body]" };
        return Err(format!(
            "{source}: entity {:?}: {present} without {missing} is a hard error — a collider with no body never moves and a body with no collider never collides; give both tables or neither",
            e.name
        ));
    }
    let c = e.collider.as_ref().unwrap();
    let b = e.rigid_body.as_ref().unwrap();
    let kind = match b.kind.as_deref().unwrap_or("dynamic") {
        "dynamic" => RigidBodyKind::Dynamic,
        "static" => RigidBodyKind::Static,
        "kinematic" => RigidBodyKind::Kinematic,
        other => {
            return Err(format!(
                "{source}: entity {:?}: unknown [entity.rigid-body] kind {other:?}; valid kinds: {VALID_RIGID_BODY_KINDS}",
                e.name
            ));
        }
    };
    // Loop 13 (wave): a static, non-sensor collider resolves
    // WITHOUT a `[physics]` table — the kinematic controller reads
    // it as plain data (see `game::build_static_colliders`), and
    // forcing a `[physics]` table would insert the Avian plugin and
    // the run-mode physics systems into a scene that never simulates.
    // Dynamic / kinematic bodies and sensors still need the table:
    // a sensor with no solver would never report, and a dynamic body
    // with no solver would never move — both silent no-ops.
    // Sleep thresholds default to the Avian values (0.15 / 0.15)
    // when there is no scene table to inherit from.
    if scene_physics.is_none() && !(kind == RigidBodyKind::Static && !c.sensor.unwrap_or(false)) {
        return Err(format!(
            "{source}: entity {:?}: [entity.collider] / [entity.rigid-body] need a [physics] table (gravity and solver parameters are scene-level, declared values) — add a [physics] table or remove the collider/rigid-body tables (a static, non-sensor collider is exempt: the loop-13 kinematic controller reads it as plain data)",
            e.name
        ));
    }
    // Collider shape: explicit, or the entity shape's natural
    // collider. A disc/plane has no natural collider.
    let collider_shape = match c.shape.as_deref() {
        Some("cuboid") => ColliderShape::Cuboid,
        Some("ball") => ColliderShape::Ball,
        Some("capsule") => ColliderShape::Capsule,
        Some("cylinder") => ColliderShape::Cylinder,
        Some(other) => {
            return Err(format!(
                "{source}: entity {:?}: unknown [entity.collider] shape {other:?}; valid shapes: {VALID_COLLIDER_SHAPES}",
                e.name
            ));
        }
        None => match shape {
            Shape::Cube => ColliderShape::Cuboid,
            Shape::Sphere => ColliderShape::Ball,
            Shape::Disc | Shape::Plane => {
                return Err(format!(
                    "{source}: entity {:?} (shape {:?}): [entity.collider] shape is required — a disc/plane has no volume, so no collider shape can be derived from it; give shape = one of {VALID_COLLIDER_SHAPES} (e.g. shape = \"cuboid\" with an explicit size)",
                    e.name, shape
                ));
            }
            // Bevy's cylinder / capsule and Avian's colliders take the
            // same [radius, height] / [radius, length] sizes.
            Shape::Cylinder => ColliderShape::Cylinder,
            Shape::Capsule => ColliderShape::Capsule,
            other => {
                return Err(format!(
                    "{source}: entity {:?} (shape {:?}): [entity.collider] shape is required — a {} has no matching collider primitive, so none can be derived from it; give shape = one of {VALID_COLLIDER_SHAPES} with an explicit size",
                    e.name, other.name(), other.name()
                ));
            }
        },
    };
    // Collider size: explicit, or the entity size when the collider
    // shape is the entity shape's natural one. Anything else needs
    // an explicit size (a cuboid on a sphere has no size to derive).
    let natural_default = matches!(
        (shape, collider_shape),
        (Shape::Cube, ColliderShape::Cuboid)
            | (Shape::Sphere, ColliderShape::Ball)
            | (Shape::Cylinder, ColliderShape::Cylinder)
            | (Shape::Capsule, ColliderShape::Capsule)
    );
    let collider_size: Vec<f32> = match (&c.size, natural_default) {
        (Some(s), _) => s.iter().map(|v| v.0).collect(),
        (None, true) => size.to_vec(),
        (None, false) => {
            return Err(format!(
                "{source}: entity {:?}: [entity.collider] size is required — the collider shape {:?} is not the entity shape's natural collider, so no size can be derived from the entity; give size explicitly (cuboid [x, y, z], ball [radius], capsule [radius, length], cylinder [radius, height])",
                e.name, collider_shape
            ));
        }
    };
    let want = match collider_shape {
        ColliderShape::Cuboid => "3 values [x, y, z]",
        ColliderShape::Ball => "1 value [radius]",
        ColliderShape::Capsule => "2 values [radius, length]",
        ColliderShape::Cylinder => "2 values [radius, height]",
    };
    let ok_len = match collider_shape {
        ColliderShape::Cuboid => collider_size.len() == 3,
        ColliderShape::Ball => collider_size.len() == 1,
        ColliderShape::Capsule | ColliderShape::Cylinder => collider_size.len() == 2,
    };
    if !ok_len {
        return Err(format!(
            "{source}: entity {:?}: [entity.collider] size needs {want}, got {collider_size:?}",
            e.name
        ));
    }
    if collider_size.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return Err(format!(
            "{source}: entity {:?}: [entity.collider] size values must be finite and > 0, got {collider_size:?}",
            e.name
        ));
    }
    let friction = c.friction.map(|f| f.0).unwrap_or(0.5);
    if !friction.is_finite() || friction < 0.0 {
        return Err(format!(
            "{source}: entity {:?}: [entity.collider] friction must be finite and >= 0, got {friction}",
            e.name
        ));
    }
    let restitution = c.restitution.map(|f| f.0).unwrap_or(0.0);
    if !restitution.is_finite() || !(0.0..=1.0).contains(&restitution) {
        return Err(format!(
            "{source}: entity {:?}: [entity.collider] restitution must be finite and in [0, 1] (Avian: above 1 is unstable), got {restitution}",
            e.name
        ));
    }
    let mass = b.mass.map(|f| f.0);
    let density = b.density.map(|f| f.0);
    if mass.is_some() && density.is_some() {
        return Err(format!(
            "{source}: entity {:?}: [entity.rigid-body] mass and density are mutually exclusive (mass overrides the density computation) — give one or neither",
            e.name
        ));
    }
    for (name, v) in [("mass", mass), ("density", density)] {
        if let Some(v) = v {
            if !v.is_finite() || v <= 0.0 {
                return Err(format!(
                    "{source}: entity {:?}: [entity.rigid-body] {name} must be finite and > 0, got {v}",
                    e.name
                ));
            }
        }
    }
    let gravity_scale = b.gravity_scale.map(|f| f.0).unwrap_or(1.0);
    if !gravity_scale.is_finite() {
        return Err(format!(
            "{source}: entity {:?}: [entity.rigid-body] gravity_scale must be finite, got {gravity_scale}",
            e.name
        ));
    }
    let velocity = b
        .velocity
        .map(|v| [v[0].0, v[1].0, v[2].0])
        .unwrap_or([0.0, 0.0, 0.0]);
    let angular_velocity = b
        .angular_velocity
        .map(|v| [v[0].0, v[1].0, v[2].0])
        .unwrap_or([0.0, 0.0, 0.0]);
    for (name, v) in [
        ("velocity", velocity),
        ("angular_velocity", angular_velocity),
    ] {
        if v.iter().any(|x| !x.is_finite()) {
            return Err(format!(
                "{source}: entity {:?}: [entity.rigid-body] {name} values must be finite, got {v:?}",
                e.name
            ));
        }
    }
    let linear_damping = b.linear_damping.map(|f| f.0).unwrap_or(0.0);
    let angular_damping = b.angular_damping.map(|f| f.0).unwrap_or(0.0);
    for (name, v) in [
        ("linear_damping", linear_damping),
        ("angular_damping", angular_damping),
    ] {
        if !v.is_finite() || v < 0.0 {
            return Err(format!(
                "{source}: entity {:?}: [entity.rigid-body] {name} must be finite and >= 0, got {v}",
                e.name
            ));
        }
    }
    let sleep_threshold_linear = b
        .sleep_threshold_linear
        .map(|f| f.0)
        .unwrap_or(scene_physics.map(|s| s.sleep_threshold_linear).unwrap_or(0.15));
    let sleep_threshold_angular = b
        .sleep_threshold_angular
        .map(|f| f.0)
        .unwrap_or(scene_physics.map(|s| s.sleep_threshold_angular).unwrap_or(0.15));
    for (name, v) in [
        ("sleep_threshold_linear", sleep_threshold_linear),
        ("sleep_threshold_angular", sleep_threshold_angular),
    ] {
        if !v.is_finite() || v < 0.0 {
            return Err(format!(
                "{source}: entity {:?}: [entity.rigid-body] {name} must be finite and >= 0, got {v}",
                e.name
            ));
        }
    }
    Ok((
        Some(EntityCollider {
            shape: collider_shape,
            size: collider_size,
            sensor: c.sensor.unwrap_or(false),
            friction,
            restitution,
        }),
        Some(EntityRigidBody {
            kind,
            mass,
            density,
            gravity_scale,
            velocity,
            angular_velocity,
            linear_damping,
            angular_damping,
            sleeping: b.sleeping.unwrap_or(true)
                && scene_physics.map(|s| s.sleeping).unwrap_or(true),
            sleep_threshold_linear,
            sleep_threshold_angular,
        }),
    ))
}
