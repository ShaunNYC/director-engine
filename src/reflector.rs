//! Planar reflection (`[entity.reflector]`, WP-D1).
//!
//! A reflector is a flat shape entity (`shape = "plane"` or `"disc"`)
//! whose material adds the image of a second, mirrored camera on top of
//! its own `StandardMaterial` shading. Everything is built from Bevy
//! 0.20.1 pieces, following Bevy's own `examples/3d/mirror.rs` design:
//!
//! * **Mirrored camera.** One extra `Camera3d` per reflector renders to an
//!   offscreen `Image` (`RenderTarget::Image`). Its world matrix is the
//!   main camera's world matrix pre-multiplied by the reflection
//!   (Householder) matrix of the plane, `R = [I - 2nn^T | 2(n.p)n]`,
//!   exactly as in the Bevy example (`bevy::math::reflection_matrix`
//!   plus the plane offset) and in three.js `Reflector` / Godot. The
//!   reflected matrix has a negative determinant, so the camera sets
//!   Bevy's `Camera::invert_culling` (the mirrored winding).
//! * **Oblique near plane.** Bevy 0.20.1's `PerspectiveProjection` has
//!   `near_clip_plane` and applies Lengyel's oblique-frustum adjustment
//!   itself (`bevy_camera/src/projection.rs`,
//!   `adjust_perspective_matrix_for_clip_plane`). The plane is given in
//!   the mirrored camera's view space, pointing away from the main
//!   camera, so everything on the far side of the reflector (below a
//!   floor) is clipped out of the reflection.
//! * **Same aspect as the main view.** The texture is
//!   `resolution_scale` x the main target; Bevy's `camera_system` would
//!   refit the projection to the texture's rounded aspect, so the camera
//!   carries a `SubCameraView` covering the whole main frame
//!   (`full_size` = main size): Bevy then builds the projection with the
//!   main frame's exact aspect.
//! * **Sampling.** `ReflectorMaterial` is Bevy's `ExtendedMaterial` over
//!   the entity's own `StandardMaterial`. The fragment shader
//!   (`assets/shaders/director_reflector.wesl`) is Bevy's forward
//!   `pbr.wesl` path; after `apply_pbr_lighting` it mixes in the
//!   reflection texture sampled at the fragment's screen position (the
//!   same screen-space lookup as Bevy's mirror shader), and only then
//!   runs `main_pass_post_lighting_processing` (fog, in-shader tonemap).
//! * **Ordering.** The mirrored camera has `order = -1 - index`, below the
//!   main camera's 0, so Bevy renders it first in the same frame. Its
//!   pose is written in `PostUpdate` before transform propagation, from
//!   the main camera's and the plane's `Transform`s of the SAME tick
//!   (the timeline, param tracks and scene cameras write them in
//!   `Update`), so the reflection never lags a frame.
//! * **Visibility.** The reflector surfaces (and `exclude`d entities,
//!   forward decals and soft particles) are moved to a main-only render
//!   layer: the main camera and every light see layers 0 and that layer,
//!   the mirrored cameras see layer 0 only. So no reflector appears in
//!   any reflection, and every light still casts the same shadows.
//!
//! Registered only for scenes that have a reflector (see
//! [`scene_uses_reflectors`]): a material plugin registered for every
//! scene can move pixels at exact depth ties (see `asset_order`).

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{
    Camera, Exposure, Hdr, PerspectiveProjection, Projection, RenderTarget, SubCameraView,
};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::image::{ImageSampler, ImageSamplerDescriptor};
use bevy::light::{AmbientLight, DirectionalLight, EnvironmentMapLight, PointLight, SpotLight};
use bevy::material::OpaqueRendererMethod;
use bevy::pbr::{DistanceFog, ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, TextureFormat, TextureUsages};
use bevy::render::view::{DebandDither, Msaa};
use bevy::shader::ShaderRef;
use bevy::transform::helper::TransformHelper;

use crate::timeline::{TimelineCamera, TimelineTarget};

/// Most reflectors one scene may have (one extra full scene render each).
pub const MAX_REFLECTORS: usize = 4;

