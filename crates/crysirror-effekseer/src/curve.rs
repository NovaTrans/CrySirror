// SPDX-License-Identifier: MPL-2.0
//! Effekseer easing parameters (Parameter/Easing.h/.cpp) and keyframed
//! F-curves (Effekseer.FCurves.cpp).
use crate::reader::Reader;
use crate::value::{RandF, RandV3, RefMinMax};
use anyhow::Result;
use glam::{Vec2, Vec3};

/// Values interpolated by easings: scalars and component-wise vectors.
pub trait EaseValue: Copy + PartialEq + std::ops::Add<Output = Self> + std::ops::Sub<Output = Self> + std::ops::Mul<f32, Output = Self> + std::ops::Mul<Self, Output = Self> + std::ops::Div<Self, Output = Self> {
    fn splat(v: f32) -> Self;
}
impl EaseValue for f32 {
    fn splat(v: f32) -> Self {
        v
    }
}
impl EaseValue for Vec3 {
    fn splat(v: f32) -> Self {
        Vec3::splat(v)
    }
}

/// Easing curve kinds (`Easing3Type`).
pub fn ease(kind: i32, params: [f32; 3], t: f32) -> f32 {
    fn bounce_out(t: f32) -> f32 {
        if t < 4. / 11. {
            let t = t / 4. * 11.;
            t * t
        } else if t < 8. / 11. {
            let t = t - 4. / 11. - 2. / 11.;
            1. + (t * t - (2. / 11.) * (2. / 11.)) * 8.
        } else if t < 10. / 11. {
            let t = t - 8. / 11. - 1. / 11.;
            1. + (t * t - (1. / 11.) * (1. / 11.)) * 8.
        } else {
            let t = t - 10. / 11. - 0.5 / 11.;
            1. + (t * t - (0.5 / 11.) * (0.5 / 11.)) * 8.
        }
    }
    let pow_in = |t: f32, n: i32| t.powi(n);
    let pow_out = |t: f32, n: i32| 1. - (1. - t).powi(n);
    let pow_in_out = |t: f32, n: i32| if t <= 0.5 { (t * 2.).powi(n) * 0.5 } else { 1. - ((1. - t) * 2.).powi(n) * 0.5 };
    let back = |t: f32| (1.8 + 1.) * t * t * t - 1.8 * t * t;
    match kind {
        0 => params[0] * t * t * t + params[1] * t * t + params[2] * t,
        1 => t,
        10 => pow_in(t, 2),
        11 => pow_out(t, 2),
        12 => pow_in_out(t, 2),
        20 => pow_in(t, 3),
        21 => pow_out(t, 3),
        22 => pow_in_out(t, 3),
        30 => pow_in(t, 4),
        31 => pow_out(t, 4),
        32 => pow_in_out(t, 4),
        40 => pow_in(t, 5),
        41 => pow_out(t, 5),
        42 => pow_in_out(t, 5),
        50 => back(t),
        51 => 1. - back(1. - t),
        52 => {
            if t <= 0.5 {
                back(t * 2.) * 0.5
            } else {
                1. - back((1. - t) * 2.) * 0.5
            }
        }
        60 => 1. - bounce_out(1. - t),
        61 => bounce_out(t),
        62 => {
            if t <= 0.5 {
                (1. - bounce_out(1. - t * 2.)) * 0.5
            } else {
                bounce_out((t - 0.5) * 2.) * 0.5 + 0.5
            }
        }
        _ => 0.,
    }
}

/// Per-instance easing endpoints.
#[derive(Clone, Copy, Debug, Default)]
pub struct InstanceEasing<T> {
    pub start: T,
    pub middle: T,
    pub end: T,
    pub rate: f32,
}
fn two_point<T: EaseValue>(v: &InstanceEasing<T>, t: f32) -> T {
    v.start + (v.end - v.start) * t
}
/// The natural cubic spline through start, middle and end.
fn three_point<T: EaseValue>(v: &InstanceEasing<T>, t: f32) -> T {
    let mut t = if t > v.rate { 1. + (t - v.rate) / (1. - v.rate) } else { t / v.rate };
    t = t.clamp(0., 2.);
    let a = [v.start, v.middle, v.end];
    let same = [a[1] == a[0], a[2] == a[1]];
    let zero = T::splat(0.);
    let mut c = [zero; 3];
    c[1] = (a[0] + a[1] * -2. + a[2]) * 3.;
    let mut w = [zero; 3];
    let tmp = T::splat(4.) - w[0];
    c[1] = (c[1] - c[0]) / tmp;
    w[1] = T::splat(1.) / tmp;
    c[1] = c[1] - c[2] * w[1];
    let mut b = [zero; 3];
    let mut d = [zero; 3];
    for i in 0..2 {
        d[i] = (c[i + 1] - c[i]) * (1. / 3.);
        b[i] = a[i + 1] - a[i] - c[i] - d[i];
    }
    let j = (t.floor() as i32).clamp(0, 2) as usize;
    let dt = t - j as f32;
    if j < 2 && same[j] {
        return a[j];
    }
    a[j] + (b[j] + (c[j] + d[j] * dt) * dt) * dt
}

