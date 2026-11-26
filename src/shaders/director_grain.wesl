// Director film grain (loop 9, Engineer E) — deterministic monochrome grain
// added LAST in the [post] chain, after tonemapping, in display space.
// Since loop 15 this pass is ALSO the halftone pass (fallback (C),
// HT-1): halftone-then-grain in one fragment, grain still LAST —
// placement (A) (a separate post-tonemapping pass) hit the loop-9
// ping-pong sky crush, so the dot math lives here.
//
// Determinism: the noise is a pure function of (pixel, frame, seed) — a
// fixed integer hash, no wall clock, no unseeded random input. The frame
// index is `RenderFrameTick` (saved frame N + 1, extracted from the
// engine's `RenderJob::post_tick`), so saved frame N always carries the same
// pattern in a full render, a shard and a strided preview, and a
// repeat render is bit-identical. The seed is a fixed default
// (`film_grain_seed`, 2654435769 = 0x9E3779B9) unless the scene overrides it.
//
// The hash is the lowbias32 mixer (Chris Wellons): a bijective integer mix,
// so neighbouring pixels/frames get uncorrelated values. One hash per pixel
// (monochrome grain — the classic film look, not per-channel colour noise).

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_render::color_operations::{srgb_to_linear, linear_to_srgb};

// Must mirror `post::DirectorPostUniform` field-for-field (same order,
// same types); the Rust side builds the bytes in this order. The last
// six fields are the halftone knobs (loop 15, fallback (C)): appended
// after `pad2`, declared here so the struct stays field-for-field.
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
@group(0) @binding(2) var<uniform> uniforms: DirectorPostUniform;

fn lowbias32(v: u32) -> u32 {
    var x = v;
    x = x ^ (x >> 16u);
    x = x * 2246822519u;
    x = x ^ (x >> 13u);
    x = x * 3266489917u;
    x = x ^ (x >> 16u);
    return x;
}

// Grain is a display-space effect: the source texture is sRGB-encoded in
// storage, but `textureSample` decodes to linear and the render-target
// store re-encodes to sRGB — so grain added to the sampled value would
// land in LINEAR space, where +-0.25 swings shadows by ~100 display
// levels and shifts the frame mean (measured: mean sRGB 0.678 -> 0.389
// at strength 0.5). Convert out with Bevy's canonical
// `bevy_render::color_operations` functions (`linear_to_srgb` /
// `srgb_to_linear`, imported above), add, and convert back. A hand-rolled
// `select`-based piecewise form was tried first and is NOT used — on this
// stack it crushed the sky region (sRGB 198,205,210) to exactly 0 even
// at strength 0.001, i.e. its round trip is not identity here; the
// canonical `if`-based form is. `strength` is then in display units,
// uniform across tones, exactly as documented.

// Grain is a display-space effect: the source texture is sRGB-encoded in
// storage, but `textureSample` decodes to linear and the render-target
// store re-encodes to sRGB — so grain added to the sampled value would
// land in LINEAR space, where +-0.25 swings shadows by ~100 display
// levels and shifts the frame mean (measured: mean sRGB 0.678 -> 0.389
// at strength 0.5). Convert out with Bevy's canonical
// `bevy_render::color_operations` functions (`linear_to_srgb` /
// `srgb_to_linear`, imported above), add, and convert back. A hand-rolled
// `select`-based piecewise form was tried first and is NOT used — on this
// stack it crushed the sky region (sRGB 198,205,210) to exactly 0 even
// at strength 0.001, i.e. its round trip is not identity here; the
// canonical `if`-based form is. `strength` is then in display units,
// uniform across tones, exactly as documented.
//
// NOTE (2026-11-10): the `select`-vs-canonical theory was WRONG —
// diagnostics showed the identity passthrough AND textureLoad also crush
// the sky to 0, and the solid-grey probe proved the pass writes the
// whole frame. The crush is upstream of the shader (the source texture's
// sky samples as 0 at grain time).
// The canonical form is kept because it is Bevy's own, not because it
// was proven to fix the crush.

