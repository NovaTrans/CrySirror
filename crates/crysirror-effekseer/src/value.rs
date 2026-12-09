// SPDX-License-Identifier: MPL-2.0
//! Effekseer's parameter value types (Effekseer.InternalStruct.h) and its
//! random generator (Effekseer.Random.cpp): ranges drawn uniformly between
//! min and max, cubic easing between a start and an end value, RGBA/HSVA
//! colours and the 31-bit linear congruential generator.
use crate::reader::Reader;
use anyhow::Result;
use glam::{Vec2, Vec3};

/// The per-instance random generator.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rand {
    pub seed: i32,
}
pub const RAND_LCG_MAX: i32 = 0x7fff;
pub fn rand_lcg(seed: &mut i32) -> i32 {
    let s = (i64::from(*seed) * 1_103_515_245 + 12345) & 2_147_483_647;
    *seed = s as i32;
    (s % 0x7fff) as i32
}
impl Rand {
    pub fn new(seed: i32) -> Self {
        Self { seed }
    }
    pub fn int(&mut self) -> i32 {
        rand_lcg(&mut self.seed)
    }
    pub fn next(&mut self) -> f32 {
        rand_lcg(&mut self.seed) as f32 / (RAND_LCG_MAX - 1) as f32
    }
    pub fn range(&mut self, min: f32, max: f32) -> f32 {
        self.next() * (max - min) + min
    }
}