/// `ParameterEasingFloat` / `ParameterEasingSIMDVec3`.
#[derive(Clone, Debug, Default)]
pub struct Easing<R> {
    pub ref_start: RefMinMax,
    pub ref_end: RefMinMax,
    pub ref_middle: RefMinMax,
    pub start: R,
    pub end: R,
    pub middle: R,
    pub kind: i32,
    pub params: [f32; 3],
    pub channel_count: i32,
    pub channels: [i32; 3],
    pub middle_enabled: bool,
    pub individual: Option<[i32; 3]>,
}
pub type EasingFloat = Easing<RandF>;
pub type EasingVec3 = Easing<RandV3>;

pub trait RandomRange: Copy + Default {
    const ELEMS: usize;
    fn load(r: &mut Reader) -> Result<Self>;
}
impl RandomRange for RandF {
    const ELEMS: usize = 1;
    fn load(r: &mut Reader) -> Result<Self> {
        RandF::load(r)
    }
}
impl RandomRange for RandV3 {
    const ELEMS: usize = 3;
    fn load(r: &mut Reader) -> Result<Self> {
        RandV3::load(r)
    }
}

impl<R: RandomRange> Easing<R> {
    /// Loads a block of `size` bytes. `dynamic_version` and `append_version`
    /// are the first versions with dynamic references and the 1.6 fields.
    pub fn load(r: &mut Reader, size: usize, version: i32, dynamic_version: i32, append_version: i32) -> Result<Self> {
        let block = r.bytes(size)?;
        let mut r = Reader::new(block);
        let mut e = Self { kind: 0, ..Default::default() };
        if version >= dynamic_version {
            e.ref_start = RefMinMax::load(&mut r)?;
            e.ref_end = RefMinMax::load(&mut r)?;
        }
        e.start = R::load(&mut r)?;
        e.end = R::load(&mut r)?;
        if version >= append_version {
            e.middle_enabled = r.i32()? > 0;
            if e.middle_enabled {
                e.ref_middle = RefMinMax::load(&mut r)?;
                e.middle = R::load(&mut r)?;
            }
            e.kind = r.i32()?;
            if e.kind == 0 {
                e.params = r.f32s()?;
            }
            let mut channel = r.i32()?;
            for i in 0..R::ELEMS {
                e.channels[i] = channel & 0xff;
                channel >>= 8;
            }
            e.channel_count = e.channels[..R::ELEMS].iter().copied().max().unwrap_or(0) + 1;
            if r.i32()? > 0 {
                let mut kinds = [0; 3];
                for k in kinds.iter_mut().take(R::ELEMS) {
                    *k = r.i32()?;
                }
                e.individual = Some(kinds);
            }
        } else {
            e.params = r.f32s()?;
            e.channel_count = R::ELEMS as i32;
            e.channels = [0, 1, 2];
        }
        Ok(e)
    }
}
impl Easing<RandF> {
    pub fn value(&self, inst: &InstanceEasing<f32>, time: f32) -> f32 {
        let kind = self.individual.map_or(self.kind, |k| k[0]);
        let t = ease(kind, self.params, time);
        if self.middle_enabled { three_point(inst, t) } else { two_point(inst, t) }
    }
}
impl Easing<RandV3> {
    pub fn value(&self, inst: &InstanceEasing<Vec3>, time: f32) -> Vec3 {
        let at = |kind: i32| {
            let t = ease(kind, self.params, time);
            if self.middle_enabled { three_point(inst, t) } else { two_point(inst, t) }
        };
        match self.individual {
            Some(k) => Vec3::new(at(k[0]).x, at(k[1]).y, at(k[2]).z),
            None => at(self.kind),
        }
    }
}
/// The middle point's position along the easing (`Rate`).
pub fn middle_rate(d1: f32, d2: f32) -> f32 {
    if d1 + d2 > 0.000001 { d1 / (d1 + d2) } else { 0. }
}

