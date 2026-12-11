// SPDX-License-Identifier: MPL-2.0
// Metallic-roughness PBR (glTF 2.0): Cook-Torrance GGX/Smith/Schlick,
// directional sun with PCF shadows, clustered point/spot/rect lights,
// split-sum IBL and SH9 diffuse.
struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
    /// Per-vertex auxiliary vector (`_AUX`); ones when the primitive has none.
    @location(4) aux: vec4<f32>,
    @location(5) blinn_view: vec3<f32>,
    @location(6) baked_sun: f32,
};

// Optional second vertex stream of primitives with an `_AUX` attribute.
struct AuxIn {
    @location(6) aux: vec4<f32>,
    @location(7) baked_sun: f32,
};

// Receiver-space detail normals. The material input and diffuse color are
// unchanged. The storage hash bins all prints; a fragment visits only its bin.
fn pn_base() -> u32 { return light_indices[arrayLength(&light_indices)-1u]; }
fn pn_u(at:u32) -> u32 {return light_indices[pn_base()+at];}
fn pn_f(at: u32) -> f32 { return bitcast<f32>(pn_u(at)); }
fn pn_texel(p: vec2<i32>, sz: vec2<i32>) -> vec3<f32> {
    let xy=clamp(p,vec2<i32>(0),sz-vec2<i32>(1));
    let x=pn_u(pn_u(3)+u32(xy.x+xy.y*sz.x));
    return vec3<f32>(f32(x&255u),f32((x>>8u)&255u),f32((x>>16u)&255u))*(1.0/255.0);
}
fn pn_sample(uv: vec2<f32>) -> vec3<f32> {
    let sz=vec2<i32>(i32(pn_u(1)),i32(pn_u(2)));
    let p=uv*vec2<f32>(sz)-vec2<f32>(0.5);
    let ij=vec2<i32>(floor(p)); let d=fract(p);
    return mix(mix(pn_texel(ij,sz),pn_texel(ij+vec2<i32>(1,0),sz),d.x),
               mix(pn_texel(ij+vec2<i32>(0,1),sz),pn_texel(ij+vec2<i32>(1,1),sz),d.x),d.y);
}
fn projected_detail_normal(world: vec3<f32>, normal: vec3<f32>, eye: vec3<f32>) -> vec3<f32> {
    if pn_base()==0u || pn_u(0)==0u {return normal;}
    let cell=vec2<i32>(floor(world.xz*0.5));
    let bucket=((bitcast<u32>(cell.x)*73856093u)^(bitcast<u32>(cell.y)*19349663u))&1023u;
    let h=16u+2u*bucket;let start=pn_u(h);let count=pn_u(h+1u);var out=normal;
    for(var i=0u;i<count;i+=1u) {
        let at=pn_u(8)+8u*pn_u(start+i);
        let delta=world-vec3<f32>(pn_f(at),pn_f(at+1u),pn_f(at+2u));
        let forward=vec3<f32>(pn_f(at+3u),0.,pn_f(at+4u));let right=vec3<f32>(forward.z,0.,-forward.x);
        let extent=vec3<f32>(pn_f(at+5u),pn_f(at+6u),pn_f(at+7u));
        let lp=vec3<f32>(dot(delta,right),delta.y,dot(delta,forward))/extent;
        if any(abs(lp)>vec3<f32>(1.)) {continue;}
        let uv=lp.xz*0.5+vec2<f32>(0.5);
        let v=normalize(eye-world);
        let hgt=pn_sample(uv).x*pn_f(4u)-pn_f(5u);
        let coords=uv+hgt*vec2<f32>(dot(v,right),-dot(v,forward));
        let xy=pn_sample(coords).yz*2.-vec2<f32>(1.);
        let detail=xy*pn_f(6u);
        let nz=sqrt(max(0.,1.-dot(xy,xy)));
        let bump=right*detail.x+forward*detail.y;
        out=normalize(mix(out,normalize(out*nz+bump-out*dot(out,bump)),pn_f(7u)));
    }
    return out;
}

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    return transform_vertex(v);
}

@vertex
fn vs_aux(v: VertexIn, a: AuxIn) -> VertexOut {
    return with_aux(transform_vertex(v), a);
}
fn with_aux(transformed: VertexOut, a: AuxIn) -> VertexOut {
    var o = transformed;
    o.aux = a.aux;
    o.baked_sun = a.baked_sun;
    if material.surface.y == 11.0 {
        o.aux.w = pow(clamp(a.aux.w, 0.0, 1.0), material.effect_params[1].x);
    }
    return o;
}
// Entry points cannot call each other; both vertex paths share this.
fn transform_vertex(v: VertexIn) -> VertexOut {
    let world = shell_world(v.position, v.normal, v.uv, object.model, frame.view_proj);
    var o: VertexOut;
    o.clip = frame.view_proj * world;
    o.world = world.xyz;
    o.normal = (object.normal * vec4<f32>(v.normal, 0.0)).xyz;
    o.tangent = vec4<f32>((object.model * vec4<f32>(v.tangent.xyz, 0.0)).xyz, v.tangent.w);
    if material.surface.y == 11.0 {
        // The matched VP maps v2 (N) and v3 (T) through the same three
        // inverse-transpose rows, and normalises each before interpolation.
        let at = (object.normal * vec4<f32>(v.tangent.xyz, 0.0)).xyz;
        o.tangent = vec4<f32>(at / max(length(at), 1e-8), v.tangent.w);
    }
    o.uv = v.uv + object.uv.xy;
    o.aux = vec4<f32>(1.0);
    o.baked_sun = -1.0;
    if material.surface.y == 11.0 || material.surface.y == 16.0 || material.surface.y == 24.0 {
        o.normal = normalize(o.normal);
        let view = frame.camera_pos.xyz - world.xyz;
        o.blinn_view = view / max(length(view), 1e-8);
    }
    return o;
}

@vertex
fn vs_skinned(v: VertexIn, s: SkinIn) -> VertexOut {
    return skin_vertex(v,s);
}
@vertex
fn vs_skinned_aux(v: VertexIn,s: SkinIn,a: AuxIn) -> VertexOut {
    return with_aux(skin_vertex(v,s),a);
}
fn skin_vertex(v: VertexIn, s: SkinIn) -> VertexOut {
    let k = skin_matrix(s, object.skin.x);
    var w = v;
    w.position = (k * vec4<f32>(v.position, 1.0)).xyz;
    w.normal = (k * vec4<f32>(v.normal, 0.0)).xyz;
    w.tangent = vec4<f32>((k * vec4<f32>(v.tangent.xyz, 0.0)).xyz, v.tangent.w);
    return transform_vertex(w);
}

// Toon outline hull (CM3D2/Outline `OUTLINE` pass): the clip position moves
// along the view-space normal projected by the projection's 2x2 part, scaled
// by min(depth, 0.7) and the material's outline width.
fn outline_vertex(v: VertexIn) -> VertexOut {
    var o = transform_vertex(v);
    // P · (n_view, 0) = VP · (n_world, 0).
    let offset = (frame.view_proj * vec4<f32>(normalize(o.normal), 0.0)).xy;
    let depth = -(frame.view * vec4<f32>(o.world, 1.0)).z;
    let k = clamp(depth, 0.0, 0.7) * material.effect_params[3].y;
    o.clip = vec4<f32>(o.clip.xy + offset * k, o.clip.zw);
    return o;
}
@vertex
fn vs_outline(v: VertexIn) -> VertexOut {
    return outline_vertex(v);
}
@vertex
fn vs_outline_skinned(v: VertexIn, s: SkinIn) -> VertexOut {
    let k = skin_matrix(s, object.skin.x);
    var w = v;
    w.position = (k * vec4<f32>(v.position, 1.0)).xyz;
    w.normal = (k * vec4<f32>(v.normal, 0.0)).xyz;
    w.tangent = vec4<f32>((k * vec4<f32>(v.tangent.xyz, 0.0)).xyz, v.tangent.w);
    return outline_vertex(w);
}

fn d_ggx(nh: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}
fn v_smith_ggx_correlated(nv: f32, nl: f32, a: f32) -> f32 {
    let a2 = a * a;
    let gv = nl * sqrt(nv * nv * (1.0 - a2) + a2);
    let gl = nv * sqrt(nl * nl * (1.0 - a2) + a2);
    return 0.5 / max(gv + gl, 1e-5);
}
fn f_schlick(c: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - c, 5.0);
}
fn f_schlick_roughness(c: f32, f0: vec3<f32>, r: f32) -> vec3<f32> {
    return f0 + (max(vec3<f32>(1.0 - r), f0) - f0) * pow(1.0 - c, 5.0);
}

// Clustered local lights (ADR 0018); constants mirror lights.rs.
struct Light {
    position_range: vec4<f32>,
    direction_kind: vec4<f32>,
    intensity: vec4<f32>,
    cone: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
};
@group(0) @binding(9) var<storage, read> lights: array<Light>;
@group(0) @binding(10) var<storage, read> light_grid: array<vec2<u32>>;
@group(0) @binding(11) var<storage, read> light_indices: array<u32>;
// Legacy drawables can sample their authored incident-light field by the
// final shading normal. No additional fragment-storage binding is needed.
// Native irradiance cubes already contain diffuse cosine convolution. The
// legacy resolve multiplies the recovered linear cube by albedo directly;
// the generic fallback still uses CrySirror's radiometric scene convention.
fn instance_diffuse_light(n: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    if object.skin.w == 0u { return fallback/PI; }
    let at = light_indices[arrayLength(&light_indices)-2u] + object.skin.w - 1u;
    let b = array<f32,9>(1.0,n.y,n.z,n.x,n.x*n.y,n.y*n.z,3.0*n.z*n.z-1.0,n.x*n.z,n.x*n.x-n.y*n.y);
    var e = vec3<f32>(0.0);
    for (var k=0u; k<9u; k+=1u) {
        let i = at + 3u*k;
        e += b[k]*vec3<f32>(bitcast<f32>(light_indices[i]),bitcast<f32>(light_indices[i+1u]),bitcast<f32>(light_indices[i+2u]));
    }
    return max(e,vec3<f32>(0.0));
}
// Local light tile matrices, then the virtual shadow page table (ADR 0027):
// per entry x = packed absolute page coords, y = physical page + 1 (0 = none).
// Then the irradiance volume probes (ADR 0028): 4 vec4 each (r, g, b SH L1
// already convolved to irradiance; w.x of the 4th = valid).
struct ShadowData {
    tiles: array<mat4x4<f32>, 64>,
    pages: array<vec2<u32>, 65536>,
    gi: array<vec4<f32>>,
};
@group(0) @binding(12) var<storage, read> shadow_data: ShadowData;
// Packed 64x64 R8 after 4096 radiance+visibility probe records. Reuses
// the existing bounded storage binding, not another sampled-texture slot.
fn drawable_mask_byte(at:vec2<i32>)->f32{
    let p=vec2<u32>(clamp(at,vec2<i32>(0),vec2<i32>(63)));
    let idx=p.y*64u+p.x;
    let w=bitcast<vec4<u32>>(shadow_data.gi[147456u+idx/16u])[(idx/4u)%4u];
    return f32((w>>((idx%4u)*8u))&255u)/255.0;
}
fn drawable_mask(uv:vec2<f32>)->f32{
    let p=clamp(uv,vec2<f32>(0.0),vec2<f32>(1.0))*64.0-0.5;
    let ij=vec2<i32>(floor(p));let f=fract(p);
    return mix(mix(drawable_mask_byte(ij),drawable_mask_byte(ij+vec2<i32>(1,0)),f.x),
        mix(drawable_mask_byte(ij+vec2<i32>(0,1)),drawable_mask_byte(ij+vec2<i32>(1,1)),f.x),f.y);
}
@group(0) @binding(13) var shadow_atlas: texture_depth_2d;
// Mirrors lights::SHADOW_TILES_PER_ROW / SHADOW_ATLAS / SHADOW_TILE; the
// atlas is 8192×4096: local tiles left, virtual shadow pages right (vsm.rs).
const ATLAS_TILES: u32 = 8u;
const ATLAS_DIMS: vec2<f32> = vec2<f32>(8192.0, 4096.0);
const ATLAS_TILE: f32 = 512.0;
const VSM_PAGE: f32 = 128.0;
const VSM_PHYS_X: f32 = 4096.0;
const VSM_PHYS_ROW: u32 = 32u;
const VSM_WINDOW: i32 = 64;

