use super::*;

// ---------------------------------------------------------------------------
// Scene setup (Startup system for the SceneFile variant)
// ---------------------------------------------------------------------------

/// Spawn the parsed scene: entities (materials from the active pack),
/// lights, the single camera, and the `TimelinePlayer`. Initial transforms
/// are starting poses only — `timeline::apply_timeline` overwrites them
/// every tick. Entities get a [`TimelineTarget`] with their file name so
/// tracks can drive them; the light gets [`TimelineLight`] (target
/// `"key_light"`); the camera gets [`TimelineCamera`).
///
/// When the scene file has an `[environment]` preset, this also applies
/// the place on top of the style pack: sky color (overrides the pack's
/// clear color), ambient light, a visible sun/moon disc in the sky, and
/// distance fog on the camera. Fog is a PBR `DistanceFog` component, and
/// the toon/flat shaders sample it too (same falloff as PBR), so fog
/// visibly hazes every style; sky, sun disc and light position change
/// in all styles. The toon sun disc is emissive (via
/// `StylePack::spawn_sun_disc`), so it glows instead of reading grey.
/// Ambient light is sampled by toon/flat too, when the preset is active:
/// the shaders add PBR's diffuse ambient term from the live
/// `lights.ambient_color` uniform, gated per-material by the
/// `EnvironmentAmbient` marker resource inserted here (see `style.rs`).
/// With no `[environment]` table none of this runs and the M4 behavior
/// (and hashes) are untouched.
///
/// Lights spawn as Bevy `PointLight`s or `DirectionalLight`s by kind.
/// A directional light's `intensity` is illuminance in lux and its
/// `direction` is the travel direction; it casts shadows only when the
/// scene says `shadows = true` (`DirectionalLight::shadow_maps_enabled`
/// — Bevy cascaded shadow maps, all Bevy defaults: 2048 map size,
/// 4 cascades, maximum distance 150, first cascade far bound 10). A shadows-off light casts no shadows, so
/// there is nothing to attenuate; a shadows-on one is attenuated in
/// the toon/flat shaders too (see `toon.wesl` / `flat.wesl`) — the
/// loop-4 deviation (no shadow-map attenuation in the custom shaders)
/// is closed, not just unobservable. A point light ALWAYS casts
/// shadows (`shadow_maps_enabled: true` at spawn); PBR samples its
/// cubemap, and since loop 10 so do toon/flat (see `toon.wesl` /
/// `flat.wesl` — first shadow-enabled point light in the fragment's
/// cluster, only when the scene has no directional light at all).
/// A shadow-casting directional light's cascades can be steered per
/// scene (loop 10): `cascades` (1..=4), `cascade_first_far`,
/// `cascade_max_distance`, `cascade_overlap` replace the
/// `#[require]` default `CascadeShadowConfig` on that light, and
/// `shadow_map_size` replaces the global `DirectionalLightShadowMap`
/// resource (one value per scene — `convert` rejects conflicts).
/// Absent keys leave Bevy's defaults untouched, bit-for-bit.
/// The scene's key light (if any) also sets the toon/flat key
/// direction via the `SceneKeyLight` resource (see `style.rs`):
/// the cel/flat shading follows the scene's sun instead of the fixed
/// (4, 8, 4) direction. Precedence: first directional light, else
/// first point light (direction toward it from the scene origin),
/// else no resource and the packs keep the fixed direction,
/// bit-identical.
pub fn setup_scene_file(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    mut toon_materials: ResMut<Assets<ToonMaterial>>,
    mut decal_materials: ResMut<Assets<ForwardDecalMaterial<StandardMaterial>>>,
    mut images: ResMut<Assets<Image>>,
    render_device: Res<bevy::render::renderer::RenderDevice>,
    job: Option<Res<RenderJob>>,
    active_style: Res<ActiveStyle>,
    scene_data: Res<SceneFileData>,
    asset_server: Res<AssetServer>,
    mut gate: ResMut<GltfLoadGate>,
    mut clear_color: ResMut<ClearColor>,
    mut soft_materials: Option<ResMut<Assets<crate::particle_sim::SoftParticleMaterial>>>,
    mut scattering_media: Option<ResMut<Assets<bevy::light::atmosphere::ScatteringMedium>>>,
) {
    let render_target = camera_render_target(&mut commands, &mut images, &render_device, job.as_deref());
    let pack = style_by_name(&active_style.0).expect("ActiveStyle names an unknown style pack");
    let scene = &scene_data.0;
    // Occlusion culling (loop 10): one flag for the two places that
    // need it — the directional-light spawn below and the camera
    // block at the end (the light loop runs before the camera spawns).
    let culling_on = scene
        .culling
        .as_ref()
        .map(|c| c.occlusion)
        .unwrap_or(false);

    // Style params: the `[style-params]` overrides for this render
    // (loop 7). Inserted here, before any entity (or sun disc) spawns:
    // the spawn methods read it inside queued world commands, which
    // execute in queue order at flush time — an insert queued after
    // the spawns would land too late (the same ordering rule as
    // `EnvironmentAmbient` below). Always inserted, even at the
    // defaults (all `None` = the packs' hard-coded values), so the
    // spawn code has one read path. Every render builds a fresh `App`,
    // so it cannot leak across renders.
    commands.insert_resource(scene.style_params);
    // `fps`: seconds per frame for the systems whose knobs are in
    // seconds (fog scroll, glTF clips). Read as `Option<Res<_>>`, so
    // the demo paths (no resource) keep the default 24.
    commands.insert_resource(crate::scene_file::SceneFps(scene.fps));

    // Shader patch (loop 11): the per-frame material-uniform state.
    // Inserted here, before any entity spawns (same ordering rule as
    // StyleParams above): the Update system `apply_patch_frame` reads
    // it every frame. Only for material hooks — the post hook's values
    // travel via the camera component below, not via materials.
    if let Some(patch) = &scene.shader_patch {
        if patch.hook.is_material_hook() {
            commands.insert_resource(crate::shader_patch::ShaderPatchState {
                patch: patch.clone(),
            });
        }
    }

    // Environment preset: sky, ambient light, sun disc. The sun's
    // position/intensity were already resolved onto the lights in
    // `convert`; the disc makes the sun's *angle* visible in every style
    // (including toon, whose shader ignores the point light). Ambient
    // light is a component on the camera in Bevy 0.20 (it overrides the
    // global ambient for this view); it is inserted with the fog below,
    // after the camera is spawned.
    // WP-G: a scene that sets `[lighting] ambient_*` without a preset
    // gets the same marker, so toon / flat sample the ambient it sets
    // (same insertion-order rule as below).
    if scene.environment.is_none() && scene.lighting.as_ref().is_some_and(|l| l.sets_ambient()) {
        commands.insert_resource(crate::style::EnvironmentAmbient);
    }
    if let Some(env) = &scene.environment {
        // Marker for the style packs: this scene has an environment
        // preset, so toon/flat materials sample the scene ambient light
        // (see `style::EnvironmentAmbient`). It MUST be inserted here,
        // before any entity spawns: the spawn methods read it inside
        // queued world commands, which execute in queue order at flush
        // time — an insert queued after the spawns would land too late
        // and every gate would read 0. One line, additive; every render
        // builds a fresh `App`, so it cannot leak across renders.
        commands.insert_resource(crate::style::EnvironmentAmbient);
        // `[output] transparent_background`: the background stays
        // the transparent clear `run_unified` set (alpha 0, RGB 0) —
        // the preset still lights the scene, only its sky colour is
        // not painted. Headless renders only (a `RenderJob` exists):
        // the web preview and windowed `director run` have no frame
        // output, so the table is inert there and the sky is painted.
        if !(scene.output.transparent_background && job.is_some()) {
            clear_color.0 = Color::srgb_u8(env.sky[0], env.sky[1], env.sky[2]);
        }
        let sun_dir = Vec3::from_array(env.sun_position).normalize_or_zero();
        if sun_dir != Vec3::ZERO {
            let mut disc_pos = sun_dir * 20.0;
            // Keep the disc in the sky band a +Z camera actually sees.
            disc_pos.y = disc_pos.y.clamp(2.0, 9.0);
            // The disc sits on the far side of the scene from the camera,
            // so its camera-facing side points AWAY from the sun light —
            // a lit PBR sphere would render as a dark hole. The sun must
            // glow, so under PBR it gets an unlit material; other packs
            // get the disc through `StylePack::spawn_sun_disc` (toon:
            // emissive material, so it glows instead of landing in a
            // cel band; flat/wire fall back to the plain spawn path).
            if active_style.0 == "pbr" {
                commands.spawn((
                    Mesh3d(meshes.add(Sphere::new(env.sun_disc_radius))),
                    MeshMaterial3d(std_materials.add(StandardMaterial {
                        base_color: Color::srgb_u8(
                            env.sun_disc_color[0],
                            env.sun_disc_color[1],
                            env.sun_disc_color[2],
                        ),
                        unlit: true,
                        ..default()
                    })),
                    Transform::from_translation(disc_pos),
                ));
            } else {
                let disc = pack.spawn_sun_disc(
                    &mut commands,
                    meshes.add(Sphere::new(env.sun_disc_radius)),
                    &mut std_materials,
                    &mut toon_materials,
                    Transform::from_translation(disc_pos),
                    env.sun_disc_color,
                );
                // No TimelineTarget: the sun disc is static set dressing.
                let _ = disc;
            }
        }
        // Procedural sky (loop 10): the gradient dome. Spawned after
        // the sun disc, inside the `[environment]` block — `[sky]`
        // requires a preset (validated in `convert`), so `env` is the
        // horizon default and the sun direction. The dome is a set
        // piece like the disc: no TimelineTarget, and it never casts
        // shadows (a 40 m sphere around the scene would shadow
        // everything — `NotShadowCaster`). Unlit in every style via
        // the pack's own treatment (see `StylePack::spawn_sky_dome`).
        // The dome sits at the origin with radius 40: the camera must
        // stay inside it (see `sky.rs`).
        if let Some(sky_settings) = &scene.sky {
            let sun_dir = Vec3::from_array(env.sun_position).normalize_or_zero();
            let sky_texture = crate::sky::sky_image(
                &mut images,
                sky_settings,
                sun_dir,
                env.sun_disc_color,
            );
            let dome = pack.spawn_sky_dome(
                &mut commands,
                meshes.add(crate::sky::sky_dome_mesh()),
                &mut std_materials,
                &mut toon_materials,
                Transform::IDENTITY,
                sky_texture,
            );
            commands.entity(dome).insert(NotShadowCaster);
        }
    }

    // The scene's key light, if it has one: the toon/flat packs point
    // their fixed key light along it (see `style::SceneKeyLight`).
    // Precedence: the first directional light wins (the shader's
    // key-light direction points TOWARD the light, opposite the travel
    // direction); else the first point light (the normalized direction
    // from the scene origin to the light's position — a single uniform
    // cannot be per-pixel, and the origin is the scene centre). A
    // point light at the origin has no direction toward it, so it
    // inserts nothing (`normalize_or_zero` gives ZERO there, and for
    // non-finite positions too). It MUST be inserted here, before any
    // entity spawns: the spawn methods read it inside queued world
    // commands, which execute in queue order at flush time — an insert
    // queued after the spawns would land too late and every material
    // would keep the fixed direction (the same ordering rule as
    // `EnvironmentAmbient` above). No key light = no resource = the
    // fixed (4, 8, 4) direction, bit-identical to before.
    // (The sun disc, spawned in the environment block above, is queued
    // before this insert, so it keeps the fixed direction — harmless:
    // the disc is emissive and its light direction is never sampled.)
    let key_dir: Option<Vec3> = scene
        .lights
        .iter()
        .find(|l| l.kind == LightKind::Directional)
        .map(|dir_light| {
            -Vec3::from_array(
                dir_light
                    .direction
                    .expect("directional light always has a direction"),
            )
        })
        .or_else(|| {
            scene
                .lights
                .iter()
                .find(|l| l.kind == LightKind::Point)
                .and_then(|point_light| {
                    let dir = Vec3::from_array(
                        point_light
                            .position
                            .expect("point light always has a position"),
                    )
                    .normalize_or_zero();
                    if dir != Vec3::ZERO { Some(dir) } else { None }
                })
        });
    if let Some(dir) = key_dir {
        commands.insert_resource(crate::style::SceneKeyLight(dir));
    }

    // The outline mechanism configuration (loop 7): the toon spawn
    // methods read it inside queued world commands, so it MUST be
    // inserted here, before any entity spawns (same ordering rule as
    // `EnvironmentAmbient` / `SceneKeyLight` above — an insert queued
    // after the spawns would land too late and every shell would read
    // the defaults). Every render builds a fresh `App`, so it cannot
    // leak across renders.
    commands.insert_resource(scene.outline.clone());

    // Material textures (loop 9): one cache per render, keyed by the
    // exact texture parameters (see `material::TextureKey`) — entities
    // sharing a material share one `Image` asset. Built lazily per
    // entity in the loop below, so a scene with no `[entity.material]`
    // table allocates nothing and spawns exactly as before.
    let mut texture_cache: HashMap<TextureKey, Handle<Image>> = HashMap::new();

    // Particle system (loop 10): the `Particles` resource (the
    // emitters) is read by `animate_particles` every frame; the
    // per-particle `Particle` component is attached below, at spawn.
    // The lookup maps each particle entity name (`{name}#p{global}`)
    // to its (emitter index, particle index) — the emitter's own
    // `name` field is the key (see `particles::ParticleEmitter`).
    if !scene.particles.is_empty() {
        commands.insert_resource(Particles(scene.particles.clone()));
    }
    // Simulated emitters: one dynamic mesh each + the `SimParticles`
    // resource (nothing at all when the scene has none).
    crate::particle_sim::spawn_sim_emitters(
        &mut commands,
        &mut meshes,
        &mut std_materials,
        soft_materials.as_deref_mut(),
        &mut images,
        &scene.sim_emitters,
    );
    // Loop 12 IK: the `[[ik]]` chains (file order = solve order).
    // Inserted here, before any entity spawns: `solve_ik` reads it
    // every frame. A scene without `[[ik]]` gets no resource and the
    // system returns immediately.
    if !scene.ik.is_empty() {
        commands.insert_resource(IkChains(scene.ik.clone()));
    }
    let particle_lookup: HashMap<String, (usize, u32)> = scene
        .particles
        .iter()
        .enumerate()
        .flat_map(|(emitter_idx, emitter)| {
            (0..emitter.count).map(move |j| {
                (
                    format!("{}#p{}", emitter.name, emitter.first_index + j),
                    (emitter_idx, j),
                )
            })
        })
        .collect();

    // Physics (loop 12): spawn order among physics entities, for the
    // state trace (Bevy query iteration order is NOT spawn order, so
    // the trace sorts by this counter — see `PhysicsBody::order`).
    // (wasm32: `physics_order` is never incremented there — the
    // increment lives in the native-only bundle insert in the loop
    // below — so the `mut` is wasm-unused; allow it rather than
    // splitting the binding.)
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    let mut physics_order: u32 = 0;
    let has_hierarchy = scene.entities.iter().any(|e| e.parent.is_some());
    let mut spawned_by_name: HashMap<String, Entity> = HashMap::new();
    for entity in &scene.entities {
        // Mesh + base transform for the shape. A disc is a Circle in the
        // XY plane, rotated flat like the demo ground; a plane already
        // lies in XZ with normal +Y. The entity's Euler rotation (degrees)
        // composes on top of the shape's base rotation, and its scale
        // applies to the whole transform; both default to identity, so
        // scenes without them (e.g. orbit) spawn byte-identical to M4.
        let user_rot = Quat::from_euler(
            EulerRot::XYZ,
            entity.rotation_euler_deg[0].to_radians(),
            entity.rotation_euler_deg[1].to_radians(),
            entity.rotation_euler_deg[2].to_radians(),
        );
        let (mesh_value, transform) = match entity.shape {
            Shape::Cube => (
                Mesh::from(Cuboid::new(entity.size[0], entity.size[1], entity.size[2])),
                Transform::from_translation(Vec3::from_array(entity.position))
                    .with_rotation(user_rot)
                    .with_scale(Vec3::from_array(entity.scale)),
            ),
            Shape::Sphere => (
                Mesh::from(Sphere::new(entity.size[0])),
                Transform::from_translation(Vec3::from_array(entity.position))
                    .with_rotation(user_rot)
                    .with_scale(Vec3::from_array(entity.scale)),
            ),
            Shape::Disc => (
                Mesh::from(Circle::new(entity.size[0])),
                Transform::from_translation(Vec3::from_array(entity.position))
                    .with_rotation(user_rot * Quat::from_rotation_x(-PI / 2.0))
                    .with_scale(Vec3::from_array(entity.scale)),
            ),
            Shape::Plane => {
                let half = if entity.size.len() == 2 {
                    Vec2::new(entity.size[0] / 2.0, entity.size[1] / 2.0)
                } else {
                    Vec2::splat(entity.size[0] / 2.0)
                };
                (
                    Mesh::from(Plane3d::new(Vec3::Y, half)),
                    Transform::from_translation(Vec3::from_array(entity.position))
                        .with_rotation(user_rot)
                        .with_scale(Vec3::from_array(entity.scale)),
                )
            }
            // Cylinder / cone / capsule / torus and the generators:
            // the mesh was built (and validated) at parse time; no base
            // rotation.
            _ => (
                entity
                    .geometry
                    .as_ref()
                    .expect("convert builds the mesh of every new shape")
                    .mesh
                    .clone(),
                Transform::from_translation(Vec3::from_array(entity.position))
                    .with_rotation(user_rot)
                    .with_scale(Vec3::from_array(entity.scale)),
            ),
        };
        // Normal maps need vertex tangents: the PBR shader only applies
        // a normal map when VERTEX_TANGENTS is set, and Bevy primitives
        // ship positions + normals + UVs but no tangents. Generate them
        // here (mikktspace, deterministic), before the mesh is added —
        // only for entities with a normal map, so every other mesh is
        // untouched and its render is bit-identical. All four shapes
        // carry indices + UVs + normals, so this succeeds for all of
        // them; the panic is a backstop, named like the glTF load-gate
        // panic, never a silent untextured render.
        let mut mesh_value = mesh_value;
        // Height-driven displacement (`[entity.material.displacement]`):
        // subdivide + displace this entity's own mesh on the CPU before
        // tangents are generated. The triangle budget was checked at
        // parse time; a failure here is a backstop panic, never a
        // silently flat surface.
        if let (Some(d), Some(maps)) = (&entity.material.displacement, &entity.material.maps) {
            if let Some(h) = maps.get(crate::texture::MapSlot::Height) {
                mesh_value = crate::relief::displace_mesh(&mesh_value, h, maps.uv(), d)
                    .unwrap_or_else(|err| {
                        panic!(
                            "entity {:?}: [entity.material.displacement] failed: {err} (shape {:?})",
                            entity.name, entity.shape
                        )
                    });
            }
        }
        if entity.material.needs_tangents() {
            if let Err(err) = mesh_value.generate_tangents() {
                panic!(
                    "entity {:?}: [entity.material] normal map / anisotropy needs mesh tangents, but generating them failed: {err} (shape {:?})",
                    entity.name, entity.shape
                );
            }
        }
        // New shapes need not be centred on their origin (a lathe
        // starts at y = 0, a tube follows its path): register the
        // bounding-box centre so a toon outline shell scales about it.
        // Queued before the spawn, so the shell's queued command sees
        // it. The four original shapes register nothing.
        let pivot = entity
            .geometry
            .as_ref()
            .and_then(|_| crate::geometry::bbox_center(&mesh_value));
        let mesh = meshes.add(mesh_value);
        if let Some(center) = pivot {
            let id = mesh.id();
            commands.queue(move |world: &mut World| {
                world
                    .get_resource_or_insert_with(crate::style::OutlinePivots::default)
                    .0
                    .insert(id, center);
            });
        }
        // NOTE: a rotation_euler track on a disc overwrites this base
        // rotation with the absolute Euler angles (same semantics as M2).
        // Per-entity `outline` overrides the shape default (cube/sphere
        // yes, disc/plane no); the scene-level `enabled` switch is
        // applied by the toon pack when it reads `OutlineConfig`.
        let outline = entity.outline.unwrap_or(entity.default_outline());
        // Procedural textures for this entity's material (loop 9):
        // generated once per distinct parameter set (the cache above),
        // empty when the material is the flat-color default.
        let textures = textures_for(&entity.material, &mut images, &mut texture_cache);
        let spawned = pack.spawn_entity_with_material(
            &mut commands,
            mesh,
            &mut std_materials,
            &mut toon_materials,
            transform,
            entity.color,
            outline,
            &entity.material,
            &textures,
        );
        commands.entity(spawned).insert(TimelineTarget(
            entity.name.clone(),
        ));
        // Physics (loop 12): spawn the Avian bundle for entities with
        // a collider + rigid body. Native only: the web build has no
        // physics plugin, and `crate::physics` does not exist on
        // wasm32 (see `src/lib.rs`). The bundle's `Position` /
        // `Rotation` are the spawn transform (explicit, never
        // placeholder-dependent), and the `order` is the scene-file
        // spawn order the state trace sorts by.
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(collider), Some(body)) = (&entity.collider, &entity.rigid_body) {
            let bundle = crate::physics::PhysicsBundle::from_resolved(
                &entity.name,
                physics_order,
                transform,
                collider,
                body,
            );
            // The bundle holds only the always-present components
            // (Bevy 0.20 rejects `Option<C>` bundle fields); the
            // sometimes-present ones go on separately.
            let mut spawned_entity = commands.entity(spawned);
            spawned_entity.insert(bundle);
            crate::physics::insert_optional_components(&mut spawned_entity, collider, body);
            physics_order += 1;
        }
        // Particle entities carry their (emitter, index) so
        // `animate_particles` can drive their transforms from the
        // frame index; every other entity looks its name up and finds
        // nothing.
        if let Some(&(emitter, index)) = particle_lookup.get(&entity.name) {
            commands.entity(spawned).insert(Particle { emitter, index });
        }
        if has_hierarchy || !scene.entity_lights.is_empty() {
            spawned_by_name.insert(entity.name.clone(), spawned);
        }
    }

    // Hierarchy (`parent = "..."`): Bevy's `ChildOf` + transform
    // propagation compose the parent's global transform with the
    // child's local one. Attached after the loop because a parent may
    // be declared after its child. `convert` guarantees every parent
    // exists, is a plain shape entity, and that there are no cycles.
    // A scene without `parent` keys skips this block entirely.
    if has_hierarchy {
        // WP-E3: children of a glTF node are attached by
        // `rig::resolve_rigs` once the model's nodes exist.
        let on_nodes: HashSet<&str> = scene.rig.attached_shapes().collect();
        for entity in scene
            .entities
            .iter()
            .filter(|e| e.parent.is_some() && !on_nodes.contains(e.name.as_str()))
        {
            let parent = entity.parent.as_deref().expect("filtered");
            let (Some(&child), Some(&parent)) =
                (spawned_by_name.get(&entity.name), spawned_by_name.get(parent))
            else {
                panic!("entity {:?}: parent {parent:?} was not spawned (convert validates parents)", entity.name);
            };
            commands.entity(child).insert(ChildOf(parent));
        }
    }

    // WP-H2 `[entity.light]`: every carried light, in one pass, in
    // entity order (shape lights parented now, model lights once their
    // root is spawned — see `attach_model_lights`). Nothing for scenes
    // without the table.
    if !scene.entity_lights.is_empty() {
        crate::scene_file::entity_light::spawn_entity_lights(
            &mut commands,
            &scene.entity_lights,
            &spawned_by_name,
        );
    }

    // (wasm32: `physics_order` is unused there — the physics bundle
    // insert in the loop above is native-only.)
    #[cfg(target_arch = "wasm32")]
    let _ = physics_order;

    // Heightmap terrains (loop 10): one custom mesh each, built from
    // the resolved knobs (see `terrain::heightmap_mesh`). Spawned
    // through the pack like any shape, so `[entity.material]` works
    // (albedo noise tiles the terrain; a normal map gets tangents
    // like any shape). Terrains cast shadows (hills shadow valleys)
    // and carry a TimelineTarget, so tracks can move them.
    for terrain in &scene.heightmaps {
        let mut mesh_value = crate::terrain::heightmap_mesh(terrain);
        if terrain.material.needs_tangents() {
            if let Err(err) = mesh_value.generate_tangents() {
                panic!(
                    "terrain {:?}: [entity.material] normal map / anisotropy needs mesh tangents, but generating them failed: {err}",
                    terrain.name
                );
            }
        }
        let mesh = meshes.add(mesh_value);
        let transform = Transform::from_translation(Vec3::from_array(terrain.position))
            .with_rotation(Quat::from_euler(
                EulerRot::XYZ,
                terrain.rotation_euler_deg[0].to_radians(),
                terrain.rotation_euler_deg[1].to_radians(),
                terrain.rotation_euler_deg[2].to_radians(),
            ))
            .with_scale(Vec3::from_array(terrain.scale));
        let textures = textures_for(&terrain.material, &mut images, &mut texture_cache);
        let spawned = pack.spawn_entity_with_material(
            &mut commands,
            mesh,
            &mut std_materials,
            &mut toon_materials,
            transform,
            terrain.color,
            false,
            &terrain.material,
            &textures,
        );
        commands
            .entity(spawned)
            .insert(TimelineTarget(terrain.name.clone()));
    }

    // Forward decals (loop 10): one 1x1 quad per `[[decal]]`, textured
    // from the generated image (cached by kind/seed/color, like the
    // material textures above). The quad mesh is Bevy's 1x1 rectangle
    // lying in XZ facing +Y, so `size` scales [width, 1, depth] and
    // `rotation` is the entity Euler convention ([90,0,0] stands it
    // up facing +Z). `ForwardDecal`'s on-add hook swaps the default
    // mesh handle for the decal mesh; the material is a
    // `StandardMaterial` with a base-colour texture carrying alpha and
    // `AlphaMode::Blend`, extended with the depth-fade factor. The
    // camera gets its `DepthPrepass` below, at the camera block.
    let mut decal_cache: HashMap<DecalTextureKey, Handle<Image>> = HashMap::new();
    for decal in &scene.decals {
        let key = DecalTextureKey {
            kind: decal.kind,
            seed: decal.seed,
            color: decal.color,
        };
        let tex = decal_cache
            .entry(key)
            .or_insert_with(|| images.add(decal_image(decal.kind, decal.seed, decal.color)))
            .clone();
        let mat = ExtendedMaterial {
            base: StandardMaterial {
                base_color: Color::srgb_u8(decal.color[0], decal.color[1], decal.color[2]),
                base_color_texture: Some(tex),
                alpha_mode: AlphaMode::Blend,
                ..default()
            },
            extension: ForwardDecalMaterialExt {
                depth_fade_factor: decal.depth_fade_factor,
            },
        };
        let transform = Transform::from_translation(Vec3::from_array(decal.position))
            .with_rotation(Quat::from_euler(
                EulerRot::XYZ,
                decal.rotation_euler_deg[0].to_radians(),
                decal.rotation_euler_deg[1].to_radians(),
                decal.rotation_euler_deg[2].to_radians(),
            ))
            .with_scale(Vec3::new(decal.size[0], 1.0, decal.size[1]));
        commands.spawn((
            ForwardDecal,
            MeshMaterial3d(decal_materials.add(mat)),
            transform,
        ));
    }
    // Water surface (loop 10): a subdivided grid mesh displaced per
    // frame by CPU Gerstner waves (see `water::update_water`), with a
    // `StandardMaterial` using Bevy's screen-space transmission for
    // refraction. The mesh is built flat here; the first `Update`
    // displaces it at tick 0 (pre-roll holds the tick at 0, so the
    // surface is settled before capture starts). `NoFrustumCulling`:
    // Bevy does not update an entity's `Aabb` when its mesh is
    // mutated, so the flat-plane AABB would go stale as the waves
    // move — and the water is the scene's ground-like surface, always
    // meant to be rendered. The `WaterState` resource carries the
    // mesh handle + flat grid + wave components to the update system;
    // a scene without `[water]` inserts nothing and the system is a
    // no-op there. PBR only — `convert` already hard-errors `[water]`
    // on any other style, so this spawn is always StandardMaterial.
    if let Some(water_settings) = &scene.water {
        let (mesh_value, flat) =
            build_water_mesh(water_settings.segments, water_settings.size);
        let mesh = meshes.add(mesh_value);
        commands.insert_resource(WaterState {
            mesh: mesh.clone(),
            flat,
            waves: wave_components(water_settings),
        });
        commands.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(std_materials.add(water_settings.standard_material())),
            Transform::from_translation(Vec3::from_array(water_settings.center)),
            NoFrustumCulling,
        ));
    }

    // glTF models: issue the loads now (Startup, before tick 0) and hand
    // the handles to the load gate; the roots spawn only once everything
    // reports loaded (see gltf_spike::poll_gltf_gate). No AssetServer::load
    // after tick 0, and no network/filesystem reads during capture.
    // Toon/flat scenes also arm the re-materialing pass: the gate stays
    // pending until every glTF mesh entity carries the target material
    // (see gltf_spike::rematerialize_gltf). PBR leaves it unset.
    if !scene.models.is_empty() {
        if active_style.0 == "toon" || active_style.0 == "flat" {
            gate.rematerial_style = Some(active_style.0);
        }
        // WP-B2: `[entity.material]` overrides on a model (pbr only,
        // `convert` refuses them elsewhere) keep the gate pending until
        // every mesh carries its overridden copy.
        // WP-I1: in toon / flat the (base-colour) overrides are applied
        // by the re-materialing pass itself.
        if gate.rematerial_style.is_none() && scene.models.iter().any(|m| !m.material.is_empty()) {
            gate.material_overrides = true;
        }
        for m in &scene.models {
            let scene_handle: Handle<WorldAsset> = asset_server
                .load(GltfAssetLabel::Scene(0).from_asset(m.model.path.clone()));
            // A clip is loaded whenever the file HAS clips: the resolved
            // clip is the named one, or clip 0 by default (CesiumMan's
            // single clip is unnamed, so it is clip 0). A model with no
            // clips is static. (Earlier bug, found by the proof: this
            // used to require `animation` to be named in TOML, so an
            // unnamed-default clip was never loaded and the model stood
            // frozen — determinism passed trivially with 1 distinct
            // hash. The proof now checks distinct-hash counts too.)
            let clip_handle = if m.model.clip_count > 0 {
                Some(asset_server.load(
                    GltfAssetLabel::Animation(m.model.clip_index)
                        .from_asset(m.model.path.clone()),
                ))
            } else {
                None
            };
            // Loop 12: every `[[animation]]` clip on this model beyond
            // the legacy one gets its own load, issued here (Startup,
            // before tick 0) so the gate waits for all of them. The
            // specs travel with the pending entry in file order.
            let directed_specs: Vec<crate::animation::AnimSpec> = scene
                .animations
                .iter()
                .filter(|s| s.target == m.name)
                .cloned()
                .collect();
            let mut extra_clips = Vec::new();
            {
                let mut seen: Vec<usize> = vec![m.model.clip_index];
                for spec in &directed_specs {
                    if seen.contains(&spec.clip_index) {
                        continue;
                    }
                    seen.push(spec.clip_index);
                    extra_clips.push((
                        spec.clip_index,
                        asset_server.load(
                            GltfAssetLabel::Animation(spec.clip_index)
                                .from_asset(m.model.path.clone()),
                        ),
                    ));
                }
            }
            gate.pending.push(PendingGltf {
                name: m.name.clone(),
                path: m.model.path.clone(),
                scene_handle,
                clip_handle,
                clip_index: m.model.clip_index,
                extra_clips,
                directed_specs,
                outline: m.outline,
                material: m.material.clone(),
                transform: Transform::from_translation(Vec3::from_array(m.position))
                    .with_rotation(Quat::from_euler(
                        EulerRot::XYZ,
                        m.rotation_euler_deg[0].to_radians(),
                        m.rotation_euler_deg[1].to_radians(),
                        m.rotation_euler_deg[2].to_radians(),
                    ))
                    .with_scale(Vec3::from_array(m.scale)),
            });
        }
        // WP-E: pose tracks, rest-pose resets and node attachments.
        if !scene.rig.is_empty() {
            gate.rig_pending = true;
            commands.insert_resource(crate::rig::CharacterRig::from_plan(&scene.rig));
        }
        gate.ready = false;
        eprintln!(
            "gltf load gate: loading {} model(s) before tick 0",
            gate.pending.len()
        );
    }

    // CSM map size (loop 10): `DirectionalLightShadowMap` is ONE
    // global resource (`LightPlugin` init-resources the 2048 default),
    // so it is set here, once, from the first directional light that
    // names a size — `convert` already proved at most one distinct
    // value is set. An `insert_resource` in this startup system lands
    // before the first frame's extract (same ordering as the other
    // resource inserts above), so the render world sees it from frame
    // 0. No light naming a size = the Bevy default stands untouched.
    if let Some(size) = scene
        .lights
        .iter()
        .filter_map(|l| l.shadow_map_size)
        .next()
    {
        commands.insert_resource(DirectionalLightShadowMap {
            size: size as usize,
        });
    }

    // Cookie occlusion (item 2): the k-th occluding light (scene
    // order) gets layer 1+k for its masks; the light itself goes on
    // layers {0, 1+k} (§2.6). Non-occluding lights get no component
    // (default layer 0).
    let mut occluding_ordinal: usize = 0;
    let mut occlusion_layer: Vec<Option<usize>> = Vec::with_capacity(scene.lights.len());
    for l in scene.lights.iter() {
        if l.cookie.as_ref().map(|c| c.occludes).unwrap_or(false) {
            occlusion_layer.push(Some(occluding_ordinal));
            occluding_ordinal += 1;
        } else {
            occlusion_layer.push(None);
        }
    }

    let mut cookie_images: Vec<(*const crate::cookie::LightCookie, Handle<Image>)> = Vec::new();
    for (i, light) in scene.lights.iter().enumerate() {
        // The first light is the preset sun when an environment is set
        // (its position/intensity were resolved in `convert`); give it
        // the preset's warm/cool color. Other lights stay white.
        let color = match (&scene.environment, i) {
            (Some(env), 0) => Color::srgb_u8(
                env.sun_light_color[0],
                env.sun_light_color[1],
                env.sun_light_color[2],
            ),
            _ => Color::WHITE,
        };
        // Many lights: an authored (and possibly hue-varied) colour;
        // `convert` refuses one on the preset-sun light.
        let color = match light.extras.color {
            Some([r, g, b]) => Color::srgb(r, g, b),
            None => color,
        };
        // `[light.cookie]`: the baked mask becomes one image asset,
        // attached below through Bevy's light-texture components
        // (`pbr_light_textures`). No cookie = no asset, no component.
        // One image per distinct cookie: the instances of an expanded
        // row share one `Arc`, so they share one asset too.
        // `[[light]] name`: the marker `param` tracks find this light by.
        let light_name = light.name.as_ref().map(|row| SceneLightName {
            row: row.clone(),
            instance: light.extras.instance.map(|(i, _)| i),
        });
        let cookie_image = light.cookie.as_ref().map(|c| {
            let key = std::sync::Arc::as_ptr(c);
            match cookie_images.iter().find(|(k, _)| *k == key) {
                Some((_, h)) => h.clone(),
                None => {
                    let h = images.add(c.image());
                    cookie_images.push((key, h.clone()));
                    h
                }
            }
        });
        match light.kind {
            LightKind::Point => {
                let defaults = PointLight::default();
                let point_entity = commands.spawn((
                    TimelineLight,
                    PointLight {
                        intensity: light.intensity,
                        color,
                        shadow_maps_enabled: light.extras.shadow_maps,
                        range: light.extras.range.unwrap_or(defaults.range),
                        radius: light.extras.radius.unwrap_or(defaults.radius),
                        // WP-B3: both false unless the scene asks
                        // (Bevy's defaults), so other scenes spawn the
                        // identical component.
                        contact_shadows_enabled: light.contact_shadows,
                        soft_shadows_enabled: light.soft_shadows == SoftShadows::On,
                        ..default()
                    },
                    Transform::from_translation(Vec3::from_array(
                        light.position.expect("point light always has a position"),
                    )),
                )).id();
                // Volumetric point light: `convert` proved an enabled
                // [volumetrics] table exists; the fog raymarch samples
                // this light's shadow cubemap (when it has one).
                if light.volumetric {
                    commands.entity(point_entity).insert(VolumetricLight);
                }
                if let Some(n) = light_name.clone() {
                    commands.entity(point_entity).insert(n);
                }
                if let Some(image) = cookie_image.clone() {
                    // The same mask on all six faces, laid out
                    // +x -x +y -y -z +z left to right (cookie.rs bakes
                    // six copies side by side).
                    commands.entity(point_entity).insert(bevy::light::PointLightTexture {
                        image,
                        cubemap_layout: bevy::camera::primitives::CubemapLayout::SequenceHorizontal,
                    });
                }
                // Cookie occlusion (item 2): six quads, a cube shell at distance
                // d (§2.7 point derivation; face order +X -X +Y -Y -Z +Z, the
                // image column order). Each face gets its own image (flip per
                // §2.7) and material, on this light's layer only.
                if let Some(k) = occlusion_layer[i] {
                    let c = light.cookie.as_ref().expect("occludes implies a cookie");
                    let pos = Vec3::from_array(
                        light.position.expect("point light always has a position"),
                    );
                    let d = crate::cookie::occlusion_distance(light.range.unwrap_or(20.0));
                    let occ_images = c.occlusion_images(crate::cookie::CookieLightKind::Point);
                    debug_assert_eq!(occ_images.len(), 6);
                    let axes = [
                        Vec3::X,
                        Vec3::NEG_X,
                        Vec3::Y,
                        Vec3::NEG_Y,
                        Vec3::NEG_Z,
                        Vec3::Z,
                    ];
                    commands.entity(point_entity).insert(
                        bevy::camera::visibility::RenderLayers::from_layers(&[0, 1 + k]),
                    );
                    for (face, axis) in axes.iter().enumerate() {
                        let rot = if *axis == Vec3::NEG_Z {
                            // from_rotation_arc is implementation-defined for the
                            // antiparallel case; the -Z face gets an explicit 180
                            // deg turn about Y (§2.7).
                            Quat::from_rotation_y(std::f32::consts::PI)
                        } else {
                            Quat::from_rotation_arc(Vec3::Z, *axis)
                        };
                        let mat = std_materials.add(StandardMaterial {
                            base_color_texture: Some(images.add(occ_images[face].clone())),
                            alpha_mode: AlphaMode::Mask(0.5),
                            base_color: Color::WHITE,
                            cull_mode: None,
                            ..default()
                        });
                        commands.spawn((
                            Mesh3d(meshes.add(Mesh::from(Plane3d::new(Vec3::Z, Vec2::splat(d))))),
                            MeshMaterial3d(mat),
                            Transform::from_translation(pos + *axis * d).with_rotation(rot),
                            bevy::camera::visibility::RenderLayers::from_layers(&[1 + k]),
                        ));
                    }
                }
            }
            LightKind::Spot => {
                // A spot light points along its transform's forward
                // (-Z); the rotation is the minimal arc from -Z onto the
                // authored direction, the same convention as the
                // directional light below. That arc also fixes the
                // cookie's orientation (its +V axis is the rotated -Y).
                let axis = Vec3::from_array(
                    light.direction.expect("spot light always has a direction"),
                );
                let mut spot = SpotLight {
                    intensity: light.intensity,
                    color,
                    shadow_maps_enabled: true,
                    inner_angle: light.inner_angle.unwrap_or(0.0).to_radians(),
                    outer_angle: light.outer_angle.unwrap_or(45.0).to_radians(),
                    contact_shadows_enabled: light.contact_shadows,
                    soft_shadows_enabled: light.soft_shadows == SoftShadows::On,
                    ..default()
                };
                if let Some(r) = light.range {
                    spot.range = r;
                }
                if let Some(r) = light.extras.radius {
                    spot.radius = r;
                }
                let e = commands
                    .spawn((
                        TimelineLight,
                        spot,
                        Transform::from_translation(Vec3::from_array(
                            light.position.expect("spot light always has a position"),
                        ))
                        .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, axis)),
                    ))
                    .id();
                // Volumetric spot light: `convert` proved an enabled
                // [volumetrics] table exists; the fog raymarch samples
                // this light's shadow map.
                if light.volumetric {
                    commands.entity(e).insert(VolumetricLight);
                }
                if let Some(n) = light_name.clone() {
                    commands.entity(e).insert(n);
                }
                if let Some(image) = cookie_image.clone() {
                    commands
                        .entity(e)
                        .insert(bevy::light::SpotLightTexture { image });
                }
                // Cookie occlusion (item 2): one quad spanning the cone
                // cross-section at d from the light (§2.7 spot derivation — mesh
                // uv == cookie uv, no flip). The quad is on this light's layer
                // only (§2.6); the light joins it there.
                if let Some(k) = occlusion_layer[i] {
                    let c = light.cookie.as_ref().expect("occludes implies a cookie");
                    let dir = Vec3::from_array(
                        light.direction.expect("spot light always has a direction"),
                    );
                    let pos =
                        Vec3::from_array(light.position.expect("spot light always has a position"));
                    let range = light.range.unwrap_or(20.0);
                    let d = crate::cookie::occlusion_distance(range);
                    let half = d * light.outer_angle.unwrap_or(45.0).to_radians().tan();
                    let rot = Quat::from_rotation_arc(Vec3::NEG_Z, dir);
                    let occ_images = c.occlusion_images(crate::cookie::CookieLightKind::Spot);
                    debug_assert_eq!(occ_images.len(), 1);
                    let mat = std_materials.add(StandardMaterial {
                        base_color_texture: Some(images.add(occ_images[0].clone())),
                        alpha_mode: AlphaMode::Mask(0.5),
                        base_color: Color::WHITE,
                        cull_mode: None,
                        ..default()
                    });
                    commands
                        .entity(e)
                        .insert(bevy::camera::visibility::RenderLayers::from_layers(&[
                            0,
                            1 + k,
                        ]));
                    commands.spawn((
                        Mesh3d(meshes.add(Mesh::from(Plane3d::new(Vec3::Z, Vec2::splat(half))))),
                        MeshMaterial3d(mat),
                        Transform::from_translation(pos + dir * d).with_rotation(rot),
                        bevy::camera::visibility::RenderLayers::from_layers(&[1 + k]),
                    ));
                }
            }
            LightKind::Rect => {
                // WP-B3: Bevy's `RectLight` lies in its local XY plane
                // and lights along local -Z, so the rotation is the
                // minimal arc from -Z onto the authored direction (the
                // spot convention): `width` runs along the rotated X.
                let axis = Vec3::from_array(light.direction.expect("rect light always has a direction"));
                let [width, height] = light.rect_size.expect("rect light always has a size");
                let defaults = bevy::light::RectLight::default();
                let e = commands
                    .spawn((
                        TimelineLight,
                        bevy::light::RectLight {
                            color,
                            intensity: light.intensity,
                            range: light.range.unwrap_or(defaults.range),
                            width,
                            height,
                        },
                        Transform::from_translation(Vec3::from_array(
                            light.position.expect("rect light always has a position"),
                        ))
                        .with_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, axis)),
                    ))
                    .id();
                if let Some(n) = light_name.clone() {
                    commands.entity(e).insert(n);
                }
            }
            LightKind::Directional => {
                // Bevy shines a directional light along its transform's
                // forward (-Z); `direction` is the travel direction, so
                // the rotation takes -Z onto it (`from_rotation_arc`
                // handles the antiparallel case). Translation is
                // meaningless for a directional light (only the rotation
                // is read: `dir_to_light = transform.back()`), so the
                // light sits at the origin. Shadows are opt-in per
                // scene (`shadows = true`): with no CSM keys the map
                // size (2048) and cascade config (4 cascades, max 150)
                // are Bevy's defaults — `LightPlugin` init-resources
                // the map size and `CascadeShadowConfig` is a
                // `#[require]` component on `DirectionalLight`, so
                // nothing else is inserted here. Default `false` = the
                // loop-5 behavior exactly. With any CSM key set, the
                // config below replaces the `#[require]` default with
                // the authored one (same insert-on-the-spawned-entity
                // pattern as the loop-9 `VolumetricLight` insert); the
                // map size itself was already set as a resource above.
                // `convert` validated every value, so `build()` cannot
                // panic: num in 1..=4, first far > 0.1, max > 0.1
                // (and > first far when num > 1), overlap in [0, 1).
                let travel = Vec3::from_array(
                    light
                        .direction
                        .expect("directional light always has a direction"),
                );
                let rotation = Quat::from_rotation_arc(Vec3::NEG_Z, travel);
                let light_entity = commands
                    .spawn((
                        TimelineLight,
                        DirectionalLight {
                            illuminance: light.intensity,
                            color,
                            shadow_maps_enabled: light.shadows,
                            contact_shadows_enabled: light.contact_shadows,
                            soft_shadow_size: match light.soft_shadows {
                                SoftShadows::Size(v) => Some(v),
                                _ => None,
                            },
                            ..default()
                        },
                        Transform::from_rotation(rotation),
                    ))
                    .id();
                // WP-B3: the atmosphere's visible sun disk (Bevy reads
                // `SunDisk` on the directional light; absent = Bevy's
                // `SunDisk::EARTH`). Only when the light sets it.
                if let Some([angle_deg, intensity]) = light.sun_disk {
                    commands.entity(light_entity).insert(bevy::light::SunDisk {
                        angular_size: angle_deg.to_radians(),
                        intensity,
                    });
                }
                if light.cascades.is_some()
                    || light.cascade_first_far.is_some()
                    || light.cascade_max_distance.is_some()
                    || light.cascade_overlap.is_some()
                {
                    let config = CascadeShadowConfigBuilder {
                        num_cascades: light.cascades.unwrap_or(4) as usize,
                        minimum_distance: 0.1,
                        maximum_distance: light.cascade_max_distance.unwrap_or(150.0),
                        first_cascade_far_bound: light.cascade_first_far.unwrap_or(10.0),
                        overlap_proportion: light.cascade_overlap.unwrap_or(0.2),
                    }
                    .build();
                    commands.entity(light_entity).insert(config);
                }
                // Volumetric light (loop 9): `convert` already proved
                // this light has `shadows = true` and an enabled
                // `[volumetrics]` table, so the marker always has a
                // shadow map to sample and a volume to scatter in.
                if light.volumetric {
                    commands.entity(light_entity).insert(VolumetricLight);
                }
                if let Some(n) = light_name.clone() {
                    commands.entity(light_entity).insert(n);
                }
                // Cookie: Bevy projects a directional light texture
                // orthographically through the light's full transform
                // (one tile spans local [-1, 1]), so the transform is
                // scaled by `size / 2` and moved to `center` — only when
                // a cookie is set. Lighting and shadow cascades read the
                // rotation alone, so neither changes.
                if let (Some(image), Some(c)) = (cookie_image.clone(), light.cookie.as_ref()) {
                    commands.entity(light_entity).insert((
                        Transform::from_rotation(rotation)
                            .with_translation(Vec3::from_array(c.center))
                            .with_scale(Vec3::new(c.size[0] * 0.5, c.size[1] * 0.5, 1.0)),
                        bevy::light::DirectionalLightTexture {
                            image,
                            tiled: c.tiled,
                        },
                    ));
                }
                // Cookie occlusion (item 2): one tile-sized quad on the light axis
                // through the cookie `center`, at the fog-box boundary depth
                // (§2.7 directional derivation — mesh uv is the cookie uv with
                // both axes flipped, so the occlusion image is the mask rotated
                // 180 deg). `convert` (V3) already proved the tile covers the fog
                // box; the placement helper is the same one V3 calls.
                if let Some(k) = occlusion_layer[i] {
                    let c = light.cookie.as_ref().expect("occludes implies a cookie");
                    let fog = scene
                        .volumetrics
                        .as_ref()
                        .expect("occludes implies volumetric, which implies a [volumetrics] table");
                    let (_, centre) = crate::cookie::directional_occlusion_placement(
                        c,
                        light
                            .direction
                            .expect("directional light always has a direction"),
                        fog.center,
                        fog.size,
                    );
                    let occ_images =
                        c.occlusion_images(crate::cookie::CookieLightKind::Directional);
                    debug_assert_eq!(occ_images.len(), 1);
                    let mat = std_materials.add(StandardMaterial {
                        base_color_texture: Some(images.add(occ_images[0].clone())),
                        alpha_mode: AlphaMode::Mask(0.5),
                        base_color: Color::WHITE,
                        cull_mode: None,
                        ..default()
                    });
                    commands.entity(light_entity).insert(
                        bevy::camera::visibility::RenderLayers::from_layers(&[0, 1 + k]),
                    );
                    commands.spawn((
                        Mesh3d(meshes.add(Mesh::from(Plane3d::new(Vec3::Z, Vec2::new(1.0, 1.0))))),
                        MeshMaterial3d(mat),
                        Transform::from_translation(Vec3::from_array(centre))
                            .with_rotation(rotation)
                            .with_scale(Vec3::new(c.size[0] * 0.5, c.size[1] * 0.5, 1.0)),
                        bevy::camera::visibility::RenderLayers::from_layers(&[1 + k]),
                    ));
                }
                // Occlusion culling (loop 10): a directional-light
                // shadow view gets `OcclusionCulling` when the LIGHT
                // entity carries the component (bevy_pbr `light.rs`) —
                // so its shadow cascades are culled. Point-light
                // shadow views never get it (their `ShadowView`
                // creation inserts no such component).
                if culling_on {
                    commands.entity(light_entity).insert(OcclusionCulling);
                }
            }
        }
    }

    // Camera starting pose: first keyframe of the first camera_position
    // track + its look-at track, if any; else the M1 demo pose. The
    // look-at resolution is the same as the runtime's
    // (`Timeline::look_at_track_for`: paired by name, else the lone
    // look-at track) — the pose here only stands until `apply_timeline`
    // runs on frame 0, which overwrites it whenever camera tracks exist.
    let mut cam_transform =
        Transform::from_xyz(-2.5, 4.5, 9.0).looking_at(Vec3::ZERO, Vec3::Y);
    if let Some(pos_track) = scene
        .timeline
        .tracks
        .iter()
        .find(|t| t.kind == TrackKind::CameraPosition)
    {
        if let Some(pos) = pos_track.sample_vec3(pos_track.keyframes[0].frame) {
            let target = scene
                .timeline
                .look_at_track_for(&pos_track.name)
                .and_then(|t| t.sample_vec3(t.keyframes[0].frame))
                .unwrap_or(Vec3::ZERO);
            cam_transform = Transform::from_xyz(pos.x, pos.y, pos.z).looking_at(target, Vec3::Y);
        }
    }
    // `[[camera]]` (or a camera-only animated knob): the camera system
    // owns pose + projection from frame 0 on; the spawn already takes
    // the frame-0 values. No cameras = nothing here, the legacy spawn.
    let scene_cameras = (!scene.cameras.is_empty()).then(|| {
        crate::scene_camera::SceneCameras::build(
            scene.cameras.clone(),
            &scene.timeline,
            scene.dof.sensor_height,
        )
        .with_dof_aperture(scene.dof.aperture_f_stops)
    });
    if let Some(sc) = &scene_cameras {
        cam_transform = sc.transform_at(&scene.timeline, 0, None).1;
    }
    let cam = commands
        .spawn((
            TimelineCamera,
            Camera3d::default(),
            scene.post.tonemapping,
            cam_transform,
        ))
        .id();
    if let Some(sc) = &scene_cameras {
        let spec = crate::scene_camera::active_camera(&sc.cameras, &scene.timeline, 0);
        commands
            .entity(cam)
            .insert(spec.projection_at(&scene.timeline, 0, None));
        // WP-B1 camera exposure: only when some [[camera]] sets one
        // (ev100 or the physical aperture / shutter / ISO form); the
        // frame-0 value, rewritten each frame by `apply_scene_cameras`.
        // Otherwise the camera keeps Bevy's required default
        // `Exposure` (ev100 9.7), untouched.
        if sc.exposure_any {
            commands.entity(cam).insert(sc.exposure_at(&scene.timeline, 0, None));
        }
    }
    // Loop 11 (web): no RenderJob on web, so no offscreen target — the
    // camera renders to the primary window. Native always has a job,
    // so this insert is the old behaviour, unchanged.
    if let Some(rt) = render_target {
        commands.entity(cam).insert(rt);
    }
    // Many lights: `[lighting]` (point shadow map size, the camera's
    // ClusterConfig, CPU/GPU clustering). Absent = nothing inserted.
    if let Some(lighting) = &scene.lighting {
        crate::many_lights::apply_lighting(&mut commands, cam, lighting);
    }
    // Loop 7 `[post] bloom`: Bevy's `Bloom` component runs the bloom
    // pass (before tonemapping) on this view's main texture; its
    // `#[require(Hdr)]` auto-inserts the HDR main texture, so the
    // thresholds run in HDR space. No `Bloom` = no bloom pass, no Hdr
    // — the pre-loop-7 pipeline, bit-identical.
    if let Some(bloom) = scene.post.bloom_component() {
        commands.entity(cam).insert(bloom);
    }
    // Loop 7 `[post]` HDR policy: a non-linear tonemapper implies the
    // HDR path (see `headless::tonemapping_needs_hdr` for the mechanism
    // and the measured LDR asymmetry — PBR full, toon shells-only,
    // flat zero). With `Hdr` the fullscreen node applies the curve
    // once, uniformly, to every style; the in-shader path switches off
    // so nothing is applied twice. `linear` / `none` stay LDR.
    if tonemapping_needs_hdr(scene.post.tonemapping) {
        commands.entity(cam).insert(Hdr);
    }
    // WP-B1 `[color-grading]`: Bevy's `ColorGrading` on the camera
    // (a required component of `Camera3d`, so the camera already has
    // the identity default; the table replaces it). Bevy applies it in
    // two places, like the tonemapper: the fullscreen tonemapping node
    // (HDR cameras) and the in-shader `tone_mapping()` call (LDR,
    // which only PBR makes — the toon / flat shaders never call it).
    // So grading implies `Hdr`, exactly like a non-linear tonemapper:
    // the fullscreen node then grades every style once. No table =
    // neither insert, bit-identical to before.
    if let Some(grading) = scene.post.color_grading_component() {
        commands.entity(cam).insert((grading, Hdr));
    }
    // WP-J2: per-channel lift / gamma / gain after the tonemapper (the
    // pass exists only in scenes with the table; see `channel_grade`).
    if let Some(c) = scene.post.channel_grade {
        commands.entity(cam).insert(c);
    }
    // Loop 9 `[ao]`: Bevy's screen-space ambient occlusion on the
    // camera. `Msaa::Off` is inserted first and only together with
    // the component: SSAO extract skips any camera whose MSAA is not
    // off (see `AoSettings`), and every camera otherwise carries
    // Bevy's default MSAA 4x. The component's `#[require]` auto-inserts
    // the `DepthPrepass` + `NormalPrepass` the SSAO compute passes
    // read — no other camera change. Off = neither insert happens
    // and the render is bit-identical to before.
    if let Some(ssao) = scene.ao.ssao_component() {
        commands.entity(cam).insert(Msaa::Off);
        commands.entity(cam).insert(ssao);
    }
    // Loop 10 `[aa]` MSAA: the explicit sample count, inserted only
    // when the table sets one — absent = nothing inserted, the camera
    // keeps Bevy's default Sample4. Placed here, next to the AO
    // block, because the two share the `Msaa` component: `convert`
    // already hard-errors `[ao]` + `msaa` != 0, so the only overlap
    // is `msaa = 0` + AO, where both inserts are the identical
    // `Msaa::Off` value.
    if let Some(msaa) = scene.aa.msaa_component() {
        commands.entity(cam).insert(msaa);
    }
    // WP-B4 `[transparency] order_independent`: Bevy's OIT on the
    // camera. The plugin is part of `CorePipelinePlugin` (registered in
    // every App); the component alone switches it on for this view.
    // Bevy panics on OIT with MSAA (`oit/mod.rs` `check_msaa`), so
    // `Msaa::Off` comes with it (`convert` refuses an explicit
    // `[aa] msaa = 4`). Inserted in the spawn command batch, so the
    // first `Changed<Camera3d>` lets Bevy add `TEXTURE_BINDING` to the
    // depth texture the resolve pass reads. Absent = nothing inserted.
    if let Some(oit) = scene.transparency.oit_component() {
        commands.entity(cam).insert((Msaa::Off, oit));
    }
    // Loop 10 `[aa]` FXAA / SMAA (Phase 2): the post AA components,
    // inserted only when the table switches them on. `convert`
    // already hard-errors `fxaa` + `smaa` together and `smaa`
    // without `msaa = 0`, so no overlap is possible here. Off =
    // nothing inserted, bit-identical to before. FXAA runs after
    // tonemapping, SMAA in three passes; both are pure functions
    // of the finished frame (see `AaSettings`).
    if let Some(fxaa) = scene.aa.fxaa_component() {
        commands.entity(cam).insert(fxaa);
    }
    if let Some(smaa) = scene.aa.smaa_component() {
        commands.entity(cam).insert(smaa);
    }
    // WP-B1 `[aa] sharpening_strength`: Bevy's contrast adaptive
    // sharpening, a fullscreen pass after FXAA / SMAA (after
    // tonemapping) reading only the finished frame. Off = nothing
    // inserted, bit-identical to before.
    if let Some(cas) = scene.aa.cas_component() {
        commands.entity(cam).insert(cas);
    }
    // Loop 10 `[dof]`: Bevy's `DepthOfField` on the camera. No
    // prepass, no MSAA change (see `DofSettings`): the plugin reads
    // the view depth texture itself, multisampled or not. Off =
    // nothing inserted, bit-identical to before.
    if let Some(dof) = scene.dof.dof_component() {
        commands.entity(cam).insert(dof);
    }
    // Loop 10 `[motion-blur]`: Bevy's `MotionBlur` on the camera.
    // Its `#[require(MotionVectorPrepass)]` auto-inserts the prepass
    // — no other camera change. Off = nothing inserted,
    // bit-identical to before. See `MotionBlurSettings` for the
    // frame-0 / sharding determinism notes.
    if let Some(motion_blur) = scene.motion_blur.motion_blur_component() {
        commands.entity(cam).insert(motion_blur);
    }
    // Loop 10 decals + culling: the camera needs a `DepthPrepass` for
    // both — forward decals project from it, and occlusion culling
    // requires it (without one the `OcclusionCulling` component is
    // ignored). Inserted only when a scene asks for one of them, so
    // every existing scene is untouched.
    // WP8 soft particles read the same depth prepass; it is inserted
    // only when an emitter sets `soft_distance`.
    let soft_particles = scene.sim_emitters.iter().any(|e| e.soft_distance > 0.0);
    if !scene.decals.is_empty() || culling_on || soft_particles {
        commands.entity(cam).insert(DepthPrepass);
    }
    if culling_on {
        commands.entity(cam).insert(OcclusionCulling);
    }
    // Loop 10 transparency / refraction: Bevy's screen-space
    // transmission only happens when the camera carries
    // `ScreenSpaceTransmission` — without it, a material with
    // `specular_transmission > 0` silently falls back to opaque
    // routing (`bevy_pbr/src/material.rs`: `has_transmission` is
    // `Has<ScreenSpaceTransmission>` on the camera) and the glass
    // renders as a solid sphere. The engine therefore inserts the
    // component whenever any entity — or the water surface — uses
    // specular transmission. `steps = 1` (default): one transmission
    // texture copy before the whole transmissive phase, so
    // transmissive objects refract the opaque scene only, not each
    // other (a documented Bevy limit — see the spec). No component
    // = no transmissive material = the pre-loop-10 pipeline,
    // bit-identical. (`diffuse_transmission` needs no component: it
    // is an opaque-pass term.)
    let needs_transmission = scene
        .entities
        .iter()
        .any(|e| e.material.needs_transmission_pass())
        || scene
            .water
            .as_ref()
            .is_some_and(|w| w.transmission > 0.0)
        // WP-B2: a glTF model with KHR_materials_transmission
        // (`transmissionFactor > 0`) needs the same camera component.
        || scene.models.iter().any(|m| m.model.has_transmission);
    // WP-B4: `[transparency] transmission_steps` / `transmission_quality`
    // override the component's fields; without them it is Bevy's
    // default, exactly as before.
    if needs_transmission {
        commands
            .entity(cam)
            .insert(scene.transparency.transmission_component());
    }
    // Loop 9 `[gi]`: sky image-based lighting. The view environment
    // map REPLACES the flat AmbientLight (inserting both would
    // double-count the ambient) — it is built from the preset sky
    // colour, with the diffuse map Lambertian-convolved on the CPU
    // (see `crate::gi::sky_environment_map`). PBR only, and
    // `convert` already hard-errors `[gi]` without a preset, so
    // `scene.environment` is Some whenever `scene.gi` is. Loop 10:
    // when `[sky]` is also present, the cubemap is built from the
    // sky's resolved zenith/horizon gradient instead of the flat
    // preset colour — one sky model, shared by the dome and the GI
    // (see `crate::gi::sky_environment_map_gradient`). A `[gi]`-only
    // scene keeps the flat sky and its pin.
    if let Some(gi_settings) = &scene.gi {
        let env = scene
            .environment
            .as_ref()
            .expect("[gi] implies [environment] (validated in convert)");
        let env_map = match &scene.sky {
            Some(sky_settings) => crate::gi::sky_environment_map_gradient(
                &mut images,
                sky_settings.zenith,
                sky_settings.horizon,
                gi_settings.intensity,
            ),
            None => crate::gi::sky_environment_map(&mut images, env.sky, gi_settings.intensity),
        };
        commands.entity(cam).insert(env_map);
    }
    // Loop 10 `[reflections]` SSR: Bevy's screen-space reflections on
    // the camera. The component's `#[require]` auto-inserts the
    // `DepthPrepass` + `DeferredPrepass` SSR reads (the deferred
    // G-buffer + depth), so this camera renders deferred while every
    // other scene stays forward — per-view, no global switch. `Msaa::Off`
    // is inserted explicitly (Bevy's `check_msaa` would disable MSAA
    // on deferred views anyway, with a warning — the `[ao]` precedent
    // is explicit over warn-path). Off = neither insert happens and
    // the render is bit-identical to before.
    if let Some(ssr) = scene.reflections.ssr_component() {
        commands.entity(cam).insert(Msaa::Off);
        commands.entity(cam).insert(ssr);
    }
    // Loop 10 `[reflections.probe]`: one reflection probe — a Bevy
    // `LightProbe` box carrying an `EnvironmentMapLight` cubemap
    // authored from the probe preset's sky colour (same builder as
    // `[gi]`). `ParallaxCorrection::Auto` is what makes it a probe
    // rather than a second view env map: reflections are corrected
    // for the fragment's position inside the box. The box size is the
    // entity's transform scale (Bevy: the probe is a unit cube scaled
    // by the transform). `convert` already validated the preset, so
    // `environment_preset` cannot return `None` here.
    if let Some(probe) = &scene.reflections.probe {
        let probe_env = environment_preset(&probe.preset)
            .expect("[reflections.probe] preset validated in convert");
        let probe_map =
            crate::gi::sky_environment_map(&mut images, probe_env.sky, probe.intensity);
        commands.spawn((
            LightProbe {
                falloff: Vec3::from_array(probe.falloff),
            },
            probe_map,
            ParallaxCorrection::Auto,
            Transform::from_translation(Vec3::from_array(probe.position))
                .with_scale(Vec3::from_array(probe.size)),
        ));
    }
    // WP-C1 / C2 `[[probe]]`: Bevy light probes (reflection probes
    // through GeneratedEnvironmentMapLight, irradiance volumes). Empty
    // = nothing spawned.
    if !scene.probes.is_empty() {
        crate::scene_file::probes_spawn(&mut commands, &mut images, &scene.probes);
    }
    // Loop 9 `[post]` cheap wins: Bevy's native `Vignette` /
    // `ChromaticAberration` run in the effect-stack pass (before
    // tonemapping); the engine's `DirectorFilmGrain` /
    // `DirectorAutoExposure` run in the custom passes in `post.rs`.
    // Auto-exposure meters in HDR linear space, so it implies `Hdr`
    // exactly like bloom does (same policy, same reason); vignette,
    // chromatic aberration and grain need no HDR and stay on the LDR
    // path when nothing else implies it.
    if let Some(vignette) = scene.post.vignette_component() {
        commands.entity(cam).insert(vignette);
    }
    if let Some(chromatic_aberration) = scene.post.chromatic_aberration_component() {
        commands.entity(cam).insert(chromatic_aberration);
    }
    // WP-B1 `[post] lens_distortion_*`: Bevy's `LensDistortion`, the
    // third effect of the same effect-stack pass (before tonemapping).
    if let Some(lens) = scene.post.lens_distortion_component() {
        commands.entity(cam).insert(lens);
    }
    if let Some(film_grain) = scene.post.film_grain_component() {
        commands.entity(cam).insert(film_grain);
    }
    if let Some(halftone) = scene.post.halftone_component() {
        commands.entity(cam).insert(halftone);
    }
    // Shader patch (loop 11, post hook): the fullscreen pass in
    // `post.rs` reads this component (uniforms) + the generated shader
    // path (process-wide static, set in `prepare_patch`). Only for the
    // post hook — material hooks ride in the material uniforms instead.
    if let Some(patch) = &scene.shader_patch {
        if patch.hook == crate::shader_patch::ShaderPatchHook::PostColor {
            commands.entity(cam).insert(crate::post::DirectorShaderPatch {
                uniforms: patch.uniform_values(),
            });
        }
    }
    if let Some(auto_exposure) = scene.post.auto_exposure_component() {
        commands.entity(cam).insert(auto_exposure);
        commands.entity(cam).insert(Hdr);
    }
    // WP-B3 `[shadows]`: the camera's shadow filter and Bevy contact
    // shadows (`ContactShadows` requires `DepthPrepass`, which Bevy
    // inserts with it). Absent = nothing inserted.
    if let Some(filter) = scene.shadows.filter_component() {
        commands.entity(cam).insert(filter);
    }
    if let Some(contact) = scene.shadows.contact_component() {
        commands.entity(cam).insert(contact);
    }
    // WP-B3 `[skybox]`: Bevy's `Skybox` from the decoded cubemap, and
    // with `environment_light = true` Bevy's
    // `GeneratedEnvironmentMapLight` filtering the same image into the
    // diffuse / specular maps on the GPU (it replaces the flat ambient
    // as the scene's ambient term, like `[gi]`). Absent = nothing.
    if let Some(sb) = &scene.skybox {
        let image = images.add(sb.cubemap.image());
        commands.entity(cam).insert(sb.skybox_component(image.clone()));
        if let Some(env) = sb.environment_component(image) {
            commands.entity(cam).insert(env);
        }
    }
    // WP-B3 `[atmosphere]`: one `Atmosphere` entity (its on-add hook
    // places the planet centre `inner_radius` below the origin) with
    // Bevy's Earth medium, plus `AtmosphereSettings` on the camera
    // (which requires `Hdr`), and optionally the atmosphere's
    // environment light. Absent = nothing.
    if let Some(atmo) = &scene.atmosphere {
        let medium = scattering_media
            .as_mut()
            .expect("ScatteringMedium assets exist (bevy_light LightPlugin)")
            .add(bevy::light::atmosphere::ScatteringMedium::default().with_density_multiplier(atmo.density));
        commands.spawn(bevy::light::Atmosphere {
            inner_radius: atmo.inner_radius,
            outer_radius: atmo.outer_radius,
            ground_albedo: Vec3::from_array(atmo.ground_albedo),
            medium,
        });
        commands.entity(cam).insert(atmo.settings_component());
        // Bevy composites the sky as `inscattering * exposure +
        // transmittance * background` (atmosphere/render_sky.wesl), so
        // the background is what lies beyond the atmosphere: space.
        // The style's clear colour there would tint the sky and would
        // not follow the camera exposure, so it is black. ([environment]
        // and transparent output are refused next to [atmosphere].)
        clear_color.0 = Color::BLACK;
        if let Some((intensity, size)) = atmo.environment {
            commands.entity(cam).insert(bevy::light::AtmosphereEnvironmentMapLight {
                intensity,
                size: UVec2::splat(size),
                ..Default::default()
            });
        }
    }
    // WP-A2 `[output] format = "exr"`: the frame is scene-linear, so
    // the display steps are switched off — `Tonemapping::None` (the
    // fullscreen tonemapping node returns early, and on an LDR camera
    // the in-shader tonemap and its dither are not compiled in:
    // `TONEMAP_IN_SHADER` is only set for an enabled tonemapper) and
    // `DebandDither::Disabled`. Everything else (HDR or not, bloom,
    // effect stack, auto-exposure, DOF, volumetrics) stays as the
    // scene asks; post-tonemap passes are refused at parse time
    // (`check_format_compat`). png8 / png16: nothing inserted.
    if scene.output.format == crate::frame_format::FrameFormat::Exr {
        commands.entity(cam).insert((
            bevy::core_pipeline::tonemapping::Tonemapping::None,
            bevy::render::view::DebandDither::Disabled,
        ));
    }
    // Distance fog + ambient light from the environment preset (fog is
    // sampled by PBR, toon, and flat alike — see the fn docs; ambient
    // is a per-camera override in Bevy 0.20, and toon/flat sample it too
    // from the live view uniform, gated by the marker resource inserted
    // here). Fog color matches the sky so distant ground fades into it.
    // WP-G: `[lighting] ambient_color / ambient_brightness` set the
    // camera's flat ambient light with or without a preset (and under
    // [gi], where the preset adds none and Bevy's global default
    // applies). An unset key keeps today's value: the preset's
    // brightness (without [gi]) or Bevy's global default, white x 80.
    let lighting_ambient = scene.lighting.as_ref().filter(|l| l.sets_ambient());
    if let Some(l) = lighting_ambient {
        let base = match (&scene.environment, scene.gi.is_none()) {
            (Some(env), true) => env.ambient_brightness,
            _ => crate::many_lights::BEVY_DEFAULT_AMBIENT_BRIGHTNESS,
        };
        let color = l
            .ambient_color
            .map(|c| Color::srgb_u8(c[0], c[1], c[2]))
            .unwrap_or(Color::WHITE);
        commands.entity(cam).insert(AmbientLight {
            color,
            brightness: l.ambient_brightness.unwrap_or(base),
            ..default()
        });
    }
    if let Some(env) = &scene.environment {
        // No flat ambient under GI: the environment map IS the
        // ambient now (see the `[gi]` block above).
        if scene.gi.is_none() && lighting_ambient.is_none() {
            commands.entity(cam).insert(AmbientLight {
                color: Color::WHITE,
                brightness: env.ambient_brightness,
                ..default()
            });
        }
        if env.fog_density > 0.0 {
            let mut fog = DistanceFog {
                color: Color::srgb_u8(env.sky[0], env.sky[1], env.sky[2]),
                falloff: FogFalloff::Exponential {
                    density: env.fog_density,
                },
                ..default()
            };
            // Optional per-scene fog directional-light color: arms
            // Bevy's inscattering term (and the toon/flat replication
            // of it). Left at Bevy's default (transparent — term off)
            // when the scene does not set it.
            if let Some(c) = env.fog_directional_light_color {
                fog.directional_light_color =
                    Color::srgb_u8(c[0], c[1], c[2]);
            }
            commands.entity(cam).insert(fog);
        }
    }
    // Volumetric fog / light shafts (loop 9): Bevy's raymarched
    // pass, style-agnostic — it runs after the main pass and before
    // early post-processing, compositing onto the finished frame, so
    // shafts appear in pbr, toon and flat alike with no per-style
    // shader work (unlike `DistanceFog`, which each shader samples).
    // `jitter` is 0.0 unless `[volumetrics] jitter` sets it (WP-J3).
    // The forked fog shader reads it as a fraction of one march step
    // and uses frame-independent noise (upstream Bevy would read a
    // world distance and add the frame count), so a dithered march is
    // still a pure function of the pixel. No density texture is ever
    // attached, so the density field is uniform and a fixed function
    // of the TOML parameters: nothing per-frame, nothing random.
    if let Some(vol) = &scene.volumetrics {
        commands.entity(cam).insert(VolumetricFog {
            ambient_color: Color::srgb_u8(
                vol.ambient_color[0],
                vol.ambient_color[1],
                vol.ambient_color[2],
            ),
            ambient_intensity: vol.ambient_intensity,
            jitter: vol.jitter,
            step_count: vol.step_count,
        });
        // Density noise: a baked, repeat-sampled 3D texture; the
        // offset scrolls per frame (`fog_noise::scroll_density`).
        let density_texture = vol
            .density_noise
            .as_ref()
            .map(|n| images.add(crate::fog_noise::build_image(n)));
        // `FogVolume` is a unit cube at the origin; the transform
        // positions/scales it into the authored box.
        let fog_volume = commands.spawn((
            FogVolume {
                fog_color: Color::srgb_u8(vol.color[0], vol.color[1], vol.color[2]),
                density_factor: vol.density,
                density_texture: density_texture.clone(),
                density_texture_offset: Vec3::ZERO,
                absorption: vol.absorption,
                scattering: vol.scattering,
                scattering_asymmetry: vol.scattering_asymmetry,
                light_tint: Color::srgb_u8(
                    vol.light_tint[0],
                    vol.light_tint[1],
                    vol.light_tint[2],
                ),
                light_intensity: vol.light_intensity,
            },
            Transform::from_translation(Vec3::from_array(vol.center))
                .with_scale(Vec3::from_array(vol.size)),
        )).id();
        if let Some(n) = &vol.density_noise {
            if n.scroll != [0.0; 3] {
                commands
                    .entity(fog_volume)
                    .insert(crate::fog_noise::DensityScroll(n.scroll));
            }
        }
        // WP-I5: `[[volumetrics.volumes]]`, spawned after the main box
        // in file order (Bevy blends the volumes of a view in its
        // query order, which follows the spawn order).
        for b in &vol.volumes {
            commands.spawn((
                FogVolume {
                    fog_color: Color::srgb_u8(b.color[0], b.color[1], b.color[2]),
                    density_factor: b.density,
                    density_texture: None,
                    density_texture_offset: Vec3::ZERO,
                    absorption: b.absorption,
                    scattering: b.scattering,
                    scattering_asymmetry: b.scattering_asymmetry,
                    light_tint: Color::srgb_u8(b.light_tint[0], b.light_tint[1], b.light_tint[2]),
                    light_intensity: b.light_intensity,
                },
                Transform::from_translation(Vec3::from_array(b.center)).with_scale(Vec3::from_array(b.size)),
                ExtraFogVolume,
            ));
        }
    }

    commands.insert_resource(TimelinePlayer::new(scene.timeline.clone()));
    if let Some(sc) = scene_cameras {
        commands.insert_resource(sc);
    }
    // `kind = "param"` tracks: no resource when there are none, so the
    // apply system is a no-op and existing scenes are unchanged.
    if let Some(p) = ParamTracks::from_scene(scene) {
        commands.insert_resource(p);
    }
}
