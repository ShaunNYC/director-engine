// Toon (cel) fragment shader for Director's `ToonMaterial` (see `src/style.rs`).
//
// 3-band cel diffuse + hard specular band + fresnel rim. By default
// lighting comes from the material uniform (a fixed artistic key light),
// NOT from Bevy's clustered lights. WP9 adds a second path, compiled in
// only under the `DIRECTOR_LIGHT_LOOP` def: the bands quantise the summed
// light of every clustered point / spot / directional light (see
// `scene_light_sum` below). The vertex stage is Bevy's default mesh vertex shader;
// its output is `bevy_pbr::render::forward_io::VertexOutput`.
//
// Two scene terms ARE sampled from Bevy's view uniforms, so the look
// tracks the scene's environment preset the way PBR does: distance fog
// (same falloff as PBR) and, when the material's `ambient` gate is set
// (scenes with an `[environment]` preset only), the scene ambient light
// (`lights.ambient_color` × `view.exposure`, PBR's diffuse ambient term
// — see the `AMBIENT_DIFFUSE_FACTOR` comment below). Without an
// environment preset the gate is 0 and the shader is exactly the old
// fixed-key-light computation. A third Bevy term is sampled too: the
// key light's shadow map attenuates the diffuse term
// (`key_light_shadow_factor`, same map PBR samples — see below), and
// the fog inscattering term is attenuated the same way Bevy's
// `apply_fog` attenuates it. With a shadow-casting directional light
// that map is the directional cascade map; with no directional light
// at all it is the first point light's cube map (loop 10 — a point
// light always casts shadows, PBR always sampled it, toon did not
// until now). With no shadow-casting key light both factors are
// exactly 1.0 and the shader is the old computation.

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::mesh_view_bindings::view;
// The scene's ambient light: the SAME `Lights` uniform PBR samples
// (`mesh_view_bindings.wesl`, group 0 binding 1, unconditional — every
// material pipeline in the view can import it, exactly like `view`).
// `lights.ambient_color` is the linear ambient color × brightness: the
// per-camera `AmbientLight` override when the scene has an environment
// preset, else the global default (white × 80). Read the value live
// here so it can never drift from PBR; whether it applies at all is
// gated per-material by `ToonParams.ambient` (see below).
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

// Bevy's clustered-forward helpers (`view_fragment_cluster_index`,
// `unpack_clusterable_object_index_ranges`,
// `get_clusterable_object_id`) — the same module PBR's lighting loop
// imports as `clustering`. Only used for the point-light shadow
// lookup below; the cluster buffers live in group 0 bindings 8/9/10
// of the same shared view bind group the directional fetch uses.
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

// The scene's DistanceFog (a component on the camera, set from the
// scene file's environment preset). `DISTANCE_FOG` is a view-key shader
// def: it is defined for every material pipeline in a fogged view,
// including this custom material, and absent otherwise — so the import
// and every use below compile out entirely in a fog-free scene, and the
// no-fog output is bit-identical to before. The uniform is the same
// `GpuFog` PBR samples, so toon fog matches PBR fog for the same scene.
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
// view bind group (`mesh_view_bindings.rs`), so toon AO can never
// drift from PBR AO. `ssao_multibounce` is Bevy's own
// visibility-to-multi-bounce map (`ssao/utils.wesl`): the same
// function PBR applies to its diffuse occlusion.
@if(SCREEN_SPACE_AMBIENT_OCCLUSION)
import bevy_pbr::render::mesh_view_bindings::screen_space_ambient_occlusion_texture;
@if(SCREEN_SPACE_AMBIENT_OCCLUSION)
import bevy_pbr::ssao::utils::ssao_multibounce;

