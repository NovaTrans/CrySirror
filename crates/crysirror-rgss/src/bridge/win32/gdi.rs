// SPDX-License-Identifier: MPL-2.0
//! GDI32 exports over the shared `crysirror_win32::gdi` objects. Window and
//! screen DCs draw into per-window surfaces; the pixels an operation changes
//! on a visible window or the screen go to the screen layer (`screen.rs`)
//! shown over the game window.
use super::{
    kernel::{R, put32, text, word},
    memory::{read_bytes, read_fixed, store},
    null, state,
};
use anyhow::Result;
use crysirror_core::service::Glyph;
use crysirror_core::image_processing::{GlyphImageSpec, ImageProcessState};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::gdi::{
    self, Bitmap, Brush, Dc, Gdi, LogFont, Object, Pen, Store, Target, raster, text as gtext,
};

const INVALID_PARAMETER: u32 = 87;
const INVALID_HANDLE: u32 = 6;

pub(super) const EXPORTS: &[&str] = &[
    "BitBlt", "CreateBitmap", "CreateCompatibleBitmap", "CreateCompatibleDC", "CreateDIBSection",
    "CreateDIBitmap", "CreateFontA", "CreatePalette", "CreatePen", "CreateSolidBrush", "DeleteDC",
    "DeleteObject", "EnumFontFamiliesExA", "GetDCOrgEx", "GetDIBits", "GetDeviceCaps", "GetLayout",
    "GetObjectA", "GetPaletteEntries", "GetPixel", "GetStockObject", "GetSystemPaletteEntries",
    "GetTextExtentPoint32A", "GetTextExtentPoint32W", "GetTextMetricsA", "GetTextMetricsW", "LineDDA",
    "LineTo", "MoveToEx", "PatBlt", "PtVisible", "RealizePalette", "ResizePalette", "SelectObject",
    "SelectPalette", "SetBkColor", "SetBkMode", "SetBrushOrgEx", "SetDIBitsToDevice", "SetLayout",
    "SetPaletteEntries", "SetPixel", "SetROP2", "SetSystemPaletteUse", "SetTextAlign", "SetTextColor",
    "StretchBlt", "StretchDIBits", "TextOutA", "TextOutW",
    // Local companions.
    "CreateBrushIndirect", "CreateHatchBrush", "CreatePatternBrush", "CreateFontIndirectA",
    "GetCurrentObject", "GetObjectType", "SetStretchBltMode", "GetBkColor", "GetTextColor",
    "SetDCBrushColor", "SetDCPenColor", "Rectangle", "Ellipse", "SetDIBits", "GetBitmapBits",
    "SetBitmapBits", "GdiFlush",
];

/// Surface helpers: the bitmap a DC targets, with window sizes from USER32.
pub(super) fn target(b: &mut crate::bridge::Bridge, hdc: u32) -> R<u32> {
    let user = &b.win32_ui.user;
    b.win32_ui.gdi.target_bitmap(hdc, |hwnd| {
        user.client_rect(hwnd).map(|r| [r[2].max(1) as u32, r[3].max(1) as u32]).unwrap_or([1, 1])
    })
}

pub(super) fn with_surface<T>(vm: &mut Vm, hdc: u32, f: impl FnOnce(&mut raster::Surface, &Dc, &Gdi) -> R<T>) -> R<T> {
    let b = state(vm).map_err(|_| 8u32)?;
    let bm = target(b, hdc)?;
    let dc = b.win32_ui.gdi.dc(hdc)?.clone();
    let mut surface = b.win32_ui.gdi.bitmap(bm)?.load(&mut b.win32_memory)?;
    let before = (dc.target != Target::Memory || dc.clip.is_some()).then(|| surface.pixels.clone());
    let out = f(&mut surface, &dc, &b.win32_ui.gdi)?;
    if let (Some(clip), Some(before)) = (&dc.clip, &before) {
        restore_outside(&mut surface, before, clip);
    }
    let before = before.filter(|_| dc.target != Target::Memory);
    let bitmap = b.win32_ui.gdi.bitmap_mut(bm)?;
    bitmap.save(&mut b.win32_memory, &surface)?;
    if let Some(before) = before {
        super::screen::window_drawn(vm, dc.target, &before, &surface).map_err(|_| 8u32)?;
    }
    Ok(out)
}

/// Undo drawing outside a DC clip region.
pub(super) fn restore_outside(surface: &mut raster::Surface, before: &[u32], clip: &gdi::region::Region) {
    let (w, h) = (surface.width as i32, surface.height as i32);
    let mut inside = vec![false; (w.max(0) * h.max(0)) as usize];
    for r in clip.rects() {
        for y in r[1].max(0)..r[3].min(h) {
            for x in r[0].max(0)..r[2].min(w) {
                inside[(y * w + x) as usize] = true;
            }
        }
    }
    for (i, keep) in inside.iter().enumerate() {
        if !keep {
            surface.pixels[i] = before[i];
        }
    }
}

fn bitmap_pixels(b: &mut crate::bridge::Bridge, h: u32) -> R<(Bitmap, raster::Surface)> {
    let bm = b.win32_ui.gdi.bitmap(h)?.clone();
    let s = bm.load(&mut b.win32_memory)?;
    Ok((bm, s))
}

