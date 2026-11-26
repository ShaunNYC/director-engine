//! Demo scene for M1: one cube on a disc, one point light, one fixed camera.
//!
//! Animation is a pure function of the frame index (`FrameTick`): the cube
//! rotates exactly 2 degrees per frame (one full turn per 180 frames). No
//! wall-clock time is read anywhere, so the same frame range renders
//! byte-identical pixels on every run.

use crate::headless::{camera_render_target, tonemapping_linear, FrameTick, RenderJob};
use crate::style::ToonMaterial;
use crate::timeline::{build_demo_timeline, TimelineCamera, TimelineCube, TimelineLight, TimelinePlayer};
use bevy::prelude::*;
use std::f32::consts::PI;

#[derive(Component)]
pub struct SpinningCube;

pub fn setup_demo_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    render_device: Res<bevy::render::renderer::RenderDevice>,
    job: Option<Res<RenderJob>>,
) {
    let render_target = camera_render_target(&mut commands, &mut images, &render_device, job.as_deref());

    // Ground disc.
    commands.spawn((
        Mesh3d(meshes.add(Circle::new(4.0))),
        MeshMaterial3d(materials.add(Color::WHITE)),
        Transform::from_rotation(Quat::from_rotation_x(-PI / 2.0)),
    ));
    // The cube. Rotation is set by `animate_by_frame_tick`, not here.
    commands.spawn((
        SpinningCube,
        Mesh3d(meshes.add(Cuboid::new(1.0, 1.0, 1.0))),
        MeshMaterial3d(materials.add(Color::srgb_u8(124, 144, 255))),
        Transform::from_xyz(0.0, 0.5, 0.0),
    ));
    // Light.
    commands.spawn((
        PointLight {
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(4.0, 8.0, 4.0),
    ));
    // Fixed camera looking at the origin.
    let cam = commands
        .spawn((
            Camera3d::default(),
            tonemapping_linear(),
            Transform::from_xyz(-2.5, 4.5, 9.0).looking_at(Vec3::ZERO, Vec3::Y),
        ))
        .id();
    if let Some(rt) = render_target {
        commands.entity(cam).insert(rt);
    }
}

/// Rotate the cube by exactly 2 degrees per frame tick.
pub fn animate_by_frame_tick(
    tick: Res<FrameTick>,
    mut query: Query<&mut Transform, With<SpinningCube>>,
) {
    let angle = tick.0 as f32 * (2.0 * PI / 180.0);
    for mut transform in query.iter_mut() {
        transform.rotation = Quat::from_rotation_y(angle);
    }
}

// ---------------------------------------------------------------------------
// M2: timeline-driven scene (same disc + lighting as the demo scene).
//
// The cube, the single camera and the light are all driven by
// `timeline::apply_timeline` from the keyframes in
// `timeline::build_demo_timeline` (48 frames): the cube travels
// left-to-right while turning 180 degrees, camera A orbits the front,
// and at frame 24 a cut switches to camera B on the back side. Light
// intensity swells mid-sequence. Initial transforms here are just
// starting poses; the timeline overwrites them every tick.
// ---------------------------------------------------------------------------

pub fn setup_timeline_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    render_device: Res<bevy::render::renderer::RenderDevice>,
    job: Option<Res<RenderJob>>,
) {
    let render_target = camera_render_target(&mut commands, &mut images, &render_device, job.as_deref());

    // Same ground disc as the demo scene.
    commands.spawn((
        Mesh3d(meshes.add(Circle::new(4.0))),
        MeshMaterial3d(materials.add(Color::WHITE)),
        Transform::from_rotation(Quat::from_rotation_x(-PI / 2.0)),
    ));
    // The cube. Transform is set by `apply_timeline`, not here.
    commands.spawn((
        TimelineCube,
        Mesh3d(meshes.add(Cuboid::new(1.0, 1.0, 1.0))),
        MeshMaterial3d(materials.add(Color::srgb_u8(124, 144, 255))),
        Transform::from_xyz(-2.5, 0.5, 0.0),
    ));
    // Key light. Intensity is set by `apply_timeline`, not here.
    commands.spawn((
        TimelineLight,
        PointLight {
            intensity: 600.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(4.0, 8.0, 4.0),
    ));
    // ONE camera. Its Transform follows the currently active camera track
    // (`apply_timeline` handles the cut at frame 24).
    let cam = commands
        .spawn((
            TimelineCamera,
            Camera3d::default(),
            tonemapping_linear(),
            Transform::from_xyz(-6.0, 3.0, 6.0).looking_at(Vec3::new(0.0, 0.5, 0.0), Vec3::Y),
        ))
        .id();
    if let Some(rt) = render_target {
        commands.entity(cam).insert(rt);
    }

    commands.insert_resource(TimelinePlayer::new(build_demo_timeline()));
}

// ---------------------------------------------------------------------------
// M3: styled demo scene — same geometry, camera, and lighting as
// `setup_demo_scene`; only the materials come from the active style pack
// (see `style::StylePack`). The pack is resolved from the `ActiveStyle`
// resource inserted by `headless::run_unified`, which is the only
// caller of this system. `setup_demo_scene` is left untouched (M1 path).
// ---------------------------------------------------------------------------

pub fn setup_styled_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    mut toon_materials: ResMut<Assets<ToonMaterial>>,
    mut images: ResMut<Assets<Image>>,
    render_device: Res<bevy::render::renderer::RenderDevice>,
    job: Option<Res<RenderJob>>,
    active_style: Res<crate::style::ActiveStyle>,
) {
    let render_target = camera_render_target(&mut commands, &mut images, &render_device, job.as_deref());
    let pack = crate::style::style_by_name(&active_style.0)
        .expect("ActiveStyle names an unknown style pack");

    // Ground disc (identical geometry/pose to the demo scene).
    pack.spawn_ground(
        &mut commands,
        meshes.add(Circle::new(4.0)),
        &mut std_materials,
        &mut toon_materials,
        Transform::from_rotation(Quat::from_rotation_x(-PI / 2.0)),
    );
    // The cube. Rotation is set by `animate_by_frame_tick`, not here.
    let cube = pack.spawn_cube(
        &mut commands,
        meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        &mut std_materials,
        &mut toon_materials,
        Transform::from_xyz(0.0, 0.5, 0.0),
    );
    commands.entity(cube).insert(SpinningCube);
    // Light (identical to the demo scene).
    commands.spawn((
        PointLight {
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(4.0, 8.0, 4.0),
    ));
    // Fixed camera (identical to the demo scene).
    let cam = commands
        .spawn((
            Camera3d::default(),
            tonemapping_linear(),
            Transform::from_xyz(-2.5, 4.5, 9.0).looking_at(Vec3::ZERO, Vec3::Y),
        ))
        .id();
    if let Some(rt) = render_target {
        commands.entity(cam).insert(rt);
    }
}