/// One resolved `[entity.reflector]` table.
#[derive(Clone, Debug, PartialEq)]
pub struct ReflectorSpec {
    /// The reflecting entity (a plane or disc shape entity).
    pub entity: String,
    /// The mesh's local plane normal: +Y for a plane, +Z for a disc
    /// (Bevy's `Circle` lies in local XY; the engine's disc transform
    /// rotates it flat).
    pub local_normal: [f32; 3],
    pub knobs: ReflectorKnobs,
    /// Fraction of the main frame's width and height.
    pub resolution_scale: f32,
    /// Entities hidden from every reflection (main view only).
    pub exclude: Vec<String>,
    /// A param track animates the entity's `[entity.material]` (or
    /// colour): the extended material's base is then refreshed from the
    /// entity's StandardMaterial every frame.
    pub material_animated: bool,
    /// WP-I4: blur radius x the surface's perceptual roughness.
    pub blur_from_roughness: bool,
    /// WP-I4: the mirrored camera carries the main camera's
    /// `VolumetricFog`.
    pub volumetrics: bool,
}

/// The animatable reflector knobs (written by `kind = "param"` tracks
/// into this component, copied into the material uniform each frame).
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct ReflectorKnobs {
    /// 0..=1: weight of the mirrored image over the surface's shading.
    pub strength: f32,
    /// 0..=0.1: blur radius as a fraction of the frame height.
    pub blur: f32,
    /// Linear RGB multiplier of the mirrored image.
    pub tint: [f32; 3],
    /// 0..=1: 0 = the same weight at every angle; 1 = Schlick Fresnel
    /// with F0 = 0 (no reflection head-on, full at grazing angles).
    pub fresnel: f32,
    /// 0..=1: screen-space offset of the lookup by the normal map's
    /// tangent-plane tilt (in fractions of the frame).
    pub distortion: f32,
    /// WP-I4: 1..=16: kernel length along the normal's screen direction
    /// over its width (1 = round).
    pub blur_stretch: f32,
}

impl Default for ReflectorKnobs {
    fn default() -> Self {
        ReflectorKnobs { strength: 1.0, blur: 0.0, tint: [1.0; 3], fresnel: 0.0, distortion: 0.0, blur_stretch: 1.0 }
    }
}

/// True when the scene has at least one reflector: the Apps register
/// [`ReflectorPlugin`] only then.
pub fn scene_uses_reflectors(reflectors: &[ReflectorSpec]) -> bool {
    !reflectors.is_empty()
}

/// The render layer seen by the main camera and the lights but by no
/// mirrored camera. Layers `1..=k` are the cookie-occluder layers of
/// the `k` occluding cookie lights (`setup_scene_file`), so this is the
/// first layer after them.
pub fn main_only_layer(occluding_cookie_lights: usize) -> usize {
    1 + occluding_cookie_lights
}

/// The layer that only reflector `index`'s mirrored camera sees (beyond
/// layer 0): entities `exclude`d by another reflector are put on it.
pub fn reflection_layer(main_only_layer: usize, index: usize) -> usize {
    main_only_layer + 1 + index
}

/// `StandardMaterial` extension of a reflector surface.
#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct ReflectorExt {
    /// rgb = linear tint, a = strength.
    #[uniform(100)]
    pub tint_strength: Vec4,
    /// x = blur radius (fraction of frame height), y = fresnel,
    /// z = distortion, w = blur stretch (WP-I4, 1 = round).
    #[uniform(100)]
    pub knobs: Vec4,
    /// WP-I4: x = 1 when the blur radius scales with the surface's
    /// perceptual roughness; yzw unused.
    #[uniform(100)]
    pub flags: Vec4,
    /// The mirrored camera's image.
    #[texture(101)]
    #[sampler(102)]
    pub reflection: Handle<Image>,
}