// Must mirror `style::ToonParams` field-for-field (all vec4<f32>).
struct ToonParams {
    base_color: vec4<f32>,
    mid_color: vec4<f32>,
    shadow_color: vec4<f32>,
    rim_color: vec4<f32>,
    light_dir_and_spec: vec4<f32>,
    band_params: vec4<f32>,
    // x: emissive strength (0..1). 0 = cel-shaded as before; 1 = unlit
    // base color (the sun-disc treatment). y/z/w: reserved, keep 0.
    emissive: vec4<f32>,
    // x: sample the scene ambient light (1) or not (0). 1 exactly when
    // the scene has an `[environment]` preset (set from Rust — see
    // `style::EnvironmentAmbient`); 0 keeps the old fixed-key-light look
    // bit-identical, which is what pins the no-environment renders.
    // The VALUE comes from the live `lights.ambient_color` uniform, not
    // from here, so it can never drift from what PBR samples. y/z/w:
    // reserved, keep 0.
    ambient: vec4<f32>,
    // Emissive color (linear RGB) for the sampled emissive texture:
    // added after shading as emissive_color.rgb * emissive texel.
    // BLACK for every non-glTF material, so the term is exactly zero.
    emissive_color: vec4<f32>,
}

@group(3) @binding(0) var<uniform> material: ToonParams;
// glTF base-color texture (UV0) and emissive texture (UV0), same binding
// indices as StandardMaterial (1/2 and 3/4). A None handle binds Bevy's
// white FallbackImage, so untextured materials sample exactly 1.0 / 0.0
// (emissive is gated by emissive_color = BLACK). Sampled only when the
// mesh has UVs (VERTEX_UVS_A); see the fragment shader.
@group(3) @binding(1) var base_color_texture: texture_2d<f32>;
@group(3) @binding(2) var base_color_sampler: sampler;
@group(3) @binding(3) var emissive_texture: texture_2d<f32>;
@group(3) @binding(4) var emissive_sampler: sampler;

// Bevy's diffuse ambient BRDF factor: `EnvBRDFApprox(diffuse,
// F_AB(1.0, NdotV)).x` from `pbr_lighting.wesl`. At roughness 1.0 the
// polynomial's NdotV dependence drops out (r.x = 0), so the factor is
// exactly 0.4524 for every view angle — a closed form of Bevy's formula,
// not a tuned value. The +0.00005
// F_AB.y epsilon is ~7e-6 linear after exposure and is dropped.
const AMBIENT_DIFFUSE_FACTOR: f32 = 0.4524;

// Point-light shadow factor for the toon key light: 1.0 = lit, 0.0 =
// fully shadowed. Bevy's point shadows are cube maps, one per
// shadow-casting point light, and the lights live in the clustered
// forward buffers — so, exactly like PBR's point-light loop
// (`pbr_functions.wesl:453-480`), this finds the fragment's cluster,
// iterates that cluster's point-light range, and fetches the shadow
// of the FIRST shadow-enabled point light in it. The cluster lists
// are built from Bevy's sorted light list (point lights first,
// shadow-enabled first, then by entity — `light.rs`), and lights
// spawn in scene-file order, so for a single-point-light scene —
// every shipped point-light scene — that IS the scene's first point
// light, i.e. the key light; the factor is then exactly PBR's factor
// for that light (same map, same biases, same fetch). With several
// point lights it is the first shadow-casting one reaching the
// fragment — the honest collapse of PBR's per-light attenuation onto
// the single cel diffuse term, documented here and in the spec.
// 1.0 when the cluster holds no shadow-enabled point light, so a
// point-light-free scene (or an unshadowed fragment) is the old
// computation bit-for-bit. `is_orthographic` follows Bevy's
// VIEW_PROJECTION_ORTHOGRAPHIC view def (WP9: an orthographic
// [[camera]] is legal in toon); a perspective view passes false.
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