// PCF visibility from the local shadow atlas; point lights pick the cube face
// by the major axis (faces +X, -X, +Y, -Y, +Z, -Z as in lights::CUBE_FACES).
fn local_shadow(slot: f32, kind: f32, world: vec3<f32>, light_pos: vec3<f32>, ng: vec3<f32>) -> f32 {
    if slot < 0.0 {
        return 1.0;
    }
    var tile = u32(slot);
    let d = world - light_pos;
    if kind < 0.5 {
        let a = abs(d);
        var face = 0u;
        if a.x >= a.y && a.x >= a.z {
            face = select(1u, 0u, d.x > 0.0);
        } else if a.y >= a.z {
            face = select(3u, 2u, d.y > 0.0);
        } else {
            face = select(5u, 4u, d.z > 0.0);
        }
        tile = tile + face;
    }
    // Normal offset of ~1.5 shadow texels at this distance (90° frustum).
    let offset = length(d) * 2.0 / ATLAS_TILE * 1.5;
    let p = shadow_data.tiles[tile] * vec4<f32>(world + ng * offset, 1.0);
    if p.w <= 0.0 {
        return 1.0;
    }
    let ndc = p.xyz / p.w;
    let origin = vec2<f32>(f32(tile % ATLAS_TILES), f32(tile / ATLAS_TILES)) * ATLAS_TILE / ATLAS_DIMS;
    let texel = 1.0 / ATLAS_DIMS;
    let lo = origin + 1.5 * texel;
    let hi = origin + ATLAS_TILE / ATLAS_DIMS - 1.5 * texel;
    let uv = origin + (ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5)) * ATLAS_TILE / ATLAS_DIMS;
    var sum = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let q = clamp(uv + vec2<f32>(f32(x), f32(y)) * texel, lo, hi);
            sum = sum + textureSampleCompareLevel(shadow_atlas, shadow_sampler, q, ndc.z - 1e-5);
        }
    }
    return sum / 9.0;
}

const CLUSTER_X: u32 = 16u;
const CLUSTER_Y: u32 = 9u;
const CLUSTER_Z: u32 = 24u;

fn cluster_of(frag: vec2<f32>, view_depth: f32) -> u32 {
    let t = frag * frame.screen.zw;
    let x = min(u32(t.x * f32(CLUSTER_X)), CLUSTER_X - 1u);
    let y = min(u32(t.y * f32(CLUSTER_Y)), CLUSTER_Y - 1u);
    let s = log(max(view_depth, frame.clusters.x) / frame.clusters.x) * frame.clusters.w;
    let z = min(u32(max(s * f32(CLUSTER_Z), 0.0)), CLUSTER_Z - 1u);
    return (z * CLUSTER_Y + y) * CLUSTER_X + x;
}

// Dielectric specular weight (KHR_materials_specular); 1 for metals.
var<private> spec_weight: f32 = 1.0;

// Cook-Torrance response to unit illuminance from direction l (times n·l).
// Materials that are not tone mapped (`raster.w`): the colour the view's
// tone mapping (`baked_lighting.y` operator, `.z` exposure) turns back into
// it. Per-channel operators invert exactly below white; PBR Neutral and the
// filmic curve are not inverted.
fn positive_root(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> vec3<f32> {
    let d = sqrt(max(b * b - 4.0 * a * c, vec3<f32>(0.0)));
    return select((-b + d) / (2.0 * a), -c / b, abs(a) < vec3<f32>(1e-6));
}
fn untonemap(c: vec3<f32>) -> vec3<f32> {
    // Packed normals (effect 13) are never tone mapped.
    if material.raster.w < 0.5 && material.surface.y != 13.0 {
        return c;
    }
    let op = frame.baked_lighting.y;
    let y = clamp(c, vec3<f32>(0.0), vec3<f32>(0.9995));
    var x = y;
    if op > 0.5 && op < 1.5 {
        // Narkowicz ACES: (2.51 − 2.43y)x² + (0.03 − 0.59y)x − 0.14y = 0.
        x = positive_root(2.51 - 2.43 * y, 0.03 - 0.59 * y, -0.14 * y);
    } else if op > 3.5 && op < 4.5 {
        x = y / (vec3<f32>(1.0) - y);
    } else if op > 4.5 && op < 5.5 {
        let t = pow(y, vec3<f32>(1.0 / 2.2));
        x = positive_root(6.2 * (1.0 - t), 0.5 - 1.7 * t, -0.06 * t) + vec3<f32>(0.004);
        x = select(x, vec3<f32>(0.0), y <= vec3<f32>(0.0));
    } else if op > 5.5 {
        let out_inv = mat3x3<f32>(
            vec3<f32>(0.64303825, 0.05926869, 0.00596190),
            vec3<f32>(0.31118675, 0.93143649, 0.06392902),
            vec3<f32>(0.04577546, 0.00929492, 0.93011838));
        let in_inv = mat3x3<f32>(
            vec3<f32>(1.76474097, -0.14702785, -0.03633683),
            vec3<f32>(-0.67577768, 1.16025151, -0.16243644),
            vec3<f32>(-0.08896329, -0.01322366, 1.19877327));
        let r = out_inv * y;
        let v = positive_root(1.0 - 0.983729 * r, 0.0245786 - 0.432951 * r, -0.000090537 - 0.238081 * r);
        x = max(in_inv * v * 0.6, vec3<f32>(0.0));
    } else if op < 0.5 || (op > 2.5 && op < 3.5) {
        return c;
    }
    return x / max(frame.baked_lighting.z, 1e-6);
}

// Two-tone diffuse (effect 14, WebGL toon without a gradient map): 0.7
// below `n·l·0.5 + 0.5 = 0.7`, else 1; no specular, no n·l falloff.
fn toon_step(nl: f32) -> f32 {
    return select(1.0, 0.7, nl * 0.5 + 0.5 < 0.7);
}

// A cube stored as six square faces in a 3x2 atlas (native face order).
fn material_cube(r: vec3<f32>) -> vec3<f32> {
    let ar = abs(r);
    var face = 0u;
    var st = vec2<f32>(0.0);
    if ar.x >= ar.y && ar.x >= ar.z {
        face = select(1u, 0u, r.x >= 0.0);
        st = vec2<f32>(select(r.z, -r.z, r.x >= 0.0), -r.y) / ar.x;
    } else if ar.y >= ar.z {
        face = select(3u, 2u, r.y >= 0.0);
        st = vec2<f32>(r.x, select(-r.z, r.z, r.y >= 0.0)) / ar.y;
    } else {
        face = select(5u, 4u, r.z >= 0.0);
        st = vec2<f32>(select(-r.x, r.x, r.z >= 0.0), -r.y) / ar.z;
    }
    let texel = 1.5 / f32(textureDimensions(t_emissive).x);
    let face_uv = clamp(st * 0.5 + 0.5, vec2<f32>(texel), vec2<f32>(1.0-texel));
    let tile = vec2<f32>(f32(face % 3u), f32(face / 3u));
    return textureSampleLevel(t_emissive, s_material,(tile+face_uv)/vec2<f32>(3.0,2.0),0.0).rgb;
}
var<private> strand_one: vec3<f32>;
var<private> strand_two: vec3<f32>;
var<private> strand_albedo: vec3<f32>;
fn strand_lobe(direction: vec3<f32>, half_vec: vec3<f32>, exponent: f32) -> f32 {
    let d=clamp(dot(direction,half_vec),-1.0,1.0);
    return smoothstep(-1.0,0.0,d) * pow(sqrt(max(1.0-d*d,0.0)),exponent);
}
fn strand_highlights(h:vec3<f32>) -> vec3<f32> {
    let p=material.effect_params;
    return strand_albedo * (p[0].rgb*p[0].w*strand_lobe(strand_one,h,p[2].z) +
        p[1].rgb*p[1].w*strand_lobe(strand_two,h,p[2].w));
}
var<private> local_gloss_mask: f32;
fn masked_local_gloss(nh: f32) -> vec3<f32> {
    let p = material.effect_params;
    return p[0].rgb * local_gloss_mask * (p[0].w * pow(nh, p[1].x) + p[1].y * pow(nh, p[1].z));
}

fn brdf(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, base: vec3<f32>, metallic: f32, f0: vec3<f32>, a: f32, nv: f32) -> vec3<f32> {
    if material.surface.y == 14.0 {
        return base * (1.0 - metallic) / PI * toon_step(dot(n, l));
    }
    let nl = max(dot(n, l), 0.0);
    if nl <= 0.0 {
        return vec3<f32>(0.0);
    }
    let h = normalize(v + l);
    if material.surface.y == 17.0 {
        return (base / PI + masked_local_gloss(max(dot(n,h),0.0))) * nl;
    }
    if material.surface.y == 18.0 {
        return (base/PI + strand_highlights(h)) * nl;
    }
    let f = f_schlick(max(dot(v, h), 0.0), f0) * spec_weight;
    let spec = d_ggx(max(dot(n, h), 0.0), a) * v_smith_ggx_correlated(nv, nl, a) * f;
    let kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
    if (material.surface.y==8.0 || material.surface.y==9.0) && material.effect_params[0].w==1.0 {
        // Angular rock/snow FP114 0x4c0/0x4d0: add T13.rgb before the
        // mixed surface colour multiplication. No T14 specular input here.
        return base * nl;
    }
    if material.surface.y == 25.0 {
        // Diffuse only: native point-light FP97 +0x2f0/0x330/0x380
        // outputs RGB(light) * radialRGB * max(N.L,0); material FP20
        // +0x360/0x3a0 multiplies this by albedo with no Fresnel or 1/pi.
        // Preserve the independently accumulated specular for now; this
        // does not assert the generic attenuation matches the retail LUT.
        return (base + spec) * nl;
    }
    return (kd * base / PI + spec) * nl;
}

// Smooth range window (UE/Frostbite): (1 - (d/r)^4)^2.
fn range_window(d2: f32, r: f32) -> f32 {
    let q = d2 / (r * r);
    let w = clamp(1.0 - q * q, 0.0, 1.0);
    return w * w;
}

// The producer implements only point lights whose radial curve is already
// represented by the host. Shadowed, spot, rect and directional volumes
// keep their existing route; the retail T5 radial texture is not assumed.
fn shared_point(light:Light)->bool {
    return light.direction_kind.w<0.5 && light.intensity.w<0.0 && !(frame.rt_shadow.y>0.5 && light.cone.w>0.5);
}
fn point_attenuation(d2:f32, r:f32, exponent:f32)->f32 {
    if exponent>0. {return pow(clamp(1.-d2/(r*r),0.,1.),exponent);}
    if exponent<0. {return pow(clamp(1.-sqrt(d2)/r,0.,1.),-exponent-1.);}
    return range_window(d2,r)/d2;
}
fn has_screen_light()->bool {return frame.planar_mode.w>0.5 && textureNumLayers(ssr_texture)>2u;}
fn light_at_pixel(xy:vec2<f32>)->vec4<f32>{
    return textureLoad(ssr_texture,vec2<i32>(xy),i32(textureNumLayers(ssr_texture))-1,0);
}
@vertex
fn vs_screen_light(@builtin(vertex_index) id:u32)->@builtin(position) vec4<f32>{
    let p=vec2<f32>(f32((id<<1u)&2u),f32(id&2u));
    return vec4<f32>(p*2.-1.,0.,1.);
}
// PPU 77c374 / post-56 FP141/142. Only for the separately scheduled
// resolve, not forward particle fog. Texture output and opacity are independent.
// Keep the core math independent of screen sampling for register-level fixtures.
fn native_post_fog(b:array<vec4<f32>,6>,z:f32,w:f32,height:f32,remote_y:f32,eye_y:f32,noise:f32)->vec4<f32>{
    let floor_eye=max(eye_y*b[3].x+b[3].y,0.);
    let base=clamp(1.-(exp(-floor_eye*floor_eye)*b[1].z+b[1].w),0.,1.);
    let scatter=b[2].rgb*noise;
    if z < 0.998046875 {
        let d=max(w*b[0].x+b[0].y,0.)*max(height*b[0].z+b[0].w,0.);
        let floor_p=max(height*b[3].x+b[3].y,0.);
        let a=max(base,max(1.-(exp2(-d*d)*b[1].x+b[1].y),
                        1.-(exp2(-1.442943454*floor_p*floor_p)*b[1].z+b[1].w)));
        return vec4<f32>(scatter*a,a);
    }
    let d=max(1000.*b[4].x+b[4].y,0.);
    let v=clamp(remote_y*b[4].z+b[4].w,0.,1.);
    let angular=1.6181640625-1./(0.6181640625+v);
    let sky_a=angular*(1.-(exp2(-d*d)*b[5].w+(1.-b[5].w)));
    return vec4<f32>(sky_a*b[5].rgb+base*scatter,sky_a+base);
}
@fragment
fn fs_reduced_scene_fog(@builtin(position) pt:vec4<f32>)->@location(0) vec4<f32> {
    let z=textureLoad(opaque_depth,vec2<i32>(pt.xy),0);
    let uv=pt.xy/vec2<f32>(textureDimensions(opaque_depth));
    let ndc=uv*vec2<f32>(2.,-2.)+vec2<f32>(-1.,1.);
    let h=frame.raster_inverse*vec4<f32>(ndc,z,1.);
    if frame.reduced_fog.y>0.5 {
        // Reconstruct an ordinary view ray at an interior depth. The native
        // far branch evaluates height at 1000 units of forward depth, not
        // at length 1000 on a normalized ray and not at the host far plane.
        let k=frame.raster_inverse*vec4<f32>(ndc,0.5,1.);
        let wp=k.xyz/k.w;
        let ray=(wp-frame.camera_pos.xyz)/max(-(frame.view*vec4<f32>(wp,1.)).z,1e-6);
        let remote_y=frame.camera_pos.y+ray.y*1000.;
        var p=wp;
        if z<0.998046875 {p=h.xyz/h.w;}
        var modulation=1.;
        if frame.fog_noise.x>0. {
            let px=clamp(uv*frame.fog_noise.yz,vec2<f32>(0.5),frame.fog_noise.yz-vec2<f32>(0.5));
            modulation+=frame.fog_noise.x*textureSampleLevel(ssr_texture,env_sampler,px/vec2<f32>(textureDimensions(ssr_texture)),i32(frame.fog_noise.w),0.).r;
        }
        return native_post_fog(frame.post_fog_bank,z,-(frame.view*vec4<f32>(p,1.)).z,p.y,remote_y,frame.camera_pos.y,modulation);
    }
    if z>=1. {return vec4<f32>(0.);}
    let f=evaluated_height_fog(h.xyz/h.w);
    return vec4<f32>(f.rgb*f.a,f.a);
}
@fragment
fn fs_screen_light(@builtin(position) clip:vec4<f32>)->@location(0) vec4<f32> {
    let xy=vec2<i32>(clip.xy);
    let z=textureLoad(opaque_depth,xy,0);
    if z>=1. {return vec4<f32>(0.,0.,0.,1.);}
    let q=frame.raster_inverse*vec4<f32>(clip.xy*frame.screen.zw*vec2<f32>(2.,-2.)+vec2<f32>(-1.,1.),z,1.);
    let world=q.xyz/q.w;
    let view_n=textureLoad(ssr_texture,xy,0,0).xyz;
    let n=(transpose(mat3x3<f32>(frame.view[0].xyz,frame.view[1].xyz,frame.view[2].xyz))*view_n);
    let norm=n/max(length(n),1e-8);
    var irradiance=vec3<f32>(0.);
    if frame.clusters.z>=0.5 {
        let cell=light_grid[cluster_of(clip.xy,-(frame.view*vec4<f32>(world,1.)).z)];
        for(var k=0u;k<cell.y;k+=1u){
            let li=lights[light_indices[cell.x+k]];
            if !shared_point(li){continue;}
            let delta=li.position_range.xyz-world;
            let r=li.position_range.w;
            let d2=max(dot(delta,delta),1e-4);
            if d2>=r*r{continue;}
            irradiance+=li.intensity.rgb * (point_attenuation(d2,r,li.cone.z)*max(dot(norm,delta*inverseSqrt(d2)),0.));
        }
    }
    var visibility=1.;
    if frame.sun_color.w>0. {
        let nl=max(dot(norm,normalize(-frame.sun_dir.xyz)),0.);
        visibility=mix(1.,sun_shadow(world,nl,clip.xy),frame.sun_color.w);
    }
    return vec4<f32>(irradiance,visibility);
}

fn local_lights(world: vec3<f32>, clip: vec2<f32>, ng: vec3<f32>, n: vec3<f32>, v: vec3<f32>, base: vec3<f32>, metallic: f32, f0: vec3<f32>, a: f32, nv: f32) -> vec3<f32> {
    if frame.clusters.z < 0.5 {
        return vec3<f32>(0.0);
    }
    let depth = -(frame.view * vec4<f32>(world, 1.0)).z;
    let cell = light_grid[cluster_of(clip, depth)];
    let use_screen_points=has_screen_light() && (material.surface.y==25. || ((material.surface.y==8. || material.surface.y==9.) && material.effect_params[0].w==1.));
    var sum=vec3<f32>(0.);
    if use_screen_points {sum=base*light_at_pixel(clip).rgb;}
    for (var k = 0u; k < cell.y; k = k + 1u) {
        let li = lights[light_indices[cell.x + k]];
        let kind = li.direction_kind.w;
        let r = li.position_range.w;
        var p = li.position_range.xyz;
        let center = world - p;
        let dc2 = dot(center, center);
        if dc2 >= r * r {
            continue;
        }
        let exponent = li.cone.z;
        if kind > 2.5 {
            // Volume lights: illuminance shaped only by the range sphere.
            var shape = range_window(dc2, r);
            if exponent > 0.0 {
                shape = pow(clamp(1.0 - dc2 / (r * r), 0.0, 1.0), exponent);
            } else if exponent < 0.0 {
                shape = pow(clamp(1.0 - sqrt(dc2) / r, 0.0, 1.0), -exponent - 1.0);
            }
            let e = li.intensity.rgb * shape;
            if kind > 3.5 {
                sum = sum + base * (1.0 - metallic) * e / PI;
            } else {
                sum = sum + brdf(n, v, -li.direction_kind.xyz, base, metallic, f0, a, nv) * e;
            }
            continue;
        }
        if kind > 1.5 {
            // Rect: closest point on the emitter, Lambertian (one-sided) emission.
            let hx = max(length(li.right.xyz), 1e-5);
            let hy = max(length(li.up.xyz), 1e-5);
            let ax = li.right.xyz / hx;
            let ay = li.up.xyz / hy;
            p = p + ax * clamp(dot(center, ax), -hx, hx) + ay * clamp(dot(center, ay), -hy, hy);
        }
        let to = p - world;
        let d2 = max(dot(to, to), 1e-4);
        let l = to * inverseSqrt(d2);
        var emit = 1.0;
        if kind > 1.5 {
            emit = max(dot(li.direction_kind.xyz, -l), 0.0);
        } else if kind > 0.5 {
            let t = clamp((dot(li.direction_kind.xyz, -l) - li.cone.x) * li.cone.y, 0.0, 1.0);
            emit = t * t;
        }
        if emit <= 0.0 {
            continue;
        }
        var atten = range_window(d2, r) / d2;
        if exponent > 0.0 {
            atten = pow(clamp(1.0 - d2 / (r * r), 0.0, 1.0), exponent);
        } else if exponent < 0.0 {
            atten = pow(clamp(1.0 - sqrt(d2) / r, 0.0, 1.0), -exponent - 1.0);
        }
        var vis = 1.0;
        if kind < 1.5 {
            if frame.rt_shadow.y > 0.5 && li.cone.w > 0.5 {
                // Ray-traced visibility of this light at this pixel (ADR 0057).
                let traced = textureLoad(ao_texture, vec2<i32>(clip), 0);
                vis = select(traced.a, traced.b, li.cone.w < 1.5);
            } else {
                vis = local_shadow(li.intensity.w, kind, world, li.position_range.xyz, ng);
            }
        }
        var lobe=brdf(n,v,l,base,metallic,f0,a,nv);
        if use_screen_points && shared_point(li) {lobe-=base*max(dot(n,l),0.);}
        sum+=lobe*li.intensity.rgb*(emit*atten*vis);
    }
    return sum;
}

fn cascade_shadow(world: vec3<f32>, nl: f32, cascade: u32) -> f32 {
    let p = frame.cascades[cascade] * vec4<f32>(world, 1.0);
    let ndc = p.xyz / p.w;
    let uv = ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    let texel = frame.env.w;
    let bias = max(0.0015 * (1.0 - nl), 0.0002) * f32(cascade + 1u);
    var sum = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            sum = sum + textureSampleCompareLevel(
                shadow_map, shadow_sampler, uv + vec2<f32>(f32(x), f32(y)) * texel, i32(cascade), ndc.z - bias);
        }
    }
    let inside = all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0)) && ndc.z <= 1.0;
    return select(1.0, sum / 9.0, inside);
}

