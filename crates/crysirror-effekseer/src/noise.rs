// SPDX-License-Identifier: MPL-2.0
//! Turbulence noise of force fields (Noise/PerlinNoise.h, Noise/CurlNoise.cpp):
//! improved Perlin noise with Effekseer's LCG permutation, its curl, and the
//! 8³ packed vector grid of the light variant.
use crate::value::Rand;
use glam::Vec3;

#[derive(Clone, Debug)]
pub struct Perlin {
    p: [u8; 512],
}
impl Perlin {
    pub fn new(seed: u32) -> Self {
        let mut s = seed;
        let mut rand = || {
            // 32-bit unsigned arithmetic as the original's uint32_t seed.
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345) & 2_147_483_647;
            (s % 0x7fff) as f32 / (0x7fff - 1) as f32
        };
        let mut p = [0u8; 512];
        for (i, v) in p.iter_mut().take(256).enumerate() {
            *v = i as u8;
        }
        for i in 0..256 {
            let target = (rand() * 255.) as usize;
            p.swap(i, target);
        }
        for i in 0..256 {
            p[256 + i] = p[i];
        }
        Self { p }
    }
    fn grad(hash: u8, x: f32, y: f32, z: f32) -> f32 {
        let h = hash & 15;
        let u = if h < 8 { x } else { y };
        let v = if h < 4 {
            y
        } else if h == 12 || h == 14 {
            x
        } else {
            z
        };
        (if h & 1 == 0 { u } else { -u }) + (if h & 2 == 0 { v } else { -v })
    }
    fn fade(t: f32) -> f32 {
        t * t * t * ((t * ((t * 6.) - 15.)) + 10.)
    }
    fn lerp(t: f32, a: f32, b: f32) -> f32 {
        a + t * (b - a)
    }
    /// `SetNoise`: signed noise in about -1..1.
    pub fn signed(&self, pos: Vec3) -> f32 {
        let fl = pos.floor();
        let xi = (fl.x as i32 & 0xff) as usize;
        let yi = (fl.y as i32 & 0xff) as usize;
        let zi = (fl.z as i32 & 0xff) as usize;
        let f = pos - fl;
        let (u, v, w) = (Self::fade(f.x), Self::fade(f.y), Self::fade(f.z));
        let p = &self.p;
        let a0 = p[xi] as usize + yi;
        let a1 = p[a0] as usize + zi;
        let a2 = p[a0 + 1] as usize + zi;
        let b0 = p[xi + 1] as usize + yi;
        let b1 = p[b0] as usize + zi;
        let b2 = p[b0 + 1] as usize + zi;
        let hashes1 = [p[a1], p[a2], p[a1 + 1], p[a2 + 1]];
        let hashes2 = [p[b1], p[b2], p[b1 + 1], p[b2 + 1]];
        let vy = [f.y, f.y - 1., f.y, f.y - 1.];
        let vz = [f.z, f.z, f.z - 1., f.z - 1.];
        let vv: [f32; 4] = std::array::from_fn(|i| {
            let g1 = Self::grad(hashes1[i], f.x, vy[i], vz[i]);
            let g2 = Self::grad(hashes2[i], f.x - 1., vy[i], vz[i]);
            g1 + u * (g2 - g1)
        });
        Self::lerp(w, Self::lerp(v, vv[0], vv[1]), Self::lerp(v, vv[2], vv[3]))
    }
    pub fn octave(&self, octaves: i32, mut pos: Vec3) -> f32 {
        let mut value = 0.;
        let mut amp = 1.;
        for _ in 0..octaves.max(0) {
            value += self.signed(pos) * amp;
            pos *= 2.;
            amp *= 0.5;
        }
        value * 0.5 + 0.5
    }
}

fn axis_noises(seed: i32) -> [Perlin; 3] {
    // `seed % n` and the products follow C++ int semantics.
    [
        Perlin::new(seed as u32),
        Perlin::new(seed.wrapping_mul(seed % 1949 + 5) as u32),
        Perlin::new(seed.wrapping_mul(seed % 3541 + 10) as u32),
    ]
}

