// SPDX-License-Identifier: MPL-2.0
/// Pixel bounds of the destination copy used by a mesh part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackdropRegion {
    /// Top-left texel in the preceding render target.
    pub origin: [u32; 2],
    /// Width and height of the populated copy.
    pub extent: [u32; 2],
}

impl BackdropRegion {
    /// Float32 reciprocal cell counts and center offsets in the clipped texture.
    pub fn grid_coefficients(self, cell: u32) -> [f32; 4] {
        let [w, h] = self.extent.map(|n| n as f32);
        let side = cell as f32;
        let center = (side + 1.) * 0.5;
        [(w / side).recip(), (h / side).recip(), center / w, center / h]
    }

    fn aligned_to_grid(self, cell: u32, target: [u32; 2]) -> Self {
        let origin = self.origin.map(|p| p / cell * cell);
        let end = [0, 1].map(|i| {
            (self.origin[i] + self.extent[i])
                .div_ceil(cell)
                .saturating_mul(cell)
                .min(target[i])
        });
        Self {
            origin,
            extent: [end[0] - origin[0], end[1] - origin[1]],
        }
    }

    /// Bound the transformed vertices, clip to the target, then include the
    /// intersected grid cells. Their origin is aligned to the target's grid.
    pub fn clipped(
        positions: &[[f32; 2]],
        scale: [f32; 2],
        offset: [f32; 2],
        size: [u32; 2],
        cell: u32,
        stored_grid: bool,
    ) -> Option<Self> {
        if cell == 0 || size.contains(&0) || positions.is_empty() {
            return None;
        }
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for pos in positions {
            for axis in 0..2 {
                let coord = pos[axis] * scale[axis] + offset[axis];
                lo[axis] = lo[axis].min(coord);
                hi[axis] = hi[axis].max(coord);
            }
        }
        let (origin, end) = if stored_grid && cell > 1 {
            // The native copy is bounded in D3D9 pixel-center coordinates.
            // At an exact lower half-pixel the preceding texel is included.
            (lo.map(|v| ((v - 0.5).ceil() - 1.0).max(0.0) as u32),
             [0, 1].map(|i| ((hi[i] - 0.5).ceil() as u32).min(size[i])))
        } else {
            (lo.map(|n| n.max(0.0).floor() as u32),
             [0, 1].map(|i| (hi[i].ceil() as u32).min(size[i])))
        };
        let extent = [0, 1].map(|i| end[i].saturating_sub(origin[i]));
        (extent[0] > 0 && extent[1] > 0)
            .then(|| Self { origin, extent }.aligned_to_grid(cell, size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_copy_edges_change_after_crossing_the_half_pixel() {
        let bounds = |lo, hi, stored| {
            let rect = BackdropRegion::clipped(&[[10., lo], [80., hi]], [1.; 2],
                [0.; 2], [1280, 720], 25, stored).unwrap();
            (rect.origin[1], rect.origin[1] + rect.extent[1])
        };
        assert_eq!(bounds(400.4532, 664.942, true), (375, 675));
        assert_eq!(bounds(400.5, 625.5, true), (375, 625));
        assert_eq!(bounds(400.51, 625.51, true), (400, 650));
        assert_eq!(bounds(400.5, 625.5, false), (400, 650));
    }
}
