// Director auto-exposure metering pass (loop 9, Engineer E).
//
// Renders the fullscreen triangle into a 1x1 target. The single fragment
// loops over the HDR source frame on a fixed 4px stride grid and writes the
// MEAN LOG2 LUMINANCE of the frame (log2, so the apply pass can correct in
// stops). The grid is a pure function of the frame — no wall clock, no
// history — so the metered value is a pure function of the frame, and a
// repeat render is bit-identical. (Bevy's native `AutoExposure` was NOT
// used: its adaptation multiplies by `globals.delta_time`, i.e. wall-clock
// frame time, and its exposure state carries across frames, which also
// breaks the engine's frame-range sharding byte-identity.)
//
// Metering region: the whole frame, equal weight per grid sample. No mask,
// no percentile filter in v1 — the mean over the stride grid IS the meter.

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
@group(0) @binding(1) var<uniform> uniforms: DirectorPostUniform;

// Fixed metering stride: every 4th pixel in x and y (160x90 = 14,400
// samples at 640x360). A full-resolution loop would be one serial fragment
// doing 230,400 texture loads; the stride grid keeps the meter cheap while
// the mean estimate is far inside the correction's own tolerance.
const METER_STRIDE: u32 = 4u;

@fragment
fn fragment_main(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let dims = textureDimensions(source_texture);
    var sum = 0.0;
    var count = 0u;
    for (var y = 0u; y < dims.y; y += METER_STRIDE) {
        for (var x = 0u; x < dims.x; x += METER_STRIDE) {
            let c = textureLoad(source_texture, vec2<i32>(i32(x), i32(y)), 0);
            // Rec.709 luminance; floor keeps log2 finite on black pixels.
            let lum = dot(c.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            sum += log2(max(lum, 0.0001));
            count += 1u;
        }
    }
    return vec4<f32>(sum / f32(count), 0.0, 0.0, 1.0);
}
