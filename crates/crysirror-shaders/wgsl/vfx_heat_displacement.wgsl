// SPDX-License-Identifier: MPL-2.0
// A vector image is not visible smoke. T6.xy is a displacement in full-scene
// texels, even when the vector image is lower-resolution than the scene.
// FP53, retail standalone distortion; the combined FP36 begins the same way.
@group(0) @binding(0) var scene_source: texture_2d<f32>;
@group(0) @binding(1) var field_source: texture_2d<f32>;
@group(0) @binding(2) var scene_sampler: sampler;
@group(0) @binding(3) var field_sampler: sampler;

@vertex fn vs(@builtin(vertex_index) v: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((v << 1u) & 2u), f32(v & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1), 0, 1);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let inverse_scene_extent = 1.0 / vec2<f32>(textureDimensions(scene_source));
    let uv = p.xy * inverse_scene_extent;
    let displacement = textureSampleLevel(field_source, field_sampler, uv, 0.0).xy;
    // No remap from [0,1] to [-1,1], no add to RGB, no alpha as strength.
    // The original fragment writes RGB; passing the scene sample's alpha
    // keeps the host transport defined, without treating it as native data.
    return textureSampleLevel(scene_source, scene_sampler, uv + displacement * inverse_scene_extent, 0.0);
}
