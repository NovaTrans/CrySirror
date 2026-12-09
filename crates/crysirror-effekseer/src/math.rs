// SPDX-License-Identifier: MPL-2.0
//! Effekseer's 4×3 matrices (`Matrix43`/`SIMD::Mat43f`): row vectors,
//! v' = v·M, rows 0–2 the linear part and row 3 the translation.
use glam::{Mat4, Vec3};

/// `Effekseer::NormalizeAngle`: into about -pi..pi, rounding half away from 0.
pub fn normalize_angle(angle: f32) -> f32 {
    let ofs = f32::from_bits((angle.to_bits() & 0x8000_0000) | 0x3F00_0000);
    angle - ((angle * 0.159154943 + ofs) as i32) as f32 * 6.283185307
}
/// `Effekseer::SinCos`: degree-10 Taylor polynomials after normalisation,
/// evaluated in the original's operation order. Rotation matrices built
/// from Euler angles use this instead of the C library.
pub fn sin_cos(x: f32) -> (f32, f32) {
    let x = normalize_angle(x);
    let x2 = x * x;
    let x4 = x * x * x * x;
    let x6 = x * x * x * x * x * x;
    let x8 = x * x * x * x * x * x * x * x;
    let x10 = x * x * x * x * x * x * x * x * x * x;
    let s = x * (1.0 - x2 / 6.0 + x4 / 120.0 - x6 / 5040.0 + x8 / 362880.0 - x10 / 39916800.0);
    let c = 1.0 - x2 / 2.0 + x4 / 24.0 - x6 / 720.0 + x8 / 40320.0 - x10 / 3628800.0;
    (s, c)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat43 {
    pub m: [[f32; 3]; 4],
}
impl Default for Mat43 {
    fn default() -> Self {
        Self::IDENTITY
    }
}
impl Mat43 {
    pub const IDENTITY: Mat43 = Mat43 { m: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., 0.]] };
    pub fn translation(t: Vec3) -> Self {
        let mut r = Self::IDENTITY;
        r.m[3] = t.to_array();
        r
    }
    pub fn scaling(s: Vec3) -> Self {
        Mat43 { m: [[s.x, 0., 0.], [0., s.y, 0.], [0., 0., s.z], [0., 0., 0.]] }
    }
    /// `RotationZXY(rz, rx, ry)`.
    pub fn rotation_zxy(rz: f32, rx: f32, ry: f32) -> Self {
        let sc = |a: f32| if a != 0. { sin_cos(a) } else { (0., 1.) };
        let (sx, cx) = sc(rx);
        let (sy, cy) = sc(ry);
        let (sz, cz) = sc(rz);
        Mat43 {
            m: [
                [cz * cy + sz * sx * sy, sz * cx, cz * -sy + sz * sx * cy],
                [-sz * cy + cz * sx * sy, cz * cx, -sz * -sy + cz * sx * cy],
                [cx * sy, -sx, cx * cy],
                [0., 0., 0.],
            ],
        }
    }
    pub fn rotation_axis(axis: Vec3, angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self::rotation_axis_sc(axis, s, c)
    }
    pub fn rotation_axis_sc(a: Vec3, s: f32, c: f32) -> Self {
        let cc = 1. - c;
        Mat43 {
            m: [
                [cc * a.x * a.x + c, cc * a.x * a.y + a.z * s, cc * a.z * a.x - a.y * s],
                [cc * a.x * a.y - a.z * s, cc * a.y * a.y + c, cc * a.y * a.z + a.x * s],
                [cc * a.z * a.x + a.y * s, cc * a.y * a.z - a.x * s, cc * a.z * a.z + c],
                [0., 0., 0.],
            ],
        }
    }
    pub fn rotation_x(a: f32) -> Self {
        let (s, c) = sin_cos(a);
        Mat43 { m: [[1., 0., 0.], [0., c, s], [0., -s, c], [0., 0., 0.]] }
    }
    pub fn rotation_y(a: f32) -> Self {
        let (s, c) = sin_cos(a);
        Mat43 { m: [[c, 0., -s], [0., 1., 0.], [s, 0., c], [0., 0., 0.]] }
    }
    pub fn rotation_z(a: f32) -> Self {
        let (s, c) = sin_cos(a);
        Mat43 { m: [[c, s, 0.], [-s, c, 0.], [0., 0., 1.], [0., 0., 0.]] }
    }
    /// v·self·rhs.
    pub fn mul(&self, rhs: &Mat43) -> Mat43 {
        let mut r = [[0f32; 3]; 4];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = self.m[i][0] * rhs.m[0][j] + self.m[i][1] * rhs.m[1][j] + self.m[i][2] * rhs.m[2][j];
                if i == 3 {
                    *v += rhs.m[3][j];
                }
            }
        }
        Mat43 { m: r }
    }
    pub fn transform_point(&self, v: Vec3) -> Vec3 {
        let m = &self.m;
        Vec3::new(
            v.x * m[0][0] + v.y * m[1][0] + v.z * m[2][0] + m[3][0],
            v.x * m[0][1] + v.y * m[1][1] + v.z * m[2][1] + m[3][1],
            v.x * m[0][2] + v.y * m[1][2] + v.z * m[2][2] + m[3][2],
        )
    }
    pub fn transform_vector(&self, v: Vec3) -> Vec3 {
        let m = &self.m;
        Vec3::new(
            v.x * m[0][0] + v.y * m[1][0] + v.z * m[2][0],
            v.x * m[0][1] + v.y * m[1][1] + v.z * m[2][1],
            v.x * m[0][2] + v.y * m[1][2] + v.z * m[2][2],
        )
    }
    pub fn row(&self, i: usize) -> Vec3 {
        Vec3::from_array(self.m[i])
    }
    pub fn set_row(&mut self, i: usize, v: Vec3) {
        self.m[i] = v.to_array();
    }
    pub fn translation_part(&self) -> Vec3 {
        self.row(3)
    }
    /// Scale, rotation and translation (`GetSRT`): row lengths, normalized rows.
    pub fn srt(&self) -> (Vec3, Mat43, Vec3) {
        let s = Vec3::new(self.row(0).length(), self.row(1).length(), self.row(2).length());
        let t = self.row(3);
        if s.x == 0. && s.y == 0. && s.z == 0. {
            return (Vec3::ZERO, Mat43::IDENTITY, t);
        }
        let mut r = Mat43::IDENTITY;
        for i in 0..3 {
            let len = [s.x, s.y, s.z][i];
            r.set_row(i, if len != 0. { self.row(i) / len } else { self.row(i) });
        }
        (s, r, t)
    }
    pub fn from_srt(s: Vec3, r: &Mat43, t: Vec3) -> Mat43 {
        let mut m = Mat43 { m: [[0.; 3]; 4] };
        m.set_row(0, r.row(0) * s.x);
        m.set_row(1, r.row(1) * s.y);
        m.set_row(2, r.row(2) * s.z);
        m.set_row(3, t);
        m
    }
    pub fn scale_part(&self) -> Vec3 {
        Vec3::new(self.row(0).length(), self.row(1).length(), self.row(2).length())
    }
    pub fn is_valid(&self) -> bool {
        self.m.iter().flatten().all(|v| v.is_finite())
    }
    /// Column-vector 4×4 equivalent (for projection with glam).
    pub fn to_mat4(&self) -> Mat4 {
        let m = &self.m;
        Mat4::from_cols_array(&[m[0][0], m[0][1], m[0][2], 0., m[1][0], m[1][1], m[1][2], 0., m[2][0], m[2][1], m[2][2], 0., m[3][0], m[3][1], m[3][2], 1.])
    }
    /// `SIMD::Quaternionf::FromMatrix` of a rotation matrix (x, y, z, w).
    pub fn quaternion(&self) -> [f32; 4] {
        let m = &self.m;
        let tr = m[0][0] + m[1][1] + m[2][2];
        if tr > 0. {
            let qw = (tr + 1.).sqrt() / 2.;
            [(m[1][2] - m[2][1]) / (4. * qw), (m[2][0] - m[0][2]) / (4. * qw), (m[0][1] - m[1][0]) / (4. * qw), qw]
        } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
            let qx = (m[0][0] - m[1][1] - m[2][2] + 1.).sqrt() / 2.;
            [qx, (m[1][0] + m[0][1]) / (4. * qx), (m[2][0] + m[0][2]) / (4. * qx), (m[1][2] - m[2][1]) / (4. * qx)]
        } else if m[1][1] > m[2][2] {
            let qy = (m[1][1] - m[0][0] - m[2][2] + 1.).sqrt() / 2.;
            [(m[1][0] + m[0][1]) / (4. * qy), qy, (m[2][1] + m[1][2]) / (4. * qy), (m[2][0] - m[0][2]) / (4. * qy)]
        } else {
            let qz = (m[2][2] - m[0][0] - m[1][1] + 1.).sqrt() / 2.;
            [(m[2][0] + m[0][2]) / (4. * qz), (m[2][1] + m[1][2]) / (4. * qz), qz, (m[0][1] - m[1][0]) / (4. * qz)]
        }
    }
    /// `Quaternionf::ToMatrix`.
    pub fn from_quaternion(q: [f32; 4]) -> Mat43 {
        let [x, y, z, w] = q;
        let (xx, yy, zz, ww) = (x * x, y * y, z * z, w * w);
        let (xy, xz, yz, xw, yw, zw) = (x * y, x * z, y * z, x * w, y * w, z * w);
        Mat43 {
            m: [
                [xx - yy - zz + ww, 2. * (xy + zw), 2. * (xz - yw)],
                [2. * (xy - zw), -xx + yy - zz + ww, 2. * (yz + xw)],
                [2. * (xz + yw), 2. * (yz - xw), -xx - yy + zz + ww],
                [0., 0., 0.],
            ],
        }
    }
    /// `Quaternionf::Slerp`.
    pub fn slerp(q1: [f32; 4], q2: [f32; 4], t: f32) -> [f32; 4] {
        let mut cosa = q1.iter().zip(&q2).map(|(a, b)| a * b).sum::<f32>();
        if cosa < 0. {
            return Self::slerp(q1, q2.map(|v| -v), t);
        }
        cosa = cosa.min(1.);
        let alpha = cosa.acos();
        if alpha < 0.00001 {
            return q1;
        }
        let (s1, s2, s) = (((1. - t) * alpha).sin(), (t * alpha).sin(), alpha.sin());
        std::array::from_fn(|i| q1[i] * s1 / s + q2[i] * s2 / s)
    }
    pub fn transpose3(&self) -> Mat43 {
        let mut r = Mat43::IDENTITY;
        for i in 0..3 {
            for j in 0..3 {
                r.m[i][j] = self.m[j][i];
            }
        }
        r
    }
    /// The linear part only (`Get3x3SubMatrix`).
    pub fn linear(&self) -> Mat43 {
        let mut r = *self;
        r.m[3] = [0.; 3];
        r
    }
    /// Linear interpolation of the matrix entries.
    pub fn lerp(a: &Mat43, b: &Mat43, t: f32) -> Mat43 {
        let mut r = *a;
        for i in 0..4 {
            for j in 0..3 {
                r.m[i][j] = a.m[i][j] + (b.m[i][j] - a.m[i][j]) * t;
            }
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn row_vector_composition_and_srt() {
        let a = Mat43::scaling(Vec3::new(2., 2., 2.));
        let b = Mat43::translation(Vec3::new(1., 0., 0.));
        // Scale first, then translate.
        assert_eq!(a.mul(&b).transform_point(Vec3::new(1., 1., 1.)), Vec3::new(3., 2., 2.));
        let r = Mat43::rotation_zxy(0., 0., std::f32::consts::FRAC_PI_2);
        let p = r.transform_point(Vec3::X);
        assert!((p - Vec3::new(0., 0., -1.)).length() < 1e-5, "{p}");
        let m = Mat43::from_srt(Vec3::new(2., 3., 4.), &r, Vec3::new(5., 6., 7.));
        let (s, _, t) = m.srt();
        assert!((s - Vec3::new(2., 3., 4.)).length() < 1e-5 && t == Vec3::new(5., 6., 7.));
    }
}
