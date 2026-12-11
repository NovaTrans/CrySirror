// SPDX-License-Identifier: MPL-2.0
// World-anchored, triplanar density pattern. This buffer carries inscattered
// light modulation, not extinction/opacity; the scene fog resolve owns opacity.
struct FogPattern {
    inverse_vp:mat4x4<f32>, view:mat4x4<f32>, eye:vec4<f32>,
    far_scale:vec4<f32>, near_scale:vec4<f32>, far_offset:vec4<f32>, near_offset:vec4<f32>,
};
@group(0) @binding(0) var<uniform> fog: FogPattern;
@group(0) @binding(1) var surface_depth:texture_depth_2d;
@group(0) @binding(2) var pattern:texture_2d<f32>;
@group(0) @binding(3) var tiled:sampler;
fn triple(p:vec3<f32>) -> f32 {
    return textureSample(pattern,tiled,p.zx).r * textureSample(pattern,tiled,p.xy).r * textureSample(pattern,tiled,p.yz).r;
}
@fragment
fn fs_fog(i:FsOut)->@location(0) vec4<f32> {
    let size=textureDimensions(surface_depth);
    let px=clamp(vec2<i32>(i.uv*vec2<f32>(size)),vec2<i32>(0),vec2<i32>(size)-1);
    let d=textureLoad(surface_depth,px,0);
    let h=fog.inverse_vp*vec4<f32>(i.uv*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.0,1.0),d,1.0);
    let p=h.xyz/h.w;
    let z=max(-(fog.view*vec4<f32>(p,1.)).z,1e-5);
    let far_ray=(p-fog.eye.xyz)/z*fog.far_scale.xyz;
    var fpos=p*fog.far_scale.xyz+fog.far_offset.xyz;
    var sum=0.0;
    for(var j=0;j<10;j+=1){sum+=triple(fpos);fpos-=0.1*far_ray;}
    let near=triple(p*fog.near_scale.xyz+fog.near_offset.xyz);
    let weight=0.3+0.5*clamp(z/fog.eye.w,0.0,1.0);
    return vec4<f32>(mix(near,sum*0.1,weight),0.,0.,1.);
}
