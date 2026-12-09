// SPDX-License-Identifier: MPL-2.0
//! Pixel formats, DIB headers and raster operations over 0x00RRGGBB pixels.
use super::{Bitmap, Brush, Pen, Store};
use crate::virtual_memory::AddressSpace;

type Result<T> = std::result::Result<T, u32>;
const INVALID_PARAMETER: u32 = 87;

/// A working copy of a bitmap's pixels.
pub struct Surface {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

fn expand(value: u32, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let v = (value & mask) >> shift;
    if bits >= 8 { v >> (bits - 8) } else { (v << (8 - bits)) | (v >> (2 * bits).saturating_sub(8).min(bits)) }
}
fn pack(c: u32, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let v = if bits >= 8 { c << (bits - 8) } else { c >> (8 - bits) };
    (v << shift) & mask
}

pub fn nearest(palette: &[u32], c: u32) -> u32 {
    let [_, r, g, b] = c.to_be_bytes().map(i32::from);
    palette
        .iter()
        .enumerate()
        .min_by_key(|(_, p)| {
            let [_, pr, pg, pb] = p.to_be_bytes().map(i32::from);
            (pr - r).pow(2) + (pg - g).pow(2) + (pb - b).pow(2)
        })
        .map_or(0, |(i, _)| i as u32)
}

impl Bitmap {
    fn masks_or_default(&self) -> [u32; 3] {
        self.masks.unwrap_or(match self.bpp {
            16 => [0x7c00, 0x03e0, 0x001f],
            _ => [0xff0000, 0x00ff00, 0x0000ff],
        })
    }
    fn bytes(&self, mem: &mut AddressSpace) -> Result<Vec<u8>> {
        let n = self.stride as usize * self.height as usize;
        match &self.store {
            Store::Host(b) => Ok(b.clone()),
            Store::Guest(addr) => {
                let mut out = vec![0; n];
                mem.read(*addr, &mut out).map_err(|_| 998u32)?;
                Ok(out)
            }
        }
    }
    fn put_bytes(&mut self, mem: &mut AddressSpace, data: Vec<u8>) -> Result<()> {
        match &mut self.store {
            Store::Host(b) => *b = data,
            Store::Guest(addr) => mem.write(*addr, &data).map_err(|_| 998u32)?,
        }
        Ok(())
    }

    /// Decode a row-major byte buffer in this bitmap's format.
    pub fn decode(&self, data: &[u8]) -> Surface {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut pixels = vec![0u32; w * h];
        let masks = self.masks_or_default();
        for y in 0..h {
            let row = if self.top_down { y } else { h - 1 - y };
            let line = &data[row * self.stride as usize..][..self.stride as usize];
            for x in 0..w {
                let index = |bits: usize| -> u32 {
                    let bit = x * bits;
                    let byte = line[bit / 8];
                    u32::from(byte >> (8 - bits - bit % 8) & ((1 << bits) - 1) as u8)
                };
                pixels[y * w + x] = match self.bpp {
                    1 | 4 | 8 => {
                        let i = if self.bpp == 8 { u32::from(line[x]) } else { index(self.bpp as usize) };
                        self.palette.get(i as usize).copied().unwrap_or(0)
                    }
                    16 => {
                        let v = u32::from(u16::from_le_bytes([line[x * 2], line[x * 2 + 1]]));
                        expand(v, masks[0]) << 16 | expand(v, masks[1]) << 8 | expand(v, masks[2])
                    }
                    24 => u32::from(line[x * 3 + 2]) << 16 | u32::from(line[x * 3 + 1]) << 8 | u32::from(line[x * 3]),
                    _ => {
                        let v = u32::from_le_bytes(line[x * 4..x * 4 + 4].try_into().unwrap());
                        expand(v, masks[0]) << 16 | expand(v, masks[1]) << 8 | expand(v, masks[2])
                    }
                };
            }
        }
        Surface { width: self.width, height: self.height, pixels }
    }

