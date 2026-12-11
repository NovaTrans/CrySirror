// SPDX-License-Identifier: MPL-2.0
// Native group-6 billows: ordinary material 0x988bd09f, VP + FP73.
// Produces a field; the colour attachment is NOT the HDR scene. All scene,
// draw and viewport parameters come from the caller (no artistic defaults).
struct Params {
    vp: mat4x4<f32>,
    particle_tint: vec4<f32>,
    particle_ambient: vec4<f32>,
    fog_range: vec4<f32>,
    fog_height: vec4<f32>,
    fog_color: vec4<f32>,
    fog_density: vec4<f32>,
    depth_inverse_projection: vec4<f32>,
    // Convert current target pixel centre into full depth texture UVs, xy
    // scale, zw offset. Includes any source/target atlas viewport origin.
    depth_uv: vec4<f32>,
    // x: per-draw radialLength.z; y: authored material g_fDepthBlend.
    draw: vec4<f32>,
}
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var billow_color: texture_2d<f32>;
@group(0) @binding(2) var linear_mask: texture_2d<f32>;
@group(0) @binding(3) var current_depth: texture_depth_2d;
@group(0) @binding(4) var color_sampler: sampler;
@group(0) @binding(5) var mask_sampler: sampler;

struct V {
    @builtin(position) clip:vec4<f32>,
    @location(0) uv:vec2<f32>,
    @location(1) color:vec4<f32>,
    @location(2) world_y_clip_w:vec2<f32>,
}
@vertex fn vs(@location(0) world:vec3<f32>, @location(1) uv:vec2<f32>, @location(2) rgba:vec4<f32>)->V {
    var o:V; o.clip=p.vp*vec4<f32>(world,1.);o.uv=uv;
    o.color=vec4<f32>(rgba.rgb*p.particle_tint.rgb,rgba.a);
    o.world_y_clip_w=vec2<f32>(world.y,o.clip.w);return o;
}
fn fp16(x:f32)->f32 {return quantizeToF16(x);}
@fragment fn fs(i:V)->@location(0) vec4<f32>{
    let h_color=quantizeToF16(i.color);
    let tex=quantizeToF16(textureSample(billow_color,color_sampler,i.uv).rgb);
    let mask=fp16(textureSample(linear_mask,mask_sampler,i.uv).g);
    let world_y=i.world_y_clip_w.x;let clip_w=i.world_y_clip_w.y;
    let height=fp16(max(fp16(world_y*p.fog_height.z+p.fog_height.w),0.));
    let r=quantizeToF16(max(quantizeToF16(vec2<f32>(clip_w,world_y)*p.fog_range.xz+p.fog_range.yw),vec2<f32>(0.)));
    let distance_height=fp16(r.x*r.y);
    let visible_distance=fp16(exp2(fp16(-distance_height*distance_height)));
    let visible_height=fp16(exp2(fp16(fp16(-height*height)*1.442943454)));
    let visibility=fp16(min(visible_distance,visible_height));
    // FP in8.rgb is uniform zero in this VP (out11 = c464.x).
    let original_lit=quantizeToF16(h_color.rgb*quantizeToF16(p.particle_ambient.rgb));
    let relative=quantizeToF16(original_lit*tex-p.fog_color.rgb);
    let fog_factor=fp16(visibility*p.fog_density.x+p.fog_density.y);
    let field_rgb=max(quantizeToF16(fog_factor*relative+p.fog_color.rgb),vec3<f32>(0.));
    // Use already-decoded host depth. Original T11's depth bytes (w,x,y)
    // are converted to this UNORM24 value before depth reconstruction.
    let sample_uv=i.clip.xy*p.depth_uv.xy+p.depth_uv.zw;
    // Retail 78B5F8 -> 78B0E0 packs NEAREST/NEAREST and CLAMP_TO_EDGE
    // in the depth-view descriptor; ParticleBuild 1EC0 forwards its filters.
    // Never interpolate opaque depth across an edge before the soft test.
    let size=vec2<i32>(textureDimensions(current_depth));
    let at=clamp(vec2<i32>(floor(sample_uv*vec2<f32>(size))),vec2<i32>(0),size-vec2<i32>(1));
    let z=textureLoad(current_depth,at,0);
    let scene_w=p.depth_inverse_projection.y/(z-p.depth_inverse_projection.x);
    let soft=fp16(clamp((scene_w-clip_w)/((p.draw.x*2.)*fp16(p.draw.y)),0.,1.));
    let a=fp16(clamp(fp16(h_color.a*soft)*mask,0.,1.));
    return vec4<f32>(field_rgb,a);
}