/// `random_float`: stored as max then min.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RandF {
    pub max: f32,
    pub min: f32,
}
impl RandF {
    pub fn load(r: &mut Reader) -> Result<Self> {
        Ok(Self { max: r.f32()?, min: r.f32()? })
    }
    pub fn fixed(v: f32) -> Self {
        Self { max: v, min: v }
    }
    pub fn value(&self, g: &mut Rand) -> f32 {
        g.range(self.min, self.max)
    }
}
/// `random_int`: stored as max then min; drawn as a float.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RandI {
    pub max: i32,
    pub min: i32,
}
impl RandI {
    pub fn load(r: &mut Reader) -> Result<Self> {
        Ok(Self { max: r.i32()?, min: r.i32()? })
    }
    pub fn value(&self, g: &mut Rand) -> f32 {
        g.range(self.min as f32, self.max as f32)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RandV2 {
    pub max: Vec2,
    pub min: Vec2,
}
impl RandV2 {
    pub fn load(r: &mut Reader) -> Result<Self> {
        let [a, b, c, d] = r.f32s::<4>()?;
        Ok(Self { max: Vec2::new(a, b), min: Vec2::new(c, d) })
    }
    pub fn value(&self, g: &mut Rand) -> Vec2 {
        Vec2::new(g.range(self.min.x, self.max.x), g.range(self.min.y, self.max.y))
    }
}
pub fn vec3(r: &mut Reader) -> Result<Vec3> {
    let [x, y, z] = r.f32s::<3>()?;
    Ok(Vec3::new(x, y, z))
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RandV3 {
    pub max: Vec3,
    pub min: Vec3,
}
impl RandV3 {
    pub fn load(r: &mut Reader) -> Result<Self> {
        Ok(Self { max: vec3(r)?, min: vec3(r)? })
    }
    pub fn value(&self, g: &mut Rand) -> Vec3 {
        Vec3::new(g.range(self.min.x, self.max.x), g.range(self.min.y, self.max.y), g.range(self.min.z, self.max.z))
    }
    /// Shared random channels: component i draws channel `channels[i]`.
    pub fn value_channels(&self, channels: [i32; 3], count: i32, g: &mut Rand) -> Vec3 {
        let mut v = [0f32; 3];
        for c in v.iter_mut().take(count.clamp(0, 3) as usize) {
            *c = g.next();
        }
        let at = |i: i32| v[i.clamp(0, 2) as usize];
        Vec3::new(
            at(channels[0]) * (self.max.x - self.min.x) + self.min.x,
            at(channels[1]) * (self.max.y - self.min.y) + self.min.y,
            at(channels[2]) * (self.max.z - self.min.z) + self.min.z,
        )
    }
    pub fn scale(&mut self, k: f32) {
        self.max *= k;
        self.min *= k;
    }
}

/// Cubic easing weight a·t³ + b·t² + c·t.
pub fn ease3(abc: [f32; 3], t: f32) -> f32 {
    abc[0] * t * t * t + abc[1] * t * t + abc[2] * t
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EasingF {
    pub start: RandF,
    pub end: RandF,
    pub abc: [f32; 3],
}
impl EasingF {
    pub fn load(r: &mut Reader) -> Result<Self> {
        Ok(Self { start: RandF::load(r)?, end: RandF::load(r)?, abc: r.f32s()? })
    }
    pub fn value(&self, start: f32, end: f32, t: f32) -> f32 {
        start + ease3(self.abc, t) * (end - start)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EasingV2 {
    pub start: RandV2,
    pub end: RandV2,
    pub abc: [f32; 3],
}
impl EasingV2 {
    pub fn load(r: &mut Reader) -> Result<Self> {
        Ok(Self { start: RandV2::load(r)?, end: RandV2::load(r)?, abc: r.f32s()? })
    }
    pub fn value(&self, start: Vec2, end: Vec2, t: f32) -> Vec2 {
        start + (end - start) * ease3(self.abc, t)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EasingV3 {
    pub start: RandV3,
    pub end: RandV3,
    pub abc: [f32; 3],
}
impl EasingV3 {
    pub fn load(r: &mut Reader) -> Result<Self> {
        Ok(Self { start: RandV3::load(r)?, end: RandV3::load(r)?, abc: r.f32s()? })
    }
    pub fn value(&self, start: Vec3, end: Vec3, t: f32) -> Vec3 {
        start + (end - start) * ease3(self.abc, t)
    }
    pub fn scale(&mut self, k: f32) {
        self.start.scale(k);
        self.end.scale(k);
    }
}

/// RGBA8 colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub [u8; 4]);
impl Default for Color {
    fn default() -> Self {
        Color([255; 4])
    }
}
impl Color {
    pub fn load(r: &mut Reader) -> Result<Self> {
        Ok(Color([r.u8()?, r.u8()?, r.u8()?, r.u8()?]))
    }
    /// Effekseer's Color::Lerp: per channel, truncated.
    pub fn lerp(a: Color, b: Color, t: f32) -> Color {
        Color(std::array::from_fn(|i| (f32::from(a.0[i]) + (f32::from(b.0[i]) - f32::from(a.0[i])) * t).clamp(0., 255.) as u8))
    }
    /// Effekseer's Color::Mul: channel products / 255, truncated.
    pub fn mul(a: Color, b: Color) -> Color {
        Color(std::array::from_fn(|i| ((u32::from(a.0[i]) * u32::from(b.0[i])) / 255) as u8))
    }
    pub fn f32(self) -> [f32; 4] {
        self.0.map(|v| f32::from(v) / 255.)
    }
}
/// HSV (each 0..255, hue in 252 steps) to RGB, as Effekseer.
pub fn hsv_to_rgb(hsv: Color) -> Color {
    let (h, s, v) = (i32::from(hsv.0[0]).min(252), i32::from(hsv.0[1]), i32::from(hsv.0[2]));
    let hi = h / 42;
    let f = h as f32 / 42. - hi as f32;
    let hi = hi % 6;
    let sf = s as f32 / 255.;
    let p = (v as f32 * (1. - sf)) as i32;
    let q = (v as f32 * (1. - f * sf)) as i32;
    let t = (v as f32 * (1. - (1. - f) * sf)) as i32;
    let (r, g, b) = match hi {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    Color([r as u8, g as u8, b as u8, hsv.0[3]])
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorMode {
    #[default]
    Rgba,
    Hsva,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RandColor {
    pub mode: ColorMode,
    pub max: Color,
    pub min: Color,
}
impl RandColor {
    pub fn load(r: &mut Reader, version: i32) -> Result<Self> {
        let mut mode = ColorMode::Rgba;
        if version >= 4 {
            mode = if r.u8()? == 1 { ColorMode::Hsva } else { ColorMode::Rgba };
            r.u8()?;
        }
        Ok(Self { mode, max: Color::load(r)?, min: Color::load(r)? })
    }
    pub fn direct(&self, g: &mut Rand) -> Color {
        Color(std::array::from_fn(|i| g.range(f32::from(self.min.0[i]), f32::from(self.max.0[i])) as u8))
    }
    pub fn value(&self, g: &mut Rand) -> Color {
        let c = self.direct(g);
        if self.mode == ColorMode::Hsva { hsv_to_rgb(c) } else { c }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EasingColor {
    pub start: RandColor,
    pub end: RandColor,
    pub abc: [f32; 3],
}
impl EasingColor {
    pub fn load(r: &mut Reader, version: i32) -> Result<Self> {
        Ok(Self { start: RandColor::load(r, version)?, end: RandColor::load(r, version)?, abc: r.f32s()? })
    }
    pub fn value(&self, start: Color, end: Color, t: f32) -> Color {
        let o = Color::lerp(start, end, ease3(self.abc, t));
        if self.start.mode == ColorMode::Hsva { hsv_to_rgb(o) } else { o }
    }
}

/// Indexes of dynamic equations for a range (`RefMinMax`): -1 is unused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefMinMax {
    pub max: i32,
    pub min: i32,
}
impl Default for RefMinMax {
    fn default() -> Self {
        Self { max: -1, min: -1 }
    }
}
impl RefMinMax {
    pub fn load(r: &mut Reader) -> Result<Self> {
        Ok(Self { max: r.i32()?, min: r.i32()? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lcg_matches_effekseer_sequence() {
        // seed 1: (1 * 1103515245 + 12345) & 0x7fffffff = 1103527590.
        let mut s = 1;
        assert_eq!(rand_lcg(&mut s), 1103527590 % 0x7fff);
        assert_eq!(s, 1103527590);
        let mut g = Rand::new(0);
        let v = g.next();
        assert!((0.0..=1.0001).contains(&v));
    }
    #[test]
    fn hsv_red_and_white() {
        assert_eq!(hsv_to_rgb(Color([0, 255, 255, 7])), Color([255, 0, 0, 7]));
        assert_eq!(hsv_to_rgb(Color([100, 0, 200, 255])), Color([200, 200, 200, 255]));
    }
}