impl ReflectorExt {
    fn new(k: &ReflectorKnobs, spec: &ReflectorSpec, reflection: Handle<Image>) -> Self {
        let mut e = ReflectorExt {
            tint_strength: Vec4::ZERO,
            knobs: Vec4::ZERO,
            flags: Vec4::new(if spec.blur_from_roughness { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0),
            reflection,
        };
        e.set(k);
        e
    }

    fn set(&mut self, k: &ReflectorKnobs) {
        self.tint_strength = Vec4::new(k.tint[0], k.tint[1], k.tint[2], k.strength);
        self.knobs = Vec4::new(k.blur, k.fresnel, k.distortion, k.blur_stretch);
    }
}

impl MaterialExtension for ReflectorExt {
    fn fragment_shader() -> ShaderRef {
        "shaders/director_reflector.wesl".into()
    }
}

/// The reflector material type.
pub type ReflectorMaterial = ExtendedMaterial<StandardMaterial, ReflectorExt>;

/// The resolved reflectors of the scene (a resource only in reflector
/// scenes).
#[derive(Resource, Clone, Debug)]
pub struct SceneReflectors {
    pub specs: Vec<ReflectorSpec>,
    pub main_only_layer: usize,
}

/// On a reflector surface: its index into [`SceneReflectors`], the
/// extended material, and the entity's own StandardMaterial (which
/// `param` tracks keep writing; see `ReflectorSpec::material_animated`).
#[derive(Component, Clone, Debug)]
pub struct ReflectorSurface {
    pub index: usize,
    pub material: Handle<ReflectorMaterial>,
}

/// The entity's own StandardMaterial, kept after the swap so `param`
/// tracks on `entity.<name>.material.*` / `color` still have a target.
#[derive(Component, Clone, Debug)]
pub struct ReflectorBase(pub Handle<StandardMaterial>);

/// On a mirrored camera: the index of its reflector and the main frame
/// size its projection is built for.
#[derive(Component, Clone, Copy, Debug)]
pub struct ReflectionCamera {
    pub index: usize,
}

/// Registers the reflector material and systems.
pub struct ReflectorPlugin;

impl Plugin for ReflectorPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(MaterialPlugin::<ReflectorMaterial>::default())
            .add_plugins(crate::asset_order::CanonicalMaterialOrderPlugin::<ReflectorMaterial>::default())
            .add_systems(
                Startup,
                spawn_reflectors
                    .after(crate::scene_file::setup_scene_file)
                    .after(crate::gameplay::setup_gameplay),
            )
            .add_systems(
                PostUpdate,
                update_reflectors
                    .before(bevy::transform::TransformSystems::Propagate)
                    .before(bevy::camera::CameraUpdateSystems),
            );
    }
}

/// Size of the main camera's target in physical pixels.
fn main_target_size(
    target: Option<&RenderTarget>,
    images: &Assets<Image>,
    windows: &Query<&Window>,
) -> UVec2 {
    match target {
        Some(RenderTarget::Image(t)) => images
            .get(&t.handle)
            .map(|i| i.size())
            .unwrap_or(UVec2::new(640, 360)),
        _ => windows
            .iter()
            .next()
            .map(|w| UVec2::new(w.physical_width(), w.physical_height()))
            .unwrap_or(UVec2::new(640, 360)),
    }
}

