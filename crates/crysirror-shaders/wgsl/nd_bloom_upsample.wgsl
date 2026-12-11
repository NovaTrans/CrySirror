// SPDX-License-Identifier: MPL-2.0
// Disc Upsample 0xB00: quarter-ratio interpolation over the spatial halo,
// not the final screen output. Preserve the higher-resolution alpha word.
fn nd_bloom_upsample(pixel:vec2<u32>, four:array<vec4<u32>,4>, raw_scene:vec4<u32>, gain:f32) -> vec4<u32>{
    // four[] in TL,TR,BL,BR order around the higher-resolution pixel center.
    let frac=fract((vec2<f32>(pixel)+0.5)*0.25-0.5);
    let w=vec4<f32>((1.-frac.x)*(1.-frac.y), frac.x*(1.-frac.y),(1.-frac.x)*frac.y,frac.x*frac.y);
    var glow=nd_spu_unpack(four[0])*w.x;
    glow=fma(nd_spu_unpack(four[1]),vec4<f32>(w.y),glow);
    glow=fma(nd_spu_unpack(four[2]),vec4<f32>(w.z),glow);
    glow=fma(nd_spu_unpack(four[3]),vec4<f32>(w.w),glow);
    let c=fma(glow,vec4<f32>(gain),nd_spu_unpack(raw_scene));
    let hdr=((bitcast<vec4<u32>>(c)-vec4<u32>(0x38000000u))>>vec4<u32>(13u)) & vec4<u32>(65535u);
    return vec4<u32>(hdr.rgb,raw_scene.w);
}