@fragment
fn fragment_main(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(source_texture, source_sampler, in.uv);
    // Pixel coordinates from uv (hash input only — never used to sample).
    let dims = textureDimensions(source_texture);
    let px = vec2<u32>(
        u32(in.uv.x * f32(dims.x)),
        u32(in.uv.y * f32(dims.y)),
    );
    var h = uniforms.grain_seed;
    h = h ^ (px.x * 1973u);
    h = h ^ (px.y * 9277u);
    h = h ^ (uniforms.grain_frame * 26699u);
    // Uniform in [-0.5, 0.5): the top 24 bits of the hash, scaled.
    let n = f32(lowbias32(h) >> 8u) / 16777216.0 - 0.5;
    let g = n * uniforms.grain_strength;
    let display = linear_to_srgb(color.rgb);
    // Halftone / screen tone (loop 15, fallback (C) — fused here, one
    // fragment, halftone-then-grain, grain LAST). Placement (A) (a
    // separate post-tonemapping pass using post_process_write()) hit
    // the loop-9 ping-pong sky crush, so the dot math lives in this
    // pass, which samples the main texture and overwrites the out
    // texture — no toggle, no crush. Dot area is proportional to ink
    // coverage (1 - luminance): r = k * sqrt(1 - L) in cell units, so
    // at L = 0 the dot reaches the cell corners (k = 1/sqrt(2)) and at
    // L = 1 the radius is 0. SHIPPED k = 0.45 (re-validated first-class,
    // 2026-11-12): the probe-tuned value (loop-15 post.color probe,
    // round 2, tuned on linear luminance) also passes the first-class
    // display-space leg 4 and HT-5, while the normative k = 1/sqrt(2)
    // = 0.7071 FAILS leg 4 in display space — mid-grey coverage
    // 80.6% vs the 66.2% ceiling and near-white coverage 36.6% vs
    // 33.1% (both drops within bounds; HT-5 passes at both k).
    // So the shipped dots do NOT touch the cell corners at L = 0;
    // the gate's radius law governs, not the corner geometry.
    // First-class measurements: k = 0.45 — leg 4 mid-grey drop 30.8
    // coverage 43.8%, near-white drop 14.3 coverage 22.3%, HT-5 seps
    // 39.5/27.9, sky 179.8; k = 0.7071 — leg 4 mid-grey drop 69.7
    // coverage 80.6% (FAIL), near-white drop 29.3 coverage 36.6%
    // (FAIL), HT-5 seps 55.0/35.8, sky 149.5. The pattern has no
    // frame term: the dots are fixed to the page, not the world.
    // Halftone is inert at strength 0 (mix factor 0), which is what
    // keeps the post.film-grain pin bit-identical with halftone off.
    let px_f = vec2<f32>(in.uv.x * f32(dims.x), in.uv.y * f32(dims.y));
    let c = cos(uniforms.halftone_angle_rad);
    let s = sin(uniforms.halftone_angle_rad);
    let rot = vec2<f32>(px_f.x * c - px_f.y * s, px_f.x * s + px_f.y * c);
    let cell = rot / f32(uniforms.halftone_dot_size);
    let local = fract(cell);
    let d = distance(local, vec2<f32>(0.5, 0.5));
    let lum = dot(display, vec3<f32>(0.2126, 0.7152, 0.0722));
    let r = 0.45 * sqrt(max(1.0 - lum, 0.0));
    let w = 0.75 / f32(uniforms.halftone_dot_size);
    let cov = 1.0 - smoothstep(r - w, r + w, d);
    let halftone_color = vec3<f32>(
        uniforms.halftone_color_r,
        uniforms.halftone_color_g,
        uniforms.halftone_color_b,
    );
    let halftoned = mix(display, halftone_color, uniforms.halftone_strength * cov);
    let grained = clamp(halftoned + vec3<f32>(g), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(srgb_to_linear(grained), color.a);
}