/// Startup: swap each reflector entity's material, move the main-only
/// entities to their layer, give the main camera and the lights that
/// layer too, and spawn one mirrored camera per reflector.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn spawn_reflectors(
    mut commands: Commands,
    reflectors: Option<Res<SceneReflectors>>,
    targets: Query<(Entity, &TimelineTarget, Option<&MeshMaterial3d<StandardMaterial>>)>,
    std_materials: Res<Assets<StandardMaterial>>,
    mut refl_materials: ResMut<Assets<ReflectorMaterial>>,
    mut images: ResMut<Assets<Image>>,
    windows: Query<&Window>,
    main_cam: Query<
        (
            Entity,
            Option<&RenderTarget>,
            Option<&Msaa>,
            Option<&Exposure>,
            Option<&DistanceFog>,
            Option<&AmbientLight>,
            Option<&EnvironmentMapLight>,
            Option<&bevy::light::Skybox>,
            Option<&bevy::light::ShadowFilteringMethod>,
            Option<&bevy::pbr::AtmosphereSettings>,
            Option<&bevy::pbr::ScreenSpaceTransmission>,
            Option<&bevy::core_pipeline::oit::OrderIndependentTransparencySettings>,
            Option<&bevy::light::VolumetricFog>,
        ),
        With<TimelineCamera>,
    >,
    lights: Query<
        (Entity, Option<&RenderLayers>),
        Or<(With<PointLight>, With<SpotLight>, With<DirectionalLight>, With<bevy::light::RectLight>)>,
    >,
    decals: Query<Entity, With<bevy::pbr::decal::ForwardDecal>>,
    soft: Query<Entity, With<MeshMaterial3d<crate::particle_sim::SoftParticleMaterial>>>,
) {
    let Some(reflectors) = reflectors else {
        return;
    };
    let layer = reflectors.main_only_layer;
    let main_only = RenderLayers::layer(layer);
    let Some((cam, target, msaa, exposure, fog, ambient, env, skybox, filter, atmosphere, transmission, oit, volumetric)) =
        main_cam.iter().next()
    else {
        return;
    };
    let size = main_target_size(target, &images, &windows);
    commands.entity(cam).insert(RenderLayers::from_layers(&[0, layer]));
    for (light, layers) in &lights {
        let mut l = layers.cloned().unwrap_or_default().with(layer);
        for j in 0..reflectors.specs.len() {
            l = l.with(reflection_layer(layer, j));
        }
        commands.entity(light).insert(l);
    }
    for e in decals.iter().chain(soft.iter()) {
        commands.entity(e).insert(main_only.clone());
    }
    // `exclude`: an entity excluded by some reflectors is visible to the
    // main camera (main-only layer) and to every other reflector's
    // camera (its own layer), not to the ones that exclude it.
    let n = reflectors.specs.len();
    let mut excluded: Vec<(&str, Vec<bool>)> = Vec::new();
    for (index, spec) in reflectors.specs.iter().enumerate() {
        for name in &spec.exclude {
            match excluded.iter_mut().find(|(e, _)| e == name) {
                Some((_, by)) => by[index] = true,
                None => {
                    let mut by = vec![false; n];
                    by[index] = true;
                    excluded.push((name.as_str(), by));
                }
            }
        }
    }
    for (name, by) in &excluded {
        let mut layers = RenderLayers::layer(layer);
        for (j, ex) in by.iter().enumerate() {
            if !ex {
                layers = layers.with(reflection_layer(layer, j));
            }
        }
        for (e, t, _) in &targets {
            if t.0 == *name {
                commands.entity(e).insert(layers.clone());
            }
        }
    }
    for (index, spec) in reflectors.specs.iter().enumerate() {
        let Some((entity, _, Some(base))) = targets.iter().find(|(_, t, _)| t.0 == spec.entity) else {
            panic!(
                "reflector entity {:?} was not spawned with a StandardMaterial (convert validates reflectors)",
                spec.entity
            );
        };
        let w = ((size.x as f32 * spec.resolution_scale).round() as u32).max(1);
        let h = ((size.y as f32 * spec.resolution_scale).round() as u32).max(1);
        let mut image = Image::new_target_texture(w, h, TextureFormat::Rgba16Float, None);
        image.texture_descriptor.usage |= TextureUsages::TEXTURE_BINDING;
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor::linear());
        let image = images.add(image);
        let mut std = std_materials
            .get(&base.0)
            .cloned()
            .expect("the reflector's StandardMaterial exists at Startup");
        // The extension's fragment shader is a forward shader (SSR,
        // which makes Bevy default to deferred, is refused with a
        // reflector at parse time; this pins the method regardless).
        std.opaque_render_method = OpaqueRendererMethod::Forward;
        let material = refl_materials.add(ReflectorMaterial {
            base: std,
            extension: ReflectorExt::new(&spec.knobs, spec, image.clone()),
        });
        commands
            .entity(entity)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert((
                MeshMaterial3d(material.clone()),
                ReflectorBase(base.0.clone()),
                ReflectorSurface { index, material },
                spec.knobs,
                main_only.clone(),
            ));
        let mut camera = commands.spawn((
            Camera3d::default(),
            Camera {
                order: -1 - index as isize,
                invert_culling: true,
                sub_camera_view: Some(SubCameraView {
                    full_size: size,
                    offset: Vec2::ZERO,
                    size,
                }),
                ..default()
            },
            RenderTarget::Image(image.into()),
            Projection::Perspective(PerspectiveProjection::default()),
            Transform::default(),
            RenderLayers::from_layers(&[0, reflection_layer(layer, index)]),
            Hdr,
            Tonemapping::None,
            DebandDither::Disabled,
            ReflectionCamera { index },
        ));
        if let Some(m) = msaa {
            camera.insert(*m);
        }
        if let Some(x) = exposure {
            camera.insert(*x);
        }
        if let Some(x) = fog {
            camera.insert(x.clone());
        }
        if let Some(x) = ambient {
            camera.insert(x.clone());
        }
        if let Some(x) = env {
            camera.insert(x.clone());
        }
        if let Some(x) = skybox {
            camera.insert(x.clone());
        }
        if let Some(x) = filter {
            camera.insert(*x);
        }
        if let Some(x) = atmosphere {
            camera.insert(x.clone());
        }
        // Glass and water refract in the reflection too (without the
        // component Bevy routes transmissive materials as opaque).
        if let Some(x) = transmission {
            camera.insert(x.clone());
        }
        // WP-B4: order-independent transparency in the reflection too
        // (the main camera's `Msaa::Off` was copied above).
        if let Some(x) = oit {
            camera.insert(*x);
        }
        // WP-I4: `volumetrics = true` — the scene's volumetric fog in
        // the reflection. Bevy's fog march starts at the view's near
        // plane (`volumetric_fog.wesl`, `Ro_view =
        // position_ndc_to_view(vec3(ndc_xy, 1.0))`), which for this
        // camera is the oblique plane through the reflector, so the
        // reflection gets the plane-to-object part of the path only.
        // The fork's F4 hunk (vendor/bevy_pbr/FORK.md) keeps the march
        // pointing forward where the oblique far plane would flip it.
        if spec.volumetrics {
            if let Some(x) = volumetric {
                camera.insert(*x);
            }
        }
    }
}

