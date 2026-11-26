// Flat (low-poly) fragment shader for Director's `FlatMaterial` (see `src/style.rs`).
//
// Genuinely flat faceted shading: the surface normal is derived from screen-space
// derivatives of the world position (`dpdx` / `dpdy`), so it is CONSTANT across
// each triangle and jumps at every triangle edge. A sphere therefore shades as
// a cluster of flat polygonal facets, a cube as three flat faces — nothing is
// interpolated, nothing is banded. By default lighting is a single fixed
// artistic key light (ambient floor + Lambert diffuse), NOT Bevy's clustered
// lights, exactly like the toon shader. WP9 adds a second path, compiled in
// only under the `DIRECTOR_LIGHT_LOOP` def: the Lambert term becomes the
// summed light of every clustered point / spot / directional light (see
// `scene_light_sum` below). The vertex stage is Bevy's default mesh vertex shader; its
// output is `bevy_pbr::render::forward_io::VertexOutput`.
//
// Two scene terms ARE sampled from Bevy's view uniforms, so the look
// tracks the scene's environment preset the way PBR does: distance fog
// (same falloff as PBR) and, when the material's `ambient` gate is set
// (scenes with an `[environment]` preset only), the scene ambient light
// (`lights.ambient_color` × `view.exposure`, PBR's diffuse ambient term
// — see the `AMBIENT_DIFFUSE_FACTOR` comment below). Without an
// environment preset the gate is 0 and the shader is exactly the old
// fixed-key-light computation. A third Bevy term is sampled too: the
// key light's shadow map attenuates the Lambert term
// (`key_light_shadow_factor`, same map PBR samples — see below), and
// the fog inscattering term is attenuated the same way Bevy's
// `apply_fog` attenuates it. With a shadow-casting directional light
// that map is the directional cascade map; with no directional light
// at all it is the first point light's cube map (loop 10 — a point
// light always casts shadows, PBR always sampled it, flat did not
// until now). With no shadow-casting key light both factors are
// exactly 1.0 and the shader is the old computation.
//
// How this differs from the other two looks:
// - PBR: smooth interpolated vertex normals -> soft continuous shading, plus
//   specular highlights and a cast shadow.
// - Toon: 3 discrete cel bands + hard specular band + fresnel rim.
// - Flat (this): smooth Lambert gradient ACROSS faces, constant WITHIN a face,
//   no specular, no rim, no bands. Facets are the look.

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;
// The scene's ambient light: the SAME `Lights` uniform PBR samples
// (`mesh_view_bindings.wesl`, group 0 binding 1, unconditional — every
// material pipeline in the view can import it, exactly like `view`).
// `lights.ambient_color` is the linear ambient color × brightness: the
// per-camera `AmbientLight` override when the scene has an environment
// preset, else the global default (white × 80). Read the value live
// here so it can never drift from PBR; whether it applies at all is
// gated per-material by `FlatParams.ambient` (see below).
import bevy_pbr::render::mesh_view_bindings::lights;

// Bevy's directional shadow sampling (`fetch_directional_shadow`),
// the flags bit that says a directional light casts shadows, and the
// world-to-view transform (for the cascade-selecting view Z). The
// shadow-map texture + comparison sampler live in group 0 bindings
// 5/6, bound unconditionally for every view
// (`mesh_view_bindings.rs`), so this custom material can sample them
// exactly like PBR does — same maps, same biases, same cascades.
import bevy_pbr::render::shadows;
import bevy_pbr::render::mesh_view_types;
import bevy_pbr::render::view_transformations;

// Bevy's clustered-forward helpers — same import as the toon shader
// (see `toon.wesl`): only used for the point-light shadow lookup
// below; the cluster buffers live in group 0 bindings 8/9/10 of the
// same shared view bind group the directional fetch uses.
import bevy_pbr::render::clustered_forward as clustering;
// The clustered light buffer itself (group 0 binding 8): the flags
// bit that says a point light casts shadows.
import bevy_pbr::render::mesh_view_bindings::clustered_lights;
// WP9: Bevy's per-light lighting functions (`point_light`,
// `spot_light`, `directional_light`, `LightingInput`) for the general
// light loop below. Imported only under `DIRECTOR_LIGHT_LOOP`, so a
// key-light material compiles exactly the module set it always did.
@if(DIRECTOR_LIGHT_LOOP)
import bevy_pbr::render::pbr_lighting as lighting;
@if(DIRECTOR_LIGHT_LOOP)
import bevy_pbr::render::pbr_lighting::LAYER_BASE;

