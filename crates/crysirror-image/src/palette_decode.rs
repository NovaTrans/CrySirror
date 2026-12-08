// SPDX-License-Identifier: MPL-2.0
//! Palette-preserving decode of indexed PNG, BMP and XYZ images.
//!
//! Engines that key transparency on a palette slot (rather than a colour)
//! need the original indices; a straight RGBA decode loses them when two
//! slots share one colour. Truecolour inputs return `None` so callers can
//! fall back to [`crate::decode_standard`].
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Debug, PartialEq)]
pub struct PalettedImage {
    pub width: u32,
    pub height: u32,
    pub palette: Vec<[u8; 3]>,
    pub indices: Vec<u8>,
}

impl PalettedImage {
    /// RGBA expansion; pixels using `key` become fully transparent.
    pub fn to_rgba(&self, key: Option<u8>) -> crate::ImageSurface {
        let mut rgba = Vec::with_capacity(self.indices.len() * 4);
        for &i in &self.indices {
            let c = self.palette.get(usize::from(i)).copied().unwrap_or([0; 3]);
            rgba.extend([c[0], c[1], c[2], if Some(i) == key { 0 } else { 255 }]);
        }
        crate::ImageSurface { width: self.width, height: self.height, rgba }
    }
}

fn checked_pixels(w: u32, h: u32) -> Result<usize> {
    ensure!(w > 0 && h > 0 && w <= 8192 && h <= 8192, "paletted image dimensions {w}x{h}");
    Ok(w as usize * h as usize)
}

pub fn decode_paletted(bytes: &[u8]) -> Result<Option<PalettedImage>> {
    ensure!(bytes.len() <= crate::MAX_DECODED_BYTES, "encoded image exceeds 64 MiB");
    if bytes.starts_with(b"\x89PNG") {
        png(bytes)
    } else if bytes.starts_with(b"BM") {
        bmp(bytes)
    } else if bytes.starts_with(b"XYZ1") {
        xyz(bytes).map(Some)
    } else {
        Ok(None)
    }
}

fn png(bytes: &[u8]) -> Result<Option<PalettedImage>> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    if info.color_type != png::ColorType::Indexed {
        return Ok(None);
    }
    let (w, h) = (info.width, info.height);
    let n = checked_pixels(w, h)?;
    let depth = info.bit_depth as u8;
    let palette: Vec<[u8; 3]> = info
        .palette
        .as_ref()
        .context("indexed PNG without palette")?
        .chunks_exact(3)
        .map(|c| [c[0], c[1], c[2]])
        .collect();
    let mut buf = vec![0; reader.output_buffer_size().context("PNG size")?];
    let frame = reader.next_frame(&mut buf)?;
    let stride = frame.line_size;
    let mut indices = Vec::with_capacity(n);
    for y in 0..h as usize {
        let row = &buf[y * stride..(y + 1) * stride];
        for x in 0..w as usize {
            indices.push(unpack(row, x, depth));
        }
    }
    Ok(Some(PalettedImage { width: w, height: h, palette, indices }))
}

fn unpack(row: &[u8], x: usize, depth: u8) -> u8 {
    match depth {
        8 => row[x],
        4 => (row[x / 2] >> (4 - (x % 2) * 4)) & 0xf,
        2 => (row[x / 4] >> (6 - (x % 4) * 2)) & 0x3,
        _ => (row[x / 8] >> (7 - x % 8)) & 1,
    }
}

fn le16(b: &[u8], o: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(b.get(o..o + 2).context("BMP header")?.try_into()?))
}
fn le32(b: &[u8], o: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(b.get(o..o + 4).context("BMP header")?.try_into()?))
}

fn bmp(b: &[u8]) -> Result<Option<PalettedImage>> {
    let offset = le32(b, 10)? as usize;
    let header = le32(b, 14)? as usize;
    ensure!(header >= 40, "OS/2 bitmaps are not supported");
    let w = le32(b, 18)? as i32;
    let raw_h = le32(b, 22)? as i32;
    let depth = le16(b, 28)?;
    let compression = le32(b, 30)?;
    if depth > 8 {
        return Ok(None);
    }
    ensure!(matches!(depth, 1 | 4 | 8), "BMP depth {depth}");
    let (h, top_down) = (raw_h.unsigned_abs(), raw_h < 0);
    let n = checked_pixels(w as u32, h)?;
    let mut colors = le32(b, 46)? as usize;
    if colors == 0 {
        colors = 1 << depth;
    }
    ensure!(colors <= 256, "BMP palette size");
    let table = 14 + header;
    let mut palette = Vec::with_capacity(colors);
    for i in 0..colors {
        let p = b.get(table + i * 4..table + i * 4 + 3).context("BMP palette")?;
        palette.push([p[2], p[1], p[0]]);
    }
    let w = w as usize;
    let mut rows = vec![0u8; n];
    match compression {
        0 => {
            let stride = (w * depth as usize).div_ceil(32) * 4;
            for y in 0..h as usize {
                let start = offset + y * stride;
                let row = b.get(start..start + stride).context("BMP pixels truncated")?;
                for x in 0..w {
                    rows[y * w + x] = unpack(row, x, depth as u8);
                }
            }
        }
        1 if depth == 8 => rle8(&b[offset.min(b.len())..], w, h as usize, &mut rows)?,
        c => bail!("BMP compression {c}"),
    }
    let mut indices = Vec::with_capacity(n);
    for y in 0..h as usize {
        let src = if top_down { y } else { h as usize - 1 - y };
        indices.extend_from_slice(&rows[src * w..(src + 1) * w]);
    }
    Ok(Some(PalettedImage { width: w as u32, height: h, palette, indices }))
}