/// The reflection of the world matrix `m` across the plane through `p`
/// with unit normal `n`: `R * m`, `R = [I - 2nn^T | 2(n.p)n]`.
pub fn reflect_matrix(m: Mat4, p: Vec3, n: Vec3) -> Mat4 {
    let r3 = Mat3::from_cols(
        Vec3::X - 2.0 * n.x * n,
        Vec3::Y - 2.0 * n.y * n,
        Vec3::Z - 2.0 * n.z * n,
    );
    let r = Mat4::from_cols(
        r3.x_axis.extend(0.0),
        r3.y_axis.extend(0.0),
        r3.z_axis.extend(0.0),
        (2.0 * n.dot(p) * n).extend(1.0),
    );
    r * m
}

/// The mirrored camera's oblique near plane, in its view space: the
/// reflector plane (point `p`, unit normal `n`) with its normal turned
/// away from the main camera at `cam_pos` (rotation `cam_rot`), w =
/// `-(N . Q)` per `PerspectiveProjection::near_clip_plane`.
pub fn mirror_clip_plane(cam_pos: Vec3, cam_rot: Quat, p: Vec3, n: Vec3) -> Vec4 {
    let side = n.dot(cam_pos - p);
    let away = if side >= 0.0 { -n } else { n };
    let nv = (cam_rot.inverse() * away).normalize();
    nv.extend(-away.dot(p - cam_pos))
}

