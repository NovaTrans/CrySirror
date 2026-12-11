// SPDX-License-Identifier: MPL-2.0
// First post job, not the final bloom composition. Given four original
// RGBA16F inputs in raster order, return its two parallel 2:1 streams.
// Kept separate from the engine's generic Karis/tent chain.
struct NdBrightOutputs {
    bright: vec4<f32>,
    scene_half: vec4<u32>,
}

fn nd_spu_unpack(h: vec4<u32>) -> vec4<f32> {
    // The original shifts binary16 payloads; it does *not* use an IEEE
    // half decoder. On this unsigned scene HDR path 0 reads as 2^-15.
    return bitcast<vec4<f32>>((h << vec4<u32>(13u)) + vec4<u32>(0x38000000u));
}

fn nd_brightpass(p0: vec4<u32>, p1: vec4<u32>, p2: vec4<u32>, p3: vec4<u32>,
                 threshold_weights: vec4<f32>, scale_bias_power: vec4<f32>) -> NdBrightOutputs {
    let avg = ((nd_spu_unpack(p0) + nd_spu_unpack(p1)) +
               (nd_spu_unpack(p2) + nd_spu_unpack(p3))) * 0.25;
    // Original uses integer comparison of positive HDR/luma bit patterns.
    let luma = fma(avg.b, 0.07210, fma(avg.g, 0.71540, avg.r * 0.21250));
    let w = select(threshold_weights.z, threshold_weights.y,
                   bitcast<i32>(luma) > bitcast<i32>(threshold_weights.x));
    let c = fma(avg * w, vec4<f32>(scale_bias_power.x), vec4<f32>(scale_bias_power.y));
    // SPU cuflt -> subtract 0x3f800000 as a numeric float -> fma ->
    // saturating cfltu. The resulting *bits* are interpreted as floating
    // point. Substituting pow() changes the calibrated title response.
    let pivot = vec4<f32>(1065353216.0);
    let bits = fma(vec4<f32>(scale_bias_power.z), vec4<f32>(bitcast<vec4<u32>>(c)) - pivot, pivot);
    let hdr = bitcast<vec4<f32>>(vec4<u32>(max(bits, vec4<f32>(0.0))));
    let down = ((bitcast<vec4<u32>>(avg) - vec4<u32>(0x38000000u)) >> vec4<u32>(13u)) & vec4<u32>(0xffffu);
    return NdBrightOutputs(hdr, down);
}

// A80 packs four rows/columns of the bright (not the scene) stream to
// the Gaussian job's eighth-resolution compact half input. A zero bright
// output is **not** a zero half payload at this ABI boundary.
fn nd_glow_reduce(tile: array<vec4<f32>,16>) -> vec4<u32> {
    var row: array<vec4<f32>,4>;
    for(var y=0u;y<4u;y+=1u){
        let k=4u*y; row[y]=(tile[k]+tile[k+1u])+(tile[k+2u]+tile[k+3u]);
    }
    let mean=((row[0]+row[1])+(row[2]+row[3]))*0.0625;
    return ((bitcast<vec4<u32>>(max(mean,vec4<f32>(0.0001)))-vec4<u32>(0x38000000u))
        >> vec4<u32>(13u)) & vec4<u32>(65535u);
}