fn vsm_pack(a: vec2<i32>) -> u32 {
    return (u32(a.x + 32768) & 0xFFFFu) | ((u32(a.y + 32768) & 0xFFFFu) << 16u);
}
// Virtual shadow map lookup (ADR 0027): finest level whose texel covers the
// pixel footprint, falling back to coarser levels for missing pages.
fn vsm_shadow(world: vec3<f32>, nl: f32) -> f32 {
    let texel0 = frame.vsm.x;
    let levels = u32(frame.vsm.y);
    let footprint = length(world - frame.camera_pos.xyz) * frame.vsm2.y;
    let first = u32(clamp(ceil(log2(max(footprint / texel0, 1e-6))), 0.0, f32(levels - 1u)));
    let lp = (frame.vsm_view * vec4<f32>(world, 1.0)).xyz;
    let depth = (-lp.z - frame.vsm.z) / (frame.vsm.w - frame.vsm.z);
    for (var l = first; l < min(first + 3u, levels); l = l + 1u) {
        let pw = texel0 * f32(1u << l) * VSM_PAGE;
        let pc = lp.xy / pw;
        let abs_page = vec2<i32>(floor(pc));
        let slot = ((abs_page % VSM_WINDOW) + VSM_WINDOW) % VSM_WINDOW;
        let e = shadow_data.pages[l * u32(VSM_WINDOW * VSM_WINDOW) + u32(slot.y * VSM_WINDOW + slot.x)];
        if e.y == 0u || e.x != vsm_pack(abs_page) {
            continue;
        }
        let phys = e.y - 1u;
        let base = vec2<f32>(VSM_PHYS_X + f32(phys % VSM_PHYS_ROW) * VSM_PAGE, f32(phys / VSM_PHYS_ROW) * VSM_PAGE);
        let local = fract(pc);
        let t = base + vec2<f32>(local.x, 1.0 - local.y) * VSM_PAGE;
        let texel_world = pw / VSM_PAGE;
        let tan_t = sqrt(max(1.0 - nl * nl, 0.0)) / max(nl, 0.1);
        let bias = texel_world * (1.5 + 2.0 * tan_t) / (frame.vsm.w - frame.vsm.z);
        var sum = 0.0;
        for (var y = -1; y <= 1; y = y + 1) {
            for (var x = -1; x <= 1; x = x + 1) {
                let q = clamp(t + vec2<f32>(f32(x), f32(y)), base + vec2<f32>(1.5), base + vec2<f32>(VSM_PAGE - 1.5));
                sum = sum + textureSampleCompareLevel(shadow_atlas, shadow_sampler, q / ATLAS_DIMS, depth - bias);
            }
        }
        return sum / 9.0;
    }
    return 1.0;
}

// Diffuse irradiance from the GI volume (ADR 0028): trilinear over valid
// probes with a backface weight. Surfaces on the volume boundary (walls,
// floors) clamp into it; the result fades to `fallback` over one cell outside.
// Octahedral direction encoding into [-1, 1]² (visibility moments).
fn sign_nz(v: vec2<f32>) -> vec2<f32> {
    return select(vec2<f32>(-1.0), vec2<f32>(1.0), v >= vec2<f32>(0.0));
}
fn oct_encode(d: vec3<f32>) -> vec2<f32> {
    let p = d.xy / (abs(d.x) + abs(d.y) + abs(d.z));
    return select(p, (1.0 - abs(p.yx)) * sign_nz(p), d.z < 0.0);
}
// Probe distance moments (mean, mean²) of octahedral texel (x, y); borders
// wrap the way the octahedron folds, so bilinear taps cross edges correctly.
const GI_VIS: u32 = 16384u;
const GI_OCT: i32 = 8;
fn gi_moments(probe: u32, xy: vec2<i32>) -> vec2<f32> {
    var x = xy.x;
    var y = xy.y;
    if x < 0 || x >= GI_OCT {
        x = clamp(x, 0, GI_OCT - 1);
        y = GI_OCT - 1 - y;
    }
    if y < 0 || y >= GI_OCT {
        y = clamp(y, 0, GI_OCT - 1);
        x = GI_OCT - 1 - x;
    }
    let k = u32(x + y * GI_OCT);
    let v = shadow_data.gi[GI_VIS + probe * 32u + k / 2u];
    return select(v.xy, v.zw, (k & 1u) == 1u);
}
// Chebyshev visibility of a point at distance r from the probe along dir.
fn gi_visibility(probe: u32, dir: vec3<f32>, r: f32) -> f32 {
    let t = (oct_encode(dir) * 0.5 + 0.5) * f32(GI_OCT) - 0.5;
    let i0 = vec2<i32>(floor(t));
    let f = t - floor(t);
    let m = mix(
        mix(gi_moments(probe, i0), gi_moments(probe, i0 + vec2<i32>(1, 0)), f.x),
        mix(gi_moments(probe, i0 + vec2<i32>(0, 1)), gi_moments(probe, i0 + vec2<i32>(1, 1)), f.x),
        f.y);
    if r <= m.x {
        return 1.0;
    }
    let variance = max(abs(m.y - m.x * m.x), 1e-4);
    let d = r - m.x;
    let c = variance / (variance + d * d);
    return max(c * c * c, 0.0);
}

