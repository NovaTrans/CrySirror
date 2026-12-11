// SPDX-License-Identifier: MPL-2.0
// One renderer consumes both CPU-reference uploads and GPU-resident particles.
struct View {
    view_projection: mat4x4<f32>,
    inverse_view_projection: mat4x4<f32>,
    view: mat4x4<f32>,
    model: mat4x4<f32>,
    camera: vec4<f32>,
    emitter_right: vec4<f32>,
    emitter_up: vec4<f32>,
    // renderer (sprite=0/mesh=1), facing (camera, velocity, axis, local
    // plane), sheet columns, sheet rows
    mode: vec4<u32>,
    // frames, fps (0 = over life), soft distance, procedural radial coverage
    animation: vec4<f32>,
    axis: vec4<f32>,
    screen: vec4<f32>,
    // rgb, largest opacity
    fog_color: vec4<f32>,
    // density, height falloff, base height, start distance
    fog_params: vec4<f32>,
    coverage: vec4<f32>,
    density_uv: vec4<f32>,
    density: vec4<f32>,
    density_keys: array<vec4<f32>,16>,
    volume_uv:array<vec4<f32>,5>,
    volume_params:array<vec4<f32>,6>,
    volume_bank:array<vec4<f32>,5>,
}
struct Particle {
    position_age: vec4<f32>,
    velocity_lifetime: vec4<f32>,
    previous_position_rotation: vec4<f32>,
    color: vec4<f32>,
    size: vec4<f32>,
    metadata: vec4<u32>,
}
@group(0) @binding(0) var<uniform> frame: View;
@group(0) @binding(1) var<storage, read> particles: array<Particle>;
@group(0) @binding(2) var<storage, read> alive: array<u32>;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;
@group(1) @binding(2) var opaque_depth: texture_depth_2d;
@group(1) @binding(3) var coverage_image: texture_2d<f32>;
@group(1) @binding(4) var second_image: texture_2d<f32>;
@group(1) @binding(5) var volume_sphere: texture_2d<f32>;
@group(1) @binding(6) var volume_billow: texture_2d<f32>;
@group(1) @binding(7) var volume_radial: texture_2d<f32>;
@group(1) @binding(8) var volume_cell: texture_2d<f32>;

struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world: vec3<f32>,
    @location(3) @interpolate(flat) tile: vec4<f32>,
    @location(4) @interpolate(flat) shader_params: vec4<f32>,
    @location(5) @interpolate(flat) tangent:vec3<f32>,
    @location(6) @interpolate(flat) bitangent:vec3<f32>,
}
fn safe_normal(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    return select(fallback, v * inverseSqrt(max(dot(v,v), 1e-12)), dot(v,v)>1e-10);
}
fn output_at(world:vec3<f32>,uv:vec2<f32>,color:vec4<f32>)->Out {
    var o:Out;
    o.world=world; o.uv=uv; o.color=color;o.tile=vec4<f32>(0.,0.,1.,1.);o.shader_params=vec4<f32>(0.);o.tangent=vec3<f32>(1.,0.,0.);o.bitangent=vec3<f32>(0.,1.,0.);
    o.clip=frame.view_projection*vec4<f32>(world,1.0);
    return o;
}
@vertex
fn vs_sprite(@builtin(vertex_index) vertex:u32,@builtin(instance_index) instance:u32)->Out {
    let p=particles[alive[instance]];
    let corners=array<vec2<f32>,6>(vec2<f32>(-1.,-1.),vec2<f32>(1.,-1.),vec2<f32>(1.,1.),vec2<f32>(-1.,-1.),vec2<f32>(1.,1.),vec2<f32>(-1.,1.));
    let corner=corners[vertex];
    let center=(frame.model*vec4<f32>(p.position_age.xyz,1.0)).xyz;
    var right=vec3<f32>(frame.view[0][0],frame.view[1][0],frame.view[2][0]);
    var up=vec3<f32>(frame.view[0][1],frame.view[1][1],frame.view[2][1]);
    if frame.mode.y==3u {
        // Fixed in the emitter's local XY plane.
        right=safe_normal(frame.emitter_right.xyz,right);
        up=safe_normal(frame.emitter_up.xyz,up);
    } else if frame.mode.y>0u {
        var axis=(frame.model*vec4<f32>(p.velocity_lifetime.xyz,0.0)).xyz;
        if frame.mode.y==2u {axis=frame.axis.xyz;}
        up=safe_normal(axis,up);
        right=safe_normal(cross(up,frame.camera.xyz-center),right);
    }
    let angle=p.previous_position_rotation.w;
    let cs=cos(angle);let sn=sin(angle);
    let half_corner=corner*p.size.xy*0.5;
    let q=vec2<f32>(cs*half_corner.x-sn*half_corner.y,sn*half_corner.x+cs*half_corner.y);
    let scale=vec2<f32>(length(frame.model[0].xyz),length(frame.model[1].xyz));
    let world=center+right*q.x*scale.x+up*q.y*scale.y;
    let life=max(p.velocity_lifetime.w,1e-6);
    let frames=max(u32(frame.animation.x),1u);
    var tile=min(u32(clamp(p.position_age.w/life,0.,0.999999)*f32(frames)),frames-1u);
    if frame.animation.y>0.0 {tile=u32(max(p.position_age.w,0.)*frame.animation.y)%frames;}
    let columns=max(frame.mode.z,1u);let rows=max(frame.mode.w,1u);
    let uv=(vec2<f32>(corner.x*0.5+0.5,0.5-corner.y*0.5)+vec2<f32>(f32(tile%columns),f32(tile/columns)))/vec2<f32>(f32(columns),f32(rows));
    var o=output_at(world,uv,p.color);
    if frame.density.z>1.5 { o.tangent=right*cs+up*sn;o.bitangent=up*cs-right*sn; }
    if frame.density.w>0.5 {
        o.shader_params=vec4<f32>(p.size.zw,bitcast<vec2<f32>>(p.metadata.zw));
    } else if frame.density.z>0.5 {
        let phase=clamp(p.position_age.w/life,0.,1.)*15.;let k=u32(phase);
        o.shader_params=mix(frame.density_keys[k],frame.density_keys[min(k+1u,15u)],fract(phase));
    }
    let begin=vec2<f32>(f32(tile%columns),f32(tile/columns))/vec2<f32>(f32(columns),f32(rows));
    o.tile=vec4<f32>(begin,begin+vec2<f32>(1.0)/vec2<f32>(f32(columns),f32(rows)));
    return o;
}
struct MeshIn {
    @location(0) position:vec3<f32>,
    @location(1) uv:vec2<f32>,
}
@vertex
fn vs_mesh(v:MeshIn,@builtin(instance_index) instance:u32)->Out {
    let p=particles[alive[instance]];
    let a=p.previous_position_rotation.w;let cs=cos(a);let sn=sin(a);
    let q=v.position*vec3<f32>(p.size.xy,p.size.x);
    let rotated=vec3<f32>(cs*q.x-sn*q.y,sn*q.x+cs*q.y,q.z);
    return output_at((frame.model*vec4<f32>(p.position_age.xyz+rotated,1.0)).xyz,v.uv,p.color);
}
struct RibbonIn {
    @location(0) position:vec3<f32>,
    @location(1) uv:vec2<f32>,
    @location(2) color:vec4<f32>,
}
@vertex
fn vs_ribbon(v:RibbonIn)->Out {return output_at(v.position,v.uv,v.color);}

