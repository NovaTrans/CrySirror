// SPDX-License-Identifier: MIT
//! Bishop BSG and GSA images.
//!
//! Format reference: GARbro `ArcFormats/Bishop/ImageBSG.cs` and
//! `ImageGSA.cs` at `b09ee4570ccb1daf6ac56710ee8934dc0b8baeb0` (MIT, morkt
//! 2015/2017); see `SOURCE.json`. Both formats store rows bottom-up; this
//! module flips them into the shared top-left `ImageSurface` contract.
//!
//! BSG stores three colour modes crossed with three compression modes: 0
//! BGRA32, 1 BGR32 in three bytes per pixel, and 2 indexed8 with a
//! 256-entry BGRX palette. Compression 0 is raw; 1 is a per-channel RLE; 2
//! is a per-channel LZ whose literal stream is delta-coded. GSA is a 2x2
//! block predictor over planes (alpha first for BGRA32), read through a
//! least-significant-bit-first stream.
use anyhow::{Context, Result, ensure};
use crysirror_image::{DecoderRegistry, ImageDecoder, ImageSurface, rgba_len};
use std::sync::Arc;

/// Standalone image signature of one BSG frame.
pub const BSS_GRAPHICS_SIGNATURE: &[u8] = b"BSS-Graphics\0";
/// Layer container signature; `composition_parts` splits it into frames.
pub const BSS_COMPOSITION_SIGNATURE: &[u8] = b"BSS-Composition\0";

/// GARbro's `GsaFormat.Signature` constant `0x4D428E8C` is compared against a
/// little-endian u32, so the file starts with these bytes.
pub const GSA_SIGNATURE: [u8; 4] = [0x8C, 0x8E, 0x42, 0x4D];
const BSG_HEADER_LEN: usize = 0x40;
const GSA_HEADER_LEN: usize = 0xD8;
const BSG_COLOR_MODES: u8 = 3;
const BSG_COMPRESSION_MODES: u8 = 3;