/// One keyframed channel (`FCurve`).
#[derive(Clone, Debug, Default)]
pub struct FCurve {
    offset: i32,
    len: i32,
    freq: i32,
    start_edge: i32,
    end_edge: i32,
    keys: Vec<f32>,
    pub default: f32,
    offset_max: f32,
    offset_min: f32,
}
impl FCurve {
    pub fn load(r: &mut Reader, default: f32) -> Result<Self> {
        let start_edge = r.i32()?;
        let end_edge = r.i32()?;
        let offset_max = r.f32()?;
        let offset_min = r.f32()?;
        let offset = r.i32()?;
        let len = r.i32()?;
        let freq = r.i32()?;
        let count = r.count(1 << 20)?;
        let mut keys = Vec::with_capacity(count);
        for _ in 0..count {
            keys.push(r.f32()?);
        }
        Ok(Self { offset, len, freq, start_edge, end_edge, keys, default, offset_max, offset_min })
    }
    /// `percent` timelines read the curve at living / life × 100.
    pub fn value(&self, living: f32, life: f32, percent: bool) -> f32 {
        if self.keys.is_empty() {
            return self.default;
        }
        let mut frame = if percent { living / life * 100. } else { living };
        frame -= self.offset as f32;
        let flen = self.len as f32;
        if self.len == 0 {
            return self.keys[0];
        }
        if frame < 0. {
            match self.start_edge {
                1 => frame = flen - (-frame) % flen,
                2 => frame = (-frame) % flen,
                _ => return self.keys[0],
            }
        }
        if flen < frame {
            match self.end_edge {
                1 => frame = (frame - flen) % flen,
                2 => frame = flen - (frame - flen) % flen,
                _ => return *self.keys.last().unwrap(),
            }
        }
        if (frame - flen).abs() < 0.0001 || self.freq <= 0 {
            return *self.keys.last().unwrap();
        }
        let ind = (frame / self.freq as f32).max(0.) as usize;
        if ind + 1 >= self.keys.len() {
            return *self.keys.last().unwrap();
        }
        // The original's last-key branch reads past the keys; a frame there
        // returns the last key above.
        let sub_f = self.freq as f32;
        let sub_v = self.keys[ind + 1] - self.keys[ind];
        sub_v / sub_f * (frame - (ind as i32 * self.freq) as f32) + self.keys[ind]
    }
    pub fn offset(&self, g: &mut crate::value::Rand) -> f32 {
        g.range(self.offset_min, self.offset_max)
    }
    /// `FCurve::ChangeCoordinate`.
    pub fn negate(&mut self) {
        self.offset_max = -self.offset_max;
        self.offset_min = -self.offset_min;
        for v in &mut self.keys {
            *v = -*v;
        }
    }
    pub fn magnify(&mut self, k: f32) {
        self.offset_max *= k;
        self.offset_min *= k;
        for v in &mut self.keys {
            *v *= k;
        }
    }
}
/// F-curves for 1–4 channels with a shared timeline.
#[derive(Clone, Debug, Default)]
pub struct FCurves<const N: usize> {
    pub percent: bool,
    pub channels: Vec<FCurve>,
}
impl<const N: usize> FCurves<N> {
    /// `timeline_version` is the first version storing the timeline type.
    pub fn load(r: &mut Reader, version: i32, timeline_version: i32, default: f32) -> Result<Self> {
        let percent = if version >= timeline_version { r.i32()? == 1 } else { false };
        let mut channels = Vec::with_capacity(N);
        for _ in 0..N {
            channels.push(FCurve::load(r, default)?);
        }
        Ok(Self { percent, channels })
    }
    pub fn values(&self, living: f32, life: f32) -> [f32; N] {
        std::array::from_fn(|i| self.channels[i].value(living, life, self.percent))
    }
    pub fn offsets(&self, g: &mut crate::value::Rand) -> [f32; N] {
        std::array::from_fn(|i| self.channels[i].offset(g))
    }
    pub fn magnify(&mut self, k: f32) {
        for c in &mut self.channels {
            c.magnify(k);
        }
    }
}
pub type FCurveScalar = FCurves<1>;
pub type FCurveVec2 = FCurves<2>;
pub type FCurveVec3 = FCurves<3>;
pub type FCurveColor = FCurves<4>;
pub fn v2(a: [f32; 2]) -> Vec2 {
    Vec2::from_array(a)
}
pub fn v3(a: [f32; 3]) -> Vec3 {
    Vec3::from_array(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn easing_kinds_endpoints() {
        for k in [1, 10, 11, 12, 20, 21, 22, 30, 31, 32, 40, 41, 42, 50, 51, 52, 60, 61, 62] {
            assert!(ease(k, [0.; 3], 0.).abs() < 1e-5, "{k}");
            assert!((ease(k, [0.; 3], 1.) - 1.).abs() < 1e-4, "{k}");
        }
        assert_eq!(ease(0, [0., 0., 1.], 0.5), 0.5);
    }
    #[test]
    fn three_point_passes_middle() {
        let v = InstanceEasing { start: 0f32, middle: 5., end: 10., rate: 0.5 };
        assert!((three_point(&v, 0.5) - 5.).abs() < 1e-5);
        assert!((three_point(&v, 1.) - 10.).abs() < 1e-5);
    }
}
