//! WP-J2: per-channel lift / gamma / gain (`[color-grading.channels]`).
//!
//! Bevy 0.20.1's `ColorGradingSection` (`bevy_render` `view/mod.rs`)
//! holds only scalar saturation, contrast, gamma, gain and lift per
//! tonal range, applied before the tonemapper
//! (`bevy_core_pipeline/src/tonemapping.wesl` `sectional_color_grading`),
//! so shadows and highlights cannot be tinted separately (split toning).
//! This module adds the standard per-channel lift / gamma / gain as a
//! fullscreen pass after Bevy's tonemapping, in sRGB-encoded display
//! space (see `shaders/director_channel_grade.wesl` for the formula).
//!
//! Inertness: the plugin is added only for scenes with the table, so no
//! other scene's render schedule changes. The pass follows the
//! engine's auto-exposure apply pass (`post.rs`): the
//! `post_process_write()` ping-pong with a cleared destination.

use bevy::{
    asset::{embedded_asset, load_embedded_asset, AssetServer},
    core_pipeline::{tonemapping::tonemapping, upscaling::upscaling, Core3d, Core3dSystems, FullscreenShader},
    ecs::prelude::*,
    prelude::{App, Plugin},
    render::{
        extract_component::{ExtractComponent, ExtractComponentPlugin},
        render_resource::{
            binding_types::{sampler, texture_2d, uniform_buffer},
            BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BufferUsages,
            ColorTargetState, ColorWrites, FragmentState, LoadOp, Operations, PipelineCache,
            RenderPassColorAttachment, RenderPassDescriptor, RenderPipelineDescriptor, Sampler,
            SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType, SpecializedRenderPipeline,
            SpecializedRenderPipelines, StoreOp, TextureFormat, TextureSampleType,
        },
        renderer::{RenderContext, RenderDevice, ViewQuery},
        view::ViewTarget,
        GpuResourceAppExt, RenderApp, RenderStartup,
    },
    shader::Shader,
};

/// The grade on the camera: RGB lift, gamma and gain (display space).
#[derive(Component, Clone, Copy, Debug, PartialEq, ExtractComponent)]
#[extract_app(RenderApp)]
pub struct DirectorChannelGrade {
    pub lift: [f32; 3],
    pub gamma: [f32; 3],
    pub gain: [f32; 3],
}

/// Mirrors `ChannelGradeUniform` in the shader.
#[derive(ShaderType, Clone, Copy)]
struct ChannelGradeUniform {
    lift: bevy::math::Vec4,
    inv_gamma: bevy::math::Vec4,
    gain: bevy::math::Vec4,
}

#[derive(Resource)]
struct ChannelGradePipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    fullscreen_shader: FullscreenShader,
    fragment_shader: bevy::asset::Handle<Shader>,
}

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct ChannelGradeKey {
    target_format: TextureFormat,
}

impl SpecializedRenderPipeline for ChannelGradePipeline {
    type Key = ChannelGradeKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        RenderPipelineDescriptor {
            label: Some("director_channel_grade pipeline".into()),
            layout: vec![self.layout.clone()],
            vertex: self.fullscreen_shader.to_vertex_state(),
            fragment: Some(FragmentState {
                shader: self.fragment_shader.clone(),
                targets: vec![Some(ColorTargetState {
                    format: key.target_format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
                ..Default::default()
            }),
            ..Default::default()
        }
    }
}

fn init_channel_grade(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    fullscreen_shader: Res<FullscreenShader>,
    asset_server: Res<AssetServer>,
) {
    let layout = BindGroupLayoutDescriptor::new(
        "director_channel_grade bind group layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(TextureSampleType::Float { filterable: true }),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<ChannelGradeUniform>(false),
            ),
        ),
    );
    commands.insert_resource(ChannelGradePipeline {
        layout,
        sampler: render_device.create_sampler(&SamplerDescriptor::default()),
        fullscreen_shader: fullscreen_shader.clone(),
        fragment_shader: load_embedded_asset!(asset_server.as_ref(), "shaders/director_channel_grade.wesl"),
    });
}

/// Runs once per camera schedule run, on that run's own view only
/// (`ViewQuery`). Bevy runs `Core3d` once for every camera (the planar
/// reflectors' cameras too), so a plain `Query` over every graded view
/// target also flipped the main camera's ping-pong from inside the
/// cameras rendered before it. `post_process_write` marks its
/// destination as already cleared, so the main camera's main pass then
/// loaded the previous frame's content instead of clearing, and a
/// saved frame depended on how many frames had been rendered before it
/// (a `--frame-range` shard differed from the full render; WP-K K2).
fn director_channel_grade(
    view: ViewQuery<(&ViewTarget, &DirectorChannelGrade)>,
    pipeline_cache: Res<PipelineCache>,
    pipeline: Res<ChannelGradePipeline>,
    mut specialized: ResMut<SpecializedRenderPipelines<ChannelGradePipeline>>,
    render_device: Res<RenderDevice>,
    mut ctx: RenderContext,
) {
    let (target, grade) = view.into_inner();
    {
        let key = ChannelGradeKey { target_format: target.main_texture_format() };
        let id = specialized.specialize(&pipeline_cache, &pipeline, key);
        let Some(render_pipeline) = pipeline_cache.get_render_pipeline(id) else {
            return;
        };
        let u = ChannelGradeUniform {
            lift: bevy::math::Vec3::from(grade.lift).extend(0.0),
            inv_gamma: bevy::math::Vec3::from(grade.gamma).recip().extend(1.0),
            gain: bevy::math::Vec3::from(grade.gain).extend(1.0),
        };
        let mut bytes = bevy::render::render_resource::encase::UniformBuffer::new(Vec::<u8>::new());
        bytes.write(&u).expect("channel grade uniform encodes");
        let buffer = render_device.create_buffer_with_data(&bevy::render::render_resource::BufferInitDescriptor {
            label: Some("director_channel_grade uniform"),
            contents: bytes.as_ref(),
            usage: BufferUsages::UNIFORM,
        });
        let post_process = target.post_process_write();
        let bind_group = render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&pipeline.layout),
            &BindGroupEntries::sequential((post_process.source, &pipeline.sampler, buffer.as_entire_buffer_binding())),
        );
        let desc = RenderPassDescriptor {
            label: Some("director_channel_grade"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: post_process.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations { load: LoadOp::Clear(Default::default()), store: StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        };
        let mut pass = ctx.command_encoder().begin_render_pass(&desc);
        pass.set_pipeline(render_pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Added by `run_unified` only for scenes with `[color-grading.channels]`.
pub struct ChannelGradePlugin;

impl Plugin for ChannelGradePlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "shaders/director_channel_grade.wesl");
        app.add_plugins(ExtractComponentPlugin::<DirectorChannelGrade>::default());
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_gpu_resource::<SpecializedRenderPipelines<ChannelGradePipeline>>()
            .add_systems(RenderStartup, init_channel_grade)
            .add_systems(
                Core3d,
                director_channel_grade
                    .after(tonemapping)
                    .before(bevy::anti_alias::fxaa::fxaa)
                    .before(bevy::anti_alias::smaa::smaa)
                    .before(upscaling)
                    .in_set(Core3dSystems::PostProcess),
            );
    }
}