// The scene's DistanceFog — same mechanism as the toon shader (see
// `toon.wesl`): `DISTANCE_FOG` is a view-key def, so this import and the
// helper below compile out entirely in a fog-free scene, and flat fog
// matches PBR fog for the same scene. Flat had the same gap as toon
// (fixed key light, no fog sampling).
@if(DISTANCE_FOG)
import bevy_pbr::render::mesh_view_bindings::fog;

// Bevy's screen-space ambient occlusion texture (the SSAO pass's
// spatially denoised visibility, 1.0 = unoccluded) — same mechanism
// as the fog import above: `SCREEN_SPACE_AMBIENT_OCCLUSION` is a
// view-key shader def, set for every material pipeline in a view
// whose camera carries Bevy's `ScreenSpaceAmbientOcclusion`
// component (see `bevy_pbr/.../render/mesh.rs`, `MeshPipelineKey`),
// and absent otherwise — so this import and every use below compile
// out entirely in an AO-free scene, and the no-AO output is
// bit-identical to before. The texture is the same one PBR samples
// (`pbr_fragment.wesl`), bound at group 0 binding 17 by the shared
// view bind group (`mesh_view_bindings.rs`), so flat AO can never
// drift from PBR AO. `ssao_multibounce` is Bevy's own
// visibility-to-multi-bounce map (`ssao/utils.wesl`): the same
// function PBR applies to its diffuse occlusion.
@if(SCREEN_SPACE_AMBIENT_OCCLUSION)
import bevy_pbr::render::mesh_view_bindings::screen_space_ambient_occlusion_texture;
@if(SCREEN_SPACE_AMBIENT_OCCLUSION)
import bevy_pbr::ssao::utils::ssao_multibounce;

