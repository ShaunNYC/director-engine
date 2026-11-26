//! WP-H2: lights carried by entities (`[entity.light]`).
//!
//! A plain shape entity (every instance of a `count` row, and a shape
//! attached to a glTF node with `parent = "<model>/<node>"`) or a glTF
//! model entity can carry one point or spot light at a local offset.
//! The light is a Bevy `PointLight` / `SpotLight` spawned as a child of
//! the entity (`ChildOf`), so Bevy's transform propagation composes the
//! entity's world transform (its tracks, its parent chain, its joint,
//! its physics body) with the local offset in the same frame: the light
//! never lags its geometry.
//!
//! Ordering: Bevy's light preparation (`bevy_pbr` `prepare_lights`)
//! sorts clustered lights by (kind / shadow flags, render entity), so
//! the light order the shader walks follows spawn order. Entity lights
//! are spawned in one pass by `setup_scene_file`, right after the shape
//! entities (before the `[[light]]` rows), in declaration order of the
//! `[[entity]]` rows and instance order within a row (the order of
//! [`ParsedScene::entity_lights`]); model lights are spawned there too
//! and only parented later. Nothing depends on query iteration order.

use super::*;

/// The `[entity.light]` table. Unknown keys are a hard error.
#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(not(target_arch = "wasm32"), derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub(super) struct EntityLightDto {
    /// "point" | "spot".
    #[cfg_attr(not(target_arch = "wasm32"), schemars(extend("enum" = crate::scene_file::schema_enum(VALID_ENTITY_LIGHT_KINDS))))]
    pub(super) kind: String,
    /// Offset from the entity's origin in the entity's local frame
    /// (rotated and scaled with it). Default [0, 0, 0].
    #[serde(default)]
    pub(super) offset: Option<Vec<FlexF32>>,
    /// Luminous power in lumens (Bevy `PointLight` / `SpotLight`
    /// intensity), finite and >= 0.
    pub(super) intensity: FlexF32,
    /// sRGB [r, g, b] 0..=255. Default white.
    #[serde(default)]
    pub(super) color: Option<[u8; 3]>,
    /// Bevy `range` in metres, > 0. Default Bevy's 20.
    #[serde(default)]
    pub(super) range: Option<FlexF32>,
    /// Bevy `radius` in metres (light size), >= 0. Default 0.
    #[serde(default)]
    pub(super) radius: Option<FlexF32>,
    /// Spot only (required there): the cone axis in the entity's local
    /// frame.
    #[serde(default)]
    pub(super) direction: Option<Vec<FlexF32>>,
    /// Spot only: degrees, (0, 90). Default 45.
    #[serde(default)]
    pub(super) outer_angle: Option<FlexF32>,
    /// Spot only: degrees, [0, outer_angle]. Default 0.
    #[serde(default)]
    pub(super) inner_angle: Option<FlexF32>,
    /// `true` = the light renders a shadow map. Default false (unlike a
    /// `[[light]]`): a point light's cubemap counts against `[lighting]
    /// max_shadowed_point_lights`; shadowed spot lights are capped (see
    /// [`MAX_SHADOWED_SPOT_LIGHTS`]).
    #[serde(default)]
    pub(super) shadows: Option<bool>,
}

pub(super) const VALID_ENTITY_LIGHT_KINDS: &str = "point, spot";

/// Upper bound on entity lights in one scene (every instance of a
/// `count` row carries one): the `[[light]]` row bound.
pub const MAX_ENTITY_LIGHTS: usize = crate::many_lights::MAX_LIGHT_COUNT as usize;

/// Shadowed spot lights per scene once an entity spot light asks for a
/// shadow. Bevy renders every shadowed spot light into a layer of the
/// directional / spot shadow-map array at the directional map size
/// (2048² by default, 16 MB each) every frame, and silently keeps only
/// the first `max_texture_array_layers - 4 x shadowed directional
/// lights` (`bevy_pbr` `prepare_lights`); the engine refuses before
/// either becomes an issue.
pub const MAX_SHADOWED_SPOT_LIGHTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityLightKind {
    Point,
    Spot,
}

/// One resolved entity light (shared by every instance of its row).
#[derive(Clone, Debug, PartialEq)]
pub struct EntityLight {
    pub kind: EntityLightKind,
    /// Local offset.
    pub offset: [f32; 3],
    pub intensity: f32,
    /// sRGB 0..=1.
    pub color: [f32; 3],
    pub range: Option<f32>,
    pub radius: Option<f32>,
    /// Spot: unit local axis.
    pub direction: Option<[f32; 3]>,
    /// Spot: degrees.
    pub outer_angle: f32,
    pub inner_angle: f32,
    pub shadows: bool,
}

