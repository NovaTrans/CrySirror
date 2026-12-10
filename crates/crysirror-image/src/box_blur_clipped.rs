// Copyright (C)2026 CrySirror contributors. MPL-2.0.
//! Two-dimensional box averages over the in-image part of a (2r+1)² window:
//! texels outside the image are not counted (no edge repeat), and one
//! truncating division follows the complete sum. RGB is averaged; alpha
//! keeps the source texel's value.
use crate::{ImageSurface, effects::MAX_EFFECT_PIXELS};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoxBlurClipped {
    /// Window radius; 0 copies the input.
    pub radius: u16,
    /// Reproduce sliding-window implementations that add the last row
    /// (column) a second time once the window first reaches past the far
    /// edge, and keep it twice from then on (LiveMaker's bitmap `Blur`,
    /// live102 0x6911C).
    #[serde(default)]
    pub repeat_far_edge: bool,
}

/// One axis of the sliding window: (first, last, last counted twice) per
/// position, in the update order of the native loop (remove, then add).
fn windows(len: usize, r: usize, repeat_far_edge: bool) -> Vec<(usize, usize, bool)> {
    let mut out = Vec::with_capacity(len);
    let (mut lo, mut hi, mut twice) = (0usize, r.min(len - 1), false);
    for p in 0..len {
        if p >= lo + r + 1 {
            lo += 1;
        }
        if hi + 1 == p + r {
            if hi + 1 < len {
                hi += 1;
            } else if repeat_far_edge {
                twice = true;
            }
        }
        out.push((lo, hi, twice));
    }
    out
}

impl BoxBlurClipped {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.radius <= 8192, "clipped blur radius limit");
        Ok(())
    }
    pub fn apply(&self, input: &ImageSurface, check: &dyn Fn() -> Result<()>) -> Result<ImageSurface> {
        self.validate()?;
        input.validate()?;
        ensure!(u64::from(input.width) * u64::from(input.height) <= MAX_EFFECT_PIXELS, "clipped blur pixel budget");
        let (w, h) = (input.width as usize, input.height as usize);
        let r = usize::from(self.radius);
        if r == 0 || w == 0 || h == 0 {
            return Ok(input.clone());
        }
        let rows = windows(h, r, self.repeat_far_edge);
        let cols = windows(w, r, self.repeat_far_edge);
        let src = &input.rgba;
        let mut out = src.clone();
        // Column sums of the current row window: r, g, b, count.
        let mut sum = vec![[0u64; 4]; w];
        let add_row = |sum: &mut [[u64; 4]], y: usize, sign: i64| {
            for (x, s) in sum.iter_mut().enumerate() {
                let p = &src[(y * w + x) * 4..][..3];
                for c in 0..3 {
                    s[c] = (s[c] as i64 + sign * i64::from(p[c])) as u64;
                }
                s[3] = (s[3] as i64 + sign) as u64;
            }
        };
        let (mut lo, mut hi, mut twice) = (0usize, 0usize, false);
        for y in 0..=rows[0].1 {
            add_row(&mut sum, y, 1);
        }
        hi = hi.max(rows[0].1);
        for (y, &(rlo, rhi, rtwice)) in rows.iter().enumerate() {
            if y % 64 == 0 {
                check()?;
            }
            while lo < rlo {
                add_row(&mut sum, lo, -1);
                lo += 1;
            }
            while hi < rhi {
                hi += 1;
                add_row(&mut sum, hi, 1);
            }
            if rtwice && !twice {
                add_row(&mut sum, h - 1, 1);
                twice = true;
            }
            let window = |a: usize, b: usize, extra: bool| {
                let mut t = [0u64; 4];
                for s in &sum[a..=b] {
                    for c in 0..4 {
                        t[c] += s[c];
                    }
                }
                if extra {
                    for c in 0..4 {
                        t[c] += sum[w - 1][c];
                    }
                }
                t
            };
            let (mut a, mut b, mut extra) = (cols[0].0, cols[0].1, false);
            let mut acc = window(a, b, false);
            for (x, &(clo, chi, ctwice)) in cols.iter().enumerate() {
                while a < clo {
                    for c in 0..4 {
                        acc[c] -= sum[a][c];
                    }
                    a += 1;
                }
                while b < chi {
                    b += 1;
                    for c in 0..4 {
                        acc[c] += sum[b][c];
                    }
                }
                if ctwice && !extra {
                    for c in 0..4 {
                        acc[c] += sum[w - 1][c];
                    }
                    extra = true;
                }
                let o = &mut out[(y * w + x) * 4..][..3];
                for c in 0..3 {
                    o[c] = (acc[c] / acc[3].max(1)) as u8;
                }
            }
        }
        Ok(ImageSurface { width: input.width, height: input.height, rgba: out })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(v: &[u8], w: u32) -> ImageSurface {
        ImageSurface { width: w, height: v.len() as u32 / w, rgba: v.iter().flat_map(|g| [*g, *g, *g, 255]).collect() }
    }

    #[test]
    fn clipped_window_counts_only_inside_texels() -> Result<()> {
        let img = gray(&[0, 30, 60, 90], 4);
        let out = BoxBlurClipped { radius: 1, repeat_far_edge: false }.apply(&img, &|| Ok(()))?;
        let r: Vec<u8> = out.rgba.chunks(4).map(|p| p[0]).collect();
        assert_eq!(r, vec![15, 30, 60, 75]);
        Ok(())
    }

    #[test]
    fn repeated_far_edge_counts_the_last_column_twice() -> Result<()> {
        // r = 1: from x = w − r = 3 the last texel is counted twice:
        // (60 + 90 + 90) / 3 = 80 instead of (60 + 90) / 2 = 75.
        let img = gray(&[0, 30, 60, 90], 4);
        let out = BoxBlurClipped { radius: 1, repeat_far_edge: true }.apply(&img, &|| Ok(()))?;
        let r: Vec<u8> = out.rgba.chunks(4).map(|p| p[0]).collect();
        assert_eq!(r, vec![15, 30, 60, 80]);
        assert_eq!(windows(4, 1, true), vec![(0, 1, false), (0, 2, false), (1, 3, false), (2, 3, true)]);
        Ok(())
    }
}