/// Host font service for GDI text.
pub(super) struct HostFonts<'a>(pub(super) &'a mut crate::bridge::Bridge);
impl HostFonts<'_> {
    fn alias(&self, font: &LogFont) -> R<String> {
        let fonts = self.0.fonts.as_ref().ok_or(50u32)?;
        let face = font.face.trim();
        for name in [face, face.trim_start_matches('@')] {
            if !name.is_empty() && let Ok(Some(a)) = fonts.resolve_alias(name) {
                return Ok(a);
            }
        }
        Ok("default".into())
    }
    /// Pixel em size for a LOGFONT height (negative: character height,
    /// positive: cell height).
    fn em(&self, font: &LogFont, alias: &str) -> R<f32> {
        let measure = self.0.measure.as_ref().ok_or(50u32)?;
        Ok(match font.height {
            0 => 12.,
            h if h < 0 => -h as f32,
            h => {
                let probe = measure.measure_simple(alias, 100., "").map_err(|_| 50u32)?;
                // Font descent is reported below the baseline as a negative value.
                let cell = (probe.ascent + probe.descent.abs()).max(1.);
                h as f32 * 100. / cell
            }
        })
    }
}
impl gtext::Fonts for HostFonts<'_> {
    fn metrics(&mut self, font: &LogFont) -> R<gtext::Metrics> {
        let alias = self.alias(font)?;
        let em = self.em(font, &alias)?;
        let m = self.0.measure.as_ref().ok_or(50u32)?;
        let e = m.measure_simple(&alias, em, "x").map_err(|_| 50u32)?;
        let wide = m.measure_simple(&alias, em, "W").map_err(|_| 50u32)?;
        let (ascent, descent) = (e.ascent.ceil() as i32, e.descent.abs().ceil() as i32);
        Ok(gtext::Metrics {
            height: ascent + descent,
            ascent,
            descent,
            internal_leading: (ascent + descent - em.round() as i32).max(0),
            ave_width: if font.width > 0 { font.width } else { e.advance.round() as i32 },
            max_width: wide.advance.ceil().max(em) as i32,
        })
    }
    fn extent(&mut self, font: &LogFont, text: &str) -> R<i32> {
        let alias = self.alias(font)?;
        let em = self.em(font, &alias)?;
        let m = self.0.measure.as_ref().ok_or(50u32)?;
        Ok(m.measure_simple(&alias, em, text).map_err(|_| 50u32)?.advance.ceil() as i32)
    }
    fn render(&mut self, font: &LogFont, text: &str) -> R<gtext::Coverage> {
        let metrics = self.metrics(font)?;
        let width = self.extent(font, text)?.max(1) as u32;
        let alias = self.alias(font)?;
        let em = self.em(font, &alias)?;
        let size = em.round().clamp(1., 256.) as u16;
        let b = &mut *self.0;
        let measure = b.measure.as_ref().ok_or(50u32)?;
        let fonts = b.fonts.as_ref().ok_or(50u32)?;
        let mut glyphs = Vec::new();
        for p in measure.position_simple(&alias, size, text).map_err(|_| 50u32)? {
            glyphs.push(Glyph {
                glyph_id: fonts.glyph_id(&alias, p.character).map_err(|_| 50u32)?,
                x_26_6: (p.baseline[0] * 64.).round() as i32,
                y_26_6: (p.baseline[1] * 64.).round() as i32,
                advance_26_6: 0,
            });
        }
        if font.weight >= 600 {
            let n = glyphs.len();
            for i in 0..n {
                let mut g = glyphs[i].clone();
                g.x_26_6 += 64;
                glyphs.push(g);
            }
        }
        let height = metrics.height.max(1) as u32;
        let mut job = b
            .meta
            .as_ref()
            .ok_or(50u32)?
            .begin_glyph_image(GlyphImageSpec { font: alias, size, canvas: [width, height], glyphs })
            .map_err(|_| 50u32)?;
        let image = loop {
            b.check_open().map_err(|_| 1235u32)?;
            match job.poll().map_err(|_| 50u32)? {
                ImageProcessState::Ready(i) => break i,
                ImageProcessState::Failed(_) => return Err(50),
                ImageProcessState::Pending => std::thread::sleep(std::time::Duration::from_millis(1)),
            }
        };
        let data = image.rgba().chunks_exact(4).map(|p| p[3]).collect();
        Ok(gtext::Coverage { width, height, data })
    }
}

fn logfont_a(bytes: &[u8]) -> LogFont {
    let i = |n: usize| i32::from_le_bytes(bytes[n * 4..n * 4 + 4].try_into().unwrap());
    let face_bytes = &bytes[28..60];
    let end = face_bytes.iter().position(|&c| c == 0).unwrap_or(32);
    LogFont {
        height: i(0), width: i(1), escapement: i(2), orientation: i(3), weight: i(4),
        italic: bytes[20], underline: bytes[21], strike_out: bytes[22], charset: bytes[23],
        out_precision: bytes[24], clip_precision: bytes[25], quality: bytes[26], pitch_and_family: bytes[27],
        face: String::from_utf16_lossy(&crysirror_win32::nls::cp932::decode(&face_bytes[..end])),
    }
}

fn signed(v: Value) -> R<i32> {
    word(v).map(|n| n as i32)
}

/// DIB bits view for BITMAPINFO + bits arguments.
fn dib_source(vm: &mut Vm, info: Value, bits: Value, usage: u32, palette: &[u32]) -> R<(raster::DibInfo, raster::Surface)> {
    let head = read_bytes(vm, info, 40).or_else(|_| read_bytes(vm, info, 12))?;
    let full = read_bytes(vm, info, raster::dib_info_size(&head, usage)?)?;
    let dib = raster::parse_dib(&full, usage, palette)?;
    let data = read_bytes(vm, bits, dib.image_size() as usize)?;
    let view = raster::dib_bitmap(&dib);
    let surface = view.decode(&data);
    Ok((dib, surface))
}

fn palette_rgb(g: &Gdi, dc: &Dc) -> Vec<u32> {
    match g.get(dc.palette) {
        Some(Object::Palette(p)) => p.iter().map(|e| u32::from(e[0]) << 16 | u32::from(e[1]) << 8 | u32::from(e[2])).collect(),
        _ => gdi::DEFAULT_COLORS.to_vec(),
    }
}

/// BitBlt/StretchBlt core with mono/color conversions and ROP3.
fn blit(vm: &mut Vm, hdst: u32, dst: [i32; 4], hsrc: u32, src: [i32; 4], rop: u32) -> R<u32> {
    let code = (rop >> 16) as u8;
    let b = state(vm).map_err(|_| 8u32)?;
    let dst_mono = {
        let bm = target(b, hdst)?;
        b.win32_ui.gdi.bitmap(bm)?.monochrome()
    };
    let source = if raster::uses_source(code) {
        let sbm = target(b, hsrc)?;
        let sdc = b.win32_ui.gdi.dc(hsrc)?.clone();
        let (bm, s) = bitmap_pixels(b, sbm)?;
        Some((bm.monochrome(), s, gdi::rgb(sdc.bk_color)))
    } else {
        None
    };
    let brush = b.win32_ui.gdi.brush_of(hdst)?;
    let mapped = if source.is_some() { src } else { dst };
    with_surface(vm, hdst, |d, dc, _| {
        raster::stretch_map(dst, mapped, |x, y, sx, sy| {
            let Some(old) = d.get(x, y) else { return };
            let s = match &source {
                Some((mono, pixels, src_bk)) => {
                    let Some(v) = pixels.get(sx, sy) else { return };
                    match (*mono, dst_mono) {
                        // Monochrome to color: 0 is the text color, 1 the background.
                        (true, false) => if v == 0 { gdi::rgb(dc.text_color) } else { gdi::rgb(dc.bk_color) },
                        // Color to monochrome: the source background becomes white.
                        (false, true) => if v == *src_bk { 0xffffff } else { 0 },
                        _ => v,
                    }
                }
                None => 0,
            };
            let p = raster::brush_pixel(&brush, x, y, dc.brush_org, gdi::rgb(dc.bk_color), dc.bk_mode == 2).unwrap_or(0);
            d.set(x, y, raster::rop3(code, p, s, old));
        });
        Ok(1)
    })
}