#[derive(Clone, Debug)]
pub enum Turbulence {
    /// `CurlNoise`.
    Curl { noise: Box<[Perlin; 3]>, scale: f32, octave: i32 },
    /// `LightCurlNoise`: packed 8-bit vectors on an 8³ grid.
    Light { field: Box<[u32; 512]>, scale: f32 },
}
const GRID_MASK: i32 = 255;
fn pack(v: Vec3) -> u32 {
    let q = |c: f32| ((c + 1.) * 0.5 * GRID_MASK as f32) as i32;
    let c = |c: f32| q(c).clamp(0, GRID_MASK) as u32;
    c(v.x) | (c(v.y) << 8) | (c(v.z) << 16)
}
fn unpack(v: u32) -> Vec3 {
    let c = |s: u32| ((v >> s) & 0xff) as f32 * (2. / GRID_MASK as f32) - 1.;
    Vec3::new(c(0), c(8), c(16))
}
impl Turbulence {
    pub fn curl(seed: i32, scale: f32, octave: i32) -> Self {
        Turbulence::Curl { noise: Box::new(axis_noises(seed)), scale, octave }
    }
    pub fn light(seed: i32, scale: f32, octave: i32) -> Self {
        let [x, y, z] = axis_noises(seed);
        let mut random = Rand::new(0);
        let mut field = Box::new([0u32; 512]);
        for zi in 0..8 {
            for yi in 0..8 {
                for xi in 0..8 {
                    let p = Vec3::new(xi as f32, yi as f32, zi as f32) * (1. / 8.);
                    let mut v = (Vec3::new(x.octave(octave, p), y.octave(octave, p), z.octave(octave, p)) - Vec3::splat(0.5)) * 2.;
                    if v.length() < 0.00001 {
                        v = Vec3::new(random.range(-1., 1.), random.range(-1., 1.), random.range(-1., 1.));
                    }
                    if v.length() < 0.00001 {
                        v.z = 0.1;
                    }
                    field[(zi * 8 + yi) * 8 + xi] = pack(v);
                }
            }
        }
        Turbulence::Light { field, scale }
    }
    pub fn get(&self, pos: Vec3) -> Vec3 {
        match self {
            Turbulence::Curl { noise, scale, octave } => {
                let pos = pos * *scale;
                let e = 1. / 1024.;
                let [xn, yn, zn] = &**noise;
                let o = *octave;
                let nx = |v: Vec3| Vec3::new(0., yn.octave(o, v), zn.octave(o, v));
                let ny = |v: Vec3| Vec3::new(xn.octave(o, v), 0., zn.octave(o, v));
                let nz = |v: Vec3| Vec3::new(xn.octave(o, v), yn.octave(o, v), 0.);
                let (dx, dy, dz) = (Vec3::new(e, 0., 0.), Vec3::new(0., e, 0.), Vec3::new(0., 0., e));
                let px = nx(pos + dx) - nx(pos - dx);
                let py = ny(pos + dy) - ny(pos - dy);
                let pz = nz(pos + dz) - nz(pos - dz);
                Vec3::new(py.z - pz.y, pz.x - px.z, px.y - py.x) * (1. / (e * 2.))
            }
            Turbulence::Light { field, scale } => {
                let v = pos * *scale * 8.;
                // Frac as the original: truncate, then add 1 when the sign
                // bit is set (also for -0.0).
                let frac = |x: f32| {
                    let f = x - (x as i32) as f32;
                    if f.is_sign_negative() { f + 1. } else { f }
                };
                let vf = Vec3::new(frac(v.x), frac(v.y), frac(v.z));
                let vi = [(v.x - vf.x) as i32, (v.y - vf.y) as i32, (v.z - vf.z) as i32];
                let i1 = vi.map(|c| (c & 7) as usize);
                let i2 = vi.map(|c| (c.wrapping_add(1) & 7) as usize);
                let g = |x: usize, y: usize, z: usize| unpack(field[(z * 8 + y) * 8 + x]);
                let (xf, yf, zf) = (vf.x, vf.y, vf.z);
                let v00 = g(i1[0], i1[1], i2[2]) * zf + g(i1[0], i1[1], i1[2]) * (1. - zf);
                let v10 = g(i2[0], i1[1], i2[2]) * zf + g(i2[0], i1[1], i1[2]) * (1. - zf);
                let v01 = g(i1[0], i2[1], i2[2]) * zf + g(i1[0], i2[1], i1[2]) * (1. - zf);
                let v11 = g(i2[0], i2[1], i2[2]) * zf + g(i2[0], i2[1], i1[2]) * (1. - zf);
                let v0 = v01 * yf + v00 * (1. - yf);
                let v1 = v11 * yf + v10 * (1. - yf);
                v1 * xf + v0 * (1. - xf)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn perlin_permutation_and_range() {
        let n = Perlin::new(1);
        let mut seen = [false; 256];
        for &v in &n.p[..256] {
            seen[v as usize] = true;
        }
        assert!(seen.iter().all(|&s| s), "permutation");
        assert_eq!(n.p[..256], n.p[256..]);
        // Lattice points have zero signed noise.
        assert_eq!(n.signed(Vec3::new(3., 4., 5.)), 0.);
        let v = n.octave(2, Vec3::new(0.3, 0.7, 0.1));
        assert!((0.0..=1.0).contains(&v));
        let pk = unpack(pack(Vec3::new(-1., 0., 1.)));
        assert!((pk - Vec3::new(-1., -0.0039, 1.)).abs().max_element() < 0.01, "{pk}");
    }
}
