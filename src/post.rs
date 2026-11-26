//! Loop 9 (wave 1, Engineer E) — post cheap wins: film grain and
//! auto-exposure as custom fullscreen passes, plus the plugin that wires
//! them into the render schedule.
//!
//! Spike result (local Bevy 0.20.1 source, not memory):
//! * Vignette and chromatic aberration exist natively in
//!   `bevy_post_process::effect_stack` (`Vignette`, `ChromaticAberration`)
//!   and are used directly — no custom code, see `scene_file.rs`
//!   (`PostSettings::vignette_component` / `chromatic_aberration_component`).
//! * Film grain does NOT exist in Bevy 0.20 (zero hits for "grain" in
//!   `bevy_post_process-0.20.1`): implemented here as a fullscreen pass
//!   after tonemapping.
//! * Auto-exposure exists natively (`bevy_post_process::auto_exposure`)
//!   but was REJECTED: its adaptation multiplies by
//!   `globals.delta_time` (wall-clock frame time — see
//!   `auto_exposure.wesl`: `settings.speed_up * globals.delta_time`),
//!   and its exposure state carries across frames, which also breaks the
//!   engine's frame-range sharding byte-identity. It cannot be
//!   deterministic in this engine. Auto-exposure here is a custom
//!   per-frame metering pair (meter + apply) with no history: the applied
//!   gain is a pure function of the frame. `PostProcessPlugin` does not
//!   even include `AutoExposurePlugin`, so nothing of Bevy's version is
//!   wired in.
//!
//! Chain order (all in `Core3dSystems::PostProcess`, except grain):
//! bloom -> effect stack (chromatic aberration, vignette) ->
//! director_auto_exposure (meter + apply, HDR, before tonemapping) ->
//! tonemapping -> upscaling blit -> director_film_grain (LAST, display
//! space, after the blit: it samples the main texture and overwrites
//! the out texture — see `director_film_grain` for why it does not use
//! the `post_process_write()` ping-pong). Halftone (loop 15) is fused
//! into the grain pass (fallback (C), HT-1): halftone-then-grain in one
//! fragment, grain stays LAST. The shader-patch post pass (loop 11)
//! runs after grain.
//!
//! Determinism: grain is a fixed integer hash of (pixel, frame index,
//! seed); the auto-exposure meter is a fixed-stride grid sum over the
//! frame, applied in the same frame. No wall-clock input anywhere. The
//! frame index reaches the render world via `RenderFrameTick`, extracted
//! from the main world's `RenderJob::post_tick` (saved frame N + 1 on every
//! headless render, whatever the stride; see `headless.rs`).
//!
//! Inertness: every system here queries for its component, so a scene
//! without film grain / auto-exposure runs exactly the pre-loop-9
//! pipeline. The plugin itself only adds resources and systems; the
//! pipelines compile lazily per view like Bevy's own post passes, and
//! the engine's pre-roll absorbs the compile frames.