pub(super) fn invoke(vm: &mut Vm, name: &str, form: Value, args: &[Value]) -> Result<Value> {
    if name == "LineDDA" {
        // The callback receives each point of the line, excluding the end.
        let [x0, y0, x1, y1, proc_, data] = [0, 1, 2, 3, 4, 5].map(|i| args.get(i).and_then(|v| super::dword(*v)).unwrap_or(0));
        let (x0, y0, x1, y1) = (x0 as i32, y0 as i32, x1 as i32, y1 as i32);
        let steps = (x1 - x0).abs().max((y1 - y0).abs());
        for k in 0..steps {
            let x = x0 + (i64::from(x1 - x0) * i64::from(k) / i64::from(steps)) as i32;
            let y = y0 + (i64::from(y1 - y0) * i64::from(k) / i64::from(steps)) as i32;
            super::guest::call(vm, proc_, &[x as u32, y as u32, data])?;
        }
        return Ok(Value::Int(1));
    }
    if name == "EnumFontFamiliesExA" {
        return enum_fonts(vm, args);
    }
    let run = |vm: &mut Vm| -> R<u32> {
        match (name, args) {
            ("GetStockObject", [i]) => g(vm)?.stock(word(*i)?),
            ("CreateSolidBrush", [c]) => g(vm)?.insert(Object::Brush(Brush::Solid(gdi::rgb(word(*c)?)))),
            ("CreateHatchBrush", [style, c]) => {
                let style = word(*style)?;
                if style > 5 {
                    return Err(INVALID_PARAMETER);
                }
                g(vm)?.insert(Object::Brush(Brush::Hatch(style, gdi::rgb(word(*c)?))))
            }
            ("CreateBrushIndirect", [lb]) => {
                let b: [u8; 12] = read_fixed(vm, *lb).ok_or(998u32)?;
                let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
                let brush = match w(0) {
                    0 => Brush::Solid(gdi::rgb(w(1))),
                    1 => Brush::Null,
                    2 => Brush::Hatch(w(2), gdi::rgb(w(1))),
                    _ => return Err(INVALID_PARAMETER),
                };
                g(vm)?.insert(Object::Brush(brush))
            }
            ("CreatePatternBrush", [h]) => {
                let b = state(vm).map_err(|_| 8u32)?;
                let (bm, s) = bitmap_pixels(b, word(*h)?)?;
                b.win32_ui.gdi.insert(Object::Brush(Brush::Pattern { width: bm.width, height: bm.height, pixels: s.pixels }))
            }
            ("CreatePen", [style, width, c]) => {
                let style = word(*style)?;
                if style & 0xf > 6 {
                    return Err(INVALID_PARAMETER);
                }
                g(vm)?.insert(Object::Pen(Pen { style, width: word(*width)?.max(1), color: gdi::rgb(word(*c)?) }))
            }
            ("CreateFontA", [h, w, esc, ori, weight, it, un, so, cs, op, cp, q, pf, face]) => {
                let face = if null(*face) { String::new() } else { text(vm, *face, false)? };
                let byte = |v: &Value| word(*v).map(|n| n as u8);
                g(vm)?.insert(Object::Font(LogFont {
                    height: signed(*h)?, width: signed(*w)?, escapement: signed(*esc)?, orientation: signed(*ori)?,
                    weight: signed(*weight)?, italic: byte(it)?, underline: byte(un)?, strike_out: byte(so)?,
                    charset: byte(cs)?, out_precision: byte(op)?, clip_precision: byte(cp)?, quality: byte(q)?,
                    pitch_and_family: byte(pf)?, face: face.chars().take(31).collect(),
                }))
            }
            ("CreateFontIndirectA", [lf]) => {
                let b = read_bytes(vm, *lf, 60)?;
                g(vm)?.insert(Object::Font(logfont_a(&b)))
            }
            ("CreatePalette", [lp]) => {
                let head = read_bytes(vm, *lp, 4)?;
                let (version, count) = (u16::from_le_bytes([head[0], head[1]]), u16::from_le_bytes([head[2], head[3]]));
                if version != 0x300 || count == 0 {
                    return Err(INVALID_PARAMETER);
                }
                let data = read_bytes(vm, *lp, 4 + count as usize * 4)?;
                let entries = data[4..].chunks_exact(4).map(|e| [e[0], e[1], e[2], e[3]]).collect();
                g(vm)?.insert(Object::Palette(entries))
            }
            ("CreateCompatibleDC", [_]) => g(vm)?.create_dc(Target::Memory),
            ("DeleteDC", [h]) => {
                let h = word(*h)?;
                let g = g(vm)?;
                if g.dc(h)?.target != Target::Memory {
                    return Err(INVALID_HANDLE);
                }
                g.delete_dc(h).map(|_| 1)
            }
            ("DeleteObject", [h]) => {
                let b = state(vm).map_err(|_| 8u32)?;
                b.win32_ui.gdi.delete_object(word(*h)?, &mut b.win32_memory).map(|_| 1)
            }
            ("SelectObject", [hdc, h]) => g(vm)?.select(word(*hdc)?, word(*h)?),
            ("GetCurrentObject", [hdc, kind]) => {
                let dc = g(vm)?.dc(word(*hdc)?)?.clone();
                Ok(match word(*kind)? {
                    1 => dc.pen,
                    2 => dc.brush,
                    5 => dc.palette,
                    6 => dc.font,
                    7 => dc.bitmap,
                    _ => return Err(INVALID_PARAMETER),
                })
            }
            ("GetObjectType", [h]) => {
                let h = word(*h)?;
                let g = g(vm)?;
                Ok(match g.kind(h) {
                    Some(gdi::Kind::Pen) => 1,
                    Some(gdi::Kind::Brush) => 2,
                    Some(gdi::Kind::Dc) => if g.dc(h)?.target == Target::Memory { 10 } else { 3 },
                    Some(gdi::Kind::Palette) => 5,
                    Some(gdi::Kind::Font) => 6,
                    Some(gdi::Kind::Bitmap) => 7,
                    Some(gdi::Kind::Region) => 8,
                    None => return Err(INVALID_HANDLE),
                })
            }
            ("GetObjectA", [h, size, out]) => {
                let bytes = g(vm)?.object_bytes(word(*h)?)?;
                let size = word(*size)? as usize;
                if null(*out) {
                    return Ok(bytes.len() as u32);
                }
                let n = if bytes.len() == 84 && size < 84 { 24.min(size) } else { bytes.len().min(size) };
                store(vm, *out, &bytes[..n]).then_some(n as u32).ok_or(998)
            }
            ("CreateBitmap", [w, h, planes, bpp, bits]) => {
                let (w, h, planes, bpp) = (word(*w)?, word(*h)?, word(*planes)?, word(*bpp)?);
                if planes != 1 {
                    return Err(INVALID_PARAMETER);
                }
                let stride = (w * bpp).div_ceil(16) * 2;
                let data = if null(*bits) { None } else { Some(read_bytes(vm, *bits, (stride * h) as usize)?) };
                g(vm)?.create_bitmap(w.max(1), h.max(1), bpp as u16, data.as_deref())
            }
            ("CreateCompatibleBitmap", [hdc, w, h]) => {
                let b = state(vm).map_err(|_| 8u32)?;
                let hdc = word(*hdc)?;
                let bpp = match b.win32_ui.gdi.dc(hdc)?.target {
                    Target::Memory => b.win32_ui.gdi.bitmap(b.win32_ui.gdi.dc(hdc)?.bitmap)?.bpp,
                    _ => 32,
                };
                let (w, h) = (word(*w)?, word(*h)?);
                if w == 0 || h == 0 {
                    return b.win32_ui.gdi.create_bitmap(1, 1, 1, None);
                }
                b.win32_ui.gdi.create_bitmap(w, h, if bpp == 1 { 1 } else { 32 }, None)
            }
            ("CreateDIBSection", [hdc, info, usage, bits, section, _offset]) => {
                if !null(*section) {
                    return Err(50); // file-mapping sections have no views in this profile
                }
                let b = state(vm).map_err(|_| 8u32)?;
                let hdc = word(*hdc).unwrap_or(0);
                let palette = b.win32_ui.gdi.dc(hdc).map(|d| palette_rgb(&b.win32_ui.gdi, &d.clone())).unwrap_or_else(|_| gdi::DEFAULT_COLORS.to_vec());
                let head = read_bytes(vm, *info, 40).or_else(|_| read_bytes(vm, *info, 12))?;
                let full = read_bytes(vm, *info, raster::dib_info_size(&head, word(*usage)?)?)?;
                let dib = raster::parse_dib(&full, word(*usage)?, &palette)?;
                let b = state(vm).map_err(|_| 8u32)?;
                let size = dib.image_size();
                let addr = b.win32_memory.alloc(0, size.max(1), 0x3000, 4)?;
                let mut bm = raster::dib_bitmap(&dib);
                bm.store = Store::Guest(addr);
                let h = b.win32_ui.gdi.insert(Object::Bitmap(bm))?;
                put32(vm, *bits, addr)?;
                Ok(h)
            }
            ("CreateDIBitmap", [hdc, header, init, bits, info, usage]) => {
                let head = read_bytes(vm, *header, 16)?;
                let (w, h) = (u32::from_le_bytes(head[4..8].try_into().unwrap()), i32::from_le_bytes(head[8..12].try_into().unwrap()));
                let b = state(vm).map_err(|_| 8u32)?;
                let hdc = word(*hdc).unwrap_or(0);
                let mono = b.win32_ui.gdi.dc(hdc).map(|d| d.target == Target::Memory && b.win32_ui.gdi.bitmap(d.bitmap).is_ok_and(|x| x.bpp == 1)).unwrap_or(false);
                let palette = b.win32_ui.gdi.dc(hdc).map(|d| palette_rgb(&b.win32_ui.gdi, &d.clone())).unwrap_or_else(|_| gdi::DEFAULT_COLORS.to_vec());
                let hb = b.win32_ui.gdi.create_bitmap(w.max(1), h.unsigned_abs().max(1), if mono { 1 } else { 32 }, None)?;
                if word(*init)? & 4 != 0 {
                    let (_, src) = dib_source(vm, *info, *bits, word(*usage)?, &palette)?;
                    let b = state(vm).map_err(|_| 8u32)?;
                    let bm = b.win32_ui.gdi.bitmap_mut(hb)?;
                    let mut dst = bm.decode(&vec![0; (bm.stride * bm.height) as usize]);
                    for y in 0..dst.height.min(src.height) as i32 {
                        for x in 0..dst.width.min(src.width) as i32 {
                            dst.set(x, y, src.get(x, y).unwrap_or(0));
                        }
                    }
                    bm.save(&mut b.win32_memory, &dst)?;
                }
                Ok(hb)
            }
            ("GetDIBits" | "SetDIBits", [hdc, hbm, start, lines, bits, info, usage]) => {
                let (hbm, start, lines) = (word(*hbm)?, word(*start)?, word(*lines)?);
                let b = state(vm).map_err(|_| 8u32)?;
                let palette = b.win32_ui.gdi.dc(word(*hdc).unwrap_or(0)).map(|d| palette_rgb(&b.win32_ui.gdi, &d.clone())).unwrap_or_else(|_| gdi::DEFAULT_COLORS.to_vec());
                let (bm, surface) = bitmap_pixels(b, hbm)?;
                let mut head = read_bytes(vm, *info, 40)?;
                if u32::from_le_bytes(head[..4].try_into().unwrap()) < 40 {
                    return Err(INVALID_PARAMETER);
                }
                let bpp = u16::from_le_bytes([head[14], head[15]]);
                if bpp == 0 || null(*bits) && name == "GetDIBits" {
                    // Fill in the header (and color table for indexed bitmaps).
                    let stride = (bm.width * u32::from(bm.bpp.max(1))).div_ceil(32) * 4;
                    head[4..8].copy_from_slice(&bm.width.to_le_bytes());
                    head[8..12].copy_from_slice(&(bm.height as i32).to_le_bytes());
                    head[12..14].copy_from_slice(&1u16.to_le_bytes());
                    if bpp == 0 {
                        head[14..16].copy_from_slice(&bm.bpp.to_le_bytes());
                    }
                    head[16..20].copy_from_slice(&(if bm.bpp == 16 || bm.bpp == 32 { 3u32 } else { 0 }).to_le_bytes());
                    head[20..24].copy_from_slice(&(stride * bm.height).to_le_bytes());
                    store(vm, *info, &head);
                    if bm.bpp == 32 || bm.bpp == 16 {
                        let masks: [u32; 3] = if bm.bpp == 16 { [0x7c00, 0x3e0, 0x1f] } else { [0xff0000, 0xff00, 0xff] };
                        let m: Vec<u8> = masks.iter().flat_map(|v| v.to_le_bytes()).collect();
                        super::memory::store_at(vm, *info, 40, &m)?;
                    }
                    return Ok(bm.height);
                }
                // An output color table may still be uninitialized.
                let table = raster::dib_info_size(&head, word(*usage)?)?;
                let mut full = read_bytes(vm, *info, table).unwrap_or_else(|_| head.clone());
                if full.len() < table {
                    full.resize(table, 0);
                }
                let mut dib = raster::parse_dib(&full, word(*usage)?, &palette)?;
                if dib.bpp <= 8 && name == "GetDIBits" {
                    // The color table describes the default palette for indexed requests.
                    let n = 1usize << dib.bpp;
                    let colors: Vec<u32> = if bm.bpp == dib.bpp && !bm.palette.is_empty() { bm.palette.clone() } else if dib.bpp == 1 { vec![0, 0xffffff] } else {
                        let mut c = gdi::DEFAULT_COLORS.to_vec();
                        c.resize(n, 0);
                        c
                    };
                    let table: Vec<u8> = colors.iter().take(n).flat_map(|c| [*c as u8, (c >> 8) as u8, (c >> 16) as u8, 0]).collect();
                    super::memory::store_at(vm, *info, dib.header_size, &table)?;
                    dib.colors = colors;
                }
                let view = raster::dib_bitmap(&dib);
                let stride = dib.stride() as usize;
                let rows = lines.min(dib.height.saturating_sub(start));
                if name == "GetDIBits" {
                    let mut out = raster::Surface { width: dib.width, height: dib.height, pixels: vec![0; (dib.width * dib.height) as usize] };
                    for y in 0..dib.height.min(surface.height) as i32 {
                        for x in 0..dib.width.min(surface.width) as i32 {
                            out.set(x, y, surface.get(x, y).unwrap_or(0));
                        }
                    }
                    let encoded = view.encode(&out);
                    // Scan lines are counted from the bottom for bottom-up DIBs.
                    let first = if dib.top_down { start as usize } else { (dib.height - start - rows) as usize };
                    let slice = &encoded[first * stride..(first + rows as usize) * stride];
                    store(vm, *bits, slice).then_some(rows).ok_or(998)
                } else {
                    let data = read_bytes(vm, *bits, rows as usize * stride)?;
                    let mut full_data = view.encode(&raster::Surface { width: dib.width, height: dib.height, pixels: vec![0; (dib.width * dib.height) as usize] });
                    let first = if dib.top_down { start as usize } else { (dib.height - start - rows) as usize };
                    full_data[first * stride..(first + rows as usize) * stride].copy_from_slice(&data);
                    let src = view.decode(&full_data);
                    let b = state(vm).map_err(|_| 8u32)?;
                    let bmm = b.win32_ui.gdi.bitmap_mut(hbm)?;
                    let mut dst = bmm.load(&mut b.win32_memory)?;
                    for y in 0..dst.height as i32 {
                        let sy = if dib.top_down { y } else { y };
                        let row_in = if dib.top_down { (y as u32) >= start && (y as u32) < start + rows } else { (dib.height as i32 - 1 - y) as u32 >= start && ((dib.height as i32 - 1 - y) as u32) < start + rows };
                        if !row_in {
                            continue;
                        }
                        for x in 0..dst.width as i32 {
                            if let Some(v) = src.get(x, sy) {
                                dst.set(x, y, v);
                            }
                        }
                    }
                    bmm.save(&mut b.win32_memory, &dst)?;
                    Ok(rows)
                }
            }
            ("GetBitmapBits" | "SetBitmapBits", [h, n, bits]) => {
                let b = state(vm).map_err(|_| 8u32)?;
                let bm = b.win32_ui.gdi.bitmap(word(*h)?)?.clone();
                let total = (bm.stride * bm.height) as usize;
                let n = (word(*n)? as usize).min(total);
                let mut data = match &bm.store {
                    Store::Host(d) => d.clone(),
                    Store::Guest(a) => {
                        let mut v = vec![0; total];
                        b.win32_memory.read(*a, &mut v).map_err(|_| 998u32)?;
                        v
                    }
                };
                if name == "GetBitmapBits" {
                    store(vm, *bits, &data[..n]).then_some(n as u32).ok_or(998)
                } else {
                    let src = read_bytes(vm, *bits, n)?;
                    data[..n].copy_from_slice(&src);
                    let b = state(vm).map_err(|_| 8u32)?;
                    let bmm = b.win32_ui.gdi.bitmap_mut(word(*h)?)?;
                    let surface = bmm.decode(&data);
                    bmm.save(&mut b.win32_memory, &surface)?;
                    Ok(n as u32)
                }
            }
            ("GetDCOrgEx", [hdc, out]) => {
                let b = state(vm).map_err(|_| 8u32)?;
                let dc = b.win32_ui.gdi.dc(word(*hdc)?)?.clone();
                let origin = match dc.target {
                    Target::Window(h) => b.win32_ui.user.client_origin(h)?,
                    _ => [0, 0],
                };
                let bytes: Vec<u8> = origin.iter().flat_map(|v| v.to_le_bytes()).collect();
                store(vm, *out, &bytes).then_some(1).ok_or(998)
            }
            ("GetDeviceCaps", [hdc, index]) => {
                let b = state(vm).map_err(|_| 8u32)?;
                let hdc = word(*hdc)?;
                let dc = b.win32_ui.gdi.dc(hdc)?.clone();
                let bpp = match dc.target {
                    Target::Memory => u32::from(b.win32_ui.gdi.bitmap(dc.bitmap)?.bpp),
                    _ => 32,
                };
                let [sw, sh] = b.win32_ui.user.screen;
                Ok(match word(*index)? {
                    0 => 0x4000,
                    2 => 1,
                    4 => sw * 254 / 960,
                    6 => sh * 254 / 960,
                    8 => sw,
                    10 => sh,
                    12 => bpp,
                    14 => 1,
                    16 | 18 => u32::MAX,
                    20 => 0,
                    22 => 0,
                    24 => if bpp <= 8 { 1 << bpp } else { u32::MAX },
                    26 => 0,
                    28 => 0xff,
                    30 => 0xfe,
                    32 => 0xff,
                    34 => 0x7807,
                    36 => 1,
                    38 => 0x7e99,
                    40 | 42 => 36,
                    44 => 51,
                    88 | 90 => 96,
                    104 => 0,
                    106 => 20,
                    108 => 24,
                    110..=115 => 0,
                    116 => 60,
                    117 => sh,
                    118 => sw,
                    119 => 1,
                    120 => 0x00ff,
                    121 => 0,
                    _ => 0,
                })
            }
            ("GetLayout", [hdc]) => Ok(g(vm)?.dc(word(*hdc)?)?.layout),
            ("SetLayout", [hdc, l]) => {
                let l = word(*l)?;
                Ok(std::mem::replace(&mut g(vm)?.dc_mut(word(*hdc)?)?.layout, l))
            }
            ("GetPaletteEntries" | "SetPaletteEntries", [h, startv, count, out]) => {
                let (start, count) = (word(*startv)? as usize, word(*count)? as usize);
                let entries = match g(vm)?.get(word(*h)?) {
                    Some(Object::Palette(p)) => p.clone(),
                    _ => return Err(INVALID_HANDLE),
                };
                if name == "GetPaletteEntries" {
                    if null(*out) {
                        return Ok(entries.len() as u32);
                    }
                    let n = count.min(entries.len().saturating_sub(start));
                    let bytes: Vec<u8> = entries[start..start + n].iter().flatten().copied().collect();
                    store(vm, *out, &bytes).then_some(n as u32).ok_or(998)
                } else {
                    let n = count.min(entries.len().saturating_sub(start));
                    let bytes = read_bytes(vm, *out, n * 4)?;
                    if let Some(Object::Palette(p)) = g(vm)?.get_mut(word(*h)?) {
                        for (i, e) in bytes.chunks_exact(4).enumerate() {
                            p[start + i] = [e[0], e[1], e[2], e[3]];
                        }
                    }
                    Ok(n as u32)
                }
            }
            ("ResizePalette", [h, n]) => {
                let n = word(*n)? as usize;
                if n == 0 || n > 1024 {
                    return Err(INVALID_PARAMETER);
                }
                match g(vm)?.get_mut(word(*h)?) {
                    Some(Object::Palette(p)) => {
                        p.resize(n, [0; 4]);
                        Ok(1)
                    }
                    _ => Err(INVALID_HANDLE),
                }
            }
            ("SelectPalette", [hdc, h, _]) => {
                let h = word(*h)?;
                let g = g(vm)?;
                if !matches!(g.get(h), Some(Object::Palette(_))) {
                    return Err(INVALID_HANDLE);
                }
                Ok(std::mem::replace(&mut g.dc_mut(word(*hdc)?)?.palette, h))
            }
            // A 32-bit display has no hardware palette.
            ("RealizePalette", [hdc]) => g(vm)?.dc(word(*hdc)?).map(|_| 0),
            ("GetSystemPaletteEntries", [hdc, _, _, _]) => g(vm)?.dc(word(*hdc)?).map(|_| 0),
            ("SetSystemPaletteUse", [hdc, _]) => g(vm)?.dc(word(*hdc)?).map(|_| 0),
            ("GetPixel", [hdc, x, y]) => {
                let (x, y) = (signed(*x)?, signed(*y)?);
                with_surface(vm, word(*hdc)?, |s, _, _| Ok(s.get(x, y).map_or(gdi::CLR_INVALID, gdi::colorref)))
            }
            ("SetPixel", [hdc, x, y, c]) => {
                let (x, y, c) = (signed(*x)?, signed(*y)?, gdi::rgb(word(*c)?));
                with_surface(vm, word(*hdc)?, |s, _, _| {
                    if s.get(x, y).is_none() {
                        return Ok(u32::MAX);
                    }
                    s.set(x, y, c);
                    Ok(gdi::colorref(s.get(x, y).unwrap()))
                })
            }
            ("PtVisible", [hdc, x, y]) => {
                let (x, y) = (signed(*x)?, signed(*y)?);
                with_surface(vm, word(*hdc)?, |s, _, _| Ok(u32::from(s.get(x, y).is_some())))
            }
            ("SetBkColor" | "SetTextColor" | "SetDCBrushColor" | "SetDCPenColor", [hdc, c]) => {
                let c = word(*c)?;
                let dc = g(vm)?.dc_mut(word(*hdc)?)?;
                let slot = match name {
                    "SetBkColor" => &mut dc.bk_color,
                    "SetTextColor" => &mut dc.text_color,
                    "SetDCBrushColor" => &mut dc.dc_brush,
                    _ => &mut dc.dc_pen,
                };
                Ok(std::mem::replace(slot, c & 0x00ff_ffff))
            }
            ("GetBkColor", [hdc]) => Ok(g(vm)?.dc(word(*hdc)?)?.bk_color),
            ("GetTextColor", [hdc]) => Ok(g(vm)?.dc(word(*hdc)?)?.text_color),
            ("SetBkMode", [hdc, m]) => {
                let m = word(*m)?;
                if !matches!(m, 1 | 2) {
                    return Err(INVALID_PARAMETER);
                }
                Ok(std::mem::replace(&mut g(vm)?.dc_mut(word(*hdc)?)?.bk_mode, m))
            }
            ("SetROP2", [hdc, r]) => {
                let r = word(*r)?;
                if !(1..=16).contains(&r) {
                    return Err(INVALID_PARAMETER);
                }
                Ok(std::mem::replace(&mut g(vm)?.dc_mut(word(*hdc)?)?.rop2, r))
            }
            ("SetTextAlign", [hdc, a]) => {
                let a = word(*a)?;
                Ok(std::mem::replace(&mut g(vm)?.dc_mut(word(*hdc)?)?.text_align, a))
            }
            ("SetStretchBltMode", [hdc, m]) => {
                let m = word(*m)?;
                if !(1..=4).contains(&m) {
                    return Err(INVALID_PARAMETER);
                }
                Ok(std::mem::replace(&mut g(vm)?.dc_mut(word(*hdc)?)?.stretch_mode, m))
            }
            ("SetBrushOrgEx", [hdc, x, y, prev]) => {
                let (x, y) = (signed(*x)?, signed(*y)?);
                let old = std::mem::replace(&mut g(vm)?.dc_mut(word(*hdc)?)?.brush_org, [x, y]);
                if !null(*prev) {
                    let bytes: Vec<u8> = old.iter().flat_map(|v| v.to_le_bytes()).collect();
                    store(vm, *prev, &bytes);
                }
                Ok(1)
            }
            ("MoveToEx", [hdc, x, y, prev]) => {
                let (x, y) = (signed(*x)?, signed(*y)?);
                let old = std::mem::replace(&mut g(vm)?.dc_mut(word(*hdc)?)?.position, [x, y]);
                if !null(*prev) {
                    let bytes: Vec<u8> = old.iter().flat_map(|v| v.to_le_bytes()).collect();
                    store(vm, *prev, &bytes);
                }
                Ok(1)
            }
            ("LineTo", [hdc, x, y]) => {
                let (x, y, hdc) = (signed(*x)?, signed(*y)?, word(*hdc)?);
                let pen = g(vm)?.pen_of(hdc)?;
                with_surface(vm, hdc, |s, dc, _| {
                    s.line(dc.position, [x, y], &pen, gdi::rgb(dc.bk_color), dc.bk_mode == 2, dc.rop2);
                    Ok(1)
                })?;
                g(vm)?.dc_mut(hdc)?.position = [x, y];
                Ok(1)
            }
            ("Rectangle" | "Ellipse", [hdc, l, t, r, bt]) => {
                let (hdc, rect) = (word(*hdc)?, [signed(*l)?, signed(*t)?, signed(*r)?, signed(*bt)?]);
                let pen = g(vm)?.pen_of(hdc)?;
                let brush = g(vm)?.brush_of(hdc)?;
                let ellipse = name == "Ellipse";
                with_surface(vm, hdc, |s, dc, _| {
                    let inset = if pen.style & 0xf == 5 { 0 } else { 1 };
                    let bk = gdi::rgb(dc.bk_color);
                    if ellipse {
                        let (cx, cy) = ((rect[0] + rect[2]) as f64 / 2., (rect[1] + rect[3]) as f64 / 2.);
                        let (rx, ry) = ((rect[2] - rect[0]) as f64 / 2., (rect[3] - rect[1]) as f64 / 2.);
                        for y in rect[1]..rect[3] {
                            for x in rect[0]..rect[2] {
                                let (dx, dy) = ((x as f64 + 0.5 - cx) / rx, (y as f64 + 0.5 - cy) / ry);
                                let d = dx * dx + dy * dy;
                                if d > 1. {
                                    continue;
                                }
                                let edge = inset == 1 && {
                                    let (ix, iy) = ((x as f64 + 0.5 - cx) / (rx - 1.).max(0.5), (y as f64 + 0.5 - cy) / (ry - 1.).max(0.5));
                                    ix * ix + iy * iy > 1.
                                };
                                let c = if edge { Some(pen.color) } else { raster::brush_pixel(&brush, x, y, dc.brush_org, bk, dc.bk_mode == 2) };
                                if let (Some(c), Some(d)) = (c, s.get(x, y)) {
                                    s.set(x, y, raster::rop2(dc.rop2, c, d));
                                }
                            }
                        }
                    } else {
                        s.fill([rect[0] + inset, rect[1] + inset, rect[2] - inset, rect[3] - inset], &brush, dc.brush_org, bk, dc.bk_mode == 2, dc.rop2);
                        if inset == 1 {
                            let p = [[rect[0], rect[1]], [rect[2] - 1, rect[1]], [rect[2] - 1, rect[3] - 1], [rect[0], rect[3] - 1], [rect[0], rect[1]]];
                            for w in p.windows(2) {
                                s.line(w[0], w[1], &pen, bk, dc.bk_mode == 2, dc.rop2);
                            }
                        }
                    }
                    Ok(1)
                })
            }
            ("PatBlt", [hdc, x, y, w, h, rop]) => {
                let hdc = word(*hdc)?;
                let rect = [signed(*x)?, signed(*y)?, signed(*w)?, signed(*h)?];
                blit(vm, hdc, rect, 0, rect, word(*rop)?)
            }
            ("BitBlt", [hdst, x, y, w, h, hsrc, sx, sy, rop]) => {
                let (w, h) = (signed(*w)?, signed(*h)?);
                blit(vm, word(*hdst)?, [signed(*x)?, signed(*y)?, w, h], word(*hsrc)?, [signed(*sx)?, signed(*sy)?, w, h], word(*rop)?)
            }
            ("StretchBlt", [hdst, x, y, w, h, hsrc, sx, sy, sw, sh, rop]) => blit(
                vm, word(*hdst)?, [signed(*x)?, signed(*y)?, signed(*w)?, signed(*h)?], word(*hsrc)?,
                [signed(*sx)?, signed(*sy)?, signed(*sw)?, signed(*sh)?], word(*rop)?,
            ),
            ("SetDIBitsToDevice", [hdc, x, y, w, h, sx, sy, start, lines, bits, info, usage]) => {
                let hdc = word(*hdc)?;
                let palette = { let b = state(vm).map_err(|_| 8u32)?; let d = b.win32_ui.gdi.dc(hdc)?.clone(); palette_rgb(&b.win32_ui.gdi, &d) };
                let (dib, src) = dib_source(vm, *info, *bits, word(*usage)?, &palette)?;
                let (w, h, sx, sy) = (signed(*w)?, signed(*h)?, signed(*sx)?, signed(*sy)?);
                let (start, lines) = (word(*start)? as i32, word(*lines)? as i32);
                let (x, y) = (signed(*x)?, signed(*y)?);
                let height = dib.height as i32;
                with_surface(vm, hdc, |d, _, _| {
                    // Source y is measured from the bottom for bottom-up DIBs.
                    for j in 0..h {
                        let src_row_bu = sy + (h - 1 - j);
                        let src_y = if dib.top_down { sy + j } else { height - 1 - src_row_bu };
                        let scan = if dib.top_down { src_y } else { height - 1 - src_y };
                        if scan < start || scan >= start + lines {
                            continue;
                        }
                        for i in 0..w {
                            if let Some(v) = src.get(sx + i, src_y) {
                                d.set(x + i, y + j, v);
                            }
                        }
                    }
                    Ok(h.max(0) as u32)
                })
            }
            ("StretchDIBits", [hdc, x, y, w, h, sx, sy, sw, sh, bits, info, usage, rop]) => {
                let hdc = word(*hdc)?;
                let palette = { let b = state(vm).map_err(|_| 8u32)?; let d = b.win32_ui.gdi.dc(hdc)?.clone(); palette_rgb(&b.win32_ui.gdi, &d) };
                let (dib, src) = dib_source(vm, *info, *bits, word(*usage)?, &palette)?;
                let code = (word(*rop)? >> 16) as u8;
                let dst = [signed(*x)?, signed(*y)?, signed(*w)?, signed(*h)?];
                let (sx, sy, sw, sh) = (signed(*sx)?, signed(*sy)?, signed(*sw)?, signed(*sh)?);
                // The source origin is the DIB's lower-left for bottom-up bits.
                let top = if dib.top_down { sy } else { dib.height as i32 - sy - sh };
                let brush = g(vm)?.brush_of(hdc)?;
                with_surface(vm, hdc, |d, dc, _| {
                    raster::stretch_map(dst, [sx, top, sw, sh], |px, py, ux, uy| {
                        if let (Some(old), Some(s)) = (d.get(px, py), src.get(ux, uy)) {
                            let p = raster::brush_pixel(&brush, px, py, dc.brush_org, 0, false).unwrap_or(0);
                            d.set(px, py, raster::rop3(code, p, s, old));
                        }
                    });
                    Ok(dib.height)
                })
            }
            ("GetTextMetricsA" | "GetTextMetricsW", [hdc, out]) => {
                let hdc = word(*hdc)?;
                let font = g(vm)?.font_of(hdc)?;
                let b = state(vm).map_err(|_| 8u32)?;
                let m = gtext::Fonts::metrics(&mut HostFonts(b), &font)?;
                let bytes = gtext::text_metric(&m, &font, name.ends_with('W'));
                store(vm, *out, &bytes).then_some(1).ok_or(998)
            }
            ("GetTextExtentPoint32A" | "GetTextExtentPoint32W", [hdc, s, count, out]) => {
                let hdc = word(*hdc)?;
                let wide = name.ends_with('W');
                let text = counted(vm, *s, signed(*count)?, wide)?;
                let font = g(vm)?.font_of(hdc)?;
                let b = state(vm).map_err(|_| 8u32)?;
                let mut fonts = HostFonts(b);
                let m = gtext::Fonts::metrics(&mut fonts, &font)?;
                let w = gtext::Fonts::extent(&mut fonts, &font, &text)?;
                let bytes: Vec<u8> = [w, m.height].iter().flat_map(|v| v.to_le_bytes()).collect();
                store(vm, *out, &bytes).then_some(1).ok_or(998)
            }
            ("TextOutA" | "TextOutW", [hdc, x, y, s, count]) => {
                let hdc = word(*hdc)?;
                let text = counted(vm, *s, signed(*count)?, name.ends_with('W'))?;
                let (x, y) = (signed(*x)?, signed(*y)?);
                text_out(vm, hdc, x, y, &text)
            }
            ("GdiFlush", []) => Ok(1),
            _ => Err(INVALID_PARAMETER),
        }
    };
    let result = run(vm);
    let b = state(vm)?;
    let n = match result {
        Ok(n) => n,
        Err(code) => {
            b.wininet.set_last_error(code);
            match name {
                "GetPixel" | "SetPixel" => gdi::CLR_INVALID,
                "SetBkColor" | "SetTextColor" | "SetDCBrushColor" | "SetDCPenColor" | "GetBkColor" | "GetTextColor" => gdi::CLR_INVALID,
                "SetTextAlign" => 0xffff_ffff,
                "GetLayout" | "SetLayout" => 0xffff_ffff,
                _ => 0,
            }
        }
    };
    let signed = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    Ok(Value::Int(if signed { i64::from(n as i32) } else { i64::from(n) }))
}

