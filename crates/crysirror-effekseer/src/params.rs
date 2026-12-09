// SPDX-License-Identifier: MPL-2.0
//! Per-instance evaluation of renderer parameters: colours
//! (Parameter/AllTypeColor.h), gradients, alpha cutoff (Parameter/AlphaCutoff.h),
//! custom data (Parameter/CustomData.h) and fades (`GetFadeAlpha`).
use crate::curve::InstanceEasing;
use crate::node::AllColor;
use crate::render_common::{AlphaCutoff, CustomData, Gradient, RendererCommon};
use crate::transform::{Equations, apply_f, easing_init_f};
use crate::value::{Color, Rand};
use glam::Vec2;

/// `InstanceAllTypeColorState`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ColorState {
    pub color: Color,
    pub end: Color,
    pub offset: [f32; 4],
}
fn clamp_u8(v: f32) -> u8 {
    v.clamp(0., 255.) as u8
}
impl AllColor {
    pub fn init(&self, s: &mut ColorState, rand: &mut Rand) {
        match self {
            AllColor::Fixed(c) => s.color = *c,
            AllColor::Random(r) => s.color = r.value(rand),
            AllColor::Easing(e) => {
                s.color = e.start.direct(rand);
                s.end = e.end.direct(rand);
            }
            AllColor::FCurve(f) => s.offset = f.offsets(rand),
            AllColor::Gradient(_) => {}
        }
    }
    pub fn calculate(&self, s: &ColorState, living: f32, lived: f32) -> Color {
        match self {
            AllColor::Fixed(_) | AllColor::Random(_) => s.color,
            AllColor::Easing(e) => e.value(s.color, s.end, (living / lived).clamp(0., 1.)),
            AllColor::FCurve(f) => {
                let v = f.values(living, lived);
                Color(std::array::from_fn(|i| clamp_u8(s.offset[i] + v[i])))
            }
            AllColor::Gradient(g) => {
                let v = g.color((living / lived).clamp(0., 1.));
                Color(v.map(|c| clamp_u8(c * 255.)))
            }
        }
    }
}

impl Gradient {
    fn color_and_intensity(&self, x: f32) -> [f32; 4] {
        let c = &self.colors;
        let Some(first) = c.first() else { return [1.; 4] };
        let at = |k: &(f32, [f32; 3], f32)| [k.1[0], k.1[1], k.1[2], k.2];
        if x < first.0 {
            return at(first);
        }
        let last = c.last().unwrap();
        if last.0 <= x {
            return at(last);
        }
        let mut ind = c.partition_point(|k| k.0 < x);
        if c[ind].0 != x {
            ind -= 1;
        }
        let (a, b) = (&c[ind], &c[ind + 1]);
        let area = b.0 - a.0;
        if area == 0. {
            return at(a);
        }
        let t = (x - a.0) / area;
        let (va, vb) = (at(a), at(b));
        std::array::from_fn(|i| vb[i] * t + va[i] * (1. - t))
    }
    fn alpha(&self, x: f32) -> f32 {
        let a = &self.alphas;
        let Some(first) = a.first() else { return 1. };
        if x < first.0 {
            return first.1;
        }
        let last = a.last().unwrap();
        if last.0 <= x {
            return last.1;
        }
        let mut ind = a.partition_point(|k| k.0 < x);
        if a[ind].0 != x {
            ind -= 1;
        }
        let area = a[ind + 1].0 - a[ind].0;
        if area == 0. {
            return a[ind].1;
        }
        let t = (x - a[ind].0) / area;
        a[ind + 1].1 * t + a[ind].1 * (1. - t)
    }
    /// `GetColor`: RGB times intensity, and alpha.
    pub fn color(&self, x: f32) -> [f32; 4] {
        let c = self.color_and_intensity(x);
        [c[0] * c[3], c[1] * c[3], c[2] * c[3], self.alpha(x)]
    }
}

