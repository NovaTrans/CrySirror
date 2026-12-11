// SPDX-License-Identifier: MPL-2.0
//! Cubism 5.3 blend modes: a colour blend combined with an alpha blend,
//! composited by the shader rather than fixed-function blending. The
//! formulas follow the WebGL shaders of the Cubism SDK for Web 5-r.5
//! framework (`fragshadersrccolorblend.frag`, `fragshadersrcalphablend.frag`
//! and `fragshadersrcpremultipliedalphablend.frag`); `crysirror-wgpu`'s
//! `puppet.wgsl` mirrors this reference.
//!
//! Colour blends use the core's numbering (`ColorBlendType_*` of Cubism
//! Core 6): 0 normal, 3 add, 4 add glow, 5 darken, 6 multiply, 7 colour burn,
//! 8 linear burn, 9 lighten, 10 screen, 11 colour dodge, 12 overlay,
//! 13 soft light, 14 hard light, 15 linear light, 16 hue, 17 colour. 1 and 2
//! (the pre-5.3 additive and multiplicative modes) use fixed-function
//! blending and are [`crate::PartBlend::Add`] and [`crate::PartBlend::Multiply`].
//! Alpha blends: 0 over, 1 atop, 2 out, 3 conjoint over, 4 disjoint over.

pub const COLOR_MODES: u8 = 18;
pub const ALPHA_MODES: u8 = 5;

/// Whether `color`/`alpha` is a shader-composited Cubism blend.
pub fn is_shader_blend(color: u8, alpha: u8) -> bool {
    color < COLOR_MODES && !matches!(color, 1 | 2) && alpha < ALPHA_MODES
}

fn luma(c: [f32; 3]) -> f32 {
    0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = luma(c);
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let mut out = c;
    if min < 0. {
        out = out.map(|v| l + (v - l) * l / (l - min));
    }
    if max > 1. {
        out = out.map(|v| l + (v - l) * (1. - l) / (max - l));
    }
    out
}

fn set_luma(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - luma(c);
    clip_color(c.map(|v| v + d))
}

fn set_saturation(c: [f32; 3], s: f32) -> [f32; 3] {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let mid = c[0] + c[1] + c[2] - max - min;
    let (hi, md, lo) = if min < max { (s, (mid - min) * s / (max - min), 0.) } else { (0., 0., 0.) };
    if c[0] == max {
        if c[2] < c[1] { [hi, md, lo] } else { [hi, lo, md] }
    } else if c[1] == max {
        if c[0] < c[2] { [lo, hi, md] } else { [md, hi, lo] }
    } else if c[1] < c[0] {
        [md, lo, hi]
    } else {
        [lo, md, hi]
    }
}

fn per_channel(s: [f32; 3], d: [f32; 3], f: impl Fn(f32, f32) -> f32) -> [f32; 3] {
    [f(s[0], d[0]), f(s[1], d[1]), f(s[2], d[2])]
}

/// The colour blend of straight source and destination colours.
pub fn color_blend(mode: u8, s: [f32; 3], d: [f32; 3]) -> [f32; 3] {
    match mode {
        3 => per_channel(s, d, |s, d| (s + d).min(1.)),
        4 => per_channel(s, d, |s, d| s + d),
        5 => per_channel(s, d, f32::min),
        6 => per_channel(s, d, |s, d| s * d),
        7 => per_channel(s, d, |s, d| {
            if (d - 1.).abs() < 1e-6 {
                1.
            } else if s.abs() < 1e-6 {
                0.
            } else {
                1. - ((1. - d) / s).min(1.)
            }
        }),
        8 => per_channel(s, d, |s, d| (s + d - 1.).max(0.)),
        9 => per_channel(s, d, f32::max),
        10 => per_channel(s, d, |s, d| s + d - s * d),
        11 => per_channel(s, d, |s, d| {
            if d <= 0. {
                0.
            } else if s == 1. {
                1.
            } else {
                (d / (1. - s)).min(1.)
            }
        }),
        12 => per_channel(s, d, |s, d| if d < 0.5 { 2. * s * d } else { 1. - 2. * (1. - s) * (1. - d) }),
        13 => per_channel(s, d, |s, d| {
            if s <= 0.5 {
                d - (1. - 2. * s) * d * (1. - d)
            } else if d <= 0.25 {
                d + (2. * s - 1.) * d * ((16. * d - 12.) * d + 3.)
            } else {
                d + (2. * s - 1.) * (d.sqrt() - d)
            }
        }),
        14 => per_channel(s, d, |s, d| if s < 0.5 { 2. * s * d } else { 1. - 2. * (1. - s) * (1. - d) }),
        15 => per_channel(s, d, |s, d| if s < 0.5 { (2. * s + d - 1.).max(0.) } else { (2. * (s - 0.5) + d).min(1.) }),
        16 => {
            let range = d[0].max(d[1]).max(d[2]) - d[0].min(d[1]).min(d[2]);
            set_luma(set_saturation(s, range), luma(d))
        }
        17 => set_luma(s, luma(d)),
        // Normal; the compatible modes never reach the shader.
        _ => s,
    }
}

