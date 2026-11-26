// Feedback passes (src/passes.rs): the one material every mesh wears
// on an auxiliary pass run. Unlit, no fog, no tonemapping; the render
// target is Rgba8Unorm (modes 0, 1) or Rgba32Float (mode 2), so every
// value below reaches the CPU exactly.
//
// params.x = mode: 0 = object id + depth, 1 = world-space normal,
//            2 = float normal + depth
// params.y = object id (0 = background, ids 1..=65535)
// params.z / params.w = depth range near / far (view-space metres)
//
// Mode 0 packs two 16-bit values into RGBA8:
//   r, g = object id (high byte, low byte)
//   b, a = linear view-space depth, (d - near) / (far - near) clamped
//          to [0, 1] and quantized to 0..=65535 (high byte, low byte)
// Mode 1 writes 0.5 + 0.5 * n (world space, unit length, flipped to
// face the camera on back faces) in rgb.
// Mode 2 writes n itself in rgb and the linear view-space depth in
// metres (unclamped) in a; the clear is all zero (background).

import bevy_pbr::render::forward_io::VertexOutput;
import bevy_pbr::render::view_transformations;

struct AuxParams {
    params: vec4<f32>,
}

@group(3) @binding(0) var<uniform> material: AuxParams;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    if material.params.x < 0.5 {
        let id = u32(material.params.y + 0.5);
        let near = material.params.z;
        let far = material.params.w;
        let d = -view_transformations::position_world_to_view(in.world_position.xyz).z;
        let t = clamp((d - near) / (far - near), 0.0, 1.0);
        let v = u32(round(t * 65535.0));
        return vec4<f32>(
            f32(id >> 8u) / 255.0,
            f32(id & 255u) / 255.0,
            f32(v >> 8u) / 255.0,
            f32(v & 255u) / 255.0,
        );
    }
    var n = normalize(in.world_normal);
    if !is_front {
        n = -n;
    }
    if material.params.x > 1.5 {
        let d = -view_transformations::position_world_to_view(in.world_position.xyz).z;
        return vec4<f32>(n, d);
    }
    return vec4<f32>(n * 0.5 + vec3<f32>(0.5), 1.0);
}