/// Standalone `BSS-Graphics` image. A `BSS-Composition` container is not one
/// image; split it with [`crate::archive::composition_parts`] first.
pub fn decode_bsg(bytes: &[u8]) -> Result<ImageSurface> {
    if bytes.starts_with(BSS_COMPOSITION_SIGNATURE) {
        anyhow::bail!("BSS-Composition needs composition_parts layer split");
    }
    ensure!(
        bytes.len() >= BSG_HEADER_LEN,
        "BSG header is shorter than {BSG_HEADER_LEN} bytes"
    );
    ensure!(
        bytes.starts_with(BSS_GRAPHICS_SIGNATURE),
        "BSG signature mismatch"
    );
    let width = u32::from(u16::from_le_bytes(field(bytes, 0x16)?));
    let height = u32::from(u16::from_le_bytes(field(bytes, 0x18)?));
    rgba_len(width, height)?;
    let color = bytes[0x30];
    ensure!(
        color < BSG_COLOR_MODES,
        "unsupported BSG color mode {color}"
    );
    let compression = bytes[0x31];
    ensure!(
        compression < BSG_COMPRESSION_MODES,
        "unsupported BSG compression mode {compression}"
    );
    let stride = if color == 2 { 1usize } else { 4 };
    let plane_count = match color {
        0 => 4,
        1 => 3,
        _ => 1,
    };
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .context("BSG pixel count overflow")?;
    let unpacked = i32::from_le_bytes(field(bytes, 0x12)?);
    ensure!(unpacked >= 0, "BSG unpacked size is negative");
    // The declared size bounds the plane buffer, it does not have to equal it:
    // the decoder allocates the exact pixel extent and every write is checked.
    ensure!(
        unpacked as usize >= pixels * stride,
        "BSG unpacked size {unpacked} cannot hold {width}x{height} color mode {color}"
    );
    let data_offset = i32::from_le_bytes(field(bytes, 0x32)?);
    let data_size = i32::from_le_bytes(field(bytes, 0x36)?);
    ensure!(
        data_offset >= 0 && data_size >= 0,
        "BSG data range is negative"
    );
    let data_start = data_offset as usize;
    let data_end = data_start
        .checked_add(data_size as usize)
        .context("BSG data range overflow")?;
    ensure!(
        data_end <= bytes.len(),
        "BSG data range {data_start}..{data_end} leaves the {}-byte source",
        bytes.len()
    );
    let data = &bytes[data_start..data_end];
    let palette_offset = i32::from_le_bytes(field(bytes, 0x3A)?);
    let palette = if color == 2 && palette_offset != 0 {
        ensure!(palette_offset > 0, "BSG palette offset is negative");
        let start = palette_offset as usize;
        let end = start
            .checked_add(256 * 4)
            .context("BSG palette range overflow")?;
        ensure!(
            end <= bytes.len(),
            "BSG palette range {start}..{end} leaves the {}-byte source",
            bytes.len()
        );
        Some(&bytes[start..end])
    } else {
        None
    };
    let mut planes = vec![0u8; pixels * stride];
    match compression {
        0 => unpack_bsg_raw(data, &mut planes, color, pixels)?,
        1 => {
            let mut stream = BsgStream { bytes: data, at: 0 };
            for plane in 0..plane_count {
                unpack_bsg_rle(&mut stream, &mut planes, plane, stride)?;
            }
            ensure!(
                stream.at == data.len(),
                "BSG RLE data carries {} trailing bytes",
                data.len() - stream.at
            );
        }
        _ => {
            let mut stream = BsgStream { bytes: data, at: 0 };
            for plane in 0..plane_count {
                unpack_bsg_lz(&mut stream, &mut planes, plane, stride)?;
            }
            ensure!(
                stream.at == data.len(),
                "BSG LZ data carries {} trailing bytes",
                data.len() - stream.at
            );
        }
    }
    let mut rgba = vec![0u8; pixels * 4];
    for row in 0..height as usize {
        let source = (height as usize - 1 - row) * width as usize * stride;
        let target = row * width as usize * 4;
        for column in 0..width as usize {
            let from = source + column * stride;
            let to = target + column * 4;
            match color {
                0 => {
                    rgba[to] = planes[from + 2];
                    rgba[to + 1] = planes[from + 1];
                    rgba[to + 2] = planes[from];
                    rgba[to + 3] = planes[from + 3];
                }
                1 => {
                    rgba[to] = planes[from + 2];
                    rgba[to + 1] = planes[from + 1];
                    rgba[to + 2] = planes[from];
                    rgba[to + 3] = 0xFF;
                }
                _ => {
                    let index = planes[from];
                    if let Some(palette) = palette {
                        let entry = usize::from(index) * 4;
                        rgba[to] = palette[entry + 2];
                        rgba[to + 1] = palette[entry + 1];
                        rgba[to + 2] = palette[entry];
                    } else {
                        // Observed hit masks store no palette; the byte is a
                        // coverage index, so it maps to its own grey level.
                        rgba[to] = index;
                        rgba[to + 1] = index;
                        rgba[to + 2] = index;
                    }
                    rgba[to + 3] = 0xFF;
                }
            }
        }
    }
    Ok(ImageSurface {
        width,
        height,
        rgba,
    })
}

fn field<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N]> {
    bytes
        .get(at..at + N)
        .with_context(|| format!("BSG field at {at} is truncated"))?
        .try_into()
        .map_err(|_| anyhow::anyhow!("BSG field at {at} is truncated"))
}

fn unpack_bsg_raw(data: &[u8], planes: &mut [u8], color: u8, pixels: usize) -> Result<()> {
    if color == 1 {
        ensure!(
            data.len() == pixels * 3,
            "BSG raw BGR32 data is {} bytes, expected {}",
            data.len(),
            pixels * 3
        );
        for (pixel, source) in data.chunks_exact(3).enumerate() {
            let target = pixel * 4;
            planes[target..target + 3].copy_from_slice(source);
        }
    } else {
        ensure!(
            data.len() == planes.len(),
            "BSG raw data is {} bytes, expected {}",
            data.len(),
            planes.len()
        );
        planes.copy_from_slice(data);
    }
    Ok(())
}

