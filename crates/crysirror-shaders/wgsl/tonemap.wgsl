// SPDX-License-Identifier: MPL-2.0
// ---- Tonemapping ----
struct Post {
    // x: exposure multiplier, y: tonemap (0 PBR Neutral, 1 ACES, 2 none, 3 filmic,
    // 4 Reinhard, 5 Cineon, 6 fitted ACES), z: bloom strength
    params: vec4<f32>,
    // x: auto exposure enabled, y: compensation (stops), z: unencoded output
    adapt: vec4<f32>,
    // rgb: colour filter, w: unused
    tint: vec4<f32>,
    // x: contrast, y: saturation (1 neutral), z: pre-RGB-levels desaturation
    grade: vec4<f32>,
    // Filmic curve: A shoulder, B linear, C angle, D toe; E, F, white, 2^bias.
    curve: vec4<f32>,
    curve2: vec4<f32>,
    color_offset: vec4<f32>,
};
@group(0) @binding(0) var<uniform> post: Post;
@group(0) @binding(1) var hdr: texture_2d<f32>;
@group(0) @binding(2) var hdr_sampler: sampler;
@group(0) @binding(3) var bloom: texture_2d<f32>;
@group(0) @binding(4) var adapted: texture_2d<f32>;

fn pbr_neutral(c_in: vec3<f32>) -> vec3<f32> {
    let start = 0.8 - 0.04;
    let desat = 0.15;
    var c = c_in;
    let x = min(c.r, min(c.g, c.b));
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    c = c - vec3<f32>(offset);
    let peak = max(c.r, max(c.g, c.b));
    if peak < start {
        return c;
    }
    let d = 1.0 - start;
    let new_peak = 1.0 - d * d / (peak + d - start);
    c = c * (new_peak / peak);
    let g = 1.0 - 1.0 / (desat * (peak - new_peak) + 1.0);
    return mix(c, vec3<f32>(new_peak), g);
}
fn aces(x: vec3<f32>) -> vec3<f32> {
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}
// Hable's filmic operator (Uncharted 2) with the environment's curve,
// normalised by its white point.
fn hable(x: vec3<f32>) -> vec3<f32> {
    let a = post.curve.x;
    let b = post.curve.y;
    let c = post.curve.z;
    let d = post.curve.w;
    let e = post.curve2.x;
    let f = post.curve2.y;
    return ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f;
}
fn filmic(x: vec3<f32>) -> vec3<f32> {
    return clamp(hable(post.curve2.w * x) / hable(vec3<f32>(post.curve2.z)), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn reinhard(c: vec3<f32>) -> vec3<f32> {
    return clamp(c / (vec3<f32>(1.0) + c), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn cineon(c: vec3<f32>) -> vec3<f32> {
    let x = max(vec3<f32>(0.0), c - vec3<f32>(0.004));
    return pow((x * (6.2 * x + 0.5)) / (x * (6.2 * x + 1.7) + 0.06), vec3<f32>(2.2));
}

// Stephen Hill's fit: sRGB → ACEScg-like input, RRT + ODT, back (row-major
// constants written as WGSL columns).
fn aces_fitted(c: vec3<f32>) -> vec3<f32> {
    let input = mat3x3<f32>(
        vec3<f32>(0.59719, 0.07600, 0.02840),
        vec3<f32>(0.35458, 0.90834, 0.13383),
        vec3<f32>(0.04823, 0.01566, 0.83777));
    let output = mat3x3<f32>(
        vec3<f32>(1.60475, -0.10208, -0.00327),
        vec3<f32>(-0.53108, 1.10813, -0.07276),
        vec3<f32>(-0.07367, -0.00605, 1.07602));
    var v = input * (c / 0.6);
    let a = v * (v + 0.0245786) - 0.000090537;
    let b = v * (0.983729 * v + 0.4329510) + 0.238081;
    v = output * (a / b);
    return clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn srgb_decode(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

// In the retail SPU local constants the coefficient comes from bank +48:
 // first mix exposed linear HDR toward its luminance, then apply the three
 // independent RGB gains/lifts. Do not desaturate the already tinted result.
fn pre_filter_desaturate(c:vec3<f32>, amount:f32) -> vec3<f32> {
    let lum=fma(c.b,0.07210,fma(c.g,0.71540,c.r*0.21250));
    return fma(vec3<f32>(1.0-amount),c,vec3<f32>(amount*lum));
}

@fragment
fn fs_tonemap(i: FsOut) -> @location(0) vec4<f32> {
    let sample = textureSampleLevel(hdr, hdr_sampler, i.uv, 0.0);
    var c = sample.rgb;
    if post.params.w > 0.5 && sample.a > 0.0 {
        c /= sample.a;
    }
    c = mix(c, textureSampleLevel(bloom, hdr_sampler, i.uv, 0.0).rgb, post.params.z);
    c = select(c, vec3<f32>(0.0), c != c);
    c = c * post.params.x;
    if post.adapt.x > 0.5 {
        // Metered average → middle gray.
        let avg_log = textureLoad(adapted, vec2<i32>(0, 0), 0).r;
        c = c * (0.18 * exp2(post.adapt.y - avg_log));
    }
    // Colour adjustments: filter, contrast around middle grey, saturation.
    if post.grade.z > 0.0 { c = pre_filter_desaturate(c,post.grade.z); }
    c = c * post.tint.rgb + post.color_offset.rgb;
    c = 0.18 * pow(max(c, vec3<f32>(0.0)) / 0.18, vec3<f32>(post.grade.x));
    let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    c = max(mix(vec3<f32>(luma), c, post.grade.y), vec3<f32>(0.0));
    var o: vec3<f32>;
    if post.params.y < 0.5 {
        o = pbr_neutral(c);
    } else if post.params.y < 1.5 {
        o = aces(c);
    } else if post.params.y < 2.5 {
        o = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    } else if post.params.y < 3.5 {
        o = filmic(c);
    } else if post.params.y < 4.5 {
        o = reinhard(c);
    } else if post.params.y < 5.5 {
        o = cineon(c);
    } else {
        o = aces_fitted(c);
    }
    // The output view is sRGB: write linear values. Unencoded output
    // pre-decodes so the view's encoding restores the shaded values.
    if post.adapt.z > 0.5 {
        o = srgb_decode(clamp(o, vec3<f32>(0.0), vec3<f32>(1.0)));
    }
    return vec4<f32>(o, select(1.0, sample.a, post.params.w > 0.5));
}
