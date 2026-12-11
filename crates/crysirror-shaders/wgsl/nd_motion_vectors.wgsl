// SPDX-License-Identifier: MPL-2.0
// Material output values, before 757BB0's independent colour mask / blend.
// These take the *native packed depth/stencil sample*. A host depth float or
// generic RG screen-velocity map is not an equivalent input.
struct NdPostMotionBank {
    view_world:array<vec4<f32>,3>,
    current_x_y_w:array<vec4<f32>,3>,
    previous_x_y_w:array<vec4<f32>,3>,
    screenview:vec4<f32>,
    texelsize:vec4<f32>,
    motion:vec4<f32>,
    ranges:vec4<f32>,
    train:vec4<f32>,
    explosion_center:vec4<f32>,
    explosion_factor:vec4<f32>,
    multi0:vec4<f32>,
    multi1:vec4<f32>,
}
fn nd_motion_half4(x:vec4<f32>)->vec4<f32>{
    return vec4<f32>(unpack2x16float(pack2x16float(x.xy)),unpack2x16float(pack2x16float(x.zw)));
}
fn nd_motion_world(packed:vec4<f32>,uv_ndc:vec2<f32>,b:NdPostMotionBank)->vec4<f32>{
    let code=floor(nd_motion_half4(packed).wxy*255.+vec3<f32>(.5));
    let z=dot(code,vec3<f32>(.003906250465661287,.000015258790881489404,.00000005960465188081798));
    let vz=b.screenview.y/(z-b.screenview.x);
    let view=vec4<f32>(uv_ndc*vz,vz,1.);
    return vec4<f32>(dot(view,b.view_world[0]),dot(view,b.view_world[1]),dot(view,b.view_world[2]),vz);
}
fn nd_motion_project(p:vec3<f32>,rows:array<vec4<f32>,3>)->vec2<f32>{
    let h=vec4<f32>(p,1.);
    return vec2<f32>(dot(h,rows[0]),dot(h,rows[1]))/dot(h,rows[2]);
}
// FP154: only this background pass overwrites all four channels.
fn nd_motion_camera(packed:vec4<f32>,uv:vec2<f32>,b:NdPostMotionBank)->vec4<f32>{
    let scale=vec2<f32>(.5,-.5);
    let p=nd_motion_world(packed,uv*vec2<f32>(2.,-2.)+vec2<f32>(-1.,1.),b);
    let d=uv-(nd_motion_project(p.xyz,b.previous_x_y_w)*scale+vec2<f32>(.5));
    let range=saturate(vec2<f32>(p.w)*b.ranges.xy+b.ranges.zw);
    let f=saturate(length(d*b.texelsize.zw)*b.motion.y+b.motion.z)*b.motion.x;
    let strength=unpack2x16float(pack2x16float(vec2<f32>(saturate(range.x+range.y)*f,0.))).x;
    return nd_motion_half4(vec4<f32>(0.,0.,d*strength));
}
// FP155: additive BA contribution, depth's stencil byte >=32 is excluded.
fn nd_motion_train(packed:vec4<f32>,uv:vec2<f32>,b:NdPostMotionBank)->vec4<f32>{
    let s=nd_motion_half4(packed);
    if floor(s.z*255.+.5)>=32. {return vec4<f32>(0.);}
    let p=nd_motion_world(s,uv*vec2<f32>(2.,-2.)+vec2<f32>(-1.,1.),b);
    let offs=nd_motion_project(p.xyz+b.train.xyz,b.current_x_y_w)*vec2<f32>(.5,-.5)-uv+vec2<f32>(.5);
    return nd_motion_half4(vec4<f32>(0.,0.,offs));
}
// FP156: a distinct RT13 depth/mask copy, not the train-velocity draw.
fn nd_motion_exclusion_depth(packed:vec4<f32>)->vec4<f32>{
    let s=nd_motion_half4(packed);
    let z=floor(s.z*255.+.5);
    let residual=z-64.*floor(z/64.+.5);
    if floor(residual/32.+.5)==1. {return nd_motion_half4(vec4<f32>(127./255.,1.,s.w,1.));}
    return s;
}
// FP148: additive RG only, as confirmed by the source PPU state writer.
// Ignore the BA temporary lanes: the original render-state write mask forbids them.
fn nd_motion_explosion_rg(packed:vec4<f32>,uv:vec2<f32>,b:NdPostMotionBank)->vec2<f32>{
    let ndc=uv*b.multi0.xy+b.multi0.zw;
    let p=nd_motion_world(packed,ndc,b).xyz;
    let offset=p-b.explosion_center.xyz;
    let dist2=dot(offset,offset);
    let r=dist2*b.explosion_factor.x;
    let phase=12.566370964050293*sqrt(r)-12.566370964050293*b.explosion_center.w+4.71238899230957;
    var window=0.;
    if phase<=4.712538719177246 {window=saturate((phase+14.137617111206055)*.07957746833562851);}
    let amp=window*b.explosion_factor.z*(sin(phase)*.4+.6)*exp2(-r);
    let distorted=p+offset*inverseSqrt(dist2)*amp;
    let d=(ndc-nd_motion_project(distorted,b.current_x_y_w))*b.multi1.xy;
    return nd_motion_half4(vec4<f32>(d,0.,0.)).xy;
}
