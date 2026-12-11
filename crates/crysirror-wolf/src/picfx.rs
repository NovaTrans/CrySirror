// SPDX-License-Identifier: MPL-2.0
//! Picture effects of 290 (`Game.exe` 3.739: command `loc_A32FD0`, range
//! registration `0x9A6290`, per-picture effect `0x9A1310`; manual
//! `04ev_effect`). Effects are kept apart from the 150 state and combined
//! at drawing time, so `124` reads see the 150 values as in `Game.exe`.
//!
//! Effect codes (int 0 bits 4–11 with target 0):
//!
//! | code | effect | parameters (ints 4–6), frames int 1 |
//! | --- | --- | --- |
//! | 0 | flash (fades back) | R, G, B ±200 |
//! | 1 | colour adjust | R, G, B ±200 |
//! | 2 | draw shift (final position) | X, Y |
//! | 3 | shake | X, Y, count (≥ 100000 endless) |
//! | 4 | zoom about a point | X, Y, percent |
//! | 5 / 6 | blink A (alternate) / B (repeated flash) | R, G, B, period frames |
//! | 7 | automatic zoom | X %, Y %, rest frames |
//! | 8 / 9 / 10 | automatic pattern once / loop / round trip | first, last, interval |
//! | 11 | zoom correction (100 = unchanged) | X %, Y % |
//! | 12 | draw shift before angle and zoom | X, Y |
//! | 13 | angle correction (3600 per turn) | angle |
//! | 14 | opacity correction | ± |
//! | 17 | blink flash (in and out once) | R, G, B |
//! | 18 / 19 / 20 | video speed / seek / volume | value |
//! | 21 / 22 / 23 / 24 / 26 | transforms: hue-saturation-value, monotone, blur, invert, levels | per transform |
//! | 25 | clear every effect | |
//! | 27 | clear the transforms | |
//!
//! Colours are percent offsets: `Game.exe` stores `value / 2 + 100`
//! clamped to 0–200 around the neutral 100.

use crate::game::Picture;

/// A value tweened over frames (`Game.exe` keeps from, to and the frames
/// left for each of these).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tween<T> {
    pub from: T,
    pub to: T,
    pub left: u32,
    pub total: u32,
}

pub trait Lerp: Copy {
    fn lerp(a: Self, b: Self, t: f32) -> Self;
}
impl Lerp for f32 {
    fn lerp(a: f32, b: f32, t: f32) -> f32 {
        a + (b - a) * t
    }
}
impl Lerp for [f32; 2] {
    fn lerp(a: Self, b: Self, t: f32) -> Self {
        [f32::lerp(a[0], b[0], t), f32::lerp(a[1], b[1], t)]
    }
}
impl Lerp for [f32; 3] {
    fn lerp(a: Self, b: Self, t: f32) -> Self {
        [f32::lerp(a[0], b[0], t), f32::lerp(a[1], b[1], t), f32::lerp(a[2], b[2], t)]
    }
}

impl<T: Lerp> Tween<T> {
    fn new(current: T, to: T, frames: u32) -> Self {
        Self { from: current, to, left: frames, total: frames }
    }
    fn value(&self) -> T {
        if self.total == 0 || self.left == 0 { self.to } else { T::lerp(self.from, self.to, 1. - self.left as f32 / self.total as f32) }
    }
    fn tick(&mut self) {
        self.left = self.left.saturating_sub(1);
    }
}

/// A colour pulse: flash (decays), blink flash (in, then out).
#[derive(Clone, Copy, Debug, Default)]
pub struct Pulse {
    pub color: [f32; 3],
    pub left: u32,
    pub total: u32,
    pub in_out: bool,
}