/// PostUpdate (before transform propagation): pose every mirrored camera
/// from this tick's main camera and plane, copy the main camera's
/// per-frame lighting components, and push the knobs into the materials.
#[allow(clippy::type_complexity)]
fn update_reflectors(
    mut commands: Commands,
    reflectors: Option<Res<SceneReflectors>>,
    mut set: ParamSet<(
        TransformHelper,
        Query<
            (
                Entity,
                &mut Transform,
                &mut Projection,
                &ReflectionCamera,
                Option<&mut Exposure>,
                Option<&mut DistanceFog>,
                Option<&mut AmbientLight>,
                Option<&mut EnvironmentMapLight>,
                Option<&mut bevy::light::Skybox>,
            ),
            Without<TimelineCamera>,
        >,
    )>,
    main_cam: Query<
        (
            Entity,
            &Projection,
            Option<&Exposure>,
            Option<&DistanceFog>,
            Option<&AmbientLight>,
            Option<&EnvironmentMapLight>,
            Option<&bevy::light::Skybox>,
        ),
        (With<TimelineCamera>, Without<ReflectionCamera>),
    >,
    surfaces: Query<(Entity, &ReflectorSurface, &ReflectorKnobs, &ReflectorBase)>,
    std_materials: Res<Assets<StandardMaterial>>,
    mut refl_materials: ResMut<Assets<ReflectorMaterial>>,
) {
    let Some(reflectors) = reflectors else {
        return;
    };
    let Some((cam, proj, exposure, fog, ambient, env, skybox)) = main_cam.iter().next() else {
        return;
    };
    let Projection::Perspective(main_proj) = proj else {
        // Refused at parse time (no oblique clip plane in Bevy's
        // orthographic projection).
        return;
    };
    // Global poses first (TransformHelper reads every Transform).
    let mut poses: Vec<Option<(usize, Mat4, Vec4)>> = Vec::new();
    {
        let helper = set.p0();
        let Ok(cam_g) = helper.compute_global_transform(cam) else {
            return;
        };
        let (_, cam_rot, cam_pos) = cam_g.to_scale_rotation_translation();
        for (entity, surface, _, _) in &surfaces {
            let spec = &reflectors.specs[surface.index];
            let Ok(g) = helper.compute_global_transform(entity) else {
                continue;
            };
            let affine = g.affine();
            let p = Vec3::from(affine.translation);
            // Normals transform by the inverse transpose (non-uniform
            // scale keeps the plane a plane).
            let n = (Mat3::from(affine.matrix3).inverse().transpose()
                * Vec3::from_array(spec.local_normal))
            .normalize();
            let m = reflect_matrix(cam_g.to_matrix(), p, n);
            let clip = mirror_clip_plane(cam_pos, cam_rot, p, n);
            poses.push(Some((surface.index, m, clip)));
        }
    }
    for (mirror, mut t, mut pr, rc, x_exp, x_fog, x_amb, x_env, x_sky) in set.p1().iter_mut() {
        let Some((_, m, clip)) = poses.iter().flatten().find(|(i, _, _)| *i == rc.index) else {
            continue;
        };
        *t = Transform::from_matrix(*m);
        *pr = Projection::Perspective(PerspectiveProjection {
            near_clip_plane: *clip,
            ..main_proj.clone()
        });
        if let (Some(mut a), Some(b)) = (x_exp, exposure) {
            *a = *b;
        }
        if let (Some(mut a), Some(b)) = (x_fog, fog) {
            *a = b.clone();
        }
        if let (Some(mut a), Some(b)) = (x_amb, ambient) {
            *a = b.clone();
        }
        match (x_env, env) {
            (Some(mut a), Some(b)) => *a = b.clone(),
            // The main camera's EnvironmentMapLight can arrive after
            // Startup (Bevy's GeneratedEnvironmentMapLight inserts it in
            // Update, e.g. for `[skybox] environment_light`): give the
            // mirrored camera its copy as soon as it exists.
            (None, Some(b)) => {
                commands.entity(mirror).insert(b.clone());
            }
            _ => {}
        }
        if let (Some(mut a), Some(b)) = (x_sky, skybox) {
            *a = b.clone();
        }
    }
    for (_, surface, knobs, base) in &surfaces {
        let spec = &reflectors.specs[surface.index];
        let refresh_base = spec.material_animated;
        let Some(current) = refl_materials.get(&surface.material) else {
            continue;
        };
        let want = {
            let mut e = current.extension.clone();
            e.set(knobs);
            e
        };
        let knobs_changed = want.tint_strength != current.extension.tint_strength
            || want.knobs != current.extension.knobs;
        if !knobs_changed && !refresh_base {
            continue;
        }
        let Some(mut m) = refl_materials.get_mut(&surface.material) else {
            continue;
        };
        m.extension.set(knobs);
        if refresh_base {
            if let Some(std) = std_materials.get(&base.0) {
                let mut std = std.clone();
                std.opaque_render_method = OpaqueRendererMethod::Forward;
                m.base = std;
            }
        }
    }
}

