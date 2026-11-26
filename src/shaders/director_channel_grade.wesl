// Director per-channel lift / gamma / gain (WP-J2, `[color-grading.channels]`).
//
// Runs after Bevy's tonemapping (display-referred, linear light, the
// tonemapper's output) and before anti-aliasing and the upscaling blit.
// Each channel is graded in sRGB-encoded space (the space colourists'
// wheels work in) with the Nuke Grade / ASC-style lift-gamma-gain:
//
//   e  = srgb_encode(c)                       (per channel)
//   g  = max((gain - lift) * e + lift, 0)     black -> lift, white -> gain
//   g  = g ^ (1 / gamma)
//   c' = srgb_decode(g)
//
// so lift tints the shadows (it is all of the change at black and none
// at white), gain tints the highlights, gamma bends the midtones.

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

// Must mirror `channel_grade::ChannelGradeUniform`.
struct ChannelGradeUniform {
    lift: vec4<f32>,
    inv_gamma: vec4<f32>,
    gain: vec4<f32>,
}

@group(0) @binding(0) var source_texture: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(0) @binding(2) var<uniform> grade: ChannelGradeUniform;

fn encode(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

fn decode(e: vec3<f32>) -> vec3<f32> {
    let lo = e / 12.92;
    let hi = pow((e + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, e <= vec3<f32>(0.04045));
}

@fragment
fn fragment_main(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(source_texture, source_sampler, in.uv);
    let e = encode(max(color.rgb, vec3<f32>(0.0)));
    var g = max((grade.gain.rgb - grade.lift.rgb) * e + grade.lift.rgb, vec3<f32>(0.0));
    g = pow(g, grade.inv_gamma.rgb);
    return vec4<f32>(decode(g), color.a);
}
