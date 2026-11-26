// Director auto-exposure apply pass (loop 9, Engineer E).
//
// Runs before tonemapping, in HDR linear space: reads the 1x1 meter texture
// (mean log2 luminance of the frame, written by `director_ae_meter.wesl`
// earlier in the same frame) and multiplies the frame by a gain that moves
// the mean toward the target luminance:
//
//   correction_stops = (target_log_lum - mean_log_lum) * speed
//   gain = 2 ^ clamp(correction_stops, -8, +8)
//
// `speed` (0..=1) is the fraction of the metered correction applied in one
// frame: 1.0 is the full per-frame correction, 0 is no correction. It is
// deliberately NOT Bevy's temporal speed (stops/second toward a carried
// exposure state) — a temporal rate cannot be deterministic in this engine
// (it multiplies by wall-clock delta time) and would break frame-range
// sharding byte-identity. Per-frame metering with no history is the whole
// semantics: the applied gain is a pure function of the frame.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

// Must mirror `post::DirectorPostUniform` field-for-field (same order,
// same types); the Rust side builds the bytes in this order. The last
// six fields are the halftone knobs (loop 15, fallback (C)): appended
// after `pad2`, declared here so the struct stays field-for-field;
// this shader does not use them.
struct DirectorPostUniform {
    grain_frame: u32,
    grain_strength: f32,
    grain_seed: u32,
    ae_target_log_lum: f32,
    ae_speed: f32,
    pad0: u32,
    pad1: f32,
    pad2: u32,
    halftone_dot_size: u32,
    halftone_angle_rad: f32,
    halftone_strength: f32,
    halftone_color_r: f32,
    halftone_color_g: f32,
    halftone_color_b: f32,
}

@group(0) @binding(0) var source_texture: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(0) @binding(2) var meter_texture: texture_2d<f32>;
@group(0) @binding(3) var<uniform> uniforms: DirectorPostUniform;

// Safety rail, not a knob: a near-black frame would otherwise ask for a
// huge gain (log2 floor -13.3 vs target -2.47 is +10.8 stops) and blow
// every highlight to white. 8 stops is already an extreme correction.
const MAX_CORRECTION_STOPS: f32 = 8.0;

@fragment
fn fragment_main(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let mean_log_lum = textureLoad(meter_texture, vec2<i32>(0, 0), 0).r;
    var correction = (uniforms.ae_target_log_lum - mean_log_lum) * uniforms.ae_speed;
    correction = clamp(correction, -MAX_CORRECTION_STOPS, MAX_CORRECTION_STOPS);
    let gain = exp2(correction);
    let color = textureSample(source_texture, source_sampler, in.uv);
    return vec4<f32>(color.rgb * gain, color.a);
}