/// One light to spawn: the resolved light and the expanded name of the
/// entity carrying it.
#[derive(Clone, Debug, PartialEq)]
pub struct AttachedLight {
    /// Expanded entity name (`"candle#12"`, or a model's name).
    pub target: String,
    /// True when the target is a glTF model root (attached once the
    /// model is spawned), false for a shape entity.
    pub on_model: bool,
    /// The target's shape is a disc: Bevy's circle lies in XY, so the
    /// entity transform carries a -90 degree X rotation the author
    /// never wrote; the light's local transform undoes it.
    pub disc_base: bool,
    pub light: std::sync::Arc<EntityLight>,
    /// This instance's shadow map: `light.shadows`, unless the
    /// `[lighting]` point-light budget took it away.
    pub shadows: bool,
}

/// Resolve `[entity.light]` (`what` names the entity in errors).
pub(super) fn resolve_entity_light(
    dto: &EntityLightDto,
    what: &str,
    style: &str,
    source: &str,
) -> Result<EntityLight, String> {
    let err = |msg: String| Err(format!("{source}: {what} [entity.light]: {msg}"));
    if style == "wire" {
        return err("does not apply to style \"wire\" (the wire faces are unlit: no light reaches them) — remove the table or switch the scene to pbr, toon or flat".into());
    }
    let kind = match dto.kind.as_str() {
        "point" => EntityLightKind::Point,
        "spot" => EntityLightKind::Spot,
        other => {
            return err(format!(
                "unknown kind {other:?}; valid kinds: {VALID_ENTITY_LIGHT_KINDS} (directional and rect lights have no position to carry)"
            ))
        }
    };
    // Read as lists so a wrong length is an error, not dropped values.
    for (k, v) in [("offset", &dto.offset), ("direction", &dto.direction)] {
        if let Some(v) = v {
            if v.len() != 3 {
                return err(format!("`{k}` takes 3 values [x, y, z], got {}", v.len()));
            }
        }
    }
    let offset = dto.offset.as_ref().map(|o| [o[0].0, o[1].0, o[2].0]).unwrap_or([0.0; 3]);
    if offset.iter().any(|v| !v.is_finite()) {
        return err(format!("`offset` must be finite, got {offset:?}"));
    }
    let intensity = dto.intensity.0;
    if !intensity.is_finite() || intensity < 0.0 {
        return err(format!("`intensity` must be finite and >= 0 (lumens), got {intensity}"));
    }
    let range = match dto.range {
        None => None,
        Some(r) if r.0.is_finite() && r.0 > 0.0 => Some(r.0),
        Some(r) => return err(format!("`range` must be finite and > 0 metres, got {}", r.0)),
    };
    let radius = match dto.radius {
        None => None,
        Some(r) if r.0.is_finite() && r.0 >= 0.0 => Some(r.0),
        Some(r) => return err(format!("`radius` must be finite and >= 0 metres, got {}", r.0)),
    };
    let color = dto
        .color
        .map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0])
        .unwrap_or([1.0; 3]);
    let shadows = match dto.shadows {
        Some(false) => {
            return err("`shadows = false` is the default (entity lights cast no shadow unless asked) — remove it".into())
        }
        Some(true) => true,
        None => false,
    };
    let (direction, outer, inner) = match kind {
        EntityLightKind::Point => {
            for (k, set) in [
                ("direction", dto.direction.is_some()),
                ("outer_angle", dto.outer_angle.is_some()),
                ("inner_angle", dto.inner_angle.is_some()),
            ] {
                if set {
                    return err(format!("`{k}` is only valid on kind = \"spot\" (a point light shines in every direction) — remove it"));
                }
            }
            (None, 45.0, 0.0)
        }
        EntityLightKind::Spot => {
            let Some(d) = dto.direction.as_ref() else {
                return err("kind = \"spot\" needs `direction` (the cone axis in the entity's local frame), e.g. direction = [0.0, -1.0, 0.0]".into());
            };
            let d = [d[0].0, d[1].0, d[2].0];
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if !len.is_finite() || len == 0.0 {
                return err(format!("direction {d:?} is not a usable direction; give a non-zero, finite [x, y, z]"));
            }
            let outer = dto.outer_angle.map(|a| a.0).unwrap_or(45.0);
            if !(outer.is_finite() && outer > 0.0 && outer < 90.0) {
                return err(format!("`outer_angle` must be in (0, 90) degrees, got {outer}"));
            }
            let inner = dto.inner_angle.map(|a| a.0).unwrap_or(0.0);
            if !(inner.is_finite() && inner >= 0.0 && inner <= outer) {
                return err(format!("`inner_angle` must be in [0, outer_angle = {outer}] degrees, got {inner}"));
            }
            (Some([d[0] / len, d[1] / len, d[2] / len]), outer, inner)
        }
    };
    Ok(EntityLight {
        kind,
        offset,
        intensity,
        color,
        range,
        radius,
        direction,
        outer_angle: outer,
        inner_angle: inner,
        shadows,
    })
}