fn gi_irradiance(p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    if frame.gi_extent.w < 0.5 {
        return fallback;
    }
    let ext = frame.gi_extent.xyz;
    let cnt = vec3<u32>(frame.gi_counts.xyz);
    let cells = vec3<f32>(cnt - vec3<u32>(1u));
    let cell = 2.0 * ext / cells;
    let rel0 = p - frame.gi_center.xyz;
    let outside = max(abs(rel0) - ext, vec3<f32>(0.0)) / cell;
    if any(outside >= vec3<f32>(1.0)) {
        return fallback;
    }
    let rel = clamp(rel0, -ext, ext);
    let t = (rel + ext) / (2.0 * ext) * cells;
    let b = vec3<u32>(clamp(floor(t), vec3<f32>(0.0), cells - vec3<f32>(1.0)));
    let f = t - vec3<f32>(b);
    // Visibility is tested from a point pushed off the surface toward the
    // viewer, so the surface itself does not self-occlude.
    let biased = p + (n * 0.2 + v * 0.8) * 0.3 * min(cell.x, min(cell.y, cell.z));
    var sum = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var c = 0u; c < 8u; c = c + 1u) {
        let o = vec3<u32>(c & 1u, (c >> 1u) & 1u, (c >> 2u) & 1u);
        let idx = b + o;
        let i = idx.x + cnt.x * (idx.y + cnt.y * idx.z);
        if shadow_data.gi[i * 4u + 3u].x < 0.5 {
            continue;
        }
        let tri = select(1.0 - f, f, o == vec3<u32>(1u));
        let probe = frame.gi_center.xyz - ext + vec3<f32>(idx) / cells * 2.0 * ext;
        let toward = normalize(probe - p + n * 1e-3);
        let back = (dot(toward, n) + 1.0) * 0.5;
        var w = back * back + 0.2;
        if frame.gi_counts.w > 0.5 {
            let off = biased - probe;
            let r = length(off);
            w = w * gi_visibility(i, off / max(r, 1e-4), r);
        }
        w = max(w, 1e-6);
        // Crush tiny weights so fully occluded probes stop contributing.
        if w < 0.2 {
            w = w * w * w / 0.04;
        }
        w = w * tri.x * tri.y * tri.z;
        let nn = vec4<f32>(1.0, n);
        let e = vec3<f32>(dot(shadow_data.gi[i * 4u], nn), dot(shadow_data.gi[i * 4u + 1u], nn), dot(shadow_data.gi[i * 4u + 2u], nn));
        sum = sum + max(e, vec3<f32>(0.0)) * w;
        wsum = wsum + w;
    }
    if wsum <= 1e-7 {
        return fallback;
    }
    let fade = 1.0 - max(outside.x, max(outside.y, outside.z));
    return mix(fallback, sum / wsum * frame.gi_center.w, fade);
}

// The native screen-space receive result is authoritative up close, with the
// terminal five metres blending into the input supplied by this shader family.
// Only verified programs consuming the original per-material directional
// light database use this. Generic sunlight, VFX and fog remain independent.
fn material_key_radiance() -> vec3<f32> {
    let key=frame.material_directional_radiance;
    return select(frame.sun_color.rgb*frame.sun_dir.w,key.rgb,key.w>0.5);
}

fn baked_sun_resolve(world: vec3<f32>, baked: f32, dynamic: f32) -> f32 {
    let dynamic_weight=clamp((frame.splits.w-distance(world,frame.camera_pos.xyz))/5.0,0.0,1.0);
    return mix(baked,dynamic,dynamic_weight);
}

// Cascaded sun shadows selected by view depth, blended across cascade seams.
fn sun_shadow(world: vec3<f32>, nl: f32, pixel:vec2<f32>) -> f32 {
    if frame.rt_shadow.x>0.5 {return textureLoad(ao_texture,vec2<i32>(pixel),0).g;}
    if frame.vsm2.x > 0.5 {
        return vsm_shadow(world, nl);
    }
    let depth = -(frame.view * vec4<f32>(world, 1.0)).z;
    if depth > frame.splits.w {
        return 1.0;
    }
    var c = 0u;
    for (var i = 0u; i < CASCADES - 1u; i = i + 1u) {
        if depth > frame.splits[i] {
            c = i + 1u;
        }
    }
    let s = cascade_shadow(world, nl, c);
    let end = frame.splits[c];
    let blend = clamp((end - depth) / (end * 0.1), 0.0, 1.0);
    if c < CASCADES - 1u && blend < 1.0 {
        return mix(cascade_shadow(world, nl, c + 1u), s, blend);
    }
    return s;
}

// Box-projected reflection captures (ADR 0024): weights fade in over the
// blend distance inside each box; uncovered weight keeps `fallback`.
fn probe_specular(p: vec3<f32>, r: vec3<f32>, roughness: f32, fallback: vec3<f32>) -> vec3<f32> {
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var k = 0u; k < 8u; k = k + 1u) {
        let a = frame.probes[3u * k];
        let b = frame.probes[3u * k + 1u];
        let parallax = frame.probes[3u * k + 2u].x > 0.5;
        let rel = p - a.xyz;
        let inside = b.xyz - abs(rel);
        if any(inside <= vec3<f32>(0.0)) {
            continue;
        }
        let w = clamp(min(inside.x, min(inside.y, inside.z)) / max(b.w, 1e-4), 0.0, 1.0);
        let rr = select(r, vec3<f32>(1e-6), abs(r) < vec3<f32>(1e-6));
        let far = max((b.xyz - rel) / rr, (-b.xyz - rel) / rr);
        let dir = select(r, normalize(rel + r * min(far.x, min(far.y, far.z))), parallax);
        let uv = vec2<f32>(atan2(dir.z, dir.x) / (2.0 * PI) + 0.5, acos(clamp(dir.y, -1.0, 1.0)) / PI);
        acc = acc + textureSampleLevel(probe_maps, env_sampler, uv, k, roughness * frame.env.z).rgb * a.w * w;
        wsum = wsum + w;
    }
    if wsum >= 1.0 {
        return acc / wsum;
    }
    return acc + fallback * (1.0 - wsum);
}

// Irradiance capture output (ADR 0028): radiance and the hit distance,
// negative for back faces, which contribute no light and mark probes that
// sit inside geometry.
fn gi_capture(color: vec3<f32>, world: vec3<f32>, front: bool) -> vec4<f32> {
    let d = max(length(world - frame.camera_pos.xyz), 1e-3);
    return vec4<f32>(select(vec3<f32>(0.0), color, front), select(-d, d, front));
}