/// Weights of the blended, source and destination colours for an alpha
/// blend of source and destination coverage.
pub fn alpha_weights(mode: u8, sa: f32, da: f32) -> [f32; 3] {
    match mode {
        1 => [sa * da, 0., da * (1. - sa)],
        2 => [0., 0., da * (1. - sa)],
        3 => [sa.min(da), (sa - da).max(0.), (da - sa).max(0.)],
        4 => [(sa + da - 1.).max(0.), sa.min(1. - da), da.min(1. - sa)],
        _ => [sa * da, sa * (1. - da), da * (1. - sa)],
    }
}

/// Composites a straight source colour and coverage (opacity and mask
/// applied) onto a premultiplied destination; returns premultiplied RGBA.
pub fn composite(color: u8, alpha: u8, src: [f32; 3], src_alpha: f32, dst: [f32; 4]) -> [f32; 4] {
    let (s, sa) = if src_alpha < 1e-5 { ([0.; 3], src_alpha) } else { (src, src_alpha) };
    let da = dst[3];
    let d = if da < 1e-5 { [0.; 3] } else { [dst[0] / da, dst[1] / da, dst[2] / da] };
    let c = color_blend(color, s, d);
    let p = alpha_weights(alpha, sa, da);
    let rgb: [f32; 3] = std::array::from_fn(|i| c[i] * p[0] + s[i] * p[1] + d[i] * p[2]);
    [rgb[0], rgb[1], rgb[2], p[0] + p[1] + p[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_over_is_source_over() {
        let out = composite(0, 0, [0.2, 0.4, 0.6], 0.5, [0.3, 0.3, 0.3, 0.6]);
        let expect: [f32; 4] = std::array::from_fn(|i| if i < 3 { [0.2, 0.4, 0.6][i] * 0.5 + 0.3 * 0.5 } else { 0.5 + 0.6 * 0.5 });
        for i in 0..4 {
            assert!((out[i] - expect[i]).abs() < 1e-6, "{out:?} {expect:?}");
        }
    }

    #[test]
    fn alpha_blends_weigh_the_three_regions() {
        // Atop keeps destination coverage; out removes the source's.
        assert_eq!(composite(6, 1, [0.5; 3], 1., [0.4, 0.4, 0.4, 0.8])[3], 0.8);
        let out = composite(0, 2, [1.; 3], 0.25, [0.5, 0.5, 0.5, 1.]);
        assert!((out[3] - 0.75).abs() < 1e-6 && (out[0] - 0.375).abs() < 1e-6);
        // Fully transparent sources leave the destination.
        for alpha in 0..ALPHA_MODES {
            let out = composite(12, alpha, [0.9; 3], 0., [0.2, 0.1, 0.05, 0.5]);
            assert!((out[0] - 0.2).abs() < 1e-6 && (out[3] - 0.5).abs() < 1e-6, "{alpha} {out:?}");
        }
    }

    #[test]
    fn non_separable_blends_keep_destination_luma() {
        let d = [0.2, 0.5, 0.7];
        for mode in [16, 17] {
            let c = color_blend(mode, [0.9, 0.1, 0.3], d);
            assert!((luma(c) - luma(d)).abs() < 1e-5, "{mode} {c:?}");
        }
    }
}