/// Runtime marker on a model light waiting for its model root
/// (`attach_model_lights` parents it once the root exists).
#[derive(Component, Clone, Debug)]
pub struct PendingModelLight(pub String);

/// The local transform of an entity light under its entity.
pub fn local_transform(a: &AttachedLight) -> Transform {
    let l = &a.light;
    let mut t = Transform::from_translation(Vec3::from_array(l.offset));
    if let Some(d) = l.direction {
        t.rotation = Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::from_array(d));
    }
    if a.disc_base {
        // The disc entity's transform is user_rot * rot_x(-90 deg) (see
        // `setup_scene_file`); pre-multiplying by rot_x(+90 deg) puts
        // the light back in the frame the author wrote.
        t = Transform::from_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)) * t;
    }
    t
}

/// Spawn every entity light (startup, after the entities): shape lights
/// are parented at once, model lights get [`PendingModelLight`].
pub fn spawn_entity_lights(
    commands: &mut Commands,
    lights: &[AttachedLight],
    targets: &std::collections::HashMap<String, Entity>,
) {
    for a in lights {
        let l = &a.light;
        let color = Color::srgb(l.color[0], l.color[1], l.color[2]);
        let transform = local_transform(a);
        let id = match l.kind {
            EntityLightKind::Point => {
                let d = PointLight::default();
                commands
                    .spawn((
                        PointLight {
                            intensity: l.intensity,
                            color,
                            shadow_maps_enabled: a.shadows,
                            range: l.range.unwrap_or(d.range),
                            radius: l.radius.unwrap_or(d.radius),
                            ..default()
                        },
                        transform,
                    ))
                    .id()
            }
            EntityLightKind::Spot => {
                let d = SpotLight::default();
                commands
                    .spawn((
                        SpotLight {
                            intensity: l.intensity,
                            color,
                            shadow_maps_enabled: a.shadows,
                            range: l.range.unwrap_or(d.range),
                            radius: l.radius.unwrap_or(d.radius),
                            outer_angle: l.outer_angle.to_radians(),
                            inner_angle: l.inner_angle.to_radians(),
                            ..default()
                        },
                        transform,
                    ))
                    .id()
            }
        };
        if a.on_model {
            commands.entity(id).insert(PendingModelLight(a.target.clone()));
        } else {
            let parent = *targets
                .get(&a.target)
                .unwrap_or_else(|| panic!("entity light: target {:?} was not spawned (convert validates targets)", a.target));
            commands.entity(id).insert(ChildOf(parent));
        }
    }
}

/// Parent model lights to their model roots once the load gate has
/// spawned them. Registered only for scenes with a model light. The
/// lights were spawned at startup (their order is fixed there); this
/// only adds `ChildOf`.
pub fn attach_model_lights(
    mut commands: Commands,
    pending: Query<(Entity, &PendingModelLight)>,
    roots: Query<(Entity, &crate::timeline::TimelineTarget), With<bevy::world_serialization::WorldAssetRoot>>,
) {
    if pending.is_empty() {
        return;
    }
    for (light, p) in &pending {
        if let Some((root, _)) = roots.iter().find(|(_, t)| t.0 == p.0) {
            commands.entity(light).insert(ChildOf(root)).remove::<PendingModelLight>();
        }
    }
}

/// `describe_scene` JSON for one entity light.
pub fn describe(a: &AttachedLight) -> serde_json::Value {
    let l = &a.light;
    serde_json::json!({
        "entity": a.target,
        "kind": match l.kind { EntityLightKind::Point => "point", EntityLightKind::Spot => "spot" },
        "offset": l.offset,
        "intensity": l.intensity,
        "color": l.color,
        "range": l.range,
        "radius": l.radius,
        "direction": l.direction,
        "outer_angle": (l.kind == EntityLightKind::Spot).then_some(l.outer_angle),
        "inner_angle": (l.kind == EntityLightKind::Spot).then_some(l.inner_angle),
        "shadows": l.shadows,
    })
}
