// SPDX-License-Identifier: MPL-2.0
// Two independent depth controls. Spread the NEAR footprint across the focal
// boundary before taking the greater of near and local far defocus. The output
// is scene-referred HDR: no bloom threshold, transfer curve, UI or exposure.
struct CameraDof {
    planes: vec4<f32>,
    strengths: vec4<f32>,
    projection: vec4<f32>,
    kernel: array<vec4<f32>,3>,
}
@group(0) @binding(0) var<uniform> optics: CameraDof;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var scene_depth: texture_depth_2d;
@group(0) @binding(3) var original: texture_2d<f32>;
fn edge(p: vec2<i32>) -> vec2<i32> {
    return clamp(p, vec2<i32>(0), vec2<i32>(textureDimensions(source))-1);
}
fn blur_amount(p:vec2<i32>)->vec2<f32>{
    let z=textureLoad(scene_depth,edge(p),0);
    let m=optics.projection;
    let view_depth=(m.y-z*m.w)/(m.x-z*m.z);
    let n_sp=optics.planes.x-optics.planes.y;
    let f_sp=optics.planes.w-optics.planes.z;
    let near=select(0.,clamp((view_depth-optics.planes.y)/n_sp,0.,1.),abs(n_sp)>1e-8);
    let far=select(0.,clamp((view_depth-optics.planes.z)/f_sp,0.,1.),abs(f_sp)>1e-8);
    return vec2<f32>(near,far)*optics.strengths.xy;
}
fn sample_rgb(p:vec2<i32>,axis:vec2<i32>,coc:f32)->vec3<f32>{
    let center=textureLoad(source,p,0).rgb;
    let threshold=optics.kernel[0].x*(1.-coc);
    var sum=optics.kernel[0].x*coc;
    if sum<1e-6 {return center;}
    var col=center*sum;
    for(var k=1u;k<=8u;k++){
        let w=max(optics.kernel[k/4u][k%4u]-threshold,0.);
        if w>0. {
            let d=axis*i32(k);
            col+=(textureLoad(source,edge(p-d),0).rgb+textureLoad(source,edge(p+d),0).rgb)*w;
            sum+=2.*w;
        }
    }
    return col/sum;
}
@fragment fn fs_horizontal(i:FsOut)->@location(0) vec4<f32>{
    let p=vec2<i32>(i.clip.xy);let c=blur_amount(p);
    var sum=c.x;
    if optics.strengths.x>0. {
        for(var j=1;j<=8;j++){
            let d=vec2<i32>(j,0);sum+=blur_amount(p-d).x+blur_amount(p+d).x;
        }
    }
    let n=sum/17.;
    return vec4<f32>(sample_rgb(p,vec2<i32>(1,0),max(n,c.y)),n);
}
@fragment fn fs_vertical(i:FsOut)->@location(0) vec4<f32>{
    let p=vec2<i32>(i.clip.xy);let f=blur_amount(p).y;
    var sum=textureLoad(source,p,0).a;
    if optics.strengths.x>0. {
        for(var j=1;j<=8;j++){
            let d=vec2<i32>(0,j);sum+=textureLoad(source,edge(p-d),0).a+textureLoad(source,edge(p+d),0).a;
        }
    }
    return vec4<f32>(sample_rgb(p,vec2<i32>(0,1),max(sum/17.,f)),textureLoad(original,p,0).a);
}