use bevy::{
    asset::{embedded_asset, load_embedded_asset, AssetServer},
    core_pipeline::{
        tonemapping::tonemapping,
        upscaling::upscaling,
        Core3d, Core3dSystems, FullscreenShader,
    },
    ecs::prelude::*,
    post_process::bloom::bloom,
    prelude::{App, Plugin},
    render::{
        extract_component::{ExtractComponent, ExtractComponentPlugin},
        render_resource::{
            binding_types::{sampler, texture_2d, uniform_buffer},
            BindGroupEntries, BindGroupLayoutDescriptor,
            BindGroupLayoutEntries, BlendComponent, BlendFactor, BlendOperation,
            BlendState, Buffer, BufferDescriptor, BufferUsages,
            CachedPipelineState, ColorTargetState, ColorWrites, Extent3d, FragmentState,
            LoadOp, Operations, PipelineCache, RenderPassColorAttachment,
            RenderPassDescriptor, RenderPipelineDescriptor, Sampler,
            SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType,
            SpecializedRenderPipeline, SpecializedRenderPipelines,
            StoreOp, TextureDescriptor, TextureDimension,
            TextureFormat, TextureUsages, TextureView, TextureViewDescriptor,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        view::ViewTarget,
        Extract, ExtractSchedule, GpuResourceAppExt, Render, RenderApp,
        RenderStartup, RenderSystems,
    },
    shader::Shader,
};

use crate::headless::FrameTick;

/// Default film-grain seed (0x9E3779B9, the golden-ratio constant).
/// A scene may override it with `film_grain_seed`; either way the value
/// is fixed for the render, never random per run.
pub const DEFAULT_FILM_GRAIN_SEED: u32 = 2654435769;

/// Default auto-exposure target: 0.18 linear (middle grey).
pub const DEFAULT_AUTO_EXPOSURE_TARGET: f32 = 0.18;

/// Default auto-exposure speed: 1.0 = the full metered correction.
pub const DEFAULT_AUTO_EXPOSURE_SPEED: f32 = 1.0;

/// Film grain on the camera (loop 9): strength 0..=1, fixed seed.
/// `strength == 0` is never spawned (see `scene_file.rs`) — off means
/// off, not "a zero-strength pass".
#[derive(Component, Clone, Debug, ExtractComponent)]
#[extract_app(RenderApp)]
pub struct DirectorFilmGrain {
    pub strength: f32,
    pub seed: u32,
}

/// Auto-exposure on the camera (loop 9): target mean luminance + speed.
/// `target` is linear luminance (default 0.18); `speed` is the fraction
/// of the metered correction applied in one frame, 0..=1 (default 1.0).
/// There is NO temporal state: the gain is metered from the current frame
/// and applied to the current frame (see the module docs for why Bevy's
/// temporal `AutoExposure` was rejected).
#[derive(Component, Clone, Debug, ExtractComponent)]
#[extract_app(RenderApp)]
pub struct DirectorAutoExposure {
    pub target: f32,
    pub speed: f32,
}

/// Halftone / screen tone on the camera (loop 15): dot size in pixels,
/// grid angle in radians (precomputed on the CPU, normalized mod 180),
/// strength 0..=1, dot colour in display space (sRGB 0..=1).
/// `strength == 0` is never spawned (see `scene_file.rs`) — off means
/// off, not "a zero-strength pass". Placement is fallback (C): the
/// fused grain pass (`director_film_grain`) reads this component via
/// `prepare_director_post_uniforms` — there is no separate halftone
/// pass (placement (A) hit the loop-9 ping-pong sky crush, see that
/// system's docs).
#[derive(Component, Clone, Debug, ExtractComponent)]
#[extract_app(RenderApp)]
pub struct DirectorHalftone {
    pub strength: f32,
    pub dot_size: u32,
    pub angle_rad: f32,
    pub color: [f32; 3],
}

/// Shader patch, post hook (loop 11): the `[shader-patch]` table with
/// `hook = "post.color"`, as a component on the camera. The snippet
/// itself lives in the generated shader (see `shader_patch`); this
/// component carries only the declared uniform values (fixed for the
/// render) — the frame index comes from `RenderFrameTick`, like grain.
/// The pass runs LAST (after film grain), so the snippet sees the final
/// display image. Inert without the component: no scene without a post
/// patch spawns it, and the pipeline + systems are only registered
/// when a post patch is active (see `DirectorPostPlugin`).
#[derive(Component, Clone, Debug, ExtractComponent)]
#[extract_app(RenderApp)]
pub struct DirectorShaderPatch {
    pub uniforms: [f32; 8],
}

/// The frame index in the render world, extracted once per frame from
/// the main world's `RenderJob::post_tick` (headless renders: the content
/// frame + 1, whatever the stride) or `FrameTick` (the web runner).
/// Grain patterns are a function of this, so saved frame N carries the
/// same pattern in a full render, a shard and a strided preview.
#[derive(Resource, Clone, Copy, Default)]
pub struct RenderFrameTick(pub u32);

fn extract_frame_tick(
    mut commands: Commands,
    tick: Extract<Res<FrameTick>>,
    job: Extract<Option<Res<crate::headless::RenderJob>>>,
) {
    let t = job.as_ref().map(|j| j.post_tick).unwrap_or(tick.0);
    commands.insert_resource(RenderFrameTick(t));
}

/// Shared uniforms for the grain / auto-exposure shaders. Field order
/// MUST mirror the `DirectorPostUniform` struct in
/// `director_grain.wesl`, `director_ae_meter.wesl` and
/// `director_ae_apply.wesl` (all three declare the same struct).
/// Built to bytes by hand (`to_ne_bytes` in field order) — 14 x 4-byte
/// scalars, 56 bytes, no padding surprises. The last six fields are
/// the halftone knobs (loop 15, fallback (C) — fused into the grain
/// pass, §4.3 step 3): they are appended AFTER `pad2`, the pads stay
/// untouched, and the AE shaders declare but do not use them.
#[derive(Clone, Copy, ShaderType)]
pub struct DirectorPostUniform {
    pub grain_frame: u32,
    pub grain_strength: f32,
    pub grain_seed: u32,
    pub ae_target_log_lum: f32,
    pub ae_speed: f32,
    pub pad0: u32,
    pub pad1: f32,
    pub pad2: u32,
    pub halftone_dot_size: u32,
    pub halftone_angle_rad: f32,
    pub halftone_strength: f32,
    pub halftone_color_r: f32,
    pub halftone_color_g: f32,
    pub halftone_color_b: f32,
}

impl DirectorPostUniform {
    fn to_bytes(&self) -> [u8; 56] {
        let mut out = [0u8; 56];
        let parts: [[u8; 4]; 14] = [
            self.grain_frame.to_ne_bytes(),
            self.grain_strength.to_ne_bytes(),
            self.grain_seed.to_ne_bytes(),
            self.ae_target_log_lum.to_ne_bytes(),
            self.ae_speed.to_ne_bytes(),
            self.pad0.to_ne_bytes(),
            self.pad1.to_ne_bytes(),
            self.pad2.to_ne_bytes(),
            self.halftone_dot_size.to_ne_bytes(),
            self.halftone_angle_rad.to_ne_bytes(),
            self.halftone_strength.to_ne_bytes(),
            self.halftone_color_r.to_ne_bytes(),
            self.halftone_color_g.to_ne_bytes(),
            self.halftone_color_b.to_ne_bytes(),
        ];
        for (i, p) in parts.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(p);
        }
        out
    }
}