struct BsgStream<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl BsgStream<'_> {
    fn u8(&mut self) -> Result<u8> {
        let byte = *self
            .bytes
            .get(self.at)
            .with_context(|| format!("BSG stream is truncated at {}", self.at))?;
        self.at += 1;
        Ok(byte)
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.field()?))
    }

    fn field<const N: usize>(&mut self) -> Result<[u8; N]> {
        let end = self
            .at
            .checked_add(N)
            .context("BSG stream offset overflow")?;
        let bytes = self
            .bytes
            .get(self.at..end)
            .with_context(|| format!("BSG stream is truncated at {}", self.at))?;
        self.at = end;
        Ok(bytes.try_into()?)
    }
}

fn unpack_bsg_rle(stream: &mut BsgStream, planes: &mut [u8], plane: usize, stride: usize) -> Result<()> {
    let remaining = stream.i32()?;
    ensure!(remaining >= 0, "BSG RLE plane declares {remaining} bytes");
    let mut remaining = remaining as usize;
    let mut target = plane;
    while remaining > 0 {
        let count = stream.u8()? as i8;
        remaining -= 1;
        if count >= 0 {
            for _ in 0..=count {
                ensure!(
                    remaining > 0,
                    "BSG RLE literal run exceeds the {remaining} declared bytes"
                );
                let value = stream.u8()?;
                remaining -= 1;
                *planes
                    .get_mut(target)
                    .context("BSG RLE output overruns the image")? = value;
                target += stride;
            }
        } else {
            ensure!(
                remaining > 0,
                "BSG RLE repeat run misses its value byte"
            );
            let value = stream.u8()?;
            remaining -= 1;
            for _ in 0..1 - i16::from(count) {
                *planes
                    .get_mut(target)
                    .context("BSG RLE output overruns the image")? = value;
                target += stride;
            }
        }
    }
    Ok(())
}

fn unpack_bsg_lz(stream: &mut BsgStream, planes: &mut [u8], plane: usize, stride: usize) -> Result<()> {
    let control = stream.u8()?;
    let declared = stream.i32()?;
    ensure!(
        declared >= 5,
        "BSG LZ plane declares {declared} bytes, shorter than its five-byte header"
    );
    let mut remaining = (declared - 5) as usize;
    let mut target = plane;
    while remaining > 0 {
        let byte = stream.u8()?;
        remaining -= 1;
        if byte == control {
            ensure!(remaining > 0, "BSG LZ escape is truncated");
            let mut distance = stream.u8()?;
            remaining -= 1;
            if distance != control {
                ensure!(remaining > 0, "BSG LZ match is truncated");
                let count = stream.u8()?;
                remaining -= 1;
                if distance > control {
                    distance -= 1;
                }
                let distance = usize::from(distance) * stride;
                ensure!(distance > 0, "BSG LZ match has zero distance");
                ensure!(
                    target >= distance,
                    "BSG LZ match at {target} reaches before the plane start"
                );
                for _ in 0..count {
                    let source = *planes
                        .get(target - distance)
                        .context("BSG LZ match reads outside the image")?;
                    *planes
                        .get_mut(target)
                        .context("BSG LZ output overruns the image")? = source;
                    target += stride;
                }
                continue;
            }
        }
        *planes
            .get_mut(target)
            .context("BSG LZ literal overruns the image")? = byte;
        target += stride;
    }
    let mut at = plane + stride;
    while at < planes.len() {
        planes[at] = planes[at].wrapping_add(planes[at - stride]);
        at += stride;
    }
    Ok(())
}