/// Run-length encoded 8-bit rows, stored bottom-up like uncompressed data.
fn rle8(data: &[u8], w: usize, h: usize, out: &mut [u8]) -> Result<()> {
    let (mut x, mut y, mut i) = (0usize, 0usize, 0usize);
    let mut put = |x: usize, y: usize, v: u8| {
        if x < w && y < h {
            out[y * w + x] = v;
        }
    };
    while i + 1 < data.len() {
        let (count, value) = (data[i] as usize, data[i + 1]);
        i += 2;
        if count > 0 {
            for _ in 0..count {
                put(x, y, value);
                x += 1;
            }
            continue;
        }
        match value {
            0 => (x, y) = (0, y + 1),
            1 => break,
            2 => {
                let d = data.get(i..i + 2).context("RLE delta")?;
                x += d[0] as usize;
                y += d[1] as usize;
                i += 2;
            }
            n => {
                let n = n as usize;
                let run = data.get(i..i + n).context("RLE literal")?;
                for &v in run {
                    put(x, y, v);
                    x += 1;
                }
                i += n + (n & 1);
            }
        }
    }
    Ok(())
}

/// RPG Maker 2000 XYZ: "XYZ1", width and height, then zlib of a 256-entry RGB
/// palette followed by one index per pixel.
fn xyz(b: &[u8]) -> Result<PalettedImage> {
    let w = u32::from(le16(b, 4)?);
    let h = u32::from(le16(b, 6)?);
    let n = checked_pixels(w, h)?;
    let data = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&b[8..], 768 + n)
        .map_err(|e| anyhow::anyhow!("XYZ inflate: {e:?}"))?;
    ensure!(data.len() == 768 + n, "XYZ size mismatch");
    let palette = data[..768].chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    Ok(PalettedImage { width: w, height: h, palette, indices: data[768..].to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bmp_xyz_and_png_keep_duplicate_palette_slots_apart() {
        // 2x2, palette slot 0 and 1 are both black; index 0 must stay keyed.
        let mut bmp = Vec::new();
        let pixels = [[0u8, 1, 0, 0], [2, 0, 0, 0]];
        let off = 14 + 40 + 3 * 4;
        bmp.extend(b"BM");
        bmp.extend(((off + 8) as u32).to_le_bytes());
        bmp.extend([0; 4]);
        bmp.extend((off as u32).to_le_bytes());
        bmp.extend(40u32.to_le_bytes());
        bmp.extend(2i32.to_le_bytes());
        bmp.extend(2i32.to_le_bytes());
        bmp.extend(1u16.to_le_bytes());
        bmp.extend(8u16.to_le_bytes());
        bmp.extend([0; 16]);
        bmp.extend(3u32.to_le_bytes());
        bmp.extend([0; 4]);
        bmp.extend([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 0]);
        for row in pixels {
            bmp.extend(row);
        }
        let image = decode_paletted(&bmp).unwrap().unwrap();
        // Bottom-up rows: the last stored row is the top.
        assert_eq!(image.indices, [2, 0, 0, 1]);
        let rgba = image.to_rgba(Some(0));
        assert_eq!(&rgba.rgba[4..8], &[0, 0, 0, 0]);
        assert_eq!(&rgba.rgba[12..16], &[0, 0, 0, 255]);

        let mut raw = vec![0u8; 768];
        raw[3..6].copy_from_slice(&[9, 8, 7]);
        raw.extend([1, 0, 0, 1]);
        let mut xyz = b"XYZ1".to_vec();
        xyz.extend(2u16.to_le_bytes());
        xyz.extend(2u16.to_le_bytes());
        xyz.extend(miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
        let image = decode_paletted(&xyz).unwrap().unwrap();
        assert_eq!(image.indices, [1, 0, 0, 1]);
        assert_eq!(image.palette[1], [9, 8, 7]);

        let mut png_bytes = Vec::new();
        {
            let mut e = png::Encoder::new(&mut png_bytes, 3, 1);
            e.set_color(png::ColorType::Indexed);
            e.set_depth(png::BitDepth::Four);
            e.set_palette(vec![0, 0, 0, 0, 0, 0, 1, 2, 3]);
            e.write_header().unwrap().write_image_data(&[0x12, 0x00]).unwrap();
        }
        let image = decode_paletted(&png_bytes).unwrap().unwrap();
        assert_eq!(image.indices, [1, 2, 0]);
    }
}