#[derive(Resource)]
struct DirectorPostUniformBuffer {
    buffer: Buffer,
}

fn prepare_director_post_uniforms(
    grain: Query<&DirectorFilmGrain>,
    ae: Query<&DirectorAutoExposure>,
    halftone: Query<&DirectorHalftone>,
    tick: Res<RenderFrameTick>,
    uniforms: Res<DirectorPostUniformBuffer>,
    queue: Res<RenderQueue>,
) {
    // One camera in this engine; the first (only) component wins.
    let (grain_strength, grain_seed) = match grain.iter().next() {
        Some(g) => (g.strength, g.seed),
        None => (0.0, DEFAULT_FILM_GRAIN_SEED),
    };
    let (ae_target_log_lum, ae_speed) = match ae.iter().next() {
        Some(a) => (a.target.log2(), a.speed),
        None => (DEFAULT_AUTO_EXPOSURE_TARGET.log2(), DEFAULT_AUTO_EXPOSURE_SPEED),
    };
    // Halftone (loop 15, fallback (C)): off (no component) writes an
    // inert uniform (strength 0); the fused grain pass never runs
    // without a grain or halftone component.
    let (halftone_dot_size, halftone_angle_rad, halftone_strength, halftone_color) =
        match halftone.iter().next() {
            Some(h) => (h.dot_size, h.angle_rad, h.strength, h.color),
            None => (4, 45.0f32.to_radians(), 0.0, [0.0; 3]),
        };
    let uniform = DirectorPostUniform {
        grain_frame: tick.0,
        grain_strength,
        grain_seed,
        ae_target_log_lum,
        ae_speed,
        pad0: 0,
        pad1: 0.0,
        pad2: 0,
        halftone_dot_size,
        halftone_angle_rad,
        halftone_strength,
        halftone_color_r: halftone_color[0],
        halftone_color_g: halftone_color[1],
        halftone_color_b: halftone_color[2],
    };
    queue.write_buffer(&uniforms.buffer, 0, &uniform.to_bytes());
}

/// Shared uniforms for the post-patch shader (loop 11). Field order
/// MUST mirror the `DirectorPatchPostUniform` struct in the generated
/// `post-patch-*.wesl` file (see `shader_patch::POST_TEMPLATE`):
/// frame index (u32) + 8 declared-uniform slots (f32) + 3 pads = 48
/// bytes. Built to bytes by hand, like `DirectorPostUniform` above.
#[derive(Clone, Copy, ShaderType)]
pub struct DirectorPatchPostUniform {
    pub frame: u32,
    pub u0: f32,
    pub u1: f32,
    pub u2: f32,
    pub u3: f32,
    pub u4: f32,
    pub u5: f32,
    pub u6: f32,
    pub u7: f32,
    pub pad0: u32,
    pub pad1: u32,
    pub pad2: u32,
}

impl DirectorPatchPostUniform {
    fn to_bytes(&self) -> [u8; 48] {
        let mut out = [0u8; 48];
        let parts: [[u8; 4]; 12] = [
            self.frame.to_ne_bytes(),
            self.u0.to_ne_bytes(),
            self.u1.to_ne_bytes(),
            self.u2.to_ne_bytes(),
            self.u3.to_ne_bytes(),
            self.u4.to_ne_bytes(),
            self.u5.to_ne_bytes(),
            self.u6.to_ne_bytes(),
            self.u7.to_ne_bytes(),
            self.pad0.to_ne_bytes(),
            self.pad1.to_ne_bytes(),
            self.pad2.to_ne_bytes(),
        ];
        for (i, p) in parts.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(p);
        }
        out
    }
}

#[derive(Resource)]
struct DirectorPatchPostUniformBuffer {
    buffer: Buffer,
}