// Exact sRGB transfer, for toon materials that shade display-referred values.
fn toon_encode(c: vec3<f32>) -> vec3<f32> {
    let x = max(c, vec3<f32>(0.0));
    return select(1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3<f32>(0.0031308));
}
fn toon_decode(c: vec3<f32>) -> vec3<f32> {
    let x = max(c, vec3<f32>(0.0));
    return select(pow((x + 0.055) / 1.055, vec3<f32>(2.4)), x / 12.92, x <= vec3<f32>(0.04045));
}
// Rows of the 256x3 toon lookup texture (material slot 1).
fn toon_lookup(row: f32, u: f32) -> vec4<f32> {
    return textureSampleLevel(t_mr, s_material, vec2<f32>(clamp(u, 0.0, 1.0), (row + 0.5) / 3.0), 0.0);
}
// The toon key light (display-referred colour × intensity), bounded per
// channel by the material's light limit (params.y) when positive.
fn toon_light() -> vec3<f32> {
    let light = toon_encode(frame.toon_color.rgb) * frame.toon_dir.w;
    if material.params.y > 0.0 {
        return min(light, vec3<f32>(material.params.y));
    }
    return light;
}
// Shadow tone of a linear base colour (ToonShading shade_from_base): hue
// kept, saturation sqrt(S)·min(10·sqrt(V), 1), value 0.5·sqrt(V) + 0.5.
fn toon_base_shade(c: vec3<f32>) -> vec3<f32> {
    let v = max(max(c.r, c.g), c.b);
    let d = v - min(min(c.r, c.g), c.b);
    var h = 0.0;
    if d > 1e-6 {
        if v == c.r {
            h = (c.g - c.b) / d;
        } else if v == c.g {
            h = 2.0 + (c.b - c.r) / d;
        } else {
            h = 4.0 + (c.r - c.g) / d;
        }
        h = fract(h / 6.0 + 1.0);
    }
    let s = d / (v + 1e-10);
    let s2 = min(sqrt(s), 1.0) * min(sqrt(v) * 10.0, 1.0);
    let v2 = sqrt(v) * 0.5 + 0.5;
    let hue = clamp(abs(fract(vec3<f32>(h) + vec3<f32>(1.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0) - 1.0, vec3<f32>(0.0), vec3<f32>(1.0));
    return ((hue - 1.0) * s2 + 1.0) * v2;
}
// HSV saturation × 1.5 of a linear colour (the AL ambient tone).
fn toon_ambient_tone(c: vec3<f32>) -> vec3<f32> {
    let v = max(max(c.r, c.g), c.b);
    let d = v - min(min(c.r, c.g), c.b);
    if d <= 1e-6 {
        return c;
    }
    var h = 0.0;
    if v == c.r {
        h = (c.g - c.b) / d;
    } else if v == c.g {
        h = 2.0 + (c.b - c.r) / d;
    } else {
        h = 4.0 + (c.r - c.g) / d;
    }
    h = fract(h / 6.0 + 1.0);
    let s = d / (v + 1e-10) * 1.5;
    let hue = clamp(abs(fract(vec3<f32>(h) + vec3<f32>(1.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0) - 1.0, vec3<f32>(0.0), vec3<f32>(1.0));
    return ((hue - 1.0) * s + 1.0) * v;
}
// ShaderEffect::BlockNoise: Ashima 2D simplex noise of screen blocks.
fn sn_mod289(x: vec3<f32>) -> vec3<f32> {
    return x - floor(x * (1.0 / 289.0)) * 289.0;
}
fn sn_permute(x: vec3<f32>) -> vec3<f32> {
    return sn_mod289(((x * 34.0) + 1.0) * x);
}
fn simplex2(v: vec2<f32>) -> f32 {
    let c = vec4<f32>(0.211324865405187, 0.366025403784439, -0.577350269189626, 0.024390243902439);
    var i = floor(v + dot(v, c.yy));
    let x0 = v - i + dot(i, c.xx);
    let i1 = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), x0.x > x0.y);
    var x12 = x0.xyxy + c.xxzz;
    x12 = vec4<f32>(x12.xy - i1, x12.zw);
    i = i - floor(i * (1.0 / 289.0)) * 289.0;
    let p = sn_permute(sn_permute(i.y + vec3<f32>(0.0, i1.y, 1.0)) + i.x + vec3<f32>(0.0, i1.x, 1.0));
    var m = max(vec3<f32>(0.5) - vec3<f32>(dot(x0, x0), dot(x12.xy, x12.xy), dot(x12.zw, x12.zw)), vec3<f32>(0.0));
    m = m * m;
    m = m * m;
    let x = 2.0 * fract(p * c.www) - 1.0;
    let h = abs(x) - 0.5;
    let ox = floor(x + 0.5);
    let a0 = x - ox;
    m = m * (1.79284291400159 - 0.85373472095314 * (a0 * a0 + h * h));
    let g = vec3<f32>(a0.x * x0.x + h.x * x0.y, a0.y * x12.x + h.y * x12.y, a0.z * x12.z + h.z * x12.w);
    return 130.0 * dot(m, g);
}
fn block_noise_color(frag: vec2<f32>) -> vec3<f32> {
    let p = material.effect_params;
    let pixel = vec2<f32>(frag.x, frame.screen.y - frag.y);
    var v = (pixel * 0.01 + vec2<f32>(10.0, 0.0)) * p[0].x;
    v = floor(v + floor(frame.misc.z * p[0].y) * 3.0);
    let t = fract(simplex2(v) * 0.5 + 0.5);
    let c = mix(p[1].rgb, p[2].rgb, t);
    return mix(c, vec3<f32>(0.789393), p[0].z);
}
fn toon_outline_color() -> vec4<f32> {
    return material.emissive;
}
fn toon_table(c: vec3<f32>) -> vec3<f32> {
    if material.effect_params[2].w > 0.5 {
        return toon_lookup(2.0, c.r * 0.9951).rgb;
    }
    return c;
}

// Outline colour: ramp(n·l) · outline colour · light · 2 + ambient · 2
// (display-referred, like the toon surface).
@fragment
fn fs_outline(i: VertexOut) -> @location(0) vec4<f32> {
    if object.uv.w > 0.0 && !bayer_visible(1.0 - object.uv.w, vec2<u32>(vec2<f32>(i.clip.x, frame.screen.y - i.clip.y))) { discard; }
    let n = normalize(i.normal);
    let l = normalize(-frame.toon_dir.xyz);
    let ramp = toon_lookup(0.0, dot(n, l) * 0.495 + 0.5).rgb;
    let light = toon_light();
    let ambient = toon_encode(sh_irradiance(n) * frame.env.x / PI);
    let p = material.effect_params;
    if material.raster.y > 0.5 {
        let edge = textureSample(t_normal, s_material, material_uv(i.uv)).rgb;
        let edge_ramp = toon_lookup(2.0, dot(n, l) * 0.495 + 0.5).rgb;
        var attenuation = 1.0;
        if frame.sun_color.w > 0.0 {
            attenuation = mix(1.0, sun_shadow(i.world, max(dot(n, normalize(-frame.sun_dir.xyz)), 0.0), i.clip.xy), frame.sun_color.w);
        }
        return vec4<f32>(toon_decode(edge * edge_ramp * light * (2.0 * attenuation)), attenuation);
    }
    var c = ramp * toon_outline_color().rgb * light * 2.0 + ambient * 2.0;
    if p[3].z > 0.5 {
        // Ramp-shaded (Unity) toon: the outline is shaded like the surface.
        c = toon_outline_color().rgb * (ramp * light + ambient * p[3].w);
    }
    return vec4<f32>(toon_decode(c), 1.0);
}

// Optional raw-HDR draw readback: normal production leaves mode zero.
// Factors are (N.L, shadow visibility, ambient occlusion). Owner/fog is
// (material shader index, fog opacity, front face). Preserve input alpha.
fn surface_probe(albedo:vec3<f32>, factors:vec3<f32>, key:vec3<f32>, indirect:vec3<f32>,
                 direct_result:vec3<f32>, total:vec3<f32>, fog:f32, n:vec3<f32>, front:bool, a:f32,point:vec3<f32>) -> vec4<f32> {
    let mode=u32(frame.planar_mode.z);
    var v=albedo;
    switch mode {
        case 2u:{v=factors;} case 3u:{v=key;} case 4u:{v=indirect;}
        case 5u:{v=direct_result;} case 6u:{v=total;}
        case 7u:{v=vec3<f32>(material.surface.y,fog,select(0.,1.,front));}
        case 8u:{v=n*0.5+0.5;} case 9u:{v=vec3<f32>(0.);}
        case 10u:{v=point;} case 11u:{v=vec3<f32>(material.surface.y,material.effect_params[0].z,select(0.,1.,front));} default:{}
    }
    return vec4<f32>(v,a);
}
@fragment
fn fs_main(i: VertexOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if raster_culled(front) { discard; }
    if frame.planar_mode.y > 0.5 && dot(frame.planar_clip,vec4<f32>(i.world,1.0))<0.0 {discard;}
    if material.surface.y == 20.0 {
        if frame.planar_mode.x < 0.5 {discard;}
        let q=frame.planar_vp*vec4<f32>(i.world,1.0);
        if q.w<=0.0 {discard;}
        let uv=q.xy/q.w*vec2<f32>(0.5,-0.5)+vec2<f32>(0.5);
        if any(uv<vec2<f32>(0.0)) || any(uv>vec2<f32>(1.0)) {discard;}
        let f=material.effect_params[0];let ends=material.effect_params[1].xy;
        let ndv=abs(dot(normalize(i.normal),normalize(frame.camera_pos.xyz-i.world)));
        let t=pow(clamp((ndv-f.z)/(f.w-f.z),0.0,1.0),f.y);
        let reflectance=mix(ends.y,ends.x,t);
        let reflected=textureSampleLevel(ssr_texture,s_material,uv,2,0.0).rgb;
        return vec4<f32>(reflected*f.x,clamp(reflectance,0.0,1.0));
    }
    // Sample everything first: derivatives stay in uniform control flow.
    if object.uv.w > 0.0 && !bayer_visible(1.0 - object.uv.w, vec2<u32>(vec2<f32>(i.clip.x, frame.screen.y - i.clip.y))) { discard; }
    let uv=material_uv(i.uv);
    let sampled_tn=decode_normal(textureSample(t_normal,s_material,uv));
    var surface=sample_surface(uv,i.world,i.normal,frame.camera_pos.xyz,frame.misc.z);
    // Vertex layer blend (effect 7): the emissive slot holds the second
    // layer, mixed in by 1 − aux.x; the slot then contributes no emission.
    let layer_b = textureSample(t_emissive, s_material, uv);
    if material.surface.y == 12.0 {
        surface.color = surface.color * i.aux;
    }
    if material.surface.y == 7.0 {
        let w = clamp(i.aux.x, 0.0, 1.0);
        surface.color = vec4<f32>(mix(layer_b.rgb * material.base_color.rgb, surface.color.rgb, w), surface.color.a);
        surface.emission = vec3<f32>(0.0);
    }
    // Slope layers (effect 9, or 8 with a tint): the emissive-slot texture
    // × tint on upward-facing surfaces, the base on walls. Height-mask
    // layers (effect 8, mode 2): the base where the occlusion-slot mask's
    // green channel rises above the vertex mask (`_AUX` w).
    let dual_blinn = material.surface.y == 11.0;
    let mask_layer = (material.surface.y == 8.0 && material.effect_params[1].w > 1.5) || dual_blinn;
    let painted_mask = mask_layer && !dual_blinn && material.effect_params[3].w > 0.0;
    let mask_scale=select(1.0,material.effect_params[3].w,painted_mask);
    let layer_mask = textureSample(t_occlusion, s_material, uv*mask_scale).g;
    var layer_weight = 1.0;
    if material.surface.y == 9.0 || (material.surface.y == 8.0 && material.effect_params[1].w > 0.5) || dual_blinn {
        var w = clamp(1.0 - normalize(i.normal).y, 0.0, 1.0);
        if mask_layer {
            let soft = max(select(material.effect_params[2].x, material.effect_params[0].y, dual_blinn), 1e-4);
            // Dual-Blinn FP +0x270 multiplies vertexMask × softness with
            // RSX result scale=1 (×2); +0x2b0..0x3b0 form the final weight.
            // Other height programs have their own input curve.
            let mask_slope = 1.0 + select(soft, 2.0 * soft, dual_blinn);
            w = clamp((layer_mask - mask_slope * i.aux.w + 2.0 * soft) / (2.0 * soft), 0.0, 1.0);
        }
        let authored_slope = (material.surface.y == 8.0 || material.surface.y == 9.0) && material.effect_params[1].w == 1.0 && material.effect_params[2].w >= 1.0;
        var tint = select(material.effect_params[1].rgb, vec3<f32>(1.0), dual_blinn);
        var top = layer_b.rgb * tint * material.base_color.rgb;
        if authored_slope {
            let limits=material.effect_params[3];
            let normal=normalize(i.normal);
            // Native 0x490: saturated rock fraction; world-facing normals
            // beyond the outer threshold receive only the computed top colour.
            w=clamp((normal.y-limits.y)/(limits.x-limits.y),0.,1.);
            let key=clamp((dot(normal,normalize(-frame.sun_dir.xyz))-limits.z)/(limits.w-limits.z),0.,1.);
            // Native FP 0x190/0x210 -> 0x320/0x460 -> MADs 0x440/0x470.
            // Shaded normal from the same material tangent frame, before fog/light.
            let tangent=normalize(i.tangent.xyz-normal*dot(normal,i.tangent.xyz));
            let mapped=mat3x3<f32>(tangent,cross(normal,tangent)*i.tangent.w,normal)*vec3<f32>(sampled_tn.xy*material.params.z,sampled_tn.z);
            let ndv=dot(normalize(mapped),normalize(frame.camera_pos.xyz-i.world));
            let ramp=clamp(frame.snow_angles.xz*ndv+frame.snow_angles.yw,vec2<f32>(0.),vec2<f32>(1.));
            top=(mix(material.effect_params[2].rgb,tint,key)+(material.effect_params[2].w-1.0)*(frame.snow_rim.rgb*ramp.x+frame.snow_scatter.rgb*ramp.y))*material.base_color.rgb;
        }
        layer_weight = w;
        let paint = select(vec3<f32>(1.0),mix(vec3<f32>(1.0),material.effect_params[3].rgb,w),painted_mask);
        surface.color = vec4<f32>(mix(top, surface.color.rgb, w)*paint, surface.color.a);
        surface.emission = vec3<f32>(0.0);
    }
    var base=surface.color;
    if material.indirect.y>0.5 {
        base=vec4<f32>(base.rgb*mix(1.0,material.indirect.z,drawable_mask(i.uv)),base.a);
    }

    let lm_uv = i.aux.xy * material.effect_params[0].xy + material.effect_params[0].zw;
    let lm_dx = dpdx(lm_uv);
    let lm_dy = dpdy(lm_uv);
    if material.surface.y == 10.0 {
        if (material.alpha.x == 1.0 && base.a < material.alpha.y) || base.a < material.raster.z { discard; }
        let baked = textureSampleGrad(t_emissive, s_material, lm_uv, lm_dx, lm_dy).rgb;
        var attenuation = 1.0;
        if frame.sun_color.w > 0.0 {
            let nl = max(dot(normalize(i.normal), normalize(-frame.sun_dir.xyz)), 0.0);
            attenuation = mix(1.0, sun_shadow(i.world, nl, i.clip.xy), frame.sun_color.w);
        }
        let key = frame.sun_color.rgb * frame.sun_dir.w;
        let color = mix(material.effect_params[1].rgb, base.rgb * baked, attenuation) * key;
        let fog = height_fog(i.world);
        return vec4<f32>(mix(color, fog.rgb, fog.a), 1.0);
    }
    let tn=sampled_tn;
    let specular_color = textureSample(t_specular, s_material, uv).rgb * material.surface.w;
    let occ_sample = textureSample(t_occlusion, s_material, uv);
    let occ_tex = select(occ_sample.r, 1.0, material.surface.y == 6.0 || mask_layer);
    // Toon: raw base, shadow (slot 3) and highlight (slot 6) samples.
    var toon_base = textureSample(t_base, s_material, uv);
    let toon_blend = textureSample(t_emissive, s_material, uv);
    if material.alpha.z > 1.5 && material.params.w > 0.5 {
        toon_base = mix(toon_base, toon_blend, clamp(object.uv.z, 0.0, 1.0));
    }
    // Liquid layer: per-region coverage min(max(sat(l - 1)·A, l·B), region).
    // (Blobs bound in the opacity slot, regions in the highlight slot.)
    let liquid_blob = textureSample(t_opacity, s_material, uv * material.liquid_tiling.xy + material.liquid_tiling.zw).rg;
    let liquid_region = textureSample(t_specular, s_material, uv);
    if material.alpha.z > 1.5 && material.liquid_color.a > 0.5 {
        let l = object.liquid;
        let cover = min(max(clamp(l - 1.0, vec4<f32>(0.0), vec4<f32>(1.0)) * liquid_blob.r, l * liquid_blob.g), liquid_region);
        let c = clamp(cover.r + cover.g + cover.b + cover.a, 0.0, 1.0);
        toon_base = vec4<f32>(mix(toon_base.rgb, material.liquid_color.rgb, c), toon_base.a);
    }
    let toon_hi = textureSample(t_specular, s_material, uv);
    var alpha=select(1.0,clamp(base.a,0.0,1.0),material.alpha.x>=2.0);
    if material.line_params[0].x == 2.0 {
        let cloth = cloth_coverage(uv, frame.camera_pos.xyz, object.model[3].xyz, vec2<u32>(vec2<f32>(i.clip.x, frame.screen.y - i.clip.y)));
        if cloth.x < cloth.y { discard; }
        alpha = select(1.0,cloth.x,material.alpha.x >= 2.0);
    } else if (material.alpha.x == 1.0 && base.a < material.alpha.y) || base.a < material.raster.z {
        discard;
    }


    if material.alpha.x>=2.0 && material.surface.x>0.0 {
        let depth=textureLoad(opaque_depth,vec2<i32>(i.clip.xy),0);
        let uv_depth=i.clip.xy*frame.screen.zw;
        let ndc=vec4<f32>(uv_depth*vec2<f32>(2.0,-2.0)+vec2<f32>(-1.0,1.0),depth,1.0);
        let p=frame.inv_view_proj*ndc;
        let opaque_view=-(frame.view*vec4<f32>(p.xyz/p.w,1.0)).z;
        let fragment_view=-(frame.view*vec4<f32>(i.world,1.0)).z;
        alpha=alpha*clamp((opaque_view-fragment_view)/material.surface.x,0.0,1.0);
    }
    let emissive=surface.emission;
    // Optional opaque-pass picking after alpha cutouts and LOD discard; raw
    // byte lanes are exactly representable in RGBA16F readback.
    if frame.planar_mode.z==12.0 {
        let id=object.draw_probe.x;
        return vec4<f32>(f32(id&255u),f32((id>>8u)&255u),f32((id>>16u)&255u),1.);
    }
    // alpha.z: 0 lit, 1 unlit, 2 toon.
    if material.alpha.z>0.5 && material.alpha.z<1.5 {
        var color=base.rgb+emissive;
        if material.surface.y == 13.0 {
            // View-space normal packed to RGB (effect 13); display-referred
            // values are pre-decoded so the sRGB view writes them as they are.
            let vn = normalize((frame.view * vec4<f32>(normalize(i.normal), 0.0)).xyz);
            var packed = vn * 0.5 + vec3<f32>(0.5);
            if material.effect_params[0].x > 0.5 {
                packed = select(pow((packed + 0.055) / 1.055, vec3<f32>(2.4)), packed / 12.92, packed <= vec3<f32>(0.04045));
            }
            color = packed;
        }
        if material.surface.y == 5.0 {
            let pixel = vec2<u32>(vec2<f32>(i.clip.x, frame.screen.y - i.clip.y));
            if !shell_visible(front, pixel, toon_base.a) { discard; }
            let n = normalize(i.normal);
            let nl = dot(n, normalize(-frame.toon_dir.xyz));
            var attenuation = 1.0;
            if frame.sun_color.w > 0.0 {
                attenuation = mix(1.0, sun_shadow(i.world, max(nl, 0.0), i.clip.xy), frame.sun_color.w);
            }
            let t = clamp(0.33 * nl + 0.1, 0.0, 1.0) * attenuation;
            let line = material.base_color.rgb;
            let y = dot(line, vec3<f32>(0.212673, 0.715152, 0.072175));
            let saturated = y + 1.2 * (line - y);
            let k = 1.5 * t * clamp(dot(line, vec3<f32>(0.340136)) + 0.5, 0.0, 1.0);
            let key = clamp(frame.toon_color.rgb * frame.toon_dir.w, vec3<f32>(0.0), vec3<f32>(1.0));
            let lit = clamp(mix(line, saturated, t) + k * key, vec3<f32>(0.0), vec3<f32>(1.0));
            let fog = height_fog(i.world);
            color = mix(lit, fog.rgb, fog.a);
        } else if material.surface.y == 4.0 {
            color = block_noise_color(i.clip.xy);
        }
        if frame.misc.w > 0.5 {
            return gi_capture(color, i.world, front);
        }
        let shown = untonemap(color);
        return vec4<f32>(select(shown,shown*alpha,material.alpha.x>=4.0),alpha);
    }
    if material.alpha.z > 1.5 {
        let p = material.effect_params;
        var tn_toon = normalize(i.normal);
        if !front {
            tn_toon = -tn_toon;
        }
        let tv = normalize(frame.camera_pos.xyz - i.world);
        let tl = normalize(-frame.toon_dir.xyz);
        let tex = toon_table(toon_encode(toon_base.rgb));
        let rim = clamp(pow(max(1.0 - clamp(dot(tv, tn_toon), 0.0, 1.0) + p[1].w, 0.0), p[0].w), 0.0, 1.0);
        let c = tex * material.base_color.rgb + rim * p[0].rgb;
        let u = dot(tn_toon, tl) * 0.4951 + 0.5;
        var ramp = toon_table(toon_lookup(0.0, u).rgb);
        var shadow_end = toon_table(toon_lookup(0.0, 0.0).rgb);
        var cast_light = 1.0;
        if frame.sun_color.w > 0.0 {
            cast_light = mix(1.0, sun_shadow(i.world, max(dot(tn_toon, normalize(-frame.sun_dir.xyz)), 0.0), i.clip.xy), frame.sun_color.w);
        }
        var light = toon_light();
        if material.params.x > 0.5 && material.toon_light.a > 0.0 {
            // AL skin light model (ToonShading::shadow_light).
            let lin = toon_decode(tex);
            var shade = toon_base_shade(lin);
            if material.toon_shade.a > 1.5 {
                shade = material.toon_shade.rgb;
            } else if material.toon_shade.a > 0.5 {
                let v = max(max(lin.r, lin.g), lin.b);
                let sat = (v - min(min(lin.r, lin.g), lin.b)) / (v + 1e-10);
                let k = max(min(sqrt(sat), 1.0) * min(v * 10.0, 1.0), 1.0 - v);
                shade = mix(vec3<f32>(0.450842, 0.60609, 1.0), lin, k);
            } else if material.toon.a > 0.0 {
                let bent = normalize(tn_toon - vec3<f32>(0.0, 0.25, 0.0));
                let sun = toon_encode(frame.toon_color.rgb) * frame.toon_dir.w;
                let k = 0.7 - 0.2 * (clamp(dot(sun, vec3<f32>(0.299, 0.587, 0.114)), 1.0, 3.0) - 1.0);
                let f = min(pow(max(1.0 - dot(bent, tv), 1e-4), 1.8), 1.0) * k * material.toon.a;
                shade = mix(shade, material.toon.rgb, f);
            }
            let nl = dot(tn_toon, tl);
            let key = frame.toon_color.rgb * frame.toon_dir.w;
            let lw = vec3<f32>(0.212673, 0.715152, 0.072175);
            let sh = max(sh_irradiance(tn_toon) * frame.env.x / PI, vec3<f32>(0.0));
            let ambient_tone = toon_ambient_tone(clamp(sh, vec3<f32>(0.0), vec3<f32>(1.0)) * 0.7 + 0.3);
            let lf = 0.7 - 0.2 * (clamp(dot(key, lw), 1.0, 3.0) - 1.0);
            let w = lf * 0.375 * (1.0 + clamp(nl, 0.0, 1.0));
            let mixed = mix(ambient_tone, shade, w);
            let sums = clamp(log2(max(key, vec3<f32>(1e-9))) * 0.30103, vec3<f32>(0.0), vec3<f32>(3.0)) + clamp(key, vec3<f32>(0.0), vec3<f32>(1.0));
            let s = sums.r + sums.g + sums.b;
            let fl = min(1.0 - (min(s, 4.0) - 1.0) / 6.0, 1.0);
            let kk = 1.1 + 0.9 * clamp((s - 1.0) / 3.0, 0.0, 1.0);
            let fm = fl * mixed;
            let lum = dot(fm, lw);
            let graded = lum + kk * (fm - lum);
            let tone = mix(graded, material.shadow_tone_override.rgb, material.shadow_tone_override.a);
            let lit = mix(toon_lookup(0.0, 0.0).r, toon_lookup(0.0, u).r, cast_light);
            let unlit = mix(material.toon_light.rgb, sh, clamp((dot(key, vec3<f32>(1.0 / 3.0)) - 1.0) * 0.5, 0.0, 1.0));
            let kc = min(key, vec3<f32>(1.0));
            let key_side = max(kc, kc * 0.8 + 0.2);
            let lc = mix(unlit, key_side, max(cast_light, 0.5) * clamp((nl + 0.8) * 0.625, 0.0, 1.0));
            ramp = toon_encode(lin * mix(tone, vec3<f32>(1.0), lit) * lc) / max(tex, vec3<f32>(1e-4));
            shadow_end = ramp;
            light = vec3<f32>(1.0);
        } else if material.params.x > 0.5 {
            // The tone multiplies the base in linear space; as a
            // display-referred ramp factor of the base.
            let lin = toon_decode(tex);
            var shade = toon_base_shade(lin);
            if material.toon.a > 0.0 {
                let bent = normalize(tn_toon - vec3<f32>(0.0, 0.25, 0.0));
                let sun = toon_encode(frame.toon_color.rgb) * frame.toon_dir.w;
                let k = 0.7 - 0.2 * (clamp(dot(sun, vec3<f32>(0.299, 0.587, 0.114)), 1.0, 3.0) - 1.0);
                let f = min(pow(max(1.0 - dot(bent, tv), 1e-4), 1.8), 1.0) * k * material.toon.a;
                shade = mix(shade, material.toon.rgb, f);
            }
            let inv = 1.0 / max(tex, vec3<f32>(1e-4));
            ramp = toon_encode(lin * mix(shade, vec3<f32>(1.0), toon_lookup(0.0, u).r)) * inv;
            shadow_end = toon_encode(lin * mix(shade, vec3<f32>(1.0), toon_lookup(0.0, 0.0).r)) * inv;
        }
        let rate = toon_lookup(1.0, u).r;
        let shadow_layer = toon_table(occ_sample.rgb);
        let a = occ_sample.a * (1.0 - rate);
        var m = mix(c, shadow_layer, a);
        let nh = max(dot(tn_toon, normalize(tl + tv)), 0.0);
        if p[3].x > 0.5 {
            m = m + toon_table(toon_hi.rgb) * toon_hi.a * pow(nh, p[2].z) * p[2].y;
        }
        if p[3].z > 0.5 {
            ramp = mix(shadow_end, ramp, cast_light);
        } else {
            m = mix(p[1].rgb, m, cast_light);
        }
        let ambient = toon_encode(sh_irradiance(tn_toon) * frame.env.x / PI);
        let shaded = m * ramp * light + vec3<f32>(pow(nh, 48.0) * p[2].x) + c * ambient * p[3].w;
        let fog_t = height_fog(i.world);
        var line_surface = toon_decode(shaded);
        if material.line_color.a >= 0.0 {
            let mask = textureSample(t_normal, s_material, uv);
            let line = material.line_params[0];
            if line.x == 1.0 {
                let nose = material.line_params[1];
                line_surface = mix(line_surface, nose.rgb, mask.r * nose.a);
                let view = normalize(tv + vec3<f32>(0.0, 0.36, 0.03));
                let rim = clamp(0.75 - 0.75 * dot(view, tn_toon), 0.0, 1.0) * material.toon.a * (1.0 - mask.a);
                let line_base = toon_base.rgb * mix(vec3<f32>(1.0), material.toon.rgb, rim);
                line_surface = mix(line_surface, mix(line_base, material.line_color.rgb, material.line_color.a), max(mask.g, mask.b));
            } else if line.x == 2.0 {
                let tint = mix(line_surface, material.line_color.rgb, material.line_color.a);
                let edge = clamp(4.0 * mask.r * line.y, 0.0, 1.0) * line.z;
                let source_alpha = textureSampleBias(t_base, s_material, uv, line.w).a;
                line_surface = mix(line_surface, tint, (1.0 - source_alpha) * edge);
                line_surface = mix(line_surface, mask.g * tint, mask.g);
            } else {
                let line_tint = clamp(mix(line_surface, material.line_color.rgb, material.line_color.a), vec3<f32>(0.0), vec3<f32>(0.95));
                line_surface = mix(line_surface, line_tint, select(0.0, mask.g, mask.r > 0.0));
            }
        }
        let color = mix(line_surface, fog_t.rgb, fog_t.a);
        if frame.misc.w > 0.5 {
            return gi_capture(color, i.world, front);
        }
        let shown = untonemap(color);
        return vec4<f32>(select(shown, shown * alpha, material.alpha.x >= 4.0), alpha);
    }
    let roughness = surface.roughness;
    let metallic = surface.metallic;
    var ng = normalize(i.normal);
    if !front && !dual_blinn {
        ng = -ng;
    }
    let t = normalize(i.tangent.xyz - ng * dot(ng, i.tangent.xyz));
    let b = cross(ng, t) * i.tangent.w;
    var n = normalize(mat3x3<f32>(t, b, ng) * vec3<f32>(tn.xy * material.params.z, tn.z));
    if dual_blinn || (material.surface.y==25. && material.effect_params[0].x>0.) {
        // Native normal prepass FP35 (0x10..0x180): T and N normalised
        // independently, not Gram-Schmidt. The signed cross order was
        // converted on import. Preserve the *unnormalised* result until
        // FP34's T12 length check (0x160..0x1e0), or steep normal-map
        // slopes on nonorthogonal source frames lose the geometric fallback.
        var mapped=vec3<f32>(0.);
        let layers=textureNumLayers(ssr_texture);
        if layers>2u {
            let xy=vec2<i32>(i.clip.xy);
            // 1x view-space RGBA16F prepass, shared with lighting/SSAO.
            // It stores FP35's length, so recover world space by a rigid rotation.
            if textureLoad(opaque_depth,xy,0)<1.0 {
                let nv=textureLoad(ssr_texture,xy,i32(layers)-1-i32(frame.planar_mode.w),0).xyz;
                mapped=transpose(mat3x3<f32>(frame.view[0].xyz,frame.view[1].xyz,frame.view[2].xyz))*nv;
            }
        } else {
            // Probe/planar capture has its own camera, not the main-view prepass.
            mapped=layered_prepass_normal(ng,i.tangent,tn);
        }
        n = ng;
        if dot(mapped,mapped) >= 0.89990234375 { n = normalize(mapped); }
    }
    if material.surface.y == 19.0 {
        // Original actor-frost FP: 0xaf0 samples TEX0.zw (parka) or TEX0.xy (injured shirt), 0xb50..0xc90
        // derives the snow/base weight, 0x5a0..0x620 mixes the two diffuse colors.
        // The host lights that diffuse lobe; the original sparkle and secondary
        // normal passes are intentionally not smuggled in as an ambient tint.
        let p = material.effect_params;
        let mask = drawable_mask(i.aux.xy);
        if mask > 0.0 {
            let slope = length(tn.xy * material.params.z) + mask * p[0].z * (layer_mask - 0.5);
            let dry = clamp((slope - p[0].y) / (mask * (p[0].x - p[0].y)), 0.0, 1.0);
            let coverage = (1.0-dry) * clamp(min(mask,5.0*mask-0.2),0.0,1.0);
            let lit = clamp((max(dot(n,normalize(-frame.sun_dir.xyz)),0.0)-p[2].w)/(p[3].x-p[2].w),0.0,1.0);
            let frost = mix(p[2].rgb,p[1].rgb,lit) * p[1].w;
            base = vec4<f32>(mix(base.rgb,frost,coverage),base.a);
        }
    }
    n = projected_detail_normal(i.world, n, frame.camera_pos.xyz);
    if material.surface.y == 18.0 {
        let p=material.effect_params;
        // Signed green noise shifts the two longitudinal tangents against
        // the normal. V is the strand axis on the cast cards. Meshes lacking
        // authored tangents currently supply the UV-derived basis.
        let shift=(textureSample(t_specular,s_material,uv*p[3].x).g-0.5)*p[3].y;
        strand_one=normalize(b+n*(shift+p[2].x)); strand_two=normalize(b+n*(shift+p[2].y));
        let gray=dot(toon_base.rgb,vec3<f32>(1.0/3.0));
        strand_albedo=mix(vec3<f32>(gray),toon_base.rgb,p[3].w);
    }
    var eye_gate = 1.0;
    if material.surface.y == 15.0 {
        // The native alpha is a corneal height, not cutout coverage.
        let q = uv - vec2<f32>(0.5);
        let height = clamp(0.03 - dot(q, q), 0.0, 1.0) * 4.5989;
        let veye = normalize(frame.camera_pos.xyz - i.world);
        let eye_uv = uv - height * vec2<f32>(dot(t, veye), dot(b, veye));
        let pupil = material.effect_params[1].x;
        let iris_uv = vec2<f32>(0.5) + (eye_uv - vec2<f32>(0.5)) * (1.0 - 10.0 * height * pupil);
        let iris = textureSample(t_base, s_material, iris_uv).rgb;
        base = vec4<f32>(iris * material.base_color.rgb * material.effect_params[0].w, base.a);
        n = normalize(ng + (t * q.x + b * q.y) * (1.25 * toon_base.a));
        eye_gate = 0.3999 + 0.6001 * clamp(height * 100.0, 0.0, 1.0);
    }
    if material.surface.y == 24.0 {
        // The native forward path reads the geometry normal (no normal map),
        // reflection T2 (+0x290), albedo T1 and the linear mask T3.g (+0x2e0).
        let n0=normalize(i.normal);let l0=normalize(-frame.sun_dir.xyz);
        let vf=normalize(frame.camera_pos.xyz-i.world);let nl0=clamp(dot(n0,l0),0.,1.);
        let ao0=select(1.,mix(1.,textureLoad(ao_texture,vec2<i32>(i.clip.xy),0).r,min(frame.misc.x,1.)),frame.misc.x>0.);
        var vis=1.;
        if frame.sun_color.w>0. {
            if nl0>0. {vis=mix(1.,sun_shadow(i.world,nl0,i.clip.xy),frame.sun_color.w);}
            if i.baked_sun>=0. {vis=baked_sun_resolve(i.world,i.baked_sun,vis);}
        }
        let baked=i.aux.rgb*(frame.baked_lighting.x/PI)*ao0*material.indirect.x;
        let key=material_key_radiance()*(nl0*vis);let inc=baked+key;
        let p0=material.effect_params[0];let p1=material.effect_params[1];
        let half_sun=i.blinn_view+l0;let half_amb=i.blinn_view+i.normal;
        let sun_lobe=pow(clamp(dot(n0,half_sun/max(length(half_sun),1e-7)),0.,1.),p1.x);
        let ambient_lobe=pow(clamp(dot(n0,half_amb/max(length(half_amb),1e-7)),0.,1.),p1.x);
        let mask=textureSample(t_mr,s_material,uv).g;let alb=base.rgb;
        // FP +0x130 has literal 2 (not RGBM); RGBM encodes only the
        // post-lighting output, unnecessary on our floating point scene target.
        let refl=material_cube(reflect(-vf,n0))*p1.z*inc;
        let lobes=p0.w*(key*sun_lobe+baked*(ao0*ambient_lobe));
        let spec_mix=2.*p0.rgb*mix(vec3<f32>(1.),alb,p1.y)*mask;
        let rgb=alb*inc+spec_mix*(refl+lobes);let fog=height_fog(i.world);
        if frame.planar_mode.z>0. {return surface_probe(alb,vec3<f32>(nl0,vis,ao0),key,baked,alb*key,rgb,fog.a,n0,front,1.,i.world);}
        let pixel=mix(rgb,fog.rgb,fog.a);if frame.misc.w>.5 {return gi_capture(pixel,i.world,front);} return vec4<f32>(pixel,1.);
    }
    if dual_blinn {
        // V and the geometric normal are normalised at the vertices, then
        // interpolated before the two half vectors are normalised.
        let light = normalize(-frame.sun_dir.xyz);
        let sun_half = i.blinn_view + light;
        let ambient_half = i.blinn_view + i.normal;
        let sun_dot = clamp(dot(n, sun_half / max(length(sun_half), 1e-8)), 0.0, 1.0);
        let ambient_dot = clamp(dot(n, ambient_half / max(length(ambient_half), 1e-8)), 0.0, 1.0);
        let parameters = material.effect_params[0];
        let side_mask = textureSample(t_mr, s_material, uv).g;
        let top_mask = textureSample(t_opacity, s_material, uv).g;
        let strength = mix(top_mask, side_mask, layer_weight) * parameters.z;
        let sun_spec = strength * pow(sun_dot, parameters.w);
        let ambient_spec = strength * pow(ambient_dot, parameters.w);
        let nl = max(dot(n, light), 0.0);
        var visibility = 1.0;
        if frame.sun_color.w > 0.0 && nl > 0.0 {
            if has_screen_light() {visibility=light_at_pixel(i.clip.xy).a;}
            else {visibility = mix(1.0, sun_shadow(i.world, max(dot(ng, light), 0.0), i.clip.xy), frame.sun_color.w);}
        }
        if i.baked_sun >= 0.0 && frame.sun_color.w > 0.0 {
            // Native DpMeshGather 0x88fc..0x8934: final cascade's five-metre
            // handoff. FP 0x0e0..0x150 uses radial distance, not view-space z.
            visibility = baked_sun_resolve(i.world,i.baked_sun,visibility);
        }
        var ao = 1.0;
        if frame.misc.x > 0.0 {
            ao = mix(1.0, textureLoad(ao_texture, vec2<i32>(i.clip.xy), 0).r, min(frame.misc.x, 1.0));
        }
        let alignment = max(dot(n, ng), 0.0);
        // The GLB encodes this legacy host effect in irradiance units (π
        // times the native baked RGB); removing /PI here would triple it.
        let baked = i.aux.rgb * (parameters.x * frame.baked_lighting.x / PI) * (ao * alignment * alignment);
        let direct = material_key_radiance() * (nl * visibility);
        let rgb = (base.rgb + vec3<f32>(sun_spec)) * direct + (base.rgb + vec3<f32>(ao * ambient_spec)) * baked * material.indirect.x;
        let fog = height_fog(i.world);
        if frame.planar_mode.z>0. {
            return surface_probe(base.rgb,vec3<f32>(nl,visibility,ao),direct,baked*material.indirect.x,
                             (base.rgb+vec3<f32>(sun_spec))*direct,rgb,fog.a,n,front,1.,i.world);
        }
        let color = mix(rgb, fog.rgb, fog.a);
        if frame.misc.w > 0.5 {
            return gi_capture(color, i.world, front);
        }
        return vec4<f32>(color, 1.0);
    }
    let v = normalize(frame.camera_pos.xyz - i.world);
    let nv = max(dot(n, v), 1e-4);
    let f0 = mix(min(vec3<f32>(0.04) * specular_color, vec3<f32>(1.0)), base.rgb, metallic);
    let a = roughness * roughness;
    spec_weight = select(mix(material.surface.w, 1.0, metallic), 0.0, material.surface.y == 17.0);

    // Direct sun.
    let l = normalize(-frame.sun_dir.xyz);
    let h = normalize(v + l);
    let nl = max(dot(n, l), 0.0);
    let nh = max(dot(n, h), 0.0);
    let vh = max(dot(v, h), 0.0);
    let f = f_schlick(vh, f0) * spec_weight;
    let spec = d_ggx(nh, a) * v_smith_ggx_correlated(nv, nl, a) * f;
    let kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
    var visibility = 1.0;
    if frame.sun_color.w > 0.0 && nl > 0.0 {
        visibility = mix(1.0, sun_shadow(i.world, max(dot(ng, l), 0.0),i.clip.xy), frame.sun_color.w);
    }
    let model_ambient=material.surface.y==19. && material.effect_params[3].y>0.5;
    if model_ambient && has_screen_light() && frame.sun_color.w>0. {
        // FP60 +3c0 only reads the shadow lane, not T13.rgb.
        // Other direct lobes / native distance weighting remain separately audited.
        visibility=light_at_pixel(i.clip.xy).a;
    }
    if material.surface.y==8.0 && material.effect_params[2].w==2.0 && i.baked_sun>=0. && frame.sun_color.w>0. {
        // Snow-slope native VP OUT12.w passes V8.w without scaling; original
        // FP111 0x1e0/0x290 mixes dynamic and baked visibility by radial LOD.
        visibility=baked_sun_resolve(i.world,i.baked_sun,visibility);
    }
    var direct = (kd * base.rgb / PI + spec) * frame.sun_color.rgb * frame.sun_dir.w * nl * visibility;
    if material.surface.y == 18.0 {
        direct=(base.rgb/PI + strand_highlights(h)) * frame.sun_color.rgb * frame.sun_dir.w * nl * visibility;
    }
    if material.surface.y == 17.0 {
        local_gloss_mask = toon_hi.g;
        direct = (base.rgb / PI + masked_local_gloss(nh)) * frame.sun_color.rgb * frame.sun_dir.w * nl * visibility;
    }
    if material.surface.y == 14.0 {
        direct = base.rgb * (1.0 - metallic) / PI * toon_step(dot(n, l)) * frame.sun_color.rgb * frame.sun_dir.w * visibility;
    }

    // Image-based lighting (split sum + SH9).
    let fr = f_schlick_roughness(nv, f0, roughness) * spec_weight;
    let kd_ibl = (vec3<f32>(1.0) - fr) * (1.0 - metallic);
    let irradiance = sh_irradiance(n);
    let r = reflect(-v, n);
    var prefiltered = textureSampleLevel(env_prefiltered, env_sampler, equirect_uv(r), roughness * frame.env.z).rgb * frame.env.x;
    prefiltered = probe_specular(i.world, r, roughness, prefiltered);
    // Screen-space reflections replace the environment where rays hit (ADR 0023).
    if frame.ssr.x > 0.0 && material.alpha.x < 2.0 {
        let s = textureLoad(ssr_texture, vec2<i32>(i.clip.xy), 0, 0);
        let gloss = select(1.0 - smoothstep(frame.ssr.y * 0.5, frame.ssr.y, roughness), 1.0, frame.ssr.z > 0.5);
        prefiltered = mix(prefiltered, s.rgb, clamp(s.a * gloss * frame.ssr.x, 0.0, 1.0));
    }
    let lut = textureSampleLevel(brdf_lut, env_sampler, vec2<f32>(nv, roughness), 0.0).rg;
    var specular_ibl = prefiltered * (fr * lut.x + lut.y * spec_weight);
    if material.surface.y == 15.0 {
        // Original eye cubemap: +X,-X,+Y,-Y,+Z,-Z. Address the authored
        // texels rather than borrowing an arbitrarily bright level probe.
        let eye = material.effect_params[0].xyz;
        specular_ibl = material_cube(r) * eye.x;
        direct += frame.sun_color.rgb * frame.sun_dir.w * visibility * nl * eye.y * pow(nh, eye.z) * eye_gate;
    }
    var occlusion = mix(1.0, occ_tex, material.params.w);
    if frame.misc.x > 0.0 && material.alpha.x<2.0 {
        let ssao = textureLoad(ao_texture, vec2<i32>(i.clip.xy), 0).r;
        occlusion = occlusion * mix(1.0, ssao, min(frame.misc.x, 1.0));
    }
    // The GI volume holds absolute irradiance (sky included), so the
    // environment intensity only scales the fallback and the specular term.
    var diffuse_irr = gi_irradiance(i.world, n, v, irradiance * frame.env.x);
    if frame.ssr.w > 0.0 && material.alpha.x < 2.0 {
        diffuse_irr = textureLoad(ssr_texture, vec2<i32>(i.clip.xy), 1, 0).rgb * frame.ssr.w;
    }
    if material.surface.y == 8.0 && material.effect_params[0].y > 0.5 {
        // The recognized retail column/mural passes explicitly multiply the
        // albedo by (vertex light * screen AO + directional light * N.L).
        // These values are already resolved: no generic GGX, Fresnel or /π.
        let indirect = i.aux.rgb * (material.effect_params[0].x * frame.baked_lighting.x * occlusion * material.indirect.x);
        var cosine=nl;
        var multiplier=vec3<f32>(1.0);
        if material.effect_params[0].z>0.5 {
            // This program takes the *stored* normal even on a back face
            // (FP 0xa0/0xb0), then saturate(-FACE) gates extra direct
            // transmission at 0x180..0x1d0. No BRDF or sky specular.
            cosine=max(dot(normalize(i.normal), l),0.0);
            if frame.sun_color.w>0.0 && cosine>0.0 {
                visibility=mix(1.0,sun_shadow(i.world,cosine,i.clip.xy),frame.sun_color.w);
            }
            // FP 0x90,0x120,0x130 resolve T13.w vs the VP's original v8.w.
            if i.baked_sun>=0. && frame.sun_color.w>0. {
                visibility=baked_sun_resolve(i.world,i.baked_sun,visibility);
            }
            let trans=material.effect_params[3];
            if !front { multiplier+=trans.rgb*trans.w; }
        }
        // The two-sided pass binds LightDatabase[0].color at FP +0x160.
        // Do not substitute the unconverted generic scene sun.
        let sun_rgb=select(frame.sun_color.rgb*frame.sun_dir.w,material_key_radiance(),material.effect_params[0].z>0.5);
        let sunlight = sun_rgb * (visibility * cosine)*multiplier;
        let fog = height_fog(i.world);
        if frame.planar_mode.z>0. {
            return surface_probe(base.rgb,vec3<f32>(cosine,visibility,occlusion),sunlight,indirect,
                             base.rgb*sunlight,base.rgb*(sunlight+indirect),fog.a,n,front,alpha,i.world);
        }
        let c = mix(base.rgb * (indirect + sunlight), fog.rgb, fog.a);
        if frame.misc.w > 0.5 { return gi_capture(c,i.world,front); }
        return vec4<f32>(c,alpha);
    }
    if material.surface.y == 22.0 {
        // The glass resolve writes a color and a separate *saturated* alpha:
        // the green trans-map, additive red highlight, and angular incidence.
        // TEX4 is this window's environment cube, never the generic sky.
        let p=material.effect_params;
        let t=pow(clamp((abs(dot(n,v))-p[1].x)/(p[1].y-p[1].x),0.,1.),p[0].w);
        let ambient=sh_irradiance(n)*(frame.env.x/PI);
        let key=frame.sun_color.rgb*(frame.sun_dir.w*visibility*p[2].x);
        let lighting=ambient+key*nl;
        let av=v+ng;
        let amb_spec=pow(clamp(dot(n,av/max(length(av),1e-7)),0.,1.),p[0].z);
        let key_spec=pow(clamp(dot(n,h),0.,1.),p[0].z);
        let highlight=material_cube(r)*p[0].x*lighting+p[0].y*(ambient*amb_spec+key*key_spec);
        let a=clamp(mix(p[1].z,p[1].w,t)+occ_sample.g+highlight.r,0.,1.);
        let fog=height_fog(i.world);
        let color=max(highlight+lighting*base.rgb,vec3<f32>(0.0001));
        return vec4<f32>(mix(color,fog.rgb,fog.a),a);
    }
    if material.surface.y == 23.0 {
        // FP+0x160/0x190/0x1d0: directional ambient, screen AO and
        // mix(occluded_color, 1, vertex accessibility) are independent of
        // the shadowed sun. The diffuse resolve has no specular material.
        let vertex_ao=mix(material.effect_params[0].rgb,vec3<f32>(1.),i.aux.w);
        let sky=instance_diffuse_light(n,diffuse_irr)*occlusion*material.indirect.x*vertex_ao;
        // FP+0x1b0..0x1e0 uses 1-(1-screenVisibility)*lodWeight, not
        // the static mesh texcoord's baked value. The directional ambient is separate.
        var screen_vis=visibility;
        if has_screen_light(){screen_vis=light_at_pixel(i.clip.xy).a;}
        let cloth_visibility=baked_sun_resolve(i.world,1.0,screen_vis);
        let key=material_key_radiance()*(cloth_visibility*nl);
        let fog=height_fog(i.world);
        if frame.planar_mode.z>0. {
            return surface_probe(base.rgb,vec3<f32>(nl,cloth_visibility,occlusion),key,sky,
                             base.rgb*key,base.rgb*(sky+key),fog.a,n,front,1.,i.world);
        }
        let c=mix(base.rgb*(sky+key),fog.rgb,fog.a);
        if frame.misc.w>0.5{return gi_capture(c,i.world,front);}
        return vec4<f32>(c,1.);
    }
    if material.surface.y == 21.0 {
        // The authored program samples light data. Do not apply a second
        // Lambert or GGX BRDF to the prepass resolved albedo. The environment
        // cube comes from the foreground light environment, not generic PBR. AO gates ambient, not the solar term.
        let gain=material.effect_params[0].x;
        let exponent=material.effect_params[0].y;
        let key=material_key_radiance()*(visibility*nl);
        let sky=instance_diffuse_light(n,diffuse_irr)*occlusion*material.indirect.x;
        let ha=normalize(v+ng);
        let key_spec=pow(max(dot(n,h),0.0),exponent)*gain*base.r;
        let sky_spec=pow(max(dot(n,ha),0.0),exponent)*gain*base.r;
        let rgb=key*(base.rgb+vec3<f32>(key_spec))+sky*(base.rgb+vec3<f32>(sky_spec));
        let fog=height_fog(i.world);
        if frame.planar_mode.z>0. {
            return surface_probe(base.rgb,vec3<f32>(nl,visibility,occlusion),key,sky,
                             key*(base.rgb+vec3<f32>(key_spec)),rgb,fog.a,n,front,1.,i.world);
        }
        let c=mix(rgb,fog.rgb,fog.a);
        if frame.misc.w>0.5{return gi_capture(c,i.world,front);}
        return vec4<f32>(c,1.);
    }
    if material.surface.y == 6.0 {
        let st = material.effect_params[0];
        let half_texel = vec2<f32>(0.5) / vec2<f32>(textureDimensions(t_occlusion));
        let atlas_uv = clamp(i.uv * st.xy + st.zw, half_texel, vec2<f32>(1.0) - half_texel);
        let radiance = textureSample(t_occlusion, s_material, atlas_uv).rgb;
        let direction = textureSample(t_mr, s_material, atlas_uv);
        let half_lambert = dot(n, direction.rgb - vec3<f32>(0.5)) + 0.5;
        diffuse_irr = PI * radiance * half_lambert / max(direction.a, 0.0001);
    }
    // Baked vertex irradiance (effect 8) from the `_AUX` stream.
    if material.surface.y == 8.0 {
        diffuse_irr = i.aux.rgb * material.effect_params[0].x * frame.baked_lighting.x;
    }
    if material.surface.y == 18.0 {
        // Elena FP +0x840 TEX5 samples the material cube, +0x850
        // multiplies it by hair color/saturation, +0x870 by its author
        // scale, +0x9d0 by ambient illumination along the reflected vector.
        // Its last ambient term has saturate(0.75*N.up+0.25), not Fresnel.
        // Host SH irradiance is the available analogue of AmbientColorSampler.
        let env_scale=material.effect_params[3].z;
        specular_ibl=vec3<f32>(0.0);
        if env_scale > 0.0 {
            let indir=sh_irradiance(r)*frame.env.x/PI;
            specular_ibl=material_cube(r)*strand_albedo*env_scale*indir*clamp(0.75*n.y+0.25,0.0,1.0);
        }
    }
    if material.surface.y == 16.0 {
        let p = material.effect_params;
        if p[2].y > 0.5 { diffuse_irr = i.aux.rgb * frame.baked_lighting.x; }
        let stored_n = normalize(i.normal);
        let through = max(-dot(stored_n, l), 0.0);
        let sun = frame.sun_color.rgb * (frame.sun_dir.w * visibility);
        let light_half = i.blinn_view + l;
        let sky_half = i.blinn_view + stored_n;
        let key_spec = pow(max(dot(n, light_half / max(length(light_half), 1e-7)), 0.0), p[2].x);
        let amb_spec = pow(max(dot(n, sky_half / max(length(sky_half), 1e-7)), 0.0), p[2].x);
        let strength = toon_hi.g * p[0].w;
        direct += sun * (base.rgb / PI * through * p[1].rgb * p[1].w
                         + p[0].rgb * strength * nl * key_spec);
        specular_ibl = diffuse_irr / PI * p[0].rgb * strength * amb_spec;
    }
    if material.surface.y == 15.0 {
        // Native TEX3 is not emissive: multiply it by the same incident
        // illumination as the iris (Chloe pass 0 at +0x810, Drake +0x990)
        // before applying its radial corneal gate. Our ambient and direct
        // terms come from the host light field, not the PS3 prepass buffers.
        let incident = diffuse_irr / PI + frame.sun_color.rgb * (frame.sun_dir.w * nl * visibility);
        specular_ibl *= incident * eye_gate;
    }
    var base_ambient=kd_ibl*base.rgb*diffuse_irr/PI;
    if model_ambient && object.skin.w!=0u {
        // T6 at +6d0 is per-model cosine-convolved ambience; +700/+750
        // keep that diffuse separate from the authored specular tint (and AO).
        // The native injured base is multiplied by this full lobe at +a10.
        base_ambient=base.rgb*instance_diffuse_light(n,diffuse_irr);
    }
    let ambient = (base_ambient + specular_ibl) * occlusion * material.indirect.x;
    let local = local_lights(i.world, i.clip.xy, ng, n, v, base.rgb, metallic, f0, max(a, 0.002), nv);
    let fog = height_fog(i.world);
    let color=mix(direct+local+ambient+emissive, fog.rgb, fog.a);
    if frame.misc.w > 0.5 {
        return gi_capture(color, i.world, front);
    }
    let shown = untonemap(color);
    return vec4<f32>(select(shown,shown*alpha,material.alpha.x>=4.0),alpha);
}