/// Blink A (alternating) or B (a flash every period).
#[derive(Clone, Copy, Debug, Default)]
pub struct Blink {
    pub color: [f32; 3],
    pub period: u32,
    pub alternate: bool,
    pub t: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ShakeFx {
    pub amp: [f32; 2],
    pub count: u32,
    pub period: u32,
    pub t: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AutoZoom {
    pub amp: [f32; 2],
    pub rest: u32,
    pub period: u32,
    pub t: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AutoPattern {
    pub first: i32,
    pub last: i32,
    pub interval: u32,
    /// 0 once, 1 loop, 2 round trip.
    pub mode: u8,
    pub t: u32,
}

/// An image transform (codes 21–24, 26), applied in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transform {
    /// Hue (360 per turn), saturation −255…, value −255…255.
    Hsv(i32, i32, i32),
    /// Monotone of a hue.
    Monotone(i32),
    /// Blur 1–16.
    Blur(i32),
    Invert,
    /// Old minimum, old maximum, new minimum, new maximum.
    Levels(i32, i32, i32, i32),
}

/// Effects on one picture.
#[derive(Clone, Debug, Default)]
pub struct PictureFx {
    pub flash: Option<Pulse>,
    pub color: Tween<[f32; 3]>,
    pub shift: Tween<[f32; 2]>,
    pub shift2: Tween<[f32; 2]>,
    pub shake: Option<ShakeFx>,
    /// Zoom about a point: centre and percent.
    pub zoom_point: [f32; 2],
    pub zoom: Tween<f32>,
    pub blink: Option<Blink>,
    pub auto_zoom: Option<AutoZoom>,
    pub auto_pattern: Option<AutoPattern>,
    pub zoom_correction: Tween<[f32; 2]>,
    pub angle_correction: Tween<f32>,
    pub opacity_correction: Tween<f32>,
    pub transforms: Vec<Transform>,
    /// Video controls (speed %, volume %); seeks are applied by the player.
    pub video_speed: i32,
    pub video_volume: i32,
    pub video_seek: Option<i32>,
}

impl PictureFx {
    pub fn new() -> Self {
        Self {
            zoom: Tween { from: 100., to: 100., left: 0, total: 0 },
            zoom_correction: Tween { from: [100.; 2], to: [100.; 2], left: 0, total: 0 },
            video_speed: 100,
            video_volume: 100,
            ..Default::default()
        }
    }

    /// Applies effect `code` with parameters `p` over `frames`.
    pub fn apply(&mut self, code: i32, p: [i32; 3], frames: u32, extra: i32) {
        let color = p.map(|v| (v / 2).clamp(-100, 100) as f32);
        let pf = p.map(|v| v as f32);
        match code {
            0 => self.flash = Some(Pulse { color, left: frames.max(1), total: frames.max(1), in_out: false }),
            17 => self.flash = Some(Pulse { color, left: frames.max(1), total: frames.max(1), in_out: true }),
            1 => self.color = Tween::new(self.color.value(), color, frames),
            2 => self.shift = Tween::new(self.shift.value(), [pf[0], pf[1]], frames),
            12 => self.shift2 = Tween::new(self.shift2.value(), [pf[0], pf[1]], frames),
            3 => {
                self.shake = (p[2] > 0).then_some(ShakeFx { amp: [pf[0], pf[1]], count: p[2] as u32, period: frames.max(1), t: 0 });
            }
            4 => {
                self.zoom_point = [pf[0], pf[1]];
                self.zoom = Tween::new(self.zoom.value(), pf[2], frames);
            }
            5 | 6 => {
                self.blink = (frames > 0 && p != [0; 3]).then_some(Blink { color, period: frames, alternate: code == 5, t: 0 });
            }
            7 => {
                self.auto_zoom = (frames > 0 && (p[0] != 0 || p[1] != 0)).then_some(AutoZoom { amp: [pf[0], pf[1]], rest: p[2].max(0) as u32, period: frames, t: 0 });
            }
            8..=10 => {
                self.auto_pattern = Some(AutoPattern { first: p[0], last: p[1], interval: frames.max(1), mode: (code - 8) as u8, t: 0 });
            }
            11 => self.zoom_correction = Tween::new(self.zoom_correction.value(), [pf[0], pf[1]], frames),
            13 => self.angle_correction = Tween::new(self.angle_correction.value(), pf[0], frames),
            14 => self.opacity_correction = Tween::new(self.opacity_correction.value(), pf[0], frames),
            18 => self.video_speed = p[0].max(0),
            19 => self.video_seek = Some(p[0].max(0)),
            20 => self.video_volume = p[0].max(0),
            21 => self.transforms.push(Transform::Hsv(p[0], p[1], p[2])),
            22 => self.transforms.push(Transform::Monotone(p[0])),
            23 => self.transforms.push(Transform::Blur(p[0].clamp(1, 16))),
            24 => self.transforms.push(Transform::Invert),
            26 => self.transforms.push(Transform::Levels(p[0], p[1], p[2], extra)),
            25 => {
                let transforms = std::mem::take(&mut self.transforms);
                *self = Self { transforms, ..Self::new() };
            }
            27 => self.transforms.clear(),
            c => log::warn!("WOLF: picture effect {c}"),
        }
    }

    pub fn tick(&mut self) {
        if let Some(f) = &mut self.flash {
            f.left = f.left.saturating_sub(1);
            if f.left == 0 {
                self.flash = None;
            }
        }
        self.color.tick();
        self.shift.tick();
        self.shift2.tick();
        self.zoom.tick();
        self.zoom_correction.tick();
        self.angle_correction.tick();
        self.opacity_correction.tick();
        if let Some(s) = &mut self.shake {
            s.t += 1;
            if s.count < 100_000 && s.t >= s.count * s.period {
                self.shake = None;
            }
        }
        if let Some(b) = &mut self.blink {
            b.t += 1;
        }
        if let Some(a) = &mut self.auto_zoom {
            a.t += 1;
        }
        if let Some(a) = &mut self.auto_pattern {
            a.t += 1;
            let steps = (a.last - a.first).unsigned_abs() + 1;
            if a.mode == 0 && a.t >= steps * a.interval {
                self.auto_pattern = None;
            }
        }
    }

    /// The colour offset (percent) of the pulses and blinks now.
    fn pulse_color(&self) -> [f32; 3] {
        let mut c = [0.; 3];
        if let Some(f) = &self.flash {
            let k = if f.in_out {
                let half = f.total as f32 / 2.;
                1. - ((f.total - f.left) as f32 - half).abs() / half.max(1.)
            } else {
                f.left as f32 / f.total as f32
            };
            (0..3).for_each(|i| c[i] += f.color[i] * k);
        }
        if let Some(b) = &self.blink {
            let phase = (b.t % (2 * b.period)) as f32 / b.period as f32;
            let k = if b.alternate {
                if phase < 1. { 0. } else { 1. }
            } else {
                1. - (b.t % b.period) as f32 / b.period as f32
            };
            (0..3).for_each(|i| c[i] += b.color[i] * k);
        }
        c
    }
}

/// A picture as drawn: the 150 state with its effects.
pub struct Drawn {
    pub x: f32,
    pub y: f32,
    pub zoom: [f32; 2],
    pub angle: f32,
    pub opacity: f32,
    pub color: [i32; 3],
    pub pattern: i32,
}

pub fn compose(p: &Picture) -> Drawn {
    let fx = &p.fx;
    let (mut x, mut y) = (p.x, p.y);
    let s2 = fx.shift2.value();
    x += s2[0];
    y += s2[1];
    let corr = fx.zoom_correction.value();
    let mut zoom = [p.zoom[0] * corr[0] / 100., p.zoom[1] * corr[1] / 100.];
    if let Some(a) = &fx.auto_zoom {
        let cycle = a.period + a.rest;
        let t = a.t % cycle.max(1);
        if t < a.period {
            let k = (std::f32::consts::PI * t as f32 / a.period as f32).sin();
            zoom[0] *= 1. + a.amp[0] / 100. * k;
            zoom[1] *= 1. + a.amp[1] / 100. * k;
        }
    }
    // Zoom about a point scales the position around it too.
    let z = fx.zoom.value() / 100.;
    if (z - 1.).abs() > f32::EPSILON {
        let [cx, cy] = fx.zoom_point;
        x = cx + (x - cx) * z;
        y = cy + (y - cy) * z;
        zoom = [zoom[0] * z, zoom[1] * z];
    }
    let s = fx.shift.value();
    x += s[0];
    y += s[1];
    if let Some(sh) = &fx.shake {
        let k = (std::f32::consts::TAU * sh.t as f32 / sh.period as f32).sin();
        x += sh.amp[0] * k;
        y += sh.amp[1] * k;
    }
    let pulse = fx.pulse_color();
    let adj = fx.color.value();
    let color = [0, 1, 2].map(|i| (p.color[i] as f32 + adj[i] + pulse[i]).round().clamp(0., 200.) as i32);
    let pattern = match &fx.auto_pattern {
        Some(a) => {
            let steps = (a.last - a.first).abs() + 1;
            let k = (a.t / a.interval) as i32;
            let dir = if a.last >= a.first { 1 } else { -1 };
            let i = match a.mode {
                0 => k.min(steps - 1),
                1 => k % steps,
                _ => {
                    let cycle = (2 * steps - 2).max(1);
                    let r = k % cycle;
                    if r < steps { r } else { cycle - r }
                }
            };
            a.first + dir * i
        }
        None => p.pattern,
    };
    Drawn {
        x,
        y,
        zoom,
        angle: p.angle + fx.angle_correction.value() / 10.,
        opacity: (p.opacity + fx.opacity_correction.value()).clamp(0., 255.),
        color,
        pattern,
    }
}

/// The colour matrix of a transform (straight RGBA), or `None` when it is
/// not a matrix (hue rotation, blur).
pub fn transform_matrix(t: &Transform) -> Option<[[f32; 5]; 4]> {
    const L: [f32; 3] = [0.299, 0.587, 0.114];
    let id = |r: f32, g: f32, b: f32| [[r, 0., 0., 0., 0.], [0., g, 0., 0., 0.], [0., 0., b, 0., 0.], [0., 0., 0., 1., 0.]];
    Some(match *t {
        Transform::Hsv(_, s, v) => {
            // Saturation: −255 grey, 0 unchanged; value adds ±255.
            let k = 1. + s as f32 / 255.;
            let add = v as f32 / 255.;
            let mut m = id(1., 1., 1.);
            for (row, item) in m.iter_mut().enumerate().take(3) {
                for c in 0..3 {
                    item[c] = L[c] * (1. - k) + if row == c { k } else { 0. };
                }
                item[4] = add;
            }
            m
        }
        Transform::Monotone(h) => {
            let tint = hue_rgb(h);
            let mut m = id(0., 0., 0.);
            for row in 0..3 {
                for c in 0..3 {
                    m[row][c] = L[c] * tint[row];
                }
            }
            m
        }
        Transform::Invert => {
            let mut m = id(-1., -1., -1.);
            (0..3).for_each(|r| m[r][4] = 1.);
            m
        }
        Transform::Levels(a, b, c, d) => {
            let (a, b, c, d) = (a as f32, b.max(a + 1) as f32, c as f32, d as f32);
            let k = (d - c) / (b - a);
            let mut m = id(k, k, k);
            (0..3).for_each(|r| m[r][4] = (c - a * k) / 255.);
            m
        }
        Transform::Blur(_) => return None,
    })
}

/// A full-saturation colour of a hue (0 red, 120 green, 240 blue), as
/// channel weights for the monotone tint.
fn hue_rgb(h: i32) -> [f32; 3] {
    let h = h.rem_euclid(360) as f32 / 60.;
    let x = 1. - (h % 2. - 1.).abs();
    let (r, g, b) = match h as i32 {
        0 => (1., x, 0.),
        1 => (x, 1., 0.),
        2 => (0., 1., x),
        3 => (0., x, 1.),
        4 => (x, 0., 1.),
        _ => (1., 0., x),
    };
    // Keep the luminance of grey (a tint of full brightness).
    let l = 0.299 * r + 0.587 * g + 0.114 * b;
    [r / l.max(0.1), g / l.max(0.1), b / l.max(0.1)].map(|v| v.min(4.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tweens_and_patterns() {
        let mut fx = PictureFx::new();
        fx.apply(2, [10, 20, 0], 2, 0);
        assert_eq!(fx.shift.value(), [0., 0.]);
        fx.tick();
        assert_eq!(fx.shift.value(), [5., 10.]);
        fx.tick();
        assert_eq!(fx.shift.value(), [10., 20.]);
        fx.apply(10, [1, 3, 0], 1, 0);
        let mut seen = Vec::new();
        let p = Picture { pattern: 1, fx: fx.clone(), ..Picture::default() };
        let mut p = p;
        for _ in 0..6 {
            seen.push(compose(&p).pattern);
            p.fx.tick();
        }
        assert_eq!(seen, [1, 2, 3, 2, 1, 2]);
    }
}
