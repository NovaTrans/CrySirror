// SPDX-License-Identifier: MPL-2.0
//! NURBS curves of `.efkcurve` files (Effekseer.Curve.h, CurveLoader).
use crate::reader::Reader;
use anyhow::Result;
use glam::Vec3;

#[derive(Clone, Debug, Default)]
pub struct Curve {
    points: Vec<[f64; 4]>,
    knots: Vec<f64>,
    order: i32,
    length: f32,
}
impl Curve {
    pub fn load(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let _converter_version = r.i32()?;
        let n = r.count(1 << 16)?;
        let mut points = Vec::with_capacity(n);
        for _ in 0..n {
            let mut p = [0f64; 4];
            for v in &mut p {
                *v = f64::from_le_bytes(r.bytes(8)?.try_into().unwrap());
            }
            points.push(p);
        }
        let k = r.count(1 << 16)?;
        let mut knots = Vec::with_capacity(k);
        for _ in 0..k {
            knots.push(f64::from_le_bytes(r.bytes(8)?.try_into().unwrap()));
        }
        let order = r.i32()?;
        let (_step, _kind, _dimension) = (r.i32()?, r.i32()?, r.i32()?);
        let mut length = 0f32;
        for w in points.windows(2) {
            let a = Vec3::new(w[0][0] as f32, w[0][1] as f32, w[0][2] as f32);
            let b = Vec3::new(w[1][0] as f32, w[1][1] as f32, w[1][2] as f32);
            length += (b - a).length();
        }
        Ok(Self { points, knots, order, length })
    }
    pub fn length(&self) -> f32 {
        self.length
    }
    fn basis(knot: &[f64], j: usize, p: usize, t: f64) -> f64 {
        if knot.is_empty() || knot.len() - 1 < j + p + 1 {
            return f64::NAN;
        }
        if t < knot[j] || t > knot[j + p + 1] {
            return 0.;
        }
        if p == 0 {
            return 1.;
        }
        if p == 1 && t == knot[j + 1] {
            return 1.;
        }
        let d1 = if knot[j + p] == knot[j] { 0. } else { (t - knot[j]) * Self::basis(knot, j, p - 1, t) / (knot[j + p] - knot[j]) };
        let d2 = if knot[j + p + 1] == knot[j + 1] { 0. } else { (knot[j + p + 1] - t) * Self::basis(knot, j + 1, p - 1, t) / (knot[j + p + 1] - knot[j + 1]) };
        d1 + d2
    }
    pub fn point(&self, t: f32, magnification: f32) -> Vec3 {
        if self.points.is_empty() || self.knots.is_empty() {
            return Vec3::ZERO;
        }
        if t == 0. {
            let p = self.points[0];
            return Vec3::new((p[0] * f64::from(magnification)) as f32, (p[1] * f64::from(magnification)) as f32, (p[2] * f64::from(magnification)) as f32);
        }
        let mut knot = self.knots.clone();
        knot.push(self.knots[self.knots.len() - 1] + 1.);
        let rate = (knot[knot.len() - 1] - 1.) as f32;
        let p = self.order.max(0) as usize;
        let bs: Vec<f64> = (0..self.points.len()).map(|j| self.points[j][3] * Self::basis(&knot, j, p, f64::from(t * rate))).collect();
        let w_sum: f64 = bs.iter().filter(|v| !v.is_nan()).sum();
        let mut ans = Vec3::ZERO;
        for (pt, b) in self.points.iter().zip(&bs) {
            let k = *b as f32 / w_sum as f32;
            let d = Vec3::new(pt[0] as f32 * magnification * k, pt[1] as f32 * magnification * k, pt[2] as f32 * magnification * k);
            if !d.is_nan() {
                ans += d;
            }
        }
        ans
    }
}
