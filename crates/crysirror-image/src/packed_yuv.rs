// SPDX-License-Identifier: MPL-2.0
//! Packed 4:2:2 YUV (YUY2/YUYV and UYVY, as DirectDraw overlay and capture
//! surfaces use) to RGB, BT.601 limited range with the integer conversion
//! Microsoft documents for 8-bit YUV (C = Y - 16, D = U - 128, E = V - 128;
//! R = (298C + 409E + 128) >> 8, G = (298C - 100D - 208E + 128) >> 8,
//! B = (298C + 516D + 128) >> 8, each clamped to 0..255).

/// Byte order of a packed 4:2:2 pixel pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackedYuv {
    /// Y0 U Y1 V (FourCC YUY2 / YUYV).
    Yuy2,
    /// U Y0 V Y1 (FourCC UYVY).
    Uyvy,
}

/// One BT.601 limited-range sample to 0x00RRGGBB.
pub fn yuv601_rgb(y: u8, u: u8, v: u8) -> u32 {
    let (c, d, e) = (i32::from(y) - 16, i32::from(u) - 128, i32::from(v) - 128);
    let clip = |x: i32| (x >> 8).clamp(0, 255) as u32;
    clip(298 * c + 409 * e + 128) << 16 | clip(298 * c - 100 * d - 208 * e + 128) << 8 | clip(298 * c + 516 * d + 128)
}

/// Rows of `width` pixels (`stride` bytes apart) to 0x00RRGGBB; an odd last
/// pixel uses its pair's chroma. Short input leaves missing pixels black.
pub fn packed_yuv_to_rgb(data: &[u8], width: usize, height: usize, stride: usize, order: PackedYuv) -> Vec<u32> {
    let mut out = vec![0u32; width * height];
    for y in 0..height {
        let Some(row) = data.get(y * stride..) else { break };
        for x in 0..width {
            let pair = (x / 2) * 4;
            let Some(p) = row.get(pair..pair + 4) else { break };
            let (y0, u, y1, v) = match order {
                PackedYuv::Yuy2 => (p[0], p[1], p[2], p[3]),
                PackedYuv::Uyvy => (p[1], p[0], p[3], p[2]),
            };
            out[y * width + x] = yuv601_rgb(if x % 2 == 0 { y0 } else { y1 }, u, v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_colors() {
        assert_eq!(yuv601_rgb(16, 128, 128), 0x000000);
        assert_eq!(yuv601_rgb(235, 128, 128), 0xffffff);
        // BT.601 75% bars: red Y=81 U=90 V=240, blue Y=41 U=240 V=110
        assert_eq!(yuv601_rgb(81, 90, 240), 0xff0000);
        assert_eq!(yuv601_rgb(41, 240, 110), 0x0000ff);
        let yuy2 = [235, 128, 16, 128];
        let uyvy = [128, 235, 128, 16];
        assert_eq!(packed_yuv_to_rgb(&yuy2, 2, 1, 4, PackedYuv::Yuy2), [0xffffff, 0]);
        assert_eq!(packed_yuv_to_rgb(&uyvy, 2, 1, 4, PackedYuv::Uyvy), [0xffffff, 0]);
    }
}