/// GSA image (`g01`-`g12`, `gs1`-`gs9`, `.gsa`). Types 3 and 0x83 decode to
/// BGR24; every other type decodes to BGRA32 with the alpha plane first. The
/// high bit selects 5-6-5 to 8-8-8 expansion.
pub fn decode_gsa(bytes: &[u8]) -> Result<ImageSurface> {
    ensure!(
        bytes.len() >= GSA_HEADER_LEN,
        "GSA header is shorter than {GSA_HEADER_LEN} bytes"
    );
    ensure!(bytes[..4] == GSA_SIGNATURE, "GSA signature mismatch");
    let kind = i32::from_le_bytes(field(bytes, 0xC0).context("GSA type field")?);
    let width = u32::from_le_bytes(field::<4>(bytes, 0xC4).context("GSA width field")?);
    let height = u32::from_le_bytes(field::<4>(bytes, 0xC8).context("GSA height field")?);
    rgba_len(width, height)?;
    ensure!(
        width.is_multiple_of(2),
        "GSA width {width} is not a multiple of the 2x2 block"
    );
    let bgr24 = kind == 3 || kind == 0x83;
    let pixel = if bgr24 { 3usize } else { 4 };
    let stride = if bgr24 {
        (width as usize * 3 + 3) & !3
    } else {
        width as usize * 4
    };
    let rows = (height as usize + 1) & !1;
    let mut planes = vec![
        0u8;
        stride
            .checked_mul(rows)
            .context("GSA pixel byte count overflow")?
    ];
    let mut bits = LsbBits {
        bytes: &bytes[GSA_HEADER_LEN..],
        at: 0,
    };
    if bgr24 {
        for plane in 0..3 {
            unpack_gsa_plane(&mut bits, &mut planes, plane, width as usize, height as usize, stride, pixel)?;
        }
    } else {
        for plane in [3usize, 0, 1, 2] {
            unpack_gsa_plane(&mut bits, &mut planes, plane, width as usize, height as usize, stride, pixel)?;
        }
    }
    if kind & 0x80 != 0 {
        for row in 0..height as usize {
            let mut at = row * stride;
            for _ in 0..width as usize {
                planes[at] <<= 3;
                planes[at + 1] <<= 2;
                planes[at + 2] <<= 2;
                at += pixel;
            }
        }
    }
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    for row in 0..height as usize {
        let source = (height as usize - 1 - row) * stride;
        let target = row * width as usize * 4;
        for column in 0..width as usize {
            let from = source + column * pixel;
            let to = target + column * 4;
            rgba[to] = planes[from + 2];
            rgba[to + 1] = planes[from + 1];
            rgba[to + 2] = planes[from];
            rgba[to + 3] = if bgr24 { 0xFF } else { planes[from + 3] };
        }
    }
    Ok(ImageSurface {
        width,
        height,
        rgba,
    })
}

struct LsbBits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl LsbBits<'_> {
    fn get(&mut self, count: u32) -> Result<u32> {
        let mut value = 0u32;
        for bit in 0..count {
            let index = self.at / 8;
            let byte = *self
                .bytes
                .get(index)
                .with_context(|| format!("GSA bit stream is truncated at bit {}", self.at))?;
            value |= u32::from((byte >> (self.at % 8)) & 1) << bit;
            self.at += 1;
        }
        Ok(value)
    }
}

fn unpack_gsa_plane(
    bits: &mut LsbBits,
    planes: &mut [u8],
    plane: usize,
    width: usize,
    height: usize,
    stride: usize,
    pixel: usize,
) -> Result<()> {
    let mut row = plane;
    let mut y = 0;
    while y < height {
        let mut at = row;
        let mut x = 0;
        while x < width {
            match bits.get(3)? {
                0 => gsa_copy_block(planes, at, stride, pixel)?,
                1 => gsa_delta_block(bits, planes, at, stride, pixel, 1, 0x00, false)?,
                2 => gsa_delta_block(bits, planes, at, stride, pixel, 2, 0xFF, false)?,
                3 => gsa_delta_block(bits, planes, at, stride, pixel, 3, 0xFD, false)?,
                4 => gsa_delta_block(bits, planes, at, stride, pixel, 4, 0xF9, true)?,
                5 => gsa_direct_block(bits, planes, at, stride, pixel, 6)?,
                6 => gsa_direct_block(bits, planes, at, stride, pixel, 7)?,
                _ => gsa_direct_block(bits, planes, at, stride, pixel, 8)?,
            }
            at += pixel * 2;
            x += 2;
        }
        row += 2 * stride;
        y += 2;
    }
    Ok(())
}

