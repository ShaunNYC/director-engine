// Soft particles (WP8, `[entity.emitter] soft_distance`): the fragment
// shader of `particle_sim::SoftParticleMaterial`, an
// `ExtendedMaterial<StandardMaterial, SoftParticleExt>`.
//
// It is Bevy's own forward `pbr.wesl` fragment path (StandardMaterial
// input, alpha discard, lighting or unlit, post-lighting processing)
// with one change: before lighting, the base colour alpha is multiplied
// by a proximity fade against the depth prepass, the way Bevy's forward
// decal reads it (`decal/forward.wesl`: `prepass_depth(in.position, 0u)`
// and `depth_ndc_to_view_z`, which handles perspective and orthographic
// views). The fade curve is Godot's BaseMaterial3D proximity fade:
//
//   ALPHA *= clamp(1.0 - smoothstep(scene_z + d, scene_z, frag_z), 0, 1)
//
// in view-space z, which equals smoothstep(0, 1, (frag_z - scene_z) / d)
// (three.js soft particles use the same depth difference, linearly).
// Multiplying alpha before `main_pass_post_lighting_processing` lets
// Bevy's premultiply step fade `additive` emitters as well as `alpha`.
//
// The material never runs in a prepass (`enable_prepass` = false), so
// only the forward branch of `pbr.wesl` is kept.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT,
    view_transformations::depth_ndc_to_view_z,
};
import bevy_pbr::decal::clustered::apply_decals;
@if(DEPTH_PREPASS)
import bevy_pbr::prepass::utils::prepass_depth;

struct SoftParticleParams {
    // x = 1 / soft_distance (world units); y, z, w unused (padding).
    params: vec4<f32>,
}

@group(3) @binding(100) var<uniform> soft: SoftParticleParams;

fn soft_fade(in: VertexOutput) -> f32 {
    @if(DEPTH_PREPASS) {
        let frag_z = depth_ndc_to_view_z(in.position.z);
        let scene_z = depth_ndc_to_view_z(prepass_depth(in.position, 0u));
        return smoothstep(0.0, 1.0, (frag_z - scene_z) * soft.params.x);
    }
    @else {
        return 1.0;
    }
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
    pbr_input.material.base_color.a *= soft_fade(in);

    var out: FragmentOutput;
    if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
