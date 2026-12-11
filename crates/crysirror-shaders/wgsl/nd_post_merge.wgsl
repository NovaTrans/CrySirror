// SPDX-License-Identifier: MPL-2.0
// PostProcessing +6B40/+6F0. The half stream is filtered radiance and
// transmittance, the full stream is scene radiance and view depth.
// No alpha-over on the full stream, no lerp on the half RGB.
fn nd_post_merge(pixel:vec2<u32>, taps:array<vec4<u32>,4>, packed_full:vec4<u32>) -> vec4<f32> {
    let t=fract((vec2<f32>(pixel)+0.5)*0.5-0.5);
    let tl=nd_spu_unpack(taps[0]);
    let tr=nd_spu_unpack(taps[1]);
    let bl=nd_spu_unpack(taps[2]);
    let br=nd_spu_unpack(taps[3]);
    let left=tl*(1.-t.y)+bl*t.y;
    let right=tr*(1.-t.y)+br*t.y;
    let reduced=left*(1.-t.x)+right*t.x;
    let full=nd_spu_unpack(packed_full);
    return vec4<f32>(fma(vec3<f32>(reduced.w),full.rgb,reduced.rgb),full.w);
}