    pub fn encode(&self, surface: &Surface) -> Vec<u8> {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut data = vec![0u8; self.stride as usize * h];
        let masks = self.masks_or_default();
        for y in 0..h {
            let row = if self.top_down { y } else { h - 1 - y };
            let line = &mut data[row * self.stride as usize..][..self.stride as usize];
            for x in 0..w {
                let c = surface.pixels[y * w + x];
                match self.bpp {
                    1 | 4 => {
                        let bits = self.bpp as usize;
                        let i = nearest(&self.palette, c) as u8;
                        let bit = x * bits;
                        line[bit / 8] |= i << (8 - bits - bit % 8);
                    }
                    8 => line[x] = nearest(&self.palette, c) as u8,
                    16 => {
                        let [_, r, g, b] = c.to_be_bytes().map(u32::from);
                        let v = pack(r, masks[0]) | pack(g, masks[1]) | pack(b, masks[2]);
                        line[x * 2..x * 2 + 2].copy_from_slice(&(v as u16).to_le_bytes());
                    }
                    24 => line[x * 3..x * 3 + 3].copy_from_slice(&[c as u8, (c >> 8) as u8, (c >> 16) as u8]),
                    _ => {
                        let [_, r, g, b] = c.to_be_bytes().map(u32::from);
                        let v = pack(r, masks[0]) | pack(g, masks[1]) | pack(b, masks[2]);
                        line[x * 4..x * 4 + 4].copy_from_slice(&v.to_le_bytes());
                    }
                }
            }
        }
        data
    }

    pub fn load(&self, mem: &mut AddressSpace) -> Result<Surface> {
        Ok(self.decode(&self.bytes(mem)?))
    }
    pub fn save(&mut self, mem: &mut AddressSpace, surface: &Surface) -> Result<()> {
        let data = self.encode(surface);
        self.put_bytes(mem, data)
    }
    pub fn monochrome(&self) -> bool {
        self.bpp == 1 && !self.dib
    }
}

/// A parsed BITMAPINFO.
#[derive(Clone, Debug)]
pub struct DibInfo {
    pub width: u32,
    pub height: u32,
    pub top_down: bool,
    pub bpp: u16,
    pub compression: u32,
    pub size_image: u32,
    pub colors: Vec<u32>,
    pub masks: Option<[u32; 3]>,
    pub header_size: u32,
    pub table_bytes: u32,
}
impl DibInfo {
    pub fn stride(&self) -> u32 {
        (self.width * u32::from(self.bpp)).div_ceil(32) * 4
    }
    pub fn image_size(&self) -> u32 {
        self.stride() * self.height
    }
}

/// Bytes of a BITMAPINFO (header, bit masks and color table) given at
/// least the first 40 bytes (12 for a BITMAPCOREHEADER).
pub fn dib_info_size(bytes: &[u8], usage: u32) -> Result<usize> {
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or(INVALID_PARAMETER);
    let size = u32_at(0)? as usize;
    if size == 12 {
        let bpp = bytes.get(10..12).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or(INVALID_PARAMETER)?;
        return Ok(12 + if bpp <= 8 { 3 << bpp } else { 0 });
    }
    if size < 40 {
        return Err(INVALID_PARAMETER);
    }
    let bpp = bytes.get(14..16).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or(INVALID_PARAMETER)?;
    let compression = u32_at(16)?;
    let used = u32_at(32)?;
    let masks = if compression == 3 && size < 52 { 12 } else { 0 };
    let count = if bpp <= 8 { if used == 0 { 1u32 << bpp } else { used.min(1 << bpp) } } else { used };
    Ok(size + masks + count as usize * if usage == 1 { 2 } else { 4 })
}

/// Parse a BITMAPINFOHEADER/V4/V5 (or BITMAPCOREHEADER) plus color table.
/// `palette` maps DIB_PAL_COLORS indices through the DC's logical palette.
pub fn parse_dib(bytes: &[u8], usage: u32, palette: &[u32]) -> Result<DibInfo> {
    let u32_at = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or(INVALID_PARAMETER);
    let u16_at = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or(INVALID_PARAMETER);
    let size = u32_at(0)?;
    let (width, height, bpp, compression, size_image, used, quad) = if size == 12 {
        (u32::from(u16_at(4)?), i32::from(u16_at(6)? as i16), u16_at(10)?, 0, 0, 0, 3usize)
    } else if size >= 40 {
        (u32_at(4)?, u32_at(8)? as i32, u16_at(14)?, u32_at(16)?, u32_at(20)?, u32_at(32)?, 4)
    } else {
        return Err(INVALID_PARAMETER);
    };
    if width == 0 || width > 32767 || height == 0 || height.unsigned_abs() > 32767 || !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return Err(INVALID_PARAMETER);
    }
    if !matches!(compression, 0 | 3) {
        // RLE and JPEG/PNG passthrough DIBs are not decoded by this profile.
        return Err(INVALID_PARAMETER);
    }
    let mut at = size as usize;
    let masks = if compression == 3 {
        let m = if size >= 52 { [u32_at(40)?, u32_at(44)?, u32_at(48)?] } else {
            let m = [u32_at(at)?, u32_at(at + 4)?, u32_at(at + 8)?];
            at += 12;
            m
        };
        Some(m)
    } else {
        None
    };
    let count = if bpp <= 8 { if used == 0 { 1u32 << bpp } else { used.min(1 << bpp) } } else { used };
    let mut colors = Vec::with_capacity(count as usize);
    let start = at;
    for i in 0..count as usize {
        if usage == 1 {
            let index = u16_at(start + i * 2)? as usize;
            colors.push(palette.get(index).copied().unwrap_or(0));
        } else {
            let q = bytes.get(start + i * quad..start + i * quad + 3).ok_or(INVALID_PARAMETER)?;
            colors.push(u32::from(q[2]) << 16 | u32::from(q[1]) << 8 | u32::from(q[0]));
        }
    }
    let table_bytes = (start - size as usize) as u32 + count * if usage == 1 { 2 } else { quad as u32 };
    Ok(DibInfo {
        width,
        height: height.unsigned_abs(),
        top_down: height < 0,
        bpp,
        compression,
        size_image,
        colors,
        masks,
        header_size: size,
        table_bytes,
    })
}