// Directional shadow factor for the toon key light: 1.0 = lit, 0.0 =
// fully shadowed (PCF gives partial values at shadow edges). The key
// light is the FIRST directional light (same first-wins rule as the
// `SceneKeyLight` resource that sets `light_dir_and_spec`):
// its own shadow map attenuates its own diffuse, exactly as PBR
// attenuates each directional light by its own map. 1.0 unless that
// light exists AND its SHADOWS_ENABLED flag is set — so a shadows-off
// scene never samples a shadow map and the factor is exactly 1.0
// (the call site guards on `< 1.0`, so the shadows-off path is the
// old computation bit-for-bit). A directional light exists at all:
// the factor is the FIRST directional light's, full stop — a point
// light NEVER overrides it here. Falling through to the point fetch
// when the directional light casts no shadows would darken surfaces
// the key direction lights (e.g. fog-glow-dir, whose directional
// light is shadows-off and whose point light is only a fill), and
// would move its pin. Only when the scene has NO directional light
// does the key light become the first point light (same precedence
// as `SceneKeyLight`), and only then is its shadow map fetched.
// `in.position.xy` is the frag coord (`VertexOutput.position` is
// `@builtin(position)`).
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

// Distance fog, reproducing Bevy's `fog.wesl` formulas verbatim for the
// mode in `fog.mode` (1 = linear, 2 = exponential, 3 = exponential
// squared, 4 = atmospheric; constants from `mesh_view_types.wesl`).
// Distance is Euclidean, as in `apply_fog`.
@if(DISTANCE_FOG)
fn apply_toon_fog(color: vec3<f32>, world_position: vec3<f32>, view_position: vec3<f32>, frag_coord: vec2<f32>) -> vec3<f32> {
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
    let normal = normalize(in.world_normal);
    @if(!DIRECTOR_LIGHT_LOOP)
    let light_dir = normalize(material.light_dir_and_spec.xyz);
    // WP9: under an orthographic camera every fragment looks along the
    // camera's forward axis — Bevy's `pbr_functions::calculate_view`
    // orthographic branch, verbatim (that module cannot be imported
    // here: it pulls StandardMaterial's group-3 bindings).
    @if(VIEW_PROJECTION_ORTHOGRAPHIC)
    let view_dir = normalize(vec3<f32>(view.clip_from_world[0].z, view.clip_from_world[1].z, view.clip_from_world[2].z));
    @else
    let view_dir = normalize(view.world_position - in.world_position.xyz);
    // WP9 light loop: the cel bands quantise the SUMMED light (the max
    // channel of Bevy's white diffuse radiance from every light, with
    // each light's own shadow and cookie), in the same units as the
    // key-light path's N.L: a surface PBR would show at full white
    // reads 1.0. The specular band follows the strongest single light.
    @if(DIRECTOR_LIGHT_LOOP)
    let lit = scene_light_sum(in.world_position, normal, view_dir, in.position.xy);
    @if(DIRECTOR_LIGHT_LOOP)
    let light_dir = lit.dominant_dir;
    let half_dir = normalize(light_dir + view_dir);

    @if(!DIRECTOR_LIGHT_LOOP)
    let n_dot_l = dot(normal, light_dir);
    @if(DIRECTOR_LIGHT_LOOP)
    let n_dot_l = max(max(lit.total.r, lit.total.g), lit.total.b);
    let n_dot_h = dot(normal, half_dir);

    // 3-band cel diffuse: shadow / mid / lit.
    var color: vec3<f32>;
    if n_dot_l < material.band_params.x {
        color = material.shadow_color.rgb;
    } else if n_dot_l < material.band_params.y {
        color = material.mid_color.rgb;
    } else {
        color = material.base_color.rgb;
    }
    // WP9 light loop: the lit and mid bands take the light's colour
    // (the summed light normalised to a max channel of 1, so the band
    // keeps its brightness and only its hue moves); the shadow band is
    // the unlit floor and stays the material's own shadow colour.
    @if(DIRECTOR_LIGHT_LOOP) {
        if n_dot_l >= material.band_params.x {
            color *= lit.total / max(n_dot_l, 1e-6);
        }
    }

    // Directional shadow attenuation on the diffuse term: a surface
    // facing the key light but standing in its shadow takes the shadow
    // band instead of the lit/mid band (the cel analogue of PBR's
    // direct × shadow). The specular band and fresnel rim below are
    // NOT the diffuse term and are left unattenuated. Guarded on
    // `< 1.0`, so the shadows-off path (factor exactly 1.0) is the old
    // computation bit-for-bit.
    // (WP9 light loop: each light's shadow is already inside `lit`.)
    @if(!DIRECTOR_LIGHT_LOOP)
    let shadow_factor = key_light_shadow_factor(in.world_position, normal, in.position.xy);
    @if(!DIRECTOR_LIGHT_LOOP)
    if shadow_factor < 1.0 {
        color = mix(color, material.shadow_color.rgb, 1.0 - shadow_factor);
    }

    // "Sample then quantize" (loop 5, glTF): tint all three cel bands
    // by the sampled base-color texel (UV0). An untextured material
    // samples the white fallback image (texel = 1.0); a mesh without
    // UVs (Box: POSITION + NORMAL only) skips sampling entirely, so the
    // bands are unchanged. The specular band and rim below are added
    // AFTER this multiply, so they stay untextured, as in PBR (where
    // specular/rim are not albedo-textured either).
    var texel = vec3<f32>(1.0);
    var emissive_texel = vec3<f32>(0.0);
    @if(VERTEX_UVS_A) {
        texel = textureSample(base_color_texture, base_color_sampler, in.uv).rgb;
        emissive_texel = textureSample(emissive_texture, emissive_sampler, in.uv).rgb;
    }
    color *= texel;

    // Screen-space ambient occlusion: the diffuse color is multiplied
    // by Bevy's ssao_multibounce factor (visibility -> multi-bounce
    // occlusion for this base color), exactly the factor PBR stores
    // in `diffuse_occlusion` — the same texture, the same function.
    // One deliberate difference from PBR: PBR applies the factor to
    // INDIRECT diffuse only (direct light is unoccluded), but the cel
    // bands have no direct/indirect split — the band color IS the
    // diffuse term — so the factor applies to the whole band color
    // (and to the scene-ambient addition below, which PBR also
    // occludes). The specular band, the fresnel rim, and the emissive
    // terms are NOT occluded: they are the direct-light / glow
    // analogues, and PBR leaves direct specular and emissive alone
    // too. The sun disc survives: its emissive mix (below) replaces
    // the occluded color with the unlit base color at emissive 1.0.
    // `ssao_occlusion` is 1.0 exactly when AO is off (the @if block
    // compiles out), so the AO-off path is the old computation
    // bit-for-bit. `in.position.xy` is the frag coord, `view.viewport`
    // its offset — the same sampling PBR does.
    var ssao_occlusion = vec3<f32>(1.0);
    @if(SCREEN_SPACE_AMBIENT_OCCLUSION) {
        let ssao_tex_pos = vec2<i32>(in.position.xy - view.viewport.xy);
        let ssao = textureLoad(screen_space_ambient_occlusion_texture, ssao_tex_pos, 0i).r;
        ssao_occlusion = ssao_multibounce(ssao, material.base_color.rgb);
    }
    color *= ssao_occlusion;

    // Hard specular band (a step, not a smooth highlight), gated by
    // emissive presence (loop 6): the band is scaled by
    // (1 - emissive presence), where presence is the max channel of
    // the emissive contribution already added below
    // (`emissive_color.rgb * emissive_texel`). Max-channel, not
    // luminance: a saturated blue emissive (the BoomBox FM display)
    // has luminance ~0.07, so a luminance gate would leave ~93% of
    // the wash; legibility is lost when ANY channel saturates, so the
    // gate is ~0 exactly where the display glows and exactly 1 where
    // the emissive contribution is 0 — i.e. for every non-glTF
    // material (`emissive_color` BLACK), for Fox / CesiumMan /
    // Avocado (emissive BLACK), and for meshes without UVs
    // (`emissive_texel` 0). Band threshold and magnitude unchanged.
    @if(!DIRECTOR_LIGHT_LOOP)
    let spec = step(material.light_dir_and_spec.w, n_dot_h);
    // WP9 light loop: the glint only where the strongest light alone
    // reaches the lit band (`select`, so a fragment no light reaches —
    // whose half vector may be degenerate — is exactly 0).
    @if(DIRECTOR_LIGHT_LOOP)
    let spec = select(0.0, step(material.light_dir_and_spec.w, n_dot_h), lit.dominant >= material.band_params.y);
    let emissive_contrib = material.emissive_color.rgb * emissive_texel;
    let emissive_presence = clamp(max(max(emissive_contrib.r, emissive_contrib.g), emissive_contrib.b), 0.0, 1.0);
    color += spec * vec3<f32>(0.9, 0.9, 0.9) * 0.6 * (1.0 - emissive_presence);

    // Fresnel rim.
    let fresnel = pow(1.0 - max(dot(normal, view_dir), 0.0), material.band_params.w);
    color += material.rim_color.rgb * fresnel * material.band_params.z;

    // Emissive: mix the cel result toward the unlit base color times
    // the sampled texel. Guarded so the emissive = 0 path is exactly
    // the old computation. The texel multiply is the loop-10 sky fix:
    // the sky dome is emissive AND textured, and without it the mix
    // would discard the texture and output the flat base color. It is
    // bit-identical for every existing emissive user: the sun disc has
    // no texture (texel = 1.0, the white fallback), and glTF
    // re-materialing leaves emissive.x at 0. A textured glTF mesh with
    // `[style-params] toon_emissive_strength = 1.0` now shows its
    // texture instead of its flat base color — the same fix, not a
    // second behaviour.
    if material.emissive.x > 0.0 {
        color = mix(color, material.base_color.rgb * texel, material.emissive.x);
    }

    // Sampled emissive (glTF): added after shading, like PBR's emissive
    // term — the BoomBox FM display survives in toon through this term.
    // Exactly zero for every non-glTF material (emissive_color = BLACK).
    color += material.emissive_color.rgb * emissive_texel;

    // Scene ambient light: PBR's diffuse ambient term, sampled from the
    // same live uniform PBR samples (`lights.ambient_color` = linear
    // color × brightness) and the same exposure PBR multiplies by
    // (`view.exposure`, ~0.001 at the default ev100 9.7). The diffuse
    // color is `base_color` — the cel bands are lighting, not albedo,
    // exactly as PBR multiplies its material diffuse color. Applied
    // after shading, before fog, as in PBR. The specular ambient part
    // (~7–25% of PBR's ambient) is deliberately omitted: it needs a
    // roughness/F0 the stylized materials do not define. Guarded by the
    // per-material gate, so the
    // ambient = 0 path (every scene without `[environment]`) is exactly
    // the old computation. Scale, linear pre-fog: foggy 140 → +0.0633 ×
    // base; sunset 90 → +0.0407 × base; day 80 → +0.0362 × base;
    // night 14 → +0.0063 × base. Occluded by the SSAO factor too,
    // as in PBR (its ambient term takes `diffuse_occlusion`).
    if material.ambient.x > 0.0 {
        color += material.base_color.rgb * AMBIENT_DIFFUSE_FACTOR
            * lights.ambient_color.rgb * view.exposure * ssao_occlusion;
    }

    // Distance fog from the scene (no-op in fog-free views: the call and
    // the helper compile out when DISTANCE_FOG is undefined). Applied
    // after shading and after emissive, as in PBR.
    @if(DISTANCE_FOG)
    color = apply_toon_fog(color, in.world_position.xyz, view.world_position, in.position.xy);

    return vec4<f32>(color, 1.0);
}