/// Add [`ReflectorPlugin`] and the scene's [`SceneReflectors`] to an App
/// (called only for scenes with at least one reflector).
pub fn install(app: &mut App, parsed: &crate::scene_file::ParsedScene) {
    let occluding = parsed
        .lights
        .iter()
        .filter(|l| l.cookie.as_ref().is_some_and(|c| c.occludes))
        .count();
    app.add_plugins(ReflectorPlugin).insert_resource(SceneReflectors {
        specs: parsed.reflectors.clone(),
        main_only_layer: main_only_layer(occluding),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-5
    }

    #[test]
    fn reflect_matrix_mirrors_points_across_the_plane() {
        // Floor plane y = 0.5.
        let r = reflect_matrix(Mat4::IDENTITY, Vec3::new(0.0, 0.5, 0.0), Vec3::Y);
        assert!(close(r.transform_point3(Vec3::new(1.0, 2.0, -3.0)), Vec3::new(1.0, -1.0, -3.0)));
        // Points on the plane stay put.
        assert!(close(r.transform_point3(Vec3::new(4.0, 0.5, 7.0)), Vec3::new(4.0, 0.5, 7.0)));
        // A tilted plane: reflecting twice is the identity.
        let n = Vec3::new(1.0, 2.0, 0.5).normalize();
        let p = Vec3::new(0.3, -1.0, 2.0);
        let rr = reflect_matrix(reflect_matrix(Mat4::IDENTITY, p, n), p, n);
        assert!(rr.abs_diff_eq(Mat4::IDENTITY, 1e-5));
        // It is a reflection (determinant -1), hence invert_culling.
        assert!((reflect_matrix(Mat4::IDENTITY, p, n).determinant() + 1.0).abs() < 1e-5);
    }

    #[test]
    fn mirrored_view_of_the_plane_equals_the_main_view() {
        // The mirrored camera's view of any point on the plane equals the
        // main camera's view of it, so the clip plane can be built from
        // the main camera's pose.
        let cam = Transform::from_xyz(1.0, 2.0, 5.0).looking_at(Vec3::new(0.0, 0.3, 0.0), Vec3::Y);
        let p = Vec3::ZERO;
        let n = Vec3::Y;
        let main_view = cam.to_matrix().inverse();
        let mirror_view = reflect_matrix(cam.to_matrix(), p, n).inverse();
        for q in [Vec3::new(0.5, 0.0, -1.0), Vec3::new(-2.0, 0.0, 3.0)] {
            assert!(close(main_view.transform_point3(q), mirror_view.transform_point3(q)));
        }
    }

    #[test]
    fn clip_plane_keeps_only_the_camera_side() {
        let cam = Transform::from_xyz(1.0, 2.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y);
        let p = Vec3::ZERO;
        let n = Vec3::Y;
        let plane = mirror_clip_plane(cam.translation, cam.rotation, p, n);
        let mirror_view = reflect_matrix(cam.to_matrix(), p, n).inverse();
        let side = |world: Vec3| plane.truncate().dot(mirror_view.transform_point3(world)) + plane.w;
        // Geometry above the floor (camera side) is kept in the reflection,
        // geometry below it is clipped.
        assert!(side(Vec3::new(0.0, 1.0, 0.0)) > 0.0);
        assert!(side(Vec3::new(0.0, -1.0, 0.0)) < 0.0);
        assert!(side(Vec3::new(3.0, 0.0, -2.0)).abs() < 1e-4);
        // A camera below the plane flips the kept side.
        let low = Transform::from_xyz(1.0, -2.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y);
        let plane = mirror_clip_plane(low.translation, low.rotation, p, n);
        let mirror_view = reflect_matrix(low.to_matrix(), p, n).inverse();
        let side = |world: Vec3| plane.truncate().dot(mirror_view.transform_point3(world)) + plane.w;
        assert!(side(Vec3::new(0.0, -1.0, 0.0)) > 0.0);
        assert!(side(Vec3::new(0.0, 1.0, 0.0)) < 0.0);
    }

    #[test]
    fn layers_follow_the_cookie_layers() {
        assert_eq!(main_only_layer(0), 1);
        assert_eq!(main_only_layer(2), 3);
        assert_eq!(reflection_layer(3, 0), 4);
        assert_eq!(reflection_layer(3, 3), 7);
    }
}