fn g(vm: &mut Vm) -> R<&mut Gdi> {
    Ok(&mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi)
}

/// A counted string argument (count in characters; -1 is not allowed).
pub(super) fn counted(vm: &mut Vm, s: Value, count: i32, wide: bool) -> R<String> {
    if count < 0 {
        return Err(INVALID_PARAMETER);
    }
    if count == 0 {
        return Ok(String::new());
    }
    let bytes = read_bytes(vm, s, count as usize * if wide { 2 } else { 1 })?;
    Ok(if wide {
        String::from_utf16_lossy(&bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
    } else {
        String::from_utf16_lossy(&crysirror_win32::nls::cp932::decode(&bytes))
    })
}

/// TextOut with DC alignment, background mode and TA_UPDATECP.
pub(super) fn text_out(vm: &mut Vm, hdc: u32, x: i32, y: i32, text: &str) -> R<u32> {
    let b = state(vm).map_err(|_| 8u32)?;
    let font = b.win32_ui.gdi.font_of(hdc)?;
    let dc = b.win32_ui.gdi.dc(hdc)?.clone();
    let at = if dc.text_align & 1 != 0 { dc.position } else { [x, y] };
    let bm = target(b, hdc)?;
    let mut surface = b.win32_ui.gdi.bitmap(bm)?.load(&mut b.win32_memory)?;
    let before = (dc.target != Target::Memory || dc.clip.is_some()).then(|| surface.pixels.clone());
    let bk = (dc.bk_mode == 2).then(|| gdi::rgb(dc.bk_color));
    let advance = gtext::text_out(&mut surface, &mut HostFonts(b), &font, text, at, dc.text_align, gdi::rgb(dc.text_color), bk)?;
    if let (Some(clip), Some(before)) = (&dc.clip, &before) {
        restore_outside(&mut surface, before, clip);
    }
    let before = before.filter(|_| dc.target != Target::Memory);
    let b = state(vm).map_err(|_| 8u32)?;
    b.win32_ui.gdi.bitmap_mut(bm)?.save(&mut b.win32_memory, &surface)?;
    if dc.text_align & 1 != 0 {
        b.win32_ui.gdi.dc_mut(hdc)?.position[0] += advance;
    }
    if let Some(before) = before {
        super::screen::window_drawn(vm, dc.target, &before, &surface).map_err(|_| 8u32)?;
    }
    Ok(1)
}

/// EnumFontFamiliesExA over the host font library's family aliases.
fn enum_fonts(vm: &mut Vm, args: &[Value]) -> Result<Value> {
    let [hdc, logfont, proc_, lparam, _flags] = [0, 1, 2, 3, 4].map(|i| args.get(i).copied().unwrap_or(Value::Int(0)));
    let _ = hdc;
    let wanted = read_bytes(vm, logfont, 60).map(|b| logfont_a(&b)).map_err(|e| anyhow::anyhow!("LOGFONT ({e})"))?;
    let callback = super::dword(proc_).unwrap_or(0);
    let lparam = super::dword(lparam).unwrap_or(0);
    let families = state(vm)?.fonts.as_ref().map(|f| f.aliases().unwrap_or_default()).unwrap_or_default();
    let mut last = 0;
    for face in families.iter().filter(|f| wanted.face.is_empty() || f.eq_ignore_ascii_case(&wanted.face)) {
        let lf = LogFont { height: -12, width: 0, escapement: 0, orientation: 0, weight: 400, italic: 0, underline: 0, strike_out: 0,
            charset: if wanted.charset == 1 { 128 } else { wanted.charset }, out_precision: 3, clip_precision: 2, quality: 1,
            pitch_and_family: 0x22, face: face.clone() };
        // ENUMLOGFONTEXA: LOGFONTA, full name, style, script.
        let mut elf = vec![0u8; 188];
        elf[..60].copy_from_slice(&lf.to_bytes_a());
        let full = crysirror_win32::nls::cp932::encode(&face.encode_utf16().collect::<Vec<_>>());
        let n = full.len().min(63);
        elf[60..60 + n].copy_from_slice(&full[..n]);
        elf[124..131].copy_from_slice(b"Regular");
        let script: &[u8] = if lf.charset == 128 { "日本語".as_bytes() } else { b"Western" };
        let script = if lf.charset == 128 { crysirror_win32::nls::cp932::encode(&"日本語".encode_utf16().collect::<Vec<_>>()) } else { script.to_vec() };
        elf[156..156 + script.len()].copy_from_slice(&script);
        let m = gtext::Fonts::metrics(&mut HostFonts(state(vm)?), &lf).unwrap_or_default();
        let mut ntm = gtext::text_metric(&m, &lf, false);
        ntm.resize(96, 0);
        ntm[56..60].copy_from_slice(&0x40u32.to_le_bytes()); // NTM_REGULAR
        ntm[60..64].copy_from_slice(&2048u32.to_le_bytes());
        ntm[64..68].copy_from_slice(&(m.height as u32).to_le_bytes());
        ntm[68..72].copy_from_slice(&(m.ave_width as u32).to_le_bytes());
        let pe = super::kernel::guest_alloc(vm, &elf).map_err(|e| anyhow::anyhow!("{e}"))?;
        let pn = super::kernel::guest_alloc(vm, &ntm).map_err(|e| anyhow::anyhow!("{e}"))?;
        last = super::guest::call(vm, callback, &[pe, pn, 4, lparam])?;
        if last == 0 {
            break;
        }
    }
    Ok(Value::Int(last.into()))
}