// Point-light shadow factor for the flat key light — the same fetch
// as the toon shader's `key_point_light_shadow_factor` (see
// `toon.wesl` for the full derivation): the fragment's cluster, the
// first shadow-enabled point light in it, Bevy's own
// `fetch_point_shadow`. Exact for a single-point-light scene (the
// key light); 1.0 when the cluster holds no shadow-enabled point
// light, so a point-light-free scene is the old computation
// bit-for-bit. `is_orthographic` follows Bevy's
// VIEW_PROJECTION_ORTHOGRAPHIC view def (WP9: an orthographic
// [[camera]] is legal in flat); a perspective view passes false.
fn key_point_light_shadow_factor(world_position: vec4<f32>, surface_normal: vec3<f32>, frag_coord: vec2<f32>) -> f32 {
    let view_z = view_transformations::position_world_to_view(world_position.xyz).z;
    // WP9: an orthographic camera (Bevy's VIEW_PROJECTION_ORTHOGRAPHIC
    // view def) clusters with is_orthographic = true, as PBR does.
    @if(VIEW_PROJECTION_ORTHOGRAPHIC)
    let cluster_index = clustering::view_fragment_cluster_index(frag_coord, view_z, true);
    @else
    let cluster_index = clustering::view_fragment_cluster_index(frag_coord, view_z, false);
    let ranges = clustering::unpack_clusterable_object_index_ranges(cluster_index);
    for (var i: u32 = ranges.first_point_light_index_offset; i < ranges.first_spot_light_index_offset; i = i + 1u) {
        let light_id = clustering::get_clusterable_object_id(i);
        if (clustered_lights.data[light_id].flags & mesh_view_types::POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u {
            return shadows::fetch_point_shadow(light_id, world_position, surface_normal, frag_coord);
        }
    }
    return 1.0;
}

// Directional shadow factor for the flat key light: 1.0 = lit, 0.0 =
// fully shadowed (PCF gives partial values at shadow edges). The key
// light is the FIRST directional light (same first-wins rule as the
// `SceneKeyLight` resource that sets `light_dir_and_ambient`):
// its own shadow map attenuates its own diffuse, exactly as PBR
// attenuates each directional light by its own map. 1.0 unless that
// light exists AND its SHADOWS_ENABLED flag is set — so a shadows-off
// scene never samples a shadow map and the factor is exactly 1.0.
// A directional light exists at all: the factor is the FIRST
// directional light's, full stop — a point light NEVER overrides it
// here (same reasoning as the toon shader: falling through would
// darken surfaces the key direction lights, e.g. fog-glow-dir, and
// move its pin). Only when the scene has NO directional light does
// the key light become the first point light, and only then is its
// shadow map fetched. `in.position.xy` is the frag coord
// (`VertexOutput.position` is `@builtin(position)`).
fn key_light_shadow_factor(world_position: vec4<f32>, surface_normal: vec3<f32>, frag_coord: vec2<f32>) -> f32 {
    if lights.n_directional_lights > 0u {
        let light = lights.directional_lights[0u];
        if (light.flags & mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u {
            let view_z = view_transformations::position_world_to_view(world_position.xyz).z;
            return shadows::fetch_directional_shadow(0u, world_position, surface_normal, view_z, frag_coord);
        }
        return 1.0;
    }
    return key_point_light_shadow_factor(world_position, surface_normal, frag_coord);
}

// Bevy's diffuse ambient BRDF factor: `EnvBRDFApprox(diffuse,
// F_AB(1.0, NdotV)).x` from `pbr_lighting.wesl`. At roughness 1.0 the
// polynomial's NdotV dependence drops out (r.x = 0), so the factor is
// exactly 0.4524 for every view angle — a closed form of Bevy's formula,
// not a tuned value. The +0.00005
// F_AB.y epsilon is ~7e-6 linear after exposure and is dropped.
const AMBIENT_DIFFUSE_FACTOR: f32 = 0.4524;

// Directional-light inscattering, replicating Bevy's
// `pbr_functions::apply_fog` (bevy_pbr 0.20.1) verbatim: when the fog's
// directional-light color has alpha > 0, each directional light
// contributes `pow(max(dot(view_dir, light.direction_to_light), 0),
// exponent) * light.color.rgb * view.exposure`. With no directional
// light in the view the loop runs zero times and scattering is 0 —
// exactly as in PBR. The contribution is attenuated by the light's
// shadow map when it casts shadows (`apply_fog:903-908`), sampled
// with the view-direction normal as Bevy does — the loop-4 deviation
// (no shadow-map attenuation in the custom shaders) is closed here.
// With shadows off the factor stays exactly 1.0, so the term is the
// loop-5 value bit-for-bit.
@if(DISTANCE_FOG)
fn fog_scattering(view_dir: vec3<f32>, world_position: vec3<f32>, frag_coord: vec2<f32>) -> vec3<f32> {
    var scattering = vec3<f32>(0.0);
    if fog.directional_light_color.a > 0.0 {
        for (var i: u32 = 0u; i < lights.n_directional_lights; i = i + 1u) {
            let light = lights.directional_lights[i];
            let contribution = pow(max(dot(view_dir, light.direction_to_light), 0.0), fog.directional_light_exponent)
                * light.color.rgb * view.exposure;
            var shadow = 1.0;
            if (light.flags & mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u {
                let view_z = view_transformations::position_world_to_view(world_position).z;
                shadow = shadows::fetch_directional_shadow(i, vec4<f32>(world_position, 1.0), -view_dir, view_z, frag_coord);
            }
            scattering += contribution * shadow;
        }
    }
    return scattering;
}

// Bevy's `fog.wesl::scattering_adjusted_fog_color`: the fog color the
// modes mix toward, with the inscattering term added when the
// directional-light color is set. With alpha 0 (every shipped scene)
// this is exactly `fog.base_color.rgb`.
@if(DISTANCE_FOG)
fn adjusted_fog_color(scattering: vec3<f32>) -> vec3<f32> {
    if fog.directional_light_color.a > 0.0 {
        return fog.base_color.rgb
            + scattering * fog.directional_light_color.rgb * fog.directional_light_color.a;
    }
    return fog.base_color.rgb;
}

// Distance fog, reproducing Bevy's `fog.wesl` formulas verbatim
// (1 = linear, 2 = exponential, 3 = exponential squared,
// 4 = atmospheric). Distance is Euclidean, as in Bevy's
// `pbr_functions::apply_fog`.
@if(DISTANCE_FOG)
fn apply_flat_fog(color: vec3<f32>, world_position: vec3<f32>, view_position: vec3<f32>, frag_coord: vec2<f32>) -> vec3<f32> {
    let distance = length(world_position - view_position);
    let fog_rgb = adjusted_fog_color(fog_scattering((world_position - view_position) / distance, world_position, frag_coord));
    if fog.mode == 1u {
        let factor = 1.0 - clamp((fog.be.y - distance) / (fog.be.y - fog.be.x), 0.0, 1.0);
        return mix(color, fog_rgb, factor * fog.base_color.a);
    } else if fog.mode == 2u {
        let factor = 1.0 - 1.0 / exp(distance * fog.be.x);
        return mix(color, fog_rgb, factor * fog.base_color.a);
    } else if fog.mode == 3u {
        let d = distance * fog.be.x;
        let factor = 1.0 - 1.0 / exp(d * d);
        return mix(color, fog_rgb, factor * fog.base_color.a);
    } else if fog.mode == 4u {
        let extinction = vec3<f32>(1.0) - vec3<f32>(1.0) / exp(distance * fog.be);
        let inscattering = vec3<f32>(1.0) - vec3<f32>(1.0) / exp(distance * fog.bi);
        return color * (vec3<f32>(1.0) - extinction * fog.base_color.a)
            + fog_rgb * inscattering * fog.base_color.a;
    } else {
        return color;
    }
}

// Must mirror `style::FlatParams` field-for-field (all vec4<f32>).
struct FlatParams {
    base_color: vec4<f32>,
    light_dir_and_ambient: vec4<f32>,
    shade_params: vec4<f32>,
    // x: sample the scene ambient light (1) or not (0). 1 exactly when
    // the scene has an `[environment]` preset (set from Rust — see
    // `style::EnvironmentAmbient`); 0 keeps the old fixed-key-light look
    // bit-identical, which is what pins the no-environment renders.
    // The VALUE comes from the live `lights.ambient_color` uniform, not
    // from here, so it can never drift from what PBR samples. y/z/w:
    // reserved, keep 0. (This is separate from the fixed ambient FLOOR
    // in `light_dir_and_ambient.w` — the style's own 0.35 floor stays.)
    ambient: vec4<f32>,
    // Emissive color (linear RGB) for the sampled emissive texture:
    // added after shading as emissive_color.rgb * emissive texel.
    // BLACK for every non-glTF material, so the term is exactly zero.
    emissive_color: vec4<f32>,
    // x: unlit strength (0..1) — the sky-dome treatment (loop 10),
    // mirroring toon's `emissive`: 1 = unlit base color times the
    // sampled texel, no Lambert, no ambient, no SSAO (the mix runs
    // AFTER the SSAO multiply, so the dome is SSAO-immune exactly
    // like toon's sun disc). y/z/w: reserved, keep 0. Always 0
    // except the sky dome.
    emissive: vec4<f32>,
}

@group(3) @binding(0) var<uniform> material: FlatParams;
// glTF base-color texture (UV0) and emissive texture (UV0), same binding
// indices as StandardMaterial (1/2 and 3/4). A None handle binds Bevy's
// white FallbackImage. Sampled only when the mesh has UVs (VERTEX_UVS_A).
@group(3) @binding(1) var base_color_texture: texture_2d<f32>;
@group(3) @binding(2) var base_color_sampler: sampler;
@group(3) @binding(3) var emissive_texture: texture_2d<f32>;
@group(3) @binding(4) var emissive_sampler: sampler;

// ---------------------------------------------------------------------
// WP9: the general light loop (`DIRECTOR_LIGHT_LOOP`).
//
// Compiled in only for materials whose pipeline key asks for it
// (`style::StyleLightKey`, set when the scene uses a spot light, a
// light cookie, a per-light many-lights key, an animated light
// property, or `[style-params] lights = "scene"`). Without the def
// every block below drops out and the shader is the key-light shader
// above, unchanged.
//
// The loop is Bevy's own: it walks the fragment's cluster exactly as
// `pbr_functions::apply_pbr_lighting` (bevy_pbr 0.20.1, vendored fork)
// does — point lights, then spot lights from the same cluster range,
// then every directional light — and for each light calls Bevy's
// `pbr_lighting::point_light` / `spot_light` / `directional_light`
// (distance attenuation, range falloff, the spot cone, and the light
// texture / cookie sample, `.rgb` in the vendored fork) and Bevy's
// `shadows::fetch_point_shadow` / `fetch_spot_shadow` /
// `fetch_directional_shadow` with PBR's own arguments. The surface it
// lights is a white, non-metallic, perceptual-roughness-0.5 dielectric
// with F0 = 0 (StandardMaterial's default roughness, no specular
// lobe: F0 = 0 makes Bevy's Fresnel term exactly 0), so each call
// returns PBR's diffuse radiance for a white surface. Times
// `view.exposure`, as PBR's output is. The style then turns that sum
// into its own look (toon: bands; flat: faceted Lambert).
// ---------------------------------------------------------------------
@if(DIRECTOR_LIGHT_LOOP)
struct SceneLightSum {
    // Sum over every light reaching the fragment of PBR's white diffuse
    // radiance x shadow x exposure (linear RGB).
    total: vec3<f32>,
    // Direction toward the single strongest light at this fragment
    // (max channel of its own contribution) and that strength.
    dominant_dir: vec3<f32>,
    dominant: f32,
}

@if(DIRECTOR_LIGHT_LOOP)
fn add_scene_light(sum: ptr<function, SceneLightSum>, contribution: vec3<f32>, to_light: vec3<f32>) {
    (*sum).total += contribution;
    let strength = max(max(contribution.r, contribution.g), contribution.b);
    if strength > (*sum).dominant {
        (*sum).dominant = strength;
        (*sum).dominant_dir = to_light;
    }
}

@if(DIRECTOR_LIGHT_LOOP)
fn scene_light_sum(world_position: vec4<f32>, N: vec3<f32>, V: vec3<f32>, frag_coord: vec2<f32>) -> SceneLightSum {
    // `pbr_functions::apply_pbr_lighting`'s LightingInput, filled for
    // the white reference surface described above.
    var input: lighting::LightingInput;
    let perceptual_roughness = 0.5;
    input.layers[LAYER_BASE].NdotV = max(dot(N, V), 0.0001);
    input.layers[LAYER_BASE].N = N;
    input.layers[LAYER_BASE].R = reflect(-V, N);
    input.layers[LAYER_BASE].perceptual_roughness = perceptual_roughness;
    input.layers[LAYER_BASE].roughness = lighting::perceptualRoughnessToRoughness(perceptual_roughness);
    input.P = world_position.xyz;
    input.V = V;
    input.diffuse_color = vec3<f32>(1.0);
    input.metallic = 0.0;
    input.F0_dielectric = vec3<f32>(0.0);
    input.F0_metallic = vec3<f32>(0.0);
    // Only read by the multiscatter factor, which multiplies a zero
    // Fresnel term; (1, 0) keeps its 1 / (x + y) finite.
    input.F_ab = vec2<f32>(1.0, 0.0);

    var sum: SceneLightSum;
    sum.total = vec3<f32>(0.0);
    sum.dominant_dir = N;
    sum.dominant = 0.0;

    let view_z = view_transformations::position_world_to_view(world_position.xyz).z;
    @if(VIEW_PROJECTION_ORTHOGRAPHIC)
    let cluster_index = clustering::view_fragment_cluster_index(frag_coord, view_z, true);
    @else
    let cluster_index = clustering::view_fragment_cluster_index(frag_coord, view_z, false);
    let ranges = clustering::unpack_clusterable_object_index_ranges(cluster_index);

    // Point lights.
    for (var i: u32 = ranges.first_point_light_index_offset; i < ranges.first_spot_light_index_offset; i = i + 1u) {
        let light_id = clustering::get_clusterable_object_id(i);
        var shadow = 1.0;
        if (clustered_lights.data[light_id].flags & mesh_view_types::POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u {
            shadow = shadows::fetch_point_shadow(light_id, world_position, N, frag_coord);
        }
        let c = lighting::point_light(light_id, &input, true, true) * shadow * view.exposure;
        add_scene_light(&sum, c, normalize(clustered_lights.data[light_id].position_radius.xyz - world_position.xyz));
    }

    // Spot lights (same cluster list, after the point lights).
    for (var i: u32 = ranges.first_spot_light_index_offset; i < ranges.first_rect_light_index_offset; i = i + 1u) {
        let light_id = clustering::get_clusterable_object_id(i);
        var shadow = 1.0;
        if (clustered_lights.data[light_id].flags & mesh_view_types::POINT_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u {
            shadow = shadows::fetch_spot_shadow(
                light_id,
                world_position,
                N,
                clustered_lights.data[light_id].shadow_map_near_z,
                frag_coord,
            );
        }
        let c = lighting::spot_light(light_id, &input, true) * shadow * view.exposure;
        add_scene_light(&sum, c, normalize(clustered_lights.data[light_id].position_radius.xyz - world_position.xyz));
    }

    // Directional lights.
    for (var i: u32 = 0u; i < lights.n_directional_lights; i = i + 1u) {
        var shadow = 1.0;
        if (lights.directional_lights[i].flags & mesh_view_types::DIRECTIONAL_LIGHT_FLAGS_SHADOWS_ENABLED_BIT) != 0u {
            shadow = shadows::fetch_directional_shadow(i, world_position, N, view_z, frag_coord);
        }
        let c = lighting::directional_light(i, &input, true) * shadow * view.exposure;
        add_scene_light(&sum, c, lights.directional_lights[i].direction_to_light);
    }
    return sum;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // Derivative-based flat normal: constant across each triangle.
    // `dpdx` / `dpdy` are screen-space, so the raw cross product can point
    // away from the camera depending on winding — flip it to face the viewer.
    var normal = normalize(cross(dpdx(in.world_position.xyz), dpdy(in.world_position.xyz)));
    // WP9: under an orthographic camera every fragment looks along the
    // camera's forward axis — Bevy's `pbr_functions::calculate_view`
    // orthographic branch, verbatim (that module cannot be imported
    // here: it pulls StandardMaterial's group-3 bindings).
    @if(VIEW_PROJECTION_ORTHOGRAPHIC)
    let view_dir = normalize(vec3<f32>(view.clip_from_world[0].z, view.clip_from_world[1].z, view.clip_from_world[2].z));
    @else
    let view_dir = normalize(view.world_position - in.world_position.xyz);
    if dot(normal, view_dir) < 0.0 {
        normal = -normal;
    }

    @if(!DIRECTOR_LIGHT_LOOP)
    let light_dir = normalize(material.light_dir_and_ambient.xyz);
    let ambient = material.light_dir_and_ambient.w;
    @if(!DIRECTOR_LIGHT_LOOP)
    let n_dot_l = max(dot(normal, light_dir), 0.0);

    // Ambient floor + Lambert diffuse, scaled by shade_params.x (1.0).
    // No specular, no rim, no banding: the facets carry the whole look.
    // Directional shadow attenuation on the diffuse term only (the
    // ambient floor stays, exactly like PBR's direct × shadow +
    // ambient): the Lambert term is multiplied by the first directional
    // light's shadow factor (1.0 = lit; exactly 1.0 when no directional
    // light casts shadows, so the shadows-off path is the old
    // computation bit-for-bit).
    @if(!DIRECTOR_LIGHT_LOOP)
    let shadow_factor = key_light_shadow_factor(in.world_position, normal, in.position.xy);
    @if(!DIRECTOR_LIGHT_LOOP)
    let light = ambient + (1.0 - ambient) * n_dot_l * shadow_factor * material.shade_params.x;
    // WP9 light loop: the same ambient floor + Lambert form, with the
    // Lambert term replaced by the summed light of every scene light
    // (Bevy's white diffuse radiance per light, each with its own
    // shadow and cookie — see `scene_light_sum`), per channel, so
    // coloured lights tint the facets. The facet normal is unchanged.
    @if(DIRECTOR_LIGHT_LOOP)
    let light = vec3<f32>(ambient) + (1.0 - ambient) * scene_light_sum(in.world_position, normal, view_dir, in.position.xy).total * material.shade_params.x;
    // "Sample then quantize" (loop 5, glTF): the faceted color is
    // multiplied by the sampled base-color texel (UV0). An untextured
    // material samples the white fallback image (texel = 1.0); a mesh
    // without UVs (Box) skips sampling entirely.
    var texel = vec3<f32>(1.0);
    var emissive_texel = vec3<f32>(0.0);
    @if(VERTEX_UVS_A) {
        texel = textureSample(base_color_texture, base_color_sampler, in.uv).rgb;
        emissive_texel = textureSample(emissive_texture, emissive_sampler, in.uv).rgb;
    }
    // Screen-space ambient occlusion: the diffuse color is multiplied
    // by Bevy's ssao_multibounce factor (visibility -> multi-bounce
    // occlusion for this base color), exactly the factor PBR stores
    // in `diffuse_occlusion` — the same texture, the same function.
    // One deliberate difference from PBR: PBR applies the factor to
    // INDIRECT diffuse only (direct light is unoccluded), but flat's
    // `light` factor has no direct/indirect split — the ambient floor
    // and the Lambert term are one number — so the factor applies to
    // the whole diffuse color (and to the scene-ambient addition
    // below, which PBR also occludes). The sampled emissive term is
    // NOT occluded, as in PBR. `ssao_occlusion` is 1.0 exactly when
    // AO is off (the @if block compiles out), so the AO-off path is
    // the old computation bit-for-bit. `in.position.xy` is the frag
    // coord, `view.viewport` its offset — the same sampling PBR does.
    var ssao_occlusion = vec3<f32>(1.0);
    @if(SCREEN_SPACE_AMBIENT_OCCLUSION) {
        let ssao_tex_pos = vec2<i32>(in.position.xy - view.viewport.xy);
        let ssao = textureLoad(screen_space_ambient_occlusion_texture, ssao_tex_pos, 0i).r;
        ssao_occlusion = ssao_multibounce(ssao, material.base_color.rgb);
    }
    var color = material.base_color.rgb * light * texel * ssao_occlusion;

    // Sampled emissive (glTF): added after shading, like PBR's emissive
    // term. Exactly zero for every non-glTF material (emissive_color =
    // BLACK).
    color += material.emissive_color.rgb * emissive_texel;

    // Unlit mix (loop 10, sky dome): at emissive 1.0 the output is the
    // unlit base color times the sampled texel — no Lambert, no
    // ambient, no SSAO (the mix runs after the SSAO multiply above, so
    // the dome is SSAO-immune, exactly like toon's sun disc). The
    // ambient block below is skipped for the dome because its gate is
    // 0 (see `FlatStyle::spawn_flat_dome`); fog still applies on top,
    // as in PBR. The emissive = 0 path is exactly the old computation.
    if material.emissive.x > 0.0 {
        color = mix(color, material.base_color.rgb * texel, material.emissive.x);
    }

    // Scene ambient light: PBR's diffuse ambient term, sampled from the
    // same live uniform PBR samples (`lights.ambient_color` = linear
    // color × brightness) and the same exposure PBR multiplies by
    // (`view.exposure`). Applied after the Lambert shading, before fog,
    // as in PBR; guarded by the per-material gate, so the ambient = 0
    // path (every scene without `[environment]`) is exactly the old
    // computation. Scale, linear pre-fog: foggy 140 → +0.0633 × base;
    // sunset 90 → +0.0407 × base; day 80 → +0.0362 × base;
    // night 14 → +0.0063 × base. Occluded by the SSAO factor too,
    // as in PBR (its ambient term takes `diffuse_occlusion`).
    if material.ambient.x > 0.0 {
        color += material.base_color.rgb * AMBIENT_DIFFUSE_FACTOR
            * lights.ambient_color.rgb * view.exposure * ssao_occlusion;
    }

    // Distance fog from the scene (compiles out in fog-free views).
    // Applied after shading, as in PBR.
    @if(DISTANCE_FOG)
    color = apply_flat_fog(color, in.world_position.xyz, view.world_position, in.position.xy);

    return vec4<f32>(color, 1.0);
}