fn gsa_read(planes: &[u8], at: isize) -> Result<u8> {
    ensure!(
        at >= 0 && (at as usize) < planes.len(),
        "GSA block predictor reads outside the pixel buffer"
    );
    Ok(planes[at as usize])
}

fn gsa_write(planes: &mut [u8], at: usize, value: u8) -> Result<()> {
    *planes
        .get_mut(at)
        .context("GSA block write leaves the pixel buffer")? = value;
    Ok(())
}

fn gsa_copy_block(planes: &mut [u8], at: usize, stride: usize, pixel: usize) -> Result<()> {
    let at = at as isize;
    let pixel = pixel as isize;
    let stride = stride as isize;
    let quad = [
        gsa_read(planes, at - 2 * pixel)?,
        gsa_read(planes, at - pixel)?,
        gsa_read(planes, at + stride - 2 * pixel)?,
        gsa_read(planes, at + stride - pixel)?,
    ];
    let base = at as usize;
    gsa_write(planes, base, quad[0])?;
    gsa_write(planes, base + pixel as usize, quad[1])?;
    gsa_write(planes, base + stride as usize, quad[2])?;
    gsa_write(planes, base + stride as usize + pixel as usize, quad[3])?;
    Ok(())
}

fn gsa_delta_block(
    bits: &mut LsbBits,
    planes: &mut [u8],
    at: usize,
    stride: usize,
    pixel: usize,
    count: u32,
    bias: u8,
    two_rows: bool,
) -> Result<()> {
    let base = at as isize;
    let bpp = pixel as isize;
    let stride = stride as isize;
    let sources = if two_rows {
        [
            base - 2 * stride,
            base - 2 * stride + bpp,
            base - stride,
            base - stride + bpp,
        ]
    } else {
        [
            base - 2 * bpp,
            base - bpp,
            base + stride - 2 * bpp,
            base + stride - bpp,
        ]
    };
    let targets = [0isize, bpp, stride, stride + bpp];
    for index in 0..4 {
        let predictor = gsa_read(planes, sources[index])?;
        let delta = bits.get(count)? as u8;
        let value = bias.wrapping_add(delta).wrapping_add(predictor);
        gsa_write(planes, (base + targets[index]) as usize, value)?;
    }
    Ok(())
}

fn gsa_direct_block(
    bits: &mut LsbBits,
    planes: &mut [u8],
    at: usize,
    stride: usize,
    pixel: usize,
    count: u32,
) -> Result<()> {
    for offset in [0, pixel, stride, stride + pixel] {
        let value = bits.get(count)? as u8;
        gsa_write(planes, at + offset, value)?;
    }
    Ok(())
}

/// `bsg` decoder adapter for the shared registry.
pub struct BsgDecoder;

impl ImageDecoder for BsgDecoder {
    fn decode(&self, bytes: &[u8]) -> Result<ImageSurface> {
        decode_bsg(bytes)
    }
}

/// `gsa`, `g01`-`g12` and `gs1`-`gs9` decoder adapter for the shared registry.
pub struct GsaDecoder;

impl ImageDecoder for GsaDecoder {
    fn decode(&self, bytes: &[u8]) -> Result<ImageSurface> {
        decode_gsa(bytes)
    }
}

/// Register every Bishop image extension. The shared registry owns duplicate
/// detection, so a second call returns its `duplicate image decoder` error.
pub fn register_decoders(registry: &mut DecoderRegistry) -> Result<()> {
    registry.register("bsg", Arc::new(BsgDecoder))?;
    let gsa: Arc<dyn ImageDecoder> = Arc::new(GsaDecoder);
    registry.register("gsa", gsa.clone())?;
    for number in 1..=12 {
        registry.register(&format!("g{number:02}"), gsa.clone())?;
    }
    for number in 1..=9 {
        registry.register(&format!("gs{number}"), gsa.clone())?;
    }
    Ok(())
}
