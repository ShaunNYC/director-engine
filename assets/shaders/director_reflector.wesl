// Planar reflection (WP-D1, `[entity.reflector]`): the fragment shader of
// `reflector::ReflectorMaterial`, an
// `ExtendedMaterial<StandardMaterial, ReflectorExt>`.
//
// It is Bevy's own forward `pbr.wesl` fragment path (StandardMaterial
// input, alpha discard, clustered decals, lighting or unlit,
// post-lighting processing) with one step added between lighting and
// post-lighting processing: the mirrored camera's image, sampled at this
// fragment's screen position (the lookup of Bevy's
// `screen_space_texture_material.wesl`, the mirror example's shader), is
// mixed over the lit colour:
//
//   colour.rgb = mix(lit.rgb, reflection.rgb * tint, w)
//   w = strength * schlick(F0 = 1 - fresnel, N.V)
//
// Both sides of the mix are in the same space: linear, exposure applied
// (Bevy multiplies lighting by `view.exposure` inside
// `apply_pbr_lighting`, and the mirrored camera carries the main
// camera's `Exposure`, renders HDR and does not tonemap). Distance fog
// is applied to the lit colour before the mix (see below); any
// in-shader tonemapping then applies to the mix, as to every other
// surface.
//
// `distortion` offsets the lookup by the shading normal's tilt away
// from the geometric normal (the normal map's tangent-plane part),
// projected into view space. `blur` averages a fixed 48-tap Vogel disk
// with Gaussian weights; the pattern is the same at every pixel and
// every frame (no noise, no rotation), so the result is deterministic.
//
// WP-I4: `blur_stretch` > 1 makes the kernel an ellipse whose long axis
// is the on-screen direction of the reflector's geometric normal (on a
// floor seen by an upright camera: vertical), `blur * stretch` long and
// `blur` wide; the tap count grows with the stretch (ceil(48 * stretch),
// the same tap density as the round kernel), so streaks stay continuous.
// `blur_from_roughness` scales the radius by the fragment's perceptual
// roughness (Bevy's `pbr_input.material.perceptual_roughness`, roughness
// map included). With stretch 1 and the flag off the round path below
// is exactly the old code.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::{STANDARD_MATERIAL_FLAGS_UNLIT_BIT, STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT},
    mesh_view_bindings::view,
};
@if(DISTANCE_FOG)
import bevy_pbr::render::{pbr_functions::apply_fog, mesh_view_bindings::fog};
import bevy_pbr::decal::clustered::apply_decals;

struct ReflectorParams {
    // rgb = linear tint, a = strength (0..1).
    tint_strength: vec4<f32>,
    // x = blur radius (fraction of the frame height), y = fresnel,
    // z = distortion, w = blur stretch (1 = round).
    knobs: vec4<f32>,
    // x = 1: blur radius scaled by the perceptual roughness.
    flags: vec4<f32>,
}

@group(3) @binding(100) var<uniform> reflector: ReflectorParams;
@group(3) @binding(101) var reflection_texture: texture_2d<f32>;
@group(3) @binding(102) var reflection_sampler: sampler;

const BLUR_TAPS: u32 = 48u;
const GOLDEN_ANGLE: f32 = 2.39996323;

// WP-I4: the elliptical kernel. `axis_px` = unit long-axis direction in
// pixels (y down); `radius` as in `sample_reflection`.
fn sample_reflection_stretched(uv: vec2<f32>, radius: f32, stretch: f32, axis_px: vec2<f32>) -> vec3<f32> {
    let h = view.viewport.w;
    let px_to_uv = vec2<f32>(1.0 / view.viewport.z, 1.0 / view.viewport.w);
    let major = axis_px * (radius * h * stretch);
    let minor = vec2<f32>(-axis_px.y, axis_px.x) * (radius * h);
    let taps = u32(ceil(f32(BLUR_TAPS) * stretch));
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < taps; i = i + 1u) {
        let rho = sqrt((f32(i) + 0.5) / f32(taps));
        let theta = f32(i) * GOLDEN_ANGLE;
        let d = vec2<f32>(cos(theta), sin(theta)) * rho;
        let w = exp(-2.0 * rho * rho);
        let offset_px = major * d.x + minor * d.y;
        sum = sum + w * textureSampleLevel(reflection_texture, reflection_sampler, uv + offset_px * px_to_uv, 0.0).rgb;
        weight = weight + w;
    }
    return sum / weight;
}