/// A bitmap view of caller-supplied DIB bits.
pub fn dib_bitmap(info: &DibInfo) -> Bitmap {
    Bitmap {
        width: info.width,
        height: info.height,
        bpp: info.bpp,
        planes: 1,
        stride: info.stride(),
        top_down: info.top_down,
        dib: true,
        palette: info.colors.clone(),
        masks: info.masks,
        store: Store::Host(Vec::new()),
        selected: None,
    }
}

pub fn rop3(rop: u8, p: u32, s: u32, d: u32) -> u32 {
    match rop {
        0xcc => return s,
        0xf0 => return p,
        0xaa => return d,
        0x00 => return 0,
        0xff => return 0xffffff,
        _ => {}
    }
    let mut out = 0;
    for i in 0..8 {
        if rop >> i & 1 != 0 {
            let p = if i & 4 != 0 { p } else { !p };
            let s = if i & 2 != 0 { s } else { !s };
            let d = if i & 1 != 0 { d } else { !d };
            out |= p & s & d;
        }
    }
    out & 0xffffff
}

pub fn rop2(code: u32, p: u32, d: u32) -> u32 {
    let table = (code.wrapping_sub(1) & 15) as u8;
    let mut out = 0;
    for i in 0..4 {
        if table >> i & 1 != 0 {
            let p = if i & 2 != 0 { p } else { !p };
            let d = if i & 1 != 0 { d } else { !d };
            out |= p & d;
        }
    }
    out & 0xffffff
}

/// Whether a ROP3 code reads the pattern / source.
pub fn uses_pattern(rop: u8) -> bool {
    (rop >> 4 & 0x0f) != (rop & 0x0f)
}
pub fn uses_source(rop: u8) -> bool {
    (rop >> 2 & 0x33) != (rop & 0x33)
}

const HATCH: [[u8; 8]; 6] = [
    [0, 0, 0, 0xff, 0, 0, 0, 0],                          // HS_HORIZONTAL
    [0x08; 8],                                             // HS_VERTICAL
    [0x80, 0x40, 0x20, 0x10, 0x08, 0x04, 0x02, 0x01],      // HS_FDIAGONAL
    [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80],      // HS_BDIAGONAL
    [0x08, 0x08, 0x08, 0xff, 0x08, 0x08, 0x08, 0x08],      // HS_CROSS
    [0x81, 0x42, 0x24, 0x18, 0x18, 0x24, 0x42, 0x81],      // HS_DIAGCROSS
];

/// Brush color at a device pixel; None leaves the pixel (transparent hatch
/// gaps or a null brush).
pub fn brush_pixel(brush: &Brush, x: i32, y: i32, org: [i32; 2], bk: u32, opaque: bool) -> Option<u32> {
    match brush {
        Brush::Solid(c) => Some(*c),
        Brush::Null => None,
        Brush::Hatch(style, c) => {
            let row = HATCH.get(*style as usize)?[(y - org[1]).rem_euclid(8) as usize];
            if row >> (7 - (x - org[0]).rem_euclid(8)) & 1 != 0 {
                Some(*c)
            } else {
                opaque.then_some(bk)
            }
        }
        Brush::Pattern { width, height, pixels } => {
            let px = (x - org[0]).rem_euclid(*width as i32) as usize;
            let py = (y - org[1]).rem_euclid(*height as i32) as usize;
            pixels.get(py * *width as usize + px).copied()
        }
    }
}