fn prepare_director_patch_uniforms(
    patch: Query<&DirectorShaderPatch>,
    tick: Res<RenderFrameTick>,
    uniforms: Res<DirectorPatchPostUniformBuffer>,
    queue: Res<RenderQueue>,
) {
    // One camera in this engine; the first (only) component wins.
    let u = patch.iter().next().map(|p| p.uniforms).unwrap_or([0.0; 8]);
    let uniform = DirectorPatchPostUniform {
        frame: tick.0,
        u0: u[0],
        u1: u[1],
        u2: u[2],
        u3: u[3],
        u4: u[4],
        u5: u[5],
        u6: u[6],
        u7: u[7],
        pad0: 0,
        pad1: 0,
        pad2: 0,
    };
    queue.write_buffer(&uniforms.buffer, 0, &uniform.to_bytes());
}

// ---------------------------------------------------------------------------
// Pipelines (one per pass, following `bevy_core_pipeline::blit` exactly:
// bind-group layout + fullscreen vertex + WESL fragment, specialised on
// the destination format).
// ---------------------------------------------------------------------------

#[derive(Resource)]
struct DirectorGrainPipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    fullscreen_shader: FullscreenShader,
    fragment_shader: bevy::asset::Handle<Shader>,
}

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct DirectorGrainPipelineKey {
    target_format: TextureFormat,
}

impl SpecializedRenderPipeline for DirectorGrainPipeline {
    type Key = DirectorGrainPipelineKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        RenderPipelineDescriptor {
            label: Some("director_film_grain pipeline".into()),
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

#[derive(Resource)]
struct DirectorAeMeterPipeline {
    layout: BindGroupLayoutDescriptor,
    fullscreen_shader: FullscreenShader,
    fragment_shader: bevy::asset::Handle<Shader>,
}

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct DirectorAeMeterPipelineKey {
    target_format: TextureFormat,
}

impl SpecializedRenderPipeline for DirectorAeMeterPipeline {
    type Key = DirectorAeMeterPipelineKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        // Additive blending: the single fragment's mean-log-luminance
        // output lands in a cleared 1x1 target, so the blend is a no-op
        // arithmetically — but the key keeps the blend explicit, and the
        // same pipeline could later accumulate a multi-fragment meter.
        let blend = BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
        };
        RenderPipelineDescriptor {
            label: Some("director_ae_meter pipeline".into()),
            layout: vec![self.layout.clone()],
            vertex: self.fullscreen_shader.to_vertex_state(),
            fragment: Some(FragmentState {
                shader: self.fragment_shader.clone(),
                targets: vec![Some(ColorTargetState {
                    format: key.target_format,
                    blend: Some(blend),
                    write_mask: ColorWrites::ALL,
                })],
                ..Default::default()
            }),
            ..Default::default()
        }
    }
}

#[derive(Resource)]
struct DirectorAeApplyPipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    fullscreen_shader: FullscreenShader,
    fragment_shader: bevy::asset::Handle<Shader>,
}

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct DirectorAeApplyPipelineKey {
    target_format: TextureFormat,
}