fn rgba(i:Out)->vec4<f32> {
    var uv=i.uv;
    if frame.mode.x==0u && frame.animation.w<0.5 {
        // Clamp to texel centres within this atlas cell, avoiding adjacent
        // flipbook-frame bleeding under linear filtering.
        let half_texel=vec2<f32>(0.5)/vec2<f32>(textureDimensions(image));
        uv=clamp(uv,i.tile.xy+half_texel,i.tile.zw-half_texel);
    }
    let tex=textureSample(image,image_sampler,uv);
    var color=tex*i.color;
    if frame.density.z>2.5 {
        // Fragment taps T0,T1 read the same offset texture through sRGB samplers
        // at separately scrolling phases. T2 is a linear edge mask for distortion,
        // *not* coverage. The warped T4 green supplies particle coverage; T3 is RGB.
        let q=i.shader_params.x;
        let a=textureSampleLevel(coverage_image,image_sampler,i.uv*frame.volume_uv[1].xy+q*frame.volume_uv[1].zw,0.);
        let b=textureSampleLevel(coverage_image,image_sampler,i.uv*frame.volume_uv[2].xy+q*frame.volume_uv[2].zw,0.);
        let h=0.5/vec2<f32>(textureDimensions(second_image));
        let edge=textureSampleLevel(second_image,image_sampler,clamp(i.uv,h,vec2<f32>(1.)-h),0.).r;
        let uv1=i.uv*frame.volume_uv[0].xy+frame.volume_params[0].zw+(a.rg*b.gb*edge)*frame.volume_params[0].xy;
        let h2=0.5/vec2<f32>(textureDimensions(volume_sphere));
        let density=textureSampleLevel(volume_sphere,image_sampler,clamp(uv1,h2,vec2<f32>(1.)-h2),0.).g;
        let h3=0.5/vec2<f32>(textureDimensions(image));
        let base=textureSampleLevel(image,image_sampler,clamp(uv1,h3,vec2<f32>(1.)-h3),0.).rgb;
        color=vec4<f32>(max(i.color.rgb*frame.volume_params[1].rgb*base,vec3<f32>(0.)),clamp(i.color.a*density,0.,1.));
    } else if frame.density.z>1.5 {
        // Native hot/cold volume. V5.x scrolls four independent UV sets;
        // V5.z moves the heat threshold through T2; V5.w is the coverage
        // exponent (not a colour, nor a normalized elapsed time).
        let q=i.shader_params;let p=frame.volume_params[0];
        let uv0=i.uv*frame.volume_uv[0].xy+q.x*frame.volume_uv[0].zw;
        let uv1=i.uv*frame.volume_uv[1].xy+q.x*frame.volume_uv[1].zw;
        let uv2=i.uv*frame.volume_uv[2].xy+q.x*frame.volume_uv[2].zw;
        let uv3=i.uv*frame.volume_uv[3].xy+q.x*frame.volume_uv[3].zw;
        let uv4=i.uv*frame.volume_uv[4].xy+q.x*frame.volume_uv[4].zw;
        let disp=textureSampleLevel(coverage_image,image_sampler,i.uv,0.).g*p.x+p.y;
        let eye=safe_normal(frame.camera.xyz-i.world,vec3<f32>(0.,0.,1.));
        // Normalized tangent-space view at 0x140..0x1b0; +0x1c0 reads
        // the moving height texture; +0x470 samples the hot RGB at this UV.
        let parallax=disp*vec2<f32>(dot(i.tangent,eye),dot(i.bitangent,eye));
        let hot_uv=uv3+parallax;
        let linear=frame.volume_bank[0].w>0.5;
        let lo=q.z*(1.+p.w)-p.w;
        
        let radial_texel=vec2<f32>(0.5)/vec2<f32>(textureDimensions(volume_radial));
        let radial=textureSampleLevel(volume_radial,image_sampler,clamp(i.uv,radial_texel,vec2<f32>(1.)-radial_texel),0.).g;
        let d0=textureSampleLevel(volume_cell,image_sampler,uv1,0.).g;
        let d1=textureSampleLevel(volume_cell,image_sampler,uv2,0.).g;
        // FP151: 0390/03a0 put V5.z in H6.y; 0260 set H6.x zero.
        // 0430 adds (0,V5.z) before the heat sample at 0560.
        let height=textureSampleLevel(second_image,image_sampler,select(hot_uv,hot_uv+vec2<f32>(0.,q.z),linear),0.).g;
        var t=height;
        if !linear {t=smoothstep(lo,lo+p.w,height);}
        // T3 is clamped, T4 repeats. Dot with the authored local direction
        // uses these tangent-space normals, not the world's sun.
        let se=vec2<f32>(0.5)/vec2<f32>(textureDimensions(volume_sphere));
        let ns=textureSampleLevel(volume_sphere,image_sampler,clamp(i.uv,se,vec2<f32>(1.)-se),0.).ag*2.-1.;
        let nb=textureSampleLevel(volume_billow,image_sampler,uv4,0.).ag*2.-1.;
        let n0=vec3<f32>(ns,sqrt(max(0.,1.-dot(ns,ns))))*p.z;
        let n=safe_normal(n0+vec3<f32>(nb,0.),vec3<f32>(0.,0.,1.));
        let light=safe_normal(-frame.volume_params[2].xyz,vec3<f32>(0.,1.,0.));
        let ndl=clamp(dot(n,light),0.,1.);
        let cooling=frame.volume_params[5].x;
        let glow=t*(1.+cooling);
        let smoke=i.color.rgb*frame.volume_params[3].xyz*(1.-glow);
        // Default particleAmbient constant in this material's native FP is
        // 0.3; runtime world override is separate from this local direction.
        let hot_albedo=textureSampleLevel(image,image_sampler,hot_uv,0.).rgb*frame.volume_params[4].xyz;
        let fire=hot_albedo*i.color.rgb;
        let radiance=smoke*(vec3<f32>(0.3)+ndl*frame.volume_params[1].xyz)+glow*fire;
        // T5 (radial) is read twice natively. T6/T7 are two distinct
        // samples of the same cellular texture, not extra radial sprites.
        let alpha=clamp(i.color.a*pow(max(radial+d0+d1,1e-9),q.w)*radial,0.,1.);
        color=vec4<f32>(max(radiance,vec3<f32>(0.)),alpha);
        if linear {
            let native=lit2_volume_material(i.color*vec4<f32>(frame.volume_bank[1].rgb,1.),height,radial,vec2<f32>(d0,d1),
                q.w,frame.volume_params[5].x,ndl,frame.volume_params[1].rgb,frame.volume_bank[0].rgb,frame.volume_params[3].rgb,
                hot_albedo,
                1./i.clip.w,i.world.y,frame.volume_bank[2],frame.volume_bank[3],frame.volume_bank[4]);
            color=native;
        }
    } else if frame.density.z>0.5 {
        // Original independent input-space zoom for each detail plane and
        // a third, edge-clamped, distorted tap. The native vertex opacity
        // is a *threshold*, not a multiplier for vertex colour.
        let q=i.shader_params;
        let center=i.uv-vec2<f32>(0.5);
        let d0=textureSampleLevel(coverage_image,image_sampler,center*q.y+vec2<f32>(0.5),0.).a;
        let d1=textureSampleLevel(second_image,image_sampler,center*q.w+vec2<f32>(0.5),0.).a;
        let half_texel=vec2<f32>(0.5)/vec2<f32>(textureDimensions(image));
        let edge_uv=i.uv*frame.density_uv.xy+frame.density_uv.zw+vec2<f32>(d0,d1)*frame.density.x;
        let edge=textureSampleLevel(image,image_sampler,clamp(edge_uv,half_texel,vec2<f32>(1.)-half_texel),0.).a;
        let opacity=clamp((edge*(d0*q.x+d1*q.z)-i.color.a)*frame.density.y,0.,1.);
        return vec4<f32>(i.color.rgb*frame.volume_params[0].rgb,opacity);
    }
    if frame.coverage.w > 0.0 {
        let n=abs(normalize(vec3<f32>(frame.view[0].z,frame.view[1].z,frame.view[2].z)));
        let center=frame.coverage.w*i.world+fract(frame.coverage.xyz*frame.screen.z);
        let offset=n*(0.5*frame.coverage.w);
        let a=center+offset;
        let b=center+vec3<f32>(0.5)-offset;
        let taps=vec3<f32>(
            textureSampleLevel(coverage_image,image_sampler,a.yz,0.0).a + textureSampleLevel(coverage_image,image_sampler,b.yz,0.0).a,
            textureSampleLevel(coverage_image,image_sampler,a.xz,0.0).a + textureSampleLevel(coverage_image,image_sampler,b.xz,0.0).a,
            textureSampleLevel(coverage_image,image_sampler,a.xy,0.0).a + textureSampleLevel(coverage_image,image_sampler,b.xy,0.0).a);
        color.a=i.color.a*dot(n,taps)*0.5;
    }
    if frame.animation.w>0.5 {
        let xy=i.uv*2.0-vec2<f32>(1.0);
        let r2=dot(xy,xy);
        color.a*=select(0.0,(1.0-r2)*(1.0-r2),r2<1.0);
    }
    if frame.animation.z>0.0 {
        let size=textureDimensions(opaque_depth);
        let pixel=clamp(vec2<i32>(i.clip.xy),vec2<i32>(0),vec2<i32>(size)-vec2<i32>(1));
        let depth=textureLoad(opaque_depth,pixel,0);
        if depth<1.0 {
            let uv=(vec2<f32>(pixel)+vec2<f32>(0.5))/vec2<f32>(size);
            let ndc=vec2<f32>(uv.x*2.0-1.0,1.0-uv.y*2.0);
            let h=frame.inverse_view_projection*vec4<f32>(ndc,depth,1.0);
            let seen=-(frame.view*vec4<f32>(h.xyz/h.w,1.0)).z;
            let point=-(frame.view*vec4<f32>(i.world,1.0)).z;
            color.a*=clamp((seen-point)/frame.animation.z,0.0,1.0);
        }
    }
    if frame.coverage.w > 0.0 { color.a=clamp(color.a,0.0,1.0); }
    return color;
}
// Fog opacity at the fragment (0 without fog).
fn fog_amount(i:Out)->f32 {
    if frame.fog_params.x<=0.0 {return 0.0;}
    if frame.screen.w>1.5 && frame.screen.w<2.5 {
        return frame.fog_color.w*smoothstep(frame.fog_params.w,frame.fog_params.y,length(i.world-frame.camera.xyz));
    }
    let distance=max(length(i.world-frame.camera.xyz)-frame.fog_params.w,0.0);
    if frame.screen.w>0.5 {
        let b=max(1.0-frame.fog_params.y*(i.world.y-frame.fog_params.z),0.0);
        let forward_depth=-(frame.view*vec4<f32>(i.world,1.0)).z;
        let d=select(distance,max(forward_depth-frame.fog_params.w,0.0),frame.screen.w>2.5);
        let x=frame.fog_params.x*d*b;
        return frame.fog_color.w*(1.0-exp(-x*x));
    }
    let density=frame.fog_params.x*exp(clamp(-frame.fog_params.y*(i.world.y-frame.fog_params.z),-40.,40.));
    return min(1.0-exp(-density*distance),frame.fog_color.w);
}
// Blended sprites take the fog colour; emitted (additive) light is only
// attenuated by it.
fn fogged(i:Out)->vec4<f32> {
    let c=rgba(i);
    if frame.volume_bank[0].w>0.5 {return c;} // FP151 already took its forward group-2 fog.
    if frame.density.z>2.5 {return c;} // Native ambient-only smoke has no fog-colour lerp.
    return vec4<f32>(mix(c.rgb,frame.fog_color.rgb,fog_amount(i)),c.a);
}
@fragment fn fs_alpha(i:Out)->@location(0) vec4<f32> {return fogged(i);}
@fragment fn fs_premultiplied(i:Out)->@location(0) vec4<f32> {let c=fogged(i);return vec4<f32>(c.rgb*c.a,c.a);}
// Installed regular fire-density program. The floor and regular curves share
// one density, unlike the later post-composite's independent floor density.
// Straight colour and source opacity for the common ONE/ONE_MINUS_SRC_ALPHA
// blend path. Its pass multiplies by soft-depth and premultiplies only once.
fn lit2_volume_material(vertex:vec4<f32>,heat:f32,radial:f32,cell:vec2<f32>,power:f32,cooling:f32,ndl:f32,
                        local:vec3<f32>,ambient:vec3<f32>,smoke_albedo:vec3<f32>,hot_albedo:vec3<f32>,
                        z:f32,y:f32,r:vec4<f32>,h:vec4<f32>,fog:vec4<f32>)->vec4<f32>{
    let glow=heat*(1.+cooling);
    let diffuse=quantizeToF16(vertex.rgb*smoke_albedo*(1.-glow));
    let direct=quantizeToF16(diffuse*quantizeToF16(ndl*local));
    let smoke=quantizeToF16(diffuse*ambient+direct);
    let lit=quantizeToF16(quantizeToF16(vertex.rgb*hot_albedo)*quantizeToF16(glow)+smoke);
    let cov=clamp(vertex.a*exp2(power*log2(max(quantizeToF16(quantizeToF16(radial+cell.x)+cell.y),1e-10)))*radial,0.,1.);
    let f=fog.rgb*(1.+fog.w);
    let zw=quantizeToF16(vec2<f32>(z,y));let d=max(quantizeToF16(zw*r.xz+r.yw),vec2<f32>(0.));
    let dist=quantizeToF16(d.x*d.y);let fl=max(quantizeToF16(zw.y*h.x+h.y),0.);
    let td=quantizeToF16(exp2(quantizeToF16(-dist*dist)));
    let th=quantizeToF16(exp2(quantizeToF16(quantizeToF16(-fl*fl)*1.442943454)));
    let trans=quantizeToF16(min(td,th)*h.z+h.w);
    return vec4<f32>(max(quantizeToF16(f+trans*(lit-f)),vec3<f32>(0.)),quantizeToF16(cov));
}
fn forward_density_source(tint:vec3<f32>,coverage:f32,z:f32,y:f32,r:vec4<f32>,h:vec4<f32>,fog:vec3<f32>)->vec4<f32>{
    let zw=quantizeToF16(vec2<f32>(z,y));
    let terms=max(quantizeToF16(zw*r.xz+r.yw),vec2<f32>(0.));
    let dist=quantizeToF16(terms.x*terms.y);
    let floor_dist=max(quantizeToF16(zw.y*h.x+h.y),0.);
    let td=quantizeToF16(exp2(quantizeToF16(-dist*dist)));
    let th=quantizeToF16(exp2(quantizeToF16(quantizeToF16(-floor_dist*floor_dist)*1.442943454)));
    let t=quantizeToF16(min(td,th)*h.z+h.w);
    let src=quantizeToF16(fog+t*(tint-fog));
    return vec4<f32>(max(quantizeToF16(src*coverage),vec3<f32>(0.)),0.);

}
@fragment fn fs_additive(i:Out)->@location(0) vec4<f32> {
    let c=rgba(i);
    if frame.density.z==1. && frame.volume_params[3].w>0.5 {
        let z=1./i.clip.w; // fragment position.w is the perspective reciprocal
        return forward_density_source(c.rgb,c.a,z,i.world.y,frame.volume_params[1],frame.volume_params[2],frame.volume_params[3].rgb);
    }
    let f=fog_amount(i);
    // Density program fogs the *tint* before applying particle coverage;
    // H0.w stays zero, so even ONE/ONE_MINUS_SRC_ALPHA preserves the scene.
    if frame.density.z>0.5{return vec4<f32>(max(mix(c.rgb,frame.fog_color.rgb,f)*c.a,vec3<f32>(0.)),0.);}
    return vec4<f32>(c.rgb*c.a*(1.0-f),0.);
}
@fragment fn fs_additive_color(i:Out)->@location(0) vec4<f32> {let c=rgba(i);return vec4<f32>(c.rgb*(1.0-fog_amount(i)),c.a);}
@fragment fn fs_multiply(i:Out)->@location(0) vec4<f32> {let c=fogged(i);return vec4<f32>(mix(vec3<f32>(1.0),c.rgb,c.a),0.0);}