fn sample_reflection(uv: vec2<f32>, radius: f32, stretch: f32, axis_px: vec2<f32>) -> vec3<f32> {
    if (radius <= 0.0) {
        return textureSampleLevel(reflection_texture, reflection_sampler, uv, 0.0).rgb;
    }
    if (stretch > 1.0) {
        return sample_reflection_stretched(uv, radius, stretch, axis_px);
    }
    // Radius in uv units: a fraction of the height, the same fraction
    // of the width scaled by the aspect, so the kernel is round.
    let r_uv = vec2<f32>(radius * view.viewport.w / view.viewport.z, radius);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < BLUR_TAPS; i = i + 1u) {
        // Vogel disk: tap i at radius sqrt((i + 0.5) / N), angle i * golden.
        let rho = sqrt((f32(i) + 0.5) / f32(BLUR_TAPS));
        let theta = f32(i) * GOLDEN_ANGLE;
        let offset = vec2<f32>(cos(theta), sin(theta)) * rho;
        // Gaussian falloff, sigma = radius / 2.
        let w = exp(-2.0 * rho * rho);
        sum = sum + w * textureSampleLevel(reflection_texture, reflection_sampler, uv + offset * r_uv, 0.0).rgb;
        weight = weight + w;
    }
    return sum / weight;
}

@fragment
fn fragment(
    in: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color
    );
    apply_decals(&pbr_input);

    var out: FragmentOutput;
    if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }

    // Screen-space lookup: this fragment's position in the main view.
    var uv = (in.position.xy - view.viewport.xy) / view.viewport.zw;
    let n = pbr_input.N;
    let distortion = reflector.knobs.z;
    if (distortion > 0.0) {
        let ng = normalize(pbr_input.world_normal);
        let tilt = n - ng * dot(n, ng);
        let tilt_view = (view.view_from_world * vec4<f32>(tilt, 0.0)).xy;
        // View space is y-up, uv is y-down.
        uv = uv + vec2<f32>(tilt_view.x, -tilt_view.y) * distortion;
    }
    // WP-I4: blur radius (optionally x roughness) and the long axis of a
    // stretched kernel: the geometric normal's direction on screen
    // (view space is y-up, pixels are y-down); straight-on views, where
    // the normal has no on-screen direction, fall back to vertical.
    var radius = reflector.knobs.x;
    if (reflector.flags.x > 0.5) {
        radius = radius * pbr_input.material.perceptual_roughness;
    }
    let stretch = reflector.knobs.w;
    var axis_px = vec2<f32>(0.0, 1.0);
    if (stretch > 1.0) {
        let nv = (view.view_from_world * vec4<f32>(normalize(pbr_input.world_normal), 0.0)).xy;
        if (length(nv) > 1e-4) {
            axis_px = normalize(vec2<f32>(nv.x, -nv.y));
        }
    }
    let reflection = sample_reflection(uv, radius, stretch, axis_px) * reflector.tint_strength.rgb;
    let cos_theta = clamp(abs(dot(n, pbr_input.V)), 0.0, 1.0);
    let f0 = 1.0 - reflector.knobs.y;
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - cos_theta, 5.0);
    let w = clamp(reflector.tint_strength.a * fresnel, 0.0, 1.0);

    // Distance fog: the mirrored camera already fogged the reflection
    // over the whole virtual path (eye -> plane -> object, its distance
    // to the real object). So the surface's own fog (eye -> plane) is
    // applied to the lit colour BEFORE the mix and not again after it;
    // otherwise the eye -> plane part of the path would be fogged twice.
    // Fog is affine in the colour, so for w = 0 this is exactly Bevy's
    // order (fog, then post-processing).
    var post_input = pbr_input;
    @if(DISTANCE_FOG) {
        if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT) != 0u {
            out.color = apply_fog(fog, out.color, pbr_input.world_position.xyz, view.world_position.xyz, pbr_input.frag_coord.xy);
            post_input.material.flags = post_input.material.flags & ~STANDARD_MATERIAL_FLAGS_FOG_ENABLED_BIT;
        }
    }
    out.color = vec4<f32>(mix(out.color.rgb, reflection, w), out.color.a);

    out.color = main_pass_post_lighting_processing(post_input, out.color);
    return out;
}