impl SpecializedRenderPipeline for DirectorAeApplyPipeline {
    type Key = DirectorAeApplyPipelineKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        RenderPipelineDescriptor {
            label: Some("director_ae_apply pipeline".into()),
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

/// Shader-patch post pass (loop 11): same shape as the grain pass
/// (fullscreen vertex + generated WESL fragment, specialised on the
/// destination format). The fragment shader is the generated
/// `post-patch-*.wesl` file, loaded from disk in `init_director_post`
/// (it cannot be an embedded asset: it is generated per patch).
/// Only created when a post patch is active.
#[derive(Resource)]
struct DirectorPatchPipeline {
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
    fullscreen_shader: FullscreenShader,
    fragment_shader: bevy::asset::Handle<Shader>,
}

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct DirectorPatchPipelineKey {
    target_format: TextureFormat,
}

impl SpecializedRenderPipeline for DirectorPatchPipeline {
    type Key = DirectorPatchPipelineKey;

    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor {
        RenderPipelineDescriptor {
            label: Some("director_shader_patch pipeline".into()),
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

/// The 1x1 meter target (Rgba16Float): the meter pass writes the frame's
/// mean log2 luminance here; the apply pass reads it back in the same
/// frame. Created once in `RenderStartup`; cleared every frame by the
/// meter pass's load op. Only the view is stored: a wgpu `TextureView`
/// keeps its parent texture alive, so no separate handle is needed.
#[derive(Resource)]
struct DirectorMeterTexture {
    view: TextureView,
}

/// The meter target format: f16 has ample range for a mean log luminance
/// (roughly -13..0) and is blendable everywhere lavapipe runs.
const METER_TEXTURE_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

fn init_director_post(
    mut commands: Commands,
    render_device: Res<RenderDevice>,
    fullscreen_shader: Res<FullscreenShader>,
    asset_server: Res<AssetServer>,
) {
    let grain_layout = BindGroupLayoutDescriptor::new(
        "director_film_grain bind group layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(bevy::render::render_resource::TextureSampleType::Float {
                    filterable: true,
                }),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<DirectorPostUniform>(false),
            ),
        ),
    );
    let ae_meter_layout = BindGroupLayoutDescriptor::new(
        "director_ae_meter bind group layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(bevy::render::render_resource::TextureSampleType::Float {
                    filterable: true,
                }),
                uniform_buffer::<DirectorPostUniform>(false),
            ),
        ),
    );
    let ae_apply_layout = BindGroupLayoutDescriptor::new(
        "director_ae_apply bind group layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                texture_2d(bevy::render::render_resource::TextureSampleType::Float {
                    filterable: true,
                }),
                sampler(SamplerBindingType::Filtering),
                texture_2d(bevy::render::render_resource::TextureSampleType::Float {
                    filterable: true,
                }),
                uniform_buffer::<DirectorPostUniform>(false),
            ),
        ),
    );
    let sampler = render_device.create_sampler(&SamplerDescriptor::default());
    commands.insert_resource(DirectorGrainPipeline {
        layout: grain_layout,
        sampler: sampler.clone(),
        fullscreen_shader: fullscreen_shader.clone(),
        fragment_shader: load_embedded_asset!(
            asset_server.as_ref(),
            "shaders/director_grain.wesl"
        ),
    });
    commands.insert_resource(DirectorAeMeterPipeline {
        layout: ae_meter_layout,
        fullscreen_shader: fullscreen_shader.clone(),
        fragment_shader: load_embedded_asset!(
            asset_server.as_ref(),
            "shaders/director_ae_meter.wesl"
        ),
    });
    commands.insert_resource(DirectorAeApplyPipeline {
        layout: ae_apply_layout,
        sampler,
        fullscreen_shader: fullscreen_shader.clone(),
        fragment_shader: load_embedded_asset!(
            asset_server.as_ref(),
            "shaders/director_ae_apply.wesl"
        ),
    });
    let meter_texture = render_device.create_texture(&TextureDescriptor {
        label: Some("director_ae_meter"),
        size: Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: METER_TEXTURE_FORMAT,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let meter_view = meter_texture.create_view(&TextureViewDescriptor::default());
    commands.insert_resource(DirectorMeterTexture { view: meter_view });
    let uniform_buffer = render_device.create_buffer(&BufferDescriptor {
        label: Some("director_post_uniforms"),
        size: 56,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    commands.insert_resource(DirectorPostUniformBuffer {
        buffer: uniform_buffer,
    });
    // Shader patch, post hook (loop 11): only when a post patch is
    // active for this render (the static is set in
    // `shader_patch::prepare_patch` before the App is built). The
    // fragment shader is the generated file on disk — loaded by path,
    // not embedded (it is generated per patch). The uniform buffer is
    // written every frame by `prepare_director_patch_uniforms`.
    if let Some(patch_path) = crate::shader_patch::post_patch_shader() {
        let patch_layout = BindGroupLayoutDescriptor::new(
            "director_shader_patch bind group layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    // Fully-qualified: the locals `sampler` /
                    // `uniform_buffer` below shadow the helper fns.
                    bevy::render::render_resource::binding_types::texture_2d(
                        bevy::render::render_resource::TextureSampleType::Float {
                            filterable: true,
                        },
                    ),
                    bevy::render::render_resource::binding_types::sampler(
                        SamplerBindingType::Filtering,
                    ),
                    bevy::render::render_resource::binding_types::uniform_buffer::<
                        DirectorPatchPostUniform,
                    >(false),
                ),
            ),
        );
        commands.insert_resource(DirectorPatchPipeline {
            layout: patch_layout,
            // Fresh sampler: the shared `sampler` was moved into the
            // AE-apply pipeline above, and this pass wants the same
            // default filtering sampler anyway.
            sampler: render_device.create_sampler(&SamplerDescriptor::default()),
            fullscreen_shader: fullscreen_shader.clone(),
            fragment_shader: asset_server.load(patch_path),
        });
        let patch_uniform_buffer = render_device.create_buffer(&BufferDescriptor {
            label: Some("director_patch_post_uniforms"),
            size: 48,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        commands.insert_resource(DirectorPatchPostUniformBuffer {
            buffer: patch_uniform_buffer,
        });
    }
}

// ---------------------------------------------------------------------------
// Post systems.
// ---------------------------------------------------------------------------

/// Film grain, LAST in the chain (after tonemapping, display space).
/// Runs on views carrying `DirectorFilmGrain` and/or
/// `DirectorHalftone`: the halftone effect (loop 15, fallback (C)) is
/// fused into this pass — halftone-then-grain in one fragment, grain
/// stays LAST, no new pass, no new pipeline.
///
/// Placement (loop 9, 2026-11-10): this runs AFTER the upscaling blit
/// and writes straight to the OUT texture — it does NOT use the
/// `post_process_write()` ping-pong. The ping-pong form was tried first
/// (matching Bevy's effect stack exactly: `post_process.source` +
/// `begin_tracked_render_pass` + default ops) and it crushes the sky
/// to black on this stack: the main texture the blit reads comes back
/// with a black sky and MSAA-quantised alpha (0/64/128/191/255) even
/// when the grain does not draw at all (no-draw probe), while the
/// same main texture reads correctly (sky 198,205,210, alpha 255)
/// when the grain does not toggle. The toggle breaks the next frame's
/// main-pass clear on this stack; the mechanism is not fully pinned
/// down (the `is_first_call` clear flag is per-`ColorAttachment` and
/// the attachments are re-created per frame, yet the clear is lost),
/// so the grain sidesteps the ping-pong entirely: it samples the
/// current main texture (already post-bloom / effect-stack / AE /
/// tonemapping — still the last effect) and overwrites the blit's
/// output in the out texture, which is what gets saved. No toggle, no
/// clear-flag interaction, and the next frame's main pass clears
/// exactly as in the no-grain scenes.
///
/// Placement (loop 15, 2026-11-12, HT-1): halftone was first tried as
/// its own pass at placement (A) — a `Core3dSystems::PostProcess`
/// system after tonemapping using `post_process_write()` (the AE-apply
/// pattern). It hit the same loop-9 trap: halftone-only sky mean 10.4
/// vs control 204.4 (sky pixel exactly [0,0,0]), strength-independent
/// (0.1 strength: 11.4) and identical on frame 1, while the
/// `post.color` probe of the same dot math on the same scene keeps
/// the sky (179.0) — the crush is the ping-pong, not the dot math.
/// So halftone moved to fallback (C): fused into this pass. The
/// grain pin is the tripwire — with halftone off the fused shader
/// must reproduce `post.film-grain` frame 0 bit-for-bit
/// (halftone is inert at strength 0: `mix` factor 0).
fn director_film_grain(
    view: Query<(&ViewTarget, Option<&DirectorFilmGrain>, Option<&DirectorHalftone>)>,
    pipeline_cache: Res<PipelineCache>,
    grain_pipeline: Res<DirectorGrainPipeline>,
    mut specialized: ResMut<SpecializedRenderPipelines<DirectorGrainPipeline>>,
    uniforms: Res<DirectorPostUniformBuffer>,
    render_device: Res<RenderDevice>,
    mut ctx: RenderContext,
) {
    for (target, _, _) in view
        .iter()
        .filter(|(_, grain, halftone)| grain.is_some() || halftone.is_some())
    {
        // The blit already copied the post-processed main texture to
        // the out texture; the out attachment loads (not clears) it,
        // and this fullscreen draw overwrites every pixel.
        let Some(out_attachment) = target.out_texture_color_attachment(None) else {
            continue;
        };
        let source = target.main_texture_view();
        let out_format = target
            .out_texture_view_format()
            .unwrap_or_else(|| target.main_texture_format());
        let key = DirectorGrainPipelineKey {
            target_format: out_format,
        };
        let pipeline_id =
            specialized.specialize(&pipeline_cache, &grain_pipeline, key);
        let Some(pipeline) = pipeline_cache.get_render_pipeline(pipeline_id) else {
            return;
        };
        let bind_group = render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&grain_pipeline.layout),
            &BindGroupEntries::sequential((
                source,
                &grain_pipeline.sampler,
                uniforms.buffer.as_entire_buffer_binding(),
            )),
        );
        let pass_descriptor = RenderPassDescriptor {
            label: Some("director_film_grain"),
            color_attachments: &[Some(out_attachment)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        };
        let mut render_pass = ctx.begin_tracked_render_pass(pass_descriptor);
        render_pass.set_render_pipeline(pipeline);
        render_pass.set_bind_group(0, &bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

/// Shader patch, post hook (loop 11), LAST in the chain (after film
/// grain, after the upscaling blit — same placement as grain, same
/// reason: it samples the current main texture and overwrites the
/// blit's output in the out texture, so it sees the final frame and
/// the next frame's main pass clears exactly as in the no-patch
/// scenes). Runs only on views carrying `DirectorShaderPatch`. The
/// snippet is the generated fragment shader's body (see
/// `shader_patch::generate_post_shader`); the uniforms carry the
/// frame index + declared values.
///
/// Readiness watchdog (loop 12, gaps) — two halves, both loud:
/// (1) if the pipeline's state is `Err` (the generated shader failed
/// to compile — the "engine changed under the template" failure),
/// this system panics immediately with the shader error, during
/// pre-roll, instead of ever rendering an unpatched frame. A panic
/// here is contained: the CLI exits 101, the MCP server turns the
/// `spawn_blocking` `JoinError` into a failed tool call and stays
/// alive. (2) If the pipeline never becomes ready at all (still
/// `Queued` / `Creating` — e.g. the generated file vanished
/// mid-render), the pass keeps skipping and the MAIN world's
/// `save_captured_frames` refuses the render at the first saved frame
/// (`AppExit::Error(2)`) when the drew flag is still clear — see
/// `shader_patch::post_patch_drew`. A `Queued` / `Creating` state on
/// a pre-roll frame is normal (shader compilation is async) and is
/// NOT a failure: only a captured frame rendered without the patch
/// fails the render.
fn director_shader_patch(
    view: Query<(&ViewTarget, &DirectorShaderPatch)>,
    pipeline_cache: Res<PipelineCache>,
    patch_pipeline: Res<DirectorPatchPipeline>,
    mut specialized: ResMut<SpecializedRenderPipelines<DirectorPatchPipeline>>,
    uniforms: Res<DirectorPatchPostUniformBuffer>,
    render_device: Res<RenderDevice>,
    mut ctx: RenderContext,
) {
    // Test-only: simulate a pipeline that never becomes ready (same
    // pattern as DIRECTOR_TEST_STALL in headless.rs). The pass skips
    // every frame, so the main-world watchdog half must fire at the
    // first saved frame. Never set in normal use.
    if std::env::var("DIRECTOR_TEST_POST_PIPELINE_NEVER_READY").is_ok_and(|v| v == "1") {
        return;
    }
    for (target, _) in view.iter() {
        let Some(out_attachment) = target.out_texture_color_attachment(None) else {
            continue;
        };
        let source = target.main_texture_view();
        let out_format = target
            .out_texture_view_format()
            .unwrap_or_else(|| target.main_texture_format());
        let key = DirectorPatchPipelineKey {
            target_format: out_format,
        };
        let pipeline_id =
            specialized.specialize(&pipeline_cache, &patch_pipeline, key);
        // Watchdog half 1: distinguish the pipeline states instead of
        // conflating them. `get_render_pipeline` returns `None` for
        // Queued, Creating AND Err alike — that conflation is what
        // used to make a compile failure a silent no-op.
        match pipeline_cache.get_render_pipeline_state(pipeline_id) {
            CachedPipelineState::Err(err) => {
                panic!(
                    "director shader-patch post-pipeline watchdog: the post.color pipeline failed to compile: {err} — refusing to complete the render with an unpatched frame (the generated shader is validated by naga at parse time, so this means the engine changed under the template)"
                );
            }
            CachedPipelineState::Ok(_) => {}
            CachedPipelineState::Queued | CachedPipelineState::Creating(_) => {
                // Still compiling — pre-roll absorbs it. The main-world
                // watchdog half catches it if it is still not ready
                // when a frame is captured.
                return;
            }
        }
        let Some(pipeline) = pipeline_cache.get_render_pipeline(pipeline_id) else {
            return;
        };
        let bind_group = render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&patch_pipeline.layout),
            &BindGroupEntries::sequential((
                source,
                &patch_pipeline.sampler,
                uniforms.buffer.as_entire_buffer_binding(),
            )),
        );
        let pass_descriptor = RenderPassDescriptor {
            label: Some("director_shader_patch"),
            color_attachments: &[Some(out_attachment)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        };
        let mut render_pass = ctx.begin_tracked_render_pass(pass_descriptor);
        render_pass.set_render_pipeline(pipeline);
        render_pass.set_bind_group(0, &bind_group, &[]);
        render_pass.draw(0..3, 0..1);
        // Watchdog half 2: the pass drew this frame. The main world
        // reads this flag when the frame's buffer is saved.
        crate::shader_patch::mark_post_patch_drew();
    }
}

/// Auto-exposure: meter the current HDR frame, then apply the gain to the
/// current HDR frame, both before tonemapping. Runs only on views carrying
/// `DirectorAutoExposure`. The two passes run in one system call, in one
/// command stream, so the apply pass always sees this frame's meter.
/// `ViewQuery`: runs on the current camera's own view only. Bevy runs
/// `Core3d` once per camera; a plain `Query` here metered and flipped
/// the graded camera's ping-pong from inside every other camera's run
/// (planar reflectors render first), which marked its main texture as
/// cleared before its own main pass (WP-K K2, see `channel_grade.rs`).
fn director_auto_exposure(
    view: ViewQuery<(&ViewTarget, &DirectorAutoExposure)>,
    pipeline_cache: Res<PipelineCache>,
    meter_pipeline: Res<DirectorAeMeterPipeline>,
    apply_pipeline: Res<DirectorAeApplyPipeline>,
    mut specialized_meter: ResMut<SpecializedRenderPipelines<DirectorAeMeterPipeline>>,
    mut specialized_apply: ResMut<SpecializedRenderPipelines<DirectorAeApplyPipeline>>,
    uniforms: Res<DirectorPostUniformBuffer>,
    meter_texture: Res<DirectorMeterTexture>,
    render_device: Res<RenderDevice>,
    mut ctx: RenderContext,
) {
    let (target, _) = view.into_inner();
    {
        // Meter first: it samples the current main texture (post bloom /
        // effect stack, pre-tonemapping HDR).
        let meter_key = DirectorAeMeterPipelineKey {
            target_format: METER_TEXTURE_FORMAT,
        };
        let meter_pipeline_id =
            specialized_meter.specialize(&pipeline_cache, &meter_pipeline, meter_key);
        let apply_key = DirectorAeApplyPipelineKey {
            target_format: target.main_texture_format(),
        };
        let apply_pipeline_id =
            specialized_apply.specialize(&pipeline_cache, &apply_pipeline, apply_key);
        let (Some(meter_render_pipeline), Some(apply_render_pipeline)) = (
            pipeline_cache.get_render_pipeline(meter_pipeline_id),
            pipeline_cache.get_render_pipeline(apply_pipeline_id),
        ) else {
            return;
        };
        let meter_bind_group = render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&meter_pipeline.layout),
            &BindGroupEntries::sequential((
                target.main_texture_view(),
                uniforms.buffer.as_entire_buffer_binding(),
            )),
        );
        let meter_pass_descriptor = RenderPassDescriptor {
            label: Some("director_ae_meter"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &meter_texture.view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Default::default()),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        };
        {
            let mut render_pass = ctx
                .command_encoder()
                .begin_render_pass(&meter_pass_descriptor);
            render_pass.set_pipeline(meter_render_pipeline);
            render_pass.set_bind_group(0, &meter_bind_group, &[]);
            render_pass.draw(0..3, 0..1);
        }
        // Apply: source -> destination via post_process_write, so the
        // tonemapping node downstream reads the gained frame.
        let post_process = target.post_process_write();
        let source = post_process.source;
        let destination = post_process.destination;
        let apply_bind_group = render_device.create_bind_group(
            None,
            &pipeline_cache.get_bind_group_layout(&apply_pipeline.layout),
            &BindGroupEntries::sequential((
                source,
                &apply_pipeline.sampler,
                &meter_texture.view,
                uniforms.buffer.as_entire_buffer_binding(),
            )),
        );
        let apply_pass_descriptor = RenderPassDescriptor {
            label: Some("director_ae_apply"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Default::default()),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        };
        let mut render_pass = ctx
            .command_encoder()
            .begin_render_pass(&apply_pass_descriptor);
        render_pass.set_pipeline(apply_render_pipeline);
        render_pass.set_bind_group(0, &apply_bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }
}


/// Wires the loop-9 post passes into the app. Added in `run_unified`
/// (headless.rs); inert without the components (every system queries
/// for its component, and the plugin only adds resources/systems).
pub struct DirectorPostPlugin;

impl Plugin for DirectorPostPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "shaders/director_grain.wesl");
        embedded_asset!(app, "shaders/director_ae_meter.wesl");
        embedded_asset!(app, "shaders/director_ae_apply.wesl");

        app.add_plugins(ExtractComponentPlugin::<DirectorFilmGrain>::default());
        app.add_plugins(ExtractComponentPlugin::<DirectorAutoExposure>::default());
        app.add_plugins(ExtractComponentPlugin::<DirectorHalftone>::default());

        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .init_gpu_resource::<SpecializedRenderPipelines<DirectorGrainPipeline>>()
            .init_gpu_resource::<SpecializedRenderPipelines<DirectorAeMeterPipeline>>()
            .init_gpu_resource::<SpecializedRenderPipelines<DirectorAeApplyPipeline>>()
            .add_systems(ExtractSchedule, extract_frame_tick)
            .add_systems(RenderStartup, init_director_post)
            .add_systems(
                Render,
                prepare_director_post_uniforms.in_set(RenderSystems::Prepare),
            )
            .add_systems(
                Core3d,
                director_auto_exposure
                    .after(bloom)
                    .before(tonemapping)
                    .in_set(Core3dSystems::PostProcess),
            )
            .add_systems(
                Core3d,
                director_film_grain.after(upscaling),
            );
        // Shader patch, post hook (loop 11): only when a post patch is
        // active for this render. The component extraction, pipeline
        // and uniform preparation are registered here; the pipeline
        // resource itself is created in `init_director_post` under the
        // same condition, so the two gates cannot disagree. The pass
        // runs after film grain (LAST), so the patch sees the final
        // frame including grain.
        if crate::shader_patch::post_patch_shader().is_some() {
            app.add_plugins(ExtractComponentPlugin::<DirectorShaderPatch>::default());
            let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
                return;
            };
            render_app
                .init_gpu_resource::<SpecializedRenderPipelines<DirectorPatchPipeline>>()
                .add_systems(
                    Render,
                    prepare_director_patch_uniforms.in_set(RenderSystems::Prepare),
                )
                .add_systems(
                    Core3d,
                    director_shader_patch.after(director_film_grain),
                );
        }
    }
}
