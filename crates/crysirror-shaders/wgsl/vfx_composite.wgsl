// SPDX-License-Identifier: MPL-2.0
@group(0) @binding(0) var layer: texture_2d<f32>;

@vertex fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(xy * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

@fragment fn fs(@builtin(position) point: vec4<f32>) -> @location(0) vec4<f32> {
    let accumulated = textureLoad(layer, vec2<i32>(point.xy), 0);
    return vec4<f32>(accumulated.rgb, clamp(accumulated.a, 0.0, 1.0));
}

// Depth-aware resolve of a reduced *premultiplied RGBA* world-particle
// target. The native PS3 producer packed its two normalized depths into
// bytes: this entry takes those same scalar values already decoded, never
// camera metres. ONE, ONE_MINUS_SRC_ALPHA blending is applied by the pass.
// The colour input is the completed layer: native low-resolution fog output,
// followed by the reduced world particles. It is not a cleared opacity mask.
@group(0) @binding(1) var scene_depth: texture_depth_2d;
@group(0) @binding(2) var reduced_depth: texture_depth_2d;
@group(0) @binding(3) var<uniform> edge_fix: vec4<f32>;

fn low_address(uv:vec2<f32>, size:vec2<i32>)->vec2<i32>{
    return clamp(vec2<i32>(floor(uv*vec2<f32>(size))),vec2<i32>(0),size-1);
}
fn low_bilinear(uv:vec2<f32>,size:vec2<i32>)->vec4<f32>{
    let p=uv*vec2<f32>(size)-0.5;let f=fract(p);let t=vec2<i32>(floor(p));
    let a=textureLoad(layer,clamp(t,vec2<i32>(0),size-1),0);
    let b=textureLoad(layer,clamp(t+vec2<i32>(1,0),vec2<i32>(0),size-1),0);
    let c=textureLoad(layer,clamp(t+vec2<i32>(0,1),vec2<i32>(0),size-1),0);
    let d=textureLoad(layer,clamp(t+vec2<i32>(1),vec2<i32>(0),size-1),0);
    return mix(mix(a,b,f.x),mix(c,d,f.x),f.y);
}
@fragment fn fs_reduced(@builtin(position) pixel:vec4<f32>)->@location(0) vec4<f32>{
    let size=vec2<i32>(textureDimensions(layer));let full=vec2<f32>(textureDimensions(scene_depth));
    let uv=pixel.xy/full;let step=1./vec2<f32>(size);let z=textureLoad(scene_depth,vec2<i32>(pixel.xy),0);
    // FP146: R2.x/y/z/w are -X/+X/+Y/-Y. Its strict comparisons
    // preserve this tie order. +390 chooses filtered T0 only when the
    // largest of the four errors is below edgeFix*(1-fullDepth);
    // otherwise +3a0 returns a point sample from the least-error tap T3.
    let ofs=array<vec2<f32>,4>(vec2<f32>(-step.x,0.),vec2<f32>(step.x,0.),vec2<f32>(0.,step.y),vec2<f32>(0.,-step.y));
    var near_addr=vec2<i32>(0);var least=2.;var worst=0.;
    for(var i=0u;i<4u;i++){
        let addr=low_address(uv+ofs[i],size);
        // FP146 +290 stores each difference in H4 before taking abs.
        // A one-code UNORM24 lead can tie here, preserving the earlier tap.
        let err=abs(quantizeToF16(textureLoad(reduced_depth,addr,0)-z));
        if err<least {least=err;near_addr=addr;}worst=max(worst,err);
    }
    var rgba=textureLoad(layer,near_addr,0);
    if worst<quantizeToF16(edge_fix.x*(1.-z)) {rgba=low_bilinear(uv,size);}
    // FP +3c0 is MAX against the exact native literal, not an extra alpha.
    return vec4<f32>(max(rgba.rgb,vec3<f32>(0.0001)),clamp(rgba.a,0.,1.));
}

// Native half-depth FP57 (four taps, elementwise minimum in device depth).
// This producer precedes fog and particles; FP56 is a different max variant
// used by subsequent reductions. Preserve the odd-sized viewport's last pixel.
@fragment fn fs_half_depth(@builtin(position) pixel:vec4<f32>)->@builtin(frag_depth) f32 {
    let src=vec2<i32>(textureDimensions(scene_depth));
    let p=vec2<i32>(pixel.xy)*2;
    let edge=src-1;
    let a=textureLoad(scene_depth,min(p,edge),0);
    let b=textureLoad(scene_depth,min(p+vec2<i32>(1,0),edge),0);
    let c=textureLoad(scene_depth,min(p+vec2<i32>(0,1),edge),0);
    let d=textureLoad(scene_depth,min(p+vec2<i32>(1,1),edge),0);
    return min(min(a,b),min(c,d));
}
