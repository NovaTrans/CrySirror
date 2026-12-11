// SPDX-License-Identifier: MPL-2.0
// Retail SPU separable 160x90 Bloom kernel, independent of the eventual
// upsample/display composition. Buffers are compact pairs of RGBA16 payloads.
struct NdSpatialParams {
    info: vec4<u32>,
    weights: array<vec4<f32>, 3>,
    grade: vec4<f32>,
}
@group(0) @binding(0) var<uniform> cfg: NdSpatialParams;
@group(0) @binding(1) var<storage,read> input_half: array<vec2<u32>>;
@group(0) @binding(2) var<storage,read_write> output_half: array<vec2<u32>>;
fn nd_spatial_load(at: vec2<i32>) -> vec4<f32> {
    let p = vec2<u32>(clamp(at, vec2<i32>(0), vec2<i32>(cfg.info.xy)-vec2<i32>(1)));
    let h = input_half[p.y*cfg.info.x+p.x];
    return nd_spu_unpack(vec4<u32>(h.x & 65535u, h.x >> 16u, h.y & 65535u, h.y >> 16u));
}
fn nd_spatial_pack(x: vec4<f32>) -> vec2<u32> {
    let h = ((bitcast<vec4<u32>>(x) - vec4<u32>(0x38000000u)) >> vec4<u32>(13u)) & vec4<u32>(65535u);
    return vec2<u32>(h.x | (h.y<<16u), h.z | (h.w<<16u));
}
fn nd_spatial_filter(p: vec2<i32>, dir: vec2<i32>) -> vec4<f32> {
    var c=vec4<f32>(0.0);
    for (var k=-8; k<=8; k+=1) {
        let n=u32(abs(k));
        var at=p+k*dir;
        // Retail vertical loop at 26B0 / 26F0 consumes the other pixel
        // in the packed pair for this one tap. Verified by injecting a
        // coordinate-coded intermediate tile immediately before 2480:
        // (80,38)+8 and (80,39)+7 both read (81,46). Not a blur tweak.
        if dir.y==1 && (((p.y&7)==6 && k==8)||((p.y&7)==7 && k==7)){ at.x=p.x^1; }
        c=fma(nd_spatial_load(at),vec4<f32>(cfg.weights[n/4u][n%4u]),c);
    }
    return c;
}
@compute @workgroup_size(8,8)
fn cs_nd_bloom_horizontal(@builtin(global_invocation_id) i:vec3<u32>) {
    if any(i.xy>=cfg.info.xy){return;}
    output_half[i.y*cfg.info.x+i.x]=nd_spatial_pack(nd_spatial_filter(vec2<i32>(i.xy),vec2<i32>(1,0)));
}
@compute @workgroup_size(8,8)
fn cs_nd_bloom_vertical(@builtin(global_invocation_id) i:vec3<u32>) {
    if any(i.xy>=cfg.info.xy){return;}
    let g=nd_spatial_filter(vec2<i32>(i.xy),vec2<i32>(0,1));
    let c=fma(g,vec4<f32>(cfg.grade.x),vec4<f32>(cfg.grade.y));
    let pivot=vec4<f32>(1065353216.0);
    let u=fma(vec4<f32>(cfg.grade.z),vec4<f32>(bitcast<vec4<u32>>(c))-pivot,pivot);
    let graded=bitcast<vec4<f32>>(vec4<u32>(max(u,vec4<f32>(0.0))));
    output_half[i.y*cfg.info.x+i.x]=nd_spatial_pack(max(graded,vec4<f32>(0.0001)));
}
