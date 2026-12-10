// SPDX-License-Identifier: MPL-2.0
//! Minimal OpenEXR writer: one part, scanline, uncompressed RGBA in half or
//! full float. Rows are given top first (EXR increasing-Y line order).
use anyhow::{Result, ensure};

fn attribute(out: &mut Vec<u8>, name: &str, ty: &str, value: &[u8]) {
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    out.extend_from_slice(ty.as_bytes());
    out.push(0);
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value);
}

fn box2i(w: u32, h: u32) -> Vec<u8> {
    [0i32, 0, w as i32 - 1, h as i32 - 1].iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Encode `pixels` (RGBA, `width * height`, top row first). `float` writes
/// 32-bit channels, otherwise 16-bit half floats.
pub fn encode_exr(width: u32, height: u32, pixels: &[[f32; 4]], float: bool) -> Result<Vec<u8>> {
    ensure!(width > 0 && height > 0 && pixels.len() == width as usize * height as usize, "EXR pixel count");
    let mut out = vec![0x76, 0x2f, 0x31, 0x01, 2, 0, 0, 0];
    // Channels in alphabetical order: A, B, G, R.
    let mut chlist = Vec::new();
    for name in ["A", "B", "G", "R"] {
        chlist.extend_from_slice(name.as_bytes());
        chlist.push(0);
        chlist.extend_from_slice(&(if float { 2i32 } else { 1 }).to_le_bytes());
        chlist.extend_from_slice(&[0, 0, 0, 0]);
        chlist.extend_from_slice(&1i32.to_le_bytes());
        chlist.extend_from_slice(&1i32.to_le_bytes());
    }
    chlist.push(0);
    attribute(&mut out, "channels", "chlist", &chlist);
    attribute(&mut out, "compression", "compression", &[0]);
    attribute(&mut out, "dataWindow", "box2i", &box2i(width, height));
    attribute(&mut out, "displayWindow", "box2i", &box2i(width, height));
    attribute(&mut out, "lineOrder", "lineOrder", &[0]);
    attribute(&mut out, "pixelAspectRatio", "float", &1f32.to_le_bytes());
    attribute(&mut out, "screenWindowCenter", "v2f", &[0u8; 8]);
    attribute(&mut out, "screenWindowWidth", "float", &1f32.to_le_bytes());
    out.push(0);
    let size = if float { 4 } else { 2 };
    let line = width as usize * 4 * size;
    let table = out.len() + height as usize * 8;
    for y in 0..height as usize {
        out.extend_from_slice(&((table + y * (8 + line)) as u64).to_le_bytes());
    }
    for y in 0..height as usize {
        out.extend_from_slice(&(y as i32).to_le_bytes());
        out.extend_from_slice(&(line as u32).to_le_bytes());
        let row = &pixels[y * width as usize..(y + 1) * width as usize];
        for channel in [3, 2, 1, 0] {
            for p in row {
                if float {
                    out.extend_from_slice(&p[channel].to_le_bytes());
                } else {
                    out.extend_from_slice(&half::f16::from_f32(p[channel]).to_le_bytes());
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_has_offsets_pointing_at_each_scanline() {
        let px = vec![[1.0, 0.5, 0.25, 1.0]; 6];
        let exr = encode_exr(3, 2, &px, false).unwrap();
        assert_eq!(&exr[..4], &[0x76, 0x2f, 0x31, 0x01]);
        let header_end = exr.windows(13).position(|w| w == b"screenWindowW").unwrap();
        let table = exr[header_end..].iter().position(|&b| b == 0).unwrap() + header_end;
        let _ = table;
        // Two lines of 3 px x 4 channels x 2 bytes, each with an 8-byte prefix.
        let line = 3 * 4 * 2;
        let first = u64::from_le_bytes(exr[exr.len() - 2 * (8 + line) - 16..][..8].try_into().unwrap()) as usize;
        assert_eq!(first, exr.len() - 2 * (8 + line));
        assert_eq!(i32::from_le_bytes(exr[first..first + 4].try_into().unwrap()), 0);
        // R of the first pixel is the last channel block: half(1.0) = 0x3c00.
        let r = first + 8 + 3 * 3 * 2;
        assert_eq!(&exr[r..r + 2], &half::f16::from_f32(1.0).to_le_bytes());
    }
}
