// SPDX-License-Identifier: MPL-2.0
//! A horizontal slice of classic 3D gradient noise. The permutation repeats
//! every 289 lattice cells, with directions distributed over an octahedron.
use std::sync::OnceLock;

const PERIOD: usize = 289;

#[derive(Clone, Copy)]
pub struct Axis {
    lattice: usize,
    fraction: f32,
    fade: f32,
}

impl Axis {
    pub fn new(coordinate: f32) -> Self {
        let cell = coordinate.floor();
        let f = coordinate - cell;
        Self {
            lattice: cell.rem_euclid(PERIOD as f32) as usize % PERIOD,
            fraction: f,
            fade: f * f * f * (f * (f * 6. - 15.) + 10.),
        }
    }
}

/// Precomputed XY gradient directions at Z=0, shared by all slices.
pub struct GradientPlane {
    gradients: Vec<[f32; 2]>,
}

impl GradientPlane {
    pub fn shared() -> &'static Self {
        static PLANE: OnceLock<GradientPlane> = OnceLock::new();
        PLANE.get_or_init(|| {
            let permute = |i: usize| (34 * i + 1) * i % PERIOD;
            let directions: [[f32; 2]; PERIOD] = std::array::from_fn(|i| {
                let hash = i as f32 * (1. / 7.);
                let mut gx = hash.fract();
                let mut gy = (hash.floor() * (1. / 7.)).fract() - 0.5;
                let gz = 0.5 - gx.abs() - gy.abs();
                if gz <= 0. {
                    gx -= 0.5_f32.copysign(gx);
                    gy -= 0.5_f32.copysign(gy);
                }
                let norm = 1.792_842_9 - 0.853_734_73 * (gx * gx + gy * gy + gz * gz);
                [gx * norm, gy * norm]
            });
            // Duplicate the final column/row so interpolation never branches
            // at the repeating edge of a cell.
            let mut gradients = Vec::with_capacity((PERIOD + 1) * (PERIOD + 1));
            for y in 0..=PERIOD {
                for x in 0..=PERIOD {
                    let index = permute(permute(permute(x % PERIOD) + y % PERIOD));
                    gradients.push(directions[index]);
                }
            }
            Self { gradients }
        })
    }

    #[inline]
    pub fn sample(&self, x: Axis, y: Axis) -> f32 {
        let i = y.lattice * (PERIOD + 1) + x.lattice;
        let dot = |at: usize, dx: f32, dy: f32| {
            let g = self.gradients[at];
            g[0] * dx + g[1] * dy
        };
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let a = dot(i, x.fraction, y.fraction);
        let b = dot(i + PERIOD + 1, x.fraction, y.fraction - 1.);
        let c = dot(i + 1, x.fraction - 1., y.fraction);
        let d = dot(i + PERIOD + 2, x.fraction - 1., y.fraction - 1.);
        mix(mix(a, b, y.fade), mix(c, d, y.fade), x.fade)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn periodic_plane_is_continuous_and_zero_at_lattice_points() {
        let plane = GradientPlane::shared();
        let sample = |x, y| plane.sample(Axis::new(x), Axis::new(y));
        assert_eq!(sample(-2., 0.), 0.);
        assert_eq!(sample(-0.625, 1.125), sample(288.375, 290.125));
        assert!((sample(-0.0001, 0.5) - sample(0.0001, 0.5)).abs() < 0.001);
        assert!(sample(0.25, 0.75).abs() > 0.001);
    }
}