/// `AlphaCuttoffState`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CutoffState {
    pub begin: f32,
    pub transition: i32,
    pub second: f32,
    pub third: f32,
    pub transition2: i32,
    pub end: f32,
    pub easing: InstanceEasing<f32>,
    pub offset: f32,
}
/// `InitAlphaThreshold`.
pub fn cutoff_init(kind: &AlphaCutoff, s: &mut CutoffState, eq: &dyn Equations, rand: &mut Rand) -> f32 {
    match kind {
        AlphaCutoff::Fixed { eq: i, threshold } if *i < 0 => return *threshold,
        AlphaCutoff::FourPoint { begin, transition, second, third, transition2, end } => {
            s.begin = begin.value(rand);
            s.transition = transition.value(rand) as i32;
            s.second = second.value(rand);
            s.third = third.value(rand);
            s.transition2 = transition2.value(rand) as i32;
            s.end = end.value(rand);
        }
        AlphaCutoff::Easing(e) => s.easing = easing_init_f(e, eq, rand),
        AlphaCutoff::FCurve(f) => s.offset = f.offsets(rand)[0],
        _ => {}
    }
    0.
}
/// `CalcAlphaThreshold`.
pub fn cutoff_calc(kind: &AlphaCutoff, s: &CutoffState, eq: &dyn Equations, rand: &mut Rand, living: f32, lived: f32) -> f32 {
    match kind {
        AlphaCutoff::None => 0.,
        AlphaCutoff::Fixed { eq: i, threshold } => {
            if *i >= 0 {
                apply_f(eq, *i, *threshold, rand)
            } else {
                *threshold
            }
        }
        AlphaCutoff::FourPoint { .. } => {
            let t = (living / lived).clamp(0., 1.);
            let p = [[0., s.begin], [s.transition as f32 / lived, s.second], [(lived - s.transition2 as f32) / lived, s.third], [1., s.end]];
            for i in 1..4 {
                if 0. < p[i][0] && p[i - 1][0] <= t && t <= p[i][0] {
                    let r = (t - p[i - 1][0]) / (p[i][0] - p[i - 1][0]);
                    return p[i - 1][1] + (p[i][1] - p[i - 1][1]) * r;
                }
            }
            1.
        }
        AlphaCutoff::Easing(e) => e.value(&s.easing, (living / lived).clamp(0., 1.)),
        AlphaCutoff::FCurve(f) => (f.values(living, lived)[0] + s.offset) / 100.,
    }
}

/// `InstanceCustomData`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CustomState {
    pub start: Vec2,
    pub end: Vec2,
    pub value: Vec2,
    pub offset: [f32; 4],
}
impl CustomData {
    pub fn init(&self, s: &mut CustomState, rand: &mut Rand) {
        match self {
            CustomData::Easing2D(e) => {
                s.start = e.start.value(rand);
                s.end = e.end.value(rand);
            }
            CustomData::Random2D(r) => s.value = r.value(rand),
            CustomData::FCurve2D(f) => {
                let o = f.offsets(rand);
                s.offset = [o[0], o[1], 0., 0.];
            }
            CustomData::FCurveColor(f) => s.offset = f.offsets(rand),
            _ => {}
        }
    }
    pub fn get(&self, s: &CustomState, dynamic_inputs: [f32; 4], living: f32, lived: f32) -> [f32; 4] {
        match self {
            CustomData::None => [0.; 4],
            CustomData::Fixed2D(v) => [v.x, v.y, 0., 0.],
            CustomData::Random2D(_) => [s.value.x, s.value.y, 0., 0.],
            CustomData::Easing2D(e) => {
                let v = e.value(s.start, s.end, (living / lived).clamp(0., 1.));
                [v.x, v.y, 0., 0.]
            }
            CustomData::FCurve2D(f) => {
                let v = f.values(living, lived);
                [v[0] + s.offset[0], v[1] + s.offset[1], 0., 0.]
            }
            CustomData::Fixed4D(v) => *v,
            CustomData::FCurveColor(f) => {
                let v = f.values(living, lived);
                std::array::from_fn(|i| (v[i] + s.offset[i]) / 255.)
            }
            CustomData::DynamicInput => dynamic_inputs,
        }
    }
}

fn ease_without_random(abc: [f32; 3], start: f32, end: f32, t: f32) -> f32 {
    let d = abc[0] * t * t * t + abc[1] * t * t + abc[2] * t;
    start + d * (end - start)
}
/// `GetFadeAlpha`. `active` is true for active and removing instances.
pub fn fade_alpha(rc: &RendererCommon, living: f32, lived: f32, removing_time: f32, active: bool) -> f32 {
    let mut alpha = 1.;
    if let Some(f) = &rc.fade_in
        && living < f.frames
    {
        alpha *= ease_without_random(f.abc, 0., 1., living / f.frames);
    }
    match &rc.fade_out {
        Some((1, f)) => {
            if living + f.frames > lived {
                alpha *= ease_without_random(f.abc, 1., 0., (living + f.frames - lived) / f.frames);
            }
        }
        Some((2, f)) => {
            if active {
                alpha *= ease_without_random(f.abc, 1., 0., removing_time / f.frames);
            }
        }
        _ => {}
    }
    alpha.clamp(0., 1.)
}