impl Surface {
    pub fn get(&self, x: i32, y: i32) -> Option<u32> {
        (x >= 0 && y >= 0 && (x as u32) < self.width && (y as u32) < self.height)
            .then(|| self.pixels[y as usize * self.width as usize + x as usize])
    }
    pub fn set(&mut self, x: i32, y: i32, c: u32) {
        if x >= 0 && y >= 0 && (x as u32) < self.width && (y as u32) < self.height {
            self.pixels[y as usize * self.width as usize + x as usize] = c & 0xffffff;
        }
    }

    /// Fill a rectangle (exclusive right/bottom) with a brush under ROP2.
    pub fn fill(&mut self, rect: [i32; 4], brush: &Brush, org: [i32; 2], bk: u32, opaque: bool, rop: u32) {
        for y in rect[1].max(0)..rect[3].min(self.height as i32) {
            for x in rect[0].max(0)..rect[2].min(self.width as i32) {
                if let Some(p) = brush_pixel(brush, x, y, org, bk, opaque) {
                    let d = self.get(x, y).unwrap();
                    self.set(x, y, rop2(rop, p, d));
                }
            }
        }
    }

    /// Line from `a` to `b`, excluding the final point, with pen styles.
    pub fn line(&mut self, a: [i32; 2], b: [i32; 2], pen: &Pen, bk: u32, opaque: bool, rop: u32) {
        let style = pen.style & 0xf;
        if style == 5 {
            return;
        }
        let dashes: &[u32] = match style {
            1 if pen.width <= 1 => &[18, 6],
            2 if pen.width <= 1 => &[3, 3],
            3 if pen.width <= 1 => &[9, 6, 3, 6],
            4 if pen.width <= 1 => &[9, 3, 3, 3, 3, 3],
            _ => &[],
        };
        let (dx, dy) = ((b[0] - a[0]).abs(), -(b[1] - a[1]).abs());
        let (sx, sy) = (if a[0] < b[0] { 1 } else { -1 }, if a[1] < b[1] { 1 } else { -1 });
        let (mut x, mut y, mut err) = (a[0], a[1], dx + dy);
        let mut step = 0u32;
        let half = pen.width.max(1) as i32 / 2;
        while [x, y] != b {
            let on = if dashes.is_empty() {
                true
            } else {
                let period: u32 = dashes.iter().sum();
                let mut t = step % period;
                let mut on = true;
                for d in dashes {
                    if t < *d {
                        break;
                    }
                    t -= d;
                    on = !on;
                }
                on
            };
            let color = if on { Some(pen.color) } else { opaque.then_some(bk) };
            if let Some(c) = color {
                for oy in -half..=half.max(0) - if pen.width % 2 == 0 { 1 } else { 0 } {
                    for ox in -half..=half.max(0) - if pen.width % 2 == 0 { 1 } else { 0 } {
                        if let Some(d) = self.get(x + ox, y + oy) {
                            self.set(x + ox, y + oy, rop2(rop, c, d));
                        }
                    }
                }
            }
            step += 1;
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }
}

/// Map a source rectangle onto a destination rectangle (nearest sample;
/// negative extents mirror), calling `f(dx, dy, sx, sy)`.
pub fn stretch_map(dst: [i32; 4], src: [i32; 4], mut f: impl FnMut(i32, i32, i32, i32)) {
    let [dx, dy, dw, dh] = dst;
    let [sx, sy, sw, sh] = src;
    if dw == 0 || dh == 0 || sw == 0 || sh == 0 {
        return;
    }
    let mirror_x = (dw < 0) != (sw < 0);
    let mirror_y = (dh < 0) != (sh < 0);
    let (dx0, dw) = if dw < 0 { (dx + dw + 1, -dw) } else { (dx, dw) };
    let (dy0, dh) = if dh < 0 { (dy + dh + 1, -dh) } else { (dy, dh) };
    let (sx0, sw) = if sw < 0 { (sx + sw + 1, -sw) } else { (sx, sw) };
    let (sy0, sh) = if sh < 0 { (sy + sh + 1, -sh) } else { (sy, sh) };
    for j in 0..dh {
        let mut v = (i64::from(j) * i64::from(sh) / i64::from(dh)) as i32;
        if mirror_y {
            v = sh - 1 - v;
        }
        for i in 0..dw {
            let mut u = (i64::from(i) * i64::from(sw) / i64::from(dw)) as i32;
            if mirror_x {
                u = sw - 1 - u;
            }
            f(dx0 + i, dy0 + j, sx0 + u, sy0 + v);
        }
    }
}
