// SPDX-License-Identifier: MPL-2.0
//! USER32 drawing over GDI surfaces: edges, frame controls, focus
//! rectangles, captions, icons and cursors as images, tabbed and grayed
//! text, DrawState, window scrolling, layered-window content and
//! PrintWindow. Colors come from the system color table; the classic
//! (non-themed) appearance is drawn. Built-in system icons and frame
//! glyph bitmaps are not shipped, so frame-control glyphs are drawn as
//! simple vector marks and system icons draw nothing.
use super::{
    gdi::{HostFonts, text_out, with_surface},
    kernel::{R, text, word},
    memory::{read_bytes, read_fixed, store},
    null, state,
    window::{self as win, CursorImage, put_rect, rect_at, signed, u},
};
use anyhow::Result;
use crysirror_ruby::{Value, Vm};
use crysirror_win32::{
    gdi::{self, Brush, Target, raster, text as gtext},
    user32::metrics,
};

const INVALID_PARAMETER: u32 = 87;
const INVALID_HANDLE: u32 = 6;

pub(super) const EXPORTS: &[&str] = &[
    "DrawEdge", "DrawFocusRect", "DrawFrameControl", "DrawFrame", "DrawIcon", "DrawIconEx", "DrawCaption",
    "DrawCaptionTempA", "DrawCaptionTempW", "DrawStateA", "DrawStateW", "GrayStringA", "GrayStringW", "TabbedTextOutA",
    "TabbedTextOutW", "GetTabbedTextExtentA", "GetTabbedTextExtentW", "DrawTextExA", "DrawTextExW", "PaintDesktop",
    "ScrollDC", "ScrollWindow", "ScrollWindowEx", "DrawAnimatedRects", "DrawMenuBarTemp", "CreateIcon",
    "CreateIconIndirect", "CreateIconFromResource", "CreateIconFromResourceEx", "CopyIcon", "CopyImage", "DestroyIcon",
    "DestroyCursor", "GetIconInfo", "GetIconInfoExA", "GetIconInfoExW", "LookupIconIdFromDirectory",
    "LookupIconIdFromDirectoryEx", "LoadCursorFromFileA", "LoadCursorFromFileW", "PrivateExtractIconsA",
    "PrivateExtractIconsW", "PrivateExtractIconExA", "PrivateExtractIconExW",
];

fn sys(vm: &mut Vm, index: u32) -> u32 {
    let custom = state(vm).ok().and_then(|b| b.win32_ui.user.session.sys_colors.get(&index).copied());
    gdi::rgb(custom.unwrap_or_else(|| metrics::sys_color(index)))
}

fn fill_rect(s: &mut raster::Surface, r: [i32; 4], c: u32) {
    s.fill(r, &Brush::Solid(c), [0, 0], 0, false, 13);
}

/// Classic 3-D edge colors (outer top-left, outer bottom-right, inner ...).
fn edge(vm: &mut Vm, hdc: u32, r: [i32; 4], kind: u32, flags: u32) -> R<[i32; 4]> {
    // COLOR_3DHILIGHT 20, 3DLIGHT 22, 3DSHADOW 16, 3DDKSHADOW 21, 3DFACE 15, WINDOW 5, WINDOWFRAME 6
    let (hi, light, shadow, dark, face, window, frame) = (sys(vm, 20), sys(vm, 22), sys(vm, 16), sys(vm, 21), sys(vm, 15), sys(vm, 5), sys(vm, 6));
    let flat = flags & 0x4000 != 0;
    let mono = flags & 0x8000 != 0;
    // BDR_RAISEDOUTER 1, SUNKENOUTER 2, RAISEDINNER 4, SUNKENINNER 8
    let outer = match kind & 3 {
        1 => Some(if mono { (frame, frame) } else if flat { (shadow, shadow) } else { (light, dark) }),
        2 => Some(if mono { (frame, frame) } else if flat { (shadow, shadow) } else { (shadow, hi) }),
        _ => None,
    };
    let inner = match kind & 0xc {
        4 => Some(if mono { (window, window) } else if flat { (face, face) } else { (hi, shadow) }),
        8 => Some(if mono { (window, window) } else if flat { (face, face) } else { (dark, light) }),
        _ => None,
    };
    let mut rect = r;
    with_surface(vm, hdc, |s, _, _| {
        for (tl, br) in [outer, inner].into_iter().flatten() {
            let [l, t, rr, b] = rect;
            if rr <= l || b <= t {
                break;
            }
            // BF_LEFT 1, TOP 2, RIGHT 4, BOTTOM 8, DIAGONAL 0x10
            if flags & 2 != 0 {
                fill_rect(s, [l, t, rr, t + 1], tl);
            }
            if flags & 1 != 0 {
                fill_rect(s, [l, t, l + 1, b], tl);
            }
            if flags & 8 != 0 {
                fill_rect(s, [l, b - 1, rr, b], br);
            }
            if flags & 4 != 0 {
                fill_rect(s, [rr - 1, t, rr, b], br);
            }
            rect = [l + i32::from(flags & 1 != 0), t + i32::from(flags & 2 != 0), rr - i32::from(flags & 4 != 0), b - i32::from(flags & 8 != 0)];
        }
        // BF_MIDDLE 0x800 fills the interior
        if flags & 0x800 != 0 {
            fill_rect(s, rect, if mono { window } else { face });
        }
        Ok(())
    })?;
    Ok(rect)
}

/// Blend an RGBA image onto a DC at (x, y), scaled to (w, h).
fn draw_rgba(vm: &mut Vm, hdc: u32, at: [i32; 2], size: [u32; 2], img: &CursorImage, rop_normal: bool) -> R<()> {
    let (iw, ih) = (img.width.max(1), img.height.max(1));
    let (w, h) = (if size[0] == 0 { iw } else { size[0] }, if size[1] == 0 { ih } else { size[1] });
    let rgba = img.rgba.clone();
    with_surface(vm, hdc, |s, _, _| {
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = (x * iw / w, y * ih / h);
                let i = ((sy * iw + sx) * 4) as usize;
                let Some(p) = rgba.get(i..i + 4) else { continue };
                let a = u32::from(p[3]);
                if a == 0 || !rop_normal {
                    continue;
                }
                let (dx, dy) = (at[0] + x as i32, at[1] + y as i32);
                let Some(d) = s.get(dx, dy) else { continue };
                let mix = |c: u8, sh: u32| (u32::from(c) * a + (d >> sh & 0xff) * (255 - a)) / 255;
                s.set(dx, dy, mix(p[0], 16) << 16 | mix(p[1], 8) << 8 | mix(p[2], 0));
            }
        }
        Ok(())
    })
}

fn image(vm: &mut Vm, h: u32) -> R<Option<CursorImage>> {
    let ui = &state(vm).map_err(|_| 8u32)?.win32_ui;
    if h & 0xffff_0000 == win::SYSTEM_ICON || h & 0xffff_0000 == win::SYSTEM_CURSOR {
        return Ok(None);
    }
    match ui.cursors.get(&h) {
        Some(c) => Ok(Some(CursorImage { width: c.width, height: c.height, hotspot: c.hotspot, rgba: c.rgba.clone(), defined: c.defined })),
        None => Err(1402), // ERROR_INVALID_CURSOR_HANDLE
    }
}

fn new_image(vm: &mut Vm, img: CursorImage) -> R<u32> {
    let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
    let h = win::new_image_handle(ui);
    ui.cursors.insert(h, img);
    Ok(h)
}

/// An icon or cursor from color and mask bitmaps (ICONINFO).
fn from_bitmaps(vm: &mut Vm, color: u32, mask: u32, hotspot: [u32; 2], icon: bool) -> R<u32> {
    let b = state(vm).map_err(|_| 8u32)?;
    let m = b.win32_ui.gdi.bitmap(mask)?.clone();
    let ms = m.load(&mut b.win32_memory)?;
    // a monochrome icon has a double-height mask: AND above XOR
    let (w, h) = if color == 0 { (ms.width, ms.height / 2) } else { (ms.width, ms.height) };
    let cs = if color != 0 {
        let c = b.win32_ui.gdi.bitmap(color)?.clone();
        Some((c.bpp, c.load(&mut b.win32_memory)?, c.store.clone(), c.stride))
    } else {
        None
    };
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    // a 32-bit color bitmap with any alpha uses it; otherwise the mask decides
    let alpha = cs.as_ref().and_then(|(bpp, _, store, _)| if *bpp == 32 { Some(store.clone()) } else { None });
    let alpha_bytes: Option<Vec<u8>> = match alpha {
        Some(gdi::Store::Host(d)) => Some(d),
        Some(gdi::Store::Guest(a)) => {
            let n = (w * h * 4) as usize;
            let mut v = vec![0u8; n];
            state(vm).map_err(|_| 8u32)?.win32_memory.read(a, &mut v).ok().map(|_| v)
        }
        None => None,
    };
    let has_alpha = alpha_bytes.as_ref().is_some_and(|d| d.chunks_exact(4).any(|p| p[3] != 0));
    let top_down = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.bitmap(if color != 0 { color } else { mask })?.top_down;
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let and = ms.get(x, y).unwrap_or(0) & 0xff_ffff != 0;
            let (rgb, xor) = match &cs {
                Some((_, c, _, _)) => (c.get(x, y).unwrap_or(0), false),
                None => (if ms.get(x, y + h as i32).unwrap_or(0) & 0xff_ffff != 0 { 0xff_ffff } else { 0 }, true),
            };
            let a = if has_alpha {
                let row = if top_down { y as u32 } else { h - 1 - y as u32 };
                alpha_bytes.as_ref().map_or(255, |d| d.get(((row * w + x as u32) * 4 + 3) as usize).copied().unwrap_or(255))
            } else if and {
                // AND 1: transparent (XOR 0) or screen inversion, drawn as black
                if xor && rgb != 0 { 255 } else { 0 }
            } else {
                255
            };
            rgba.extend_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, a]);
        }
    }
    let hotspot = if icon { [w / 2, h / 2] } else { [hotspot[0].min(w.saturating_sub(1)), hotspot[1].min(h.saturating_sub(1))] };
    new_image(vm, CursorImage { width: w, height: h, hotspot, rgba, defined: false })
}

/// Color and mask bitmaps of an image (GetIconInfo).
fn to_bitmaps(vm: &mut Vm, img: &CursorImage) -> R<(u32, u32)> {
    let b = state(vm).map_err(|_| 8u32)?;
    let (w, h) = (img.width, img.height);
    let color = b.win32_ui.gdi.create_bitmap(w, h, 32, None)?;
    let mask = b.win32_ui.gdi.create_bitmap(w, h, 1, None)?;
    let mut cs = raster::Surface { width: w, height: h, pixels: vec![0; (w * h) as usize] };
    let mut ms = raster::Surface { width: w, height: h, pixels: vec![0; (w * h) as usize] };
    for (i, p) in img.rgba.chunks_exact(4).enumerate() {
        cs.pixels[i] = u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2]);
        ms.pixels[i] = if p[3] == 0 { 0xff_ffff } else { 0 };
    }
    b.win32_ui.gdi.bitmap_mut(color)?.save(&mut b.win32_memory, &cs)?;
    b.win32_ui.gdi.bitmap_mut(mask)?.save(&mut b.win32_memory, &ms)?;
    Ok((color, mask))
}

/// Pick the icon directory entry nearest `size` (or the largest).
fn pick_entry(dir: &[u8], resource: bool, size: [u32; 2]) -> R<usize> {
    let count = usize::from(u16::from_le_bytes(dir.get(4..6).ok_or(13u32)?.try_into().unwrap()));
    let stride = if resource { 14 } else { 16 };
    let mut best: Option<(i64, usize)> = None;
    for i in 0..count {
        let e = dir.get(6 + i * stride..6 + i * stride + stride).ok_or(13u32)?;
        let w = if e[0] == 0 { 256 } else { u32::from(e[0]) };
        let bpp = u32::from(u16::from_le_bytes([e[6], e[7]]));
        let target = if size[0] == 0 { 32 } else { size[0] };
        let score = -(i64::from(w) - i64::from(target)).abs() * 1000 + i64::from(bpp);
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, i));
        }
    }
    best.map(|b| b.1).ok_or(13)
}

pub(super) fn invoke(vm: &mut Vm, name: &str, form: Value, args: &[Value]) -> Result<Value> {
    let wide = name.ends_with('W');
    // callbacks run outside the error-mapped body
    if matches!(name, "GrayStringA" | "GrayStringW" | "DrawStateA" | "DrawStateW") {
        let r = gray_or_state(vm, name, args, wide)?;
        return Ok(Value::Int(r.into()));
    }
    let run = |vm: &mut Vm| -> R<u32> {
        match (name, args) {
            ("DrawEdge", [hdc, r, kind, flags]) => {
                let (hdc, kind, flags) = (word(*hdc)?, word(*kind)?, word(*flags)?);
                let rect = rect_at(vm, *r)?;
                let inner = edge(vm, hdc, rect, kind, flags)?;
                // BF_ADJUST 0x2000 returns the interior
                if flags & 0x2000 != 0 {
                    put_rect(vm, *r, inner)?;
                }
                Ok(1)
            }
            ("DrawFocusRect", [hdc, r]) => {
                let r = rect_at(vm, *r)?;
                // a dotted XOR rectangle
                with_surface(vm, word(*hdc)?, |s, _, _| {
                    let mut dot = |x: i32, y: i32| {
                        if (x + y) % 2 == 0 && let Some(v) = s.get(x, y) {
                            s.set(x, y, v ^ 0xff_ffff);
                        }
                    };
                    for x in r[0]..r[2] {
                        dot(x, r[1]);
                        dot(x, r[3] - 1);
                    }
                    for y in r[1] + 1..r[3] - 1 {
                        dot(r[0], y);
                        dot(r[2] - 1, y);
                    }
                    Ok(1)
                })
            }
            ("DrawFrameControl", [hdc, r, kind, st]) => {
                let (hdc, kind, st) = (word(*hdc)?, word(*kind)?, word(*st)?);
                let rect = rect_at(vm, *r)?;
                frame_control(vm, hdc, rect, kind, st)
            }
            ("DrawFrame", [hdc, r, width, flags]) => {
                let (hdc, n) = (word(*hdc)?, signed(*width)?.max(1));
                let mut rect = rect_at(vm, *r)?;
                let _ = word(*flags)?;
                for _ in 0..n {
                    rect = edge(vm, hdc, rect, 5, 0xf)?;
                }
                Ok(1)
            }
            ("DrawIcon", [hdc, x, y, h]) => {
                let Some(img) = image(vm, word(*h)?)? else { return Ok(1) };
                draw_rgba(vm, word(*hdc)?, [signed(*x)?, signed(*y)?], [0, 0], &img, true).map(|_| 1)
            }
            ("DrawIconEx", [hdc, x, y, h, cx, cy, _step, brush, flags]) => {
                let (hdc, flags) = (word(*hdc)?, word(*flags)?);
                let at = [signed(*x)?, signed(*y)?];
                let Some(img) = image(vm, word(*h)?)? else { return Ok(1) };
                // DI_DEFAULTSIZE 8 uses the system icon size when cx/cy are 0
                let size = [word(*cx)?, word(*cy)?];
                let size = if flags & 8 != 0 && size == [0, 0] { [32, 32] } else { size };
                let brush = word(*brush)?;
                if brush != 0 {
                    // flicker-free drawing: the background is painted first
                    let (w, h) = (if size[0] == 0 { img.width } else { size[0] }, if size[1] == 0 { img.height } else { size[1] });
                    win::fill(vm, hdc, [at[0], at[1], at[0] + w as i32, at[1] + h as i32], brush)?;
                }
                draw_rgba(vm, hdc, at, size, &img, flags & 3 != 0).map(|_| 1)
            }
            ("DrawCaption" | "DrawCaptionTempA" | "DrawCaptionTempW", [h, hdc, r, rest @ ..]) => {
                let (h, hdc) = (word(*h)?, word(*hdc)?);
                let rect = rect_at(vm, *r)?;
                let flags = match (name, rest) {
                    ("DrawCaption", [f]) => word(*f)?,
                    (_, [_font, _icon, _text, f]) => word(*f)?,
                    _ => return Err(INVALID_PARAMETER),
                };
                let caption = match (name, rest) {
                    (_, [_, _, t, _]) if !null(*t) => text(vm, *t, wide)?,
                    _ => u(vm)?.window(h).map(|w| w.text.clone()).unwrap_or_default(),
                };
                // DC_ACTIVE 1: active caption colors (COLOR_ACTIVECAPTION 2 / INACTIVECAPTION 3)
                let active = flags & 1 != 0;
                let (bg, fg) = (sys(vm, if active { 2 } else { 3 }), sys(vm, if active { 9 } else { 19 }));
                with_surface(vm, hdc, |s, _, _| {
                    fill_rect(s, rect, bg);
                    Ok(())
                })?;
                if flags & 8 != 0 {
                    let dc = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.dc_mut(hdc)?;
                    let (old_c, old_m) = (dc.text_color, dc.bk_mode);
                    dc.text_color = gdi::colorref(fg);
                    dc.bk_mode = 1;
                    let r = text_out(vm, hdc, rect[0] + 4, rect[1] + 2, &caption);
                    let dc = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.dc_mut(hdc)?;
                    dc.text_color = old_c;
                    dc.bk_mode = old_m;
                    r?;
                }
                Ok(1)
            }
            ("TabbedTextOutA" | "TabbedTextOutW", [hdc, x, y, s, count, ntabs, tabs, origin]) => {
                let hdc = word(*hdc)?;
                let t = super::gdi::counted(vm, *s, signed(*count)?, wide)?;
                let stops = tab_stops(vm, signed(*ntabs)?, *tabs)?;
                let (x, y, origin) = (signed(*x)?, signed(*y)?, signed(*origin)?);
                let (w, h) = tabbed(vm, hdc, &t, x, y, &stops, origin, true)?;
                Ok((h as u32) << 16 | (w as u32 & 0xffff))
            }
            ("GetTabbedTextExtentA" | "GetTabbedTextExtentW", [hdc, s, count, ntabs, tabs]) => {
                let hdc = word(*hdc)?;
                let t = super::gdi::counted(vm, *s, signed(*count)?, wide)?;
                let stops = tab_stops(vm, signed(*ntabs)?, *tabs)?;
                let (w, h) = tabbed(vm, hdc, &t, 0, 0, &stops, 0, false)?;
                Ok((h as u32) << 16 | (w as u32 & 0xffff))
            }
            ("DrawTextExA" | "DrawTextExW", [hdc, s, count, r, format, params]) => {
                let (hdc, count, format) = (word(*hdc)?, signed(*count)?, word(*format)?);
                let t = if count < 0 { text(vm, *s, wide)? } else { super::gdi::counted(vm, *s, count, wide)? };
                // DRAWTEXTPARAMS: cbSize, iTabLength, iLeftMargin, iRightMargin, uiLengthDrawn
                let margins = if null(*params) { (0, 0) } else {
                    let p = read_bytes(vm, *params, 20)?;
                    if u32::from_le_bytes(p[..4].try_into().unwrap()) != 20 {
                        return Err(INVALID_PARAMETER);
                    }
                    (i32::from_le_bytes(p[8..12].try_into().unwrap()), i32::from_le_bytes(p[12..16].try_into().unwrap()))
                };
                let original = rect_at(vm, *r)?;
                put_rect(vm, *r, [original[0] + margins.0, original[1], original[2] - margins.1, original[3]])?;
                let h = win::draw_text(vm, hdc, &t, *r, format & 0xffff_ffff);
                let after = rect_at(vm, *r)?;
                put_rect(vm, *r, [after[0] - margins.0, after[1], after[2] + margins.1, after[3]])?;
                if !null(*params) {
                    super::memory::store_at(vm, *params, 16, &(t.encode_utf16().count() as u32).to_le_bytes())?;
                }
                h
            }
            ("PaintDesktop", [hdc]) => {
                let hdc = word(*hdc)?;
                let c = sys(vm, 1); // COLOR_DESKTOP
                with_surface(vm, hdc, |s, _, _| {
                    let r = [0, 0, s.width as i32, s.height as i32];
                    fill_rect(s, r, c);
                    Ok(1)
                })
            }
            ("ScrollDC", [hdc, dx, dy, scroll, clip, rgn, update]) => {
                let (hdc, dx, dy) = (word(*hdc)?, signed(*dx)?, signed(*dy)?);
                let sr = if null(*scroll) { None } else { Some(rect_at(vm, *scroll)?) };
                let cr = if null(*clip) { None } else { Some(rect_at(vm, *clip)?) };
                let exposed = scroll_surface(vm, hdc, dx, dy, sr, cr)?;
                if !null(*update) {
                    put_rect(vm, *update, exposed)?;
                }
                let rgn = word(*rgn)?;
                if rgn != 0 {
                    super::region::set(&mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi, rgn, gdi::region::Region::rect(exposed))?;
                }
                Ok(1)
            }
            ("ScrollWindow" | "ScrollWindowEx", _) => {
                let h = word(args[0])?;
                let (dx, dy) = (signed(args[1])?, signed(args[2])?);
                let sr = if null(args[3]) { None } else { Some(rect_at(vm, args[3])?) };
                let cr = if null(args[4]) { None } else { Some(rect_at(vm, args[4])?) };
                let flags = if name == "ScrollWindowEx" { word(args[7])? } else { 2 };
                let hdc = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.create_dc(Target::Window(h))?;
                let exposed = scroll_surface(vm, hdc, dx, dy, sr, cr);
                let _ = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.delete_dc(hdc);
                let exposed = exposed?;
                // children move with the contents (SW_SCROLLCHILDREN 1, always for ScrollWindow without a rect)
                if flags & 1 != 0 || name == "ScrollWindow" && sr.is_none() {
                    let user = u(vm)?;
                    let kids = user.z_order(h);
                    for k in kids {
                        let wr = user.window(k)?.rect;
                        let o = user.client_origin(h)?;
                        user.set_pos(k, Some([wr[0] - o[0] + dx, wr[1] - o[1] + dy]), None, None)?;
                    }
                }
                if name == "ScrollWindowEx" {
                    let rgn = word(args[5])?;
                    if rgn != 0 {
                        super::region::set(&mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi, rgn, gdi::region::Region::rect(exposed))?;
                    }
                    if !null(args[6]) {
                        put_rect(vm, args[6], exposed)?;
                    }
                }
                // SW_INVALIDATE 2 (ScrollWindow always invalidates)
                if flags & 2 != 0 {
                    u(vm)?.invalidate(h, Some(exposed))?;
                }
                Ok(if name == "ScrollWindowEx" { 3 } else { 1 })
            }
            ("DrawAnimatedRects", [h, _anim, _from, _to]) => {
                let h = word(*h)?;
                if h != 0 {
                    u(vm)?.window(h)?;
                }
                Ok(1)
            }
            ("DrawMenuBarTemp", [h, hdc, r, m, _font]) => {
                let (h, hdc, m) = (word(*h)?, word(*hdc)?, word(*m)?);
                let m = if m == 0 { u(vm)?.window(h)?.menu } else { m };
                let rect = rect_at(vm, *r)?;
                let items = u(vm)?.menu(m)?.items.clone();
                let face = sys(vm, 4); // COLOR_MENU
                with_surface(vm, hdc, |s, _, _| {
                    fill_rect(s, rect, face);
                    Ok(())
                })?;
                let mut x = rect[0] + 6;
                for it in items {
                    let label = it.text.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&");
                    let label = label.split('\t').next().unwrap_or("").to_owned();
                    text_out(vm, hdc, x, rect[1] + 2, &label)?;
                    x += label.chars().count() as i32 * 8 + 12;
                }
                Ok(metrics::MENU as u32)
            }
            // ---- icons and cursors
            ("CreateIcon", [_inst, w, h, planes, bpp, and, xor]) => {
                let (w, h, planes, bpp) = (word(*w)?, word(*h)?, word(*planes)? & 0xff, word(*bpp)? & 0xff);
                if w == 0 || h == 0 || w > 256 || h > 256 || planes != 1 || !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
                    return Err(INVALID_PARAMETER);
                }
                let mask_stride = w.div_ceil(16) * 2;
                let color_stride = (w * bpp).div_ceil(16) * 2;
                let a = read_bytes(vm, *and, (mask_stride * h) as usize)?;
                let x = read_bytes(vm, *xor, (color_stride * h) as usize)?;
                let mut rgba = Vec::with_capacity((w * h * 4) as usize);
                for y in 0..h as usize {
                    for i in 0..w as usize {
                        let transparent = a[y * mask_stride as usize + i / 8] >> (7 - i % 8) & 1 != 0;
                        let row = &x[y * color_stride as usize..];
                        let rgb = match bpp {
                            1 => if row[i / 8] >> (7 - i % 8) & 1 != 0 { 0xff_ffff } else { 0 },
                            32 => u32::from(row[i * 4 + 2]) << 16 | u32::from(row[i * 4 + 1]) << 8 | u32::from(row[i * 4]),
                            24 => u32::from(row[i * 3 + 2]) << 16 | u32::from(row[i * 3 + 1]) << 8 | u32::from(row[i * 3]),
                            16 => {
                                let v = u32::from(u16::from_le_bytes([row[i * 2], row[i * 2 + 1]]));
                                ((v >> 10 & 31) * 255 / 31) << 16 | ((v >> 5 & 31) * 255 / 31) << 8 | (v & 31) * 255 / 31
                            }
                            8 => gdi::DEFAULT_COLORS.get(usize::from(row[i]) % 20).copied().map_or(0, gdi::rgb),
                            _ => {
                                let n = row[i / 2] >> if i % 2 == 0 { 4 } else { 0 } & 0xf;
                                gdi::DEFAULT_COLORS.get(usize::from(n)).copied().map_or(0, gdi::rgb)
                            }
                        };
                        rgba.extend_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, if transparent && rgb == 0 { 0 } else { 255 }]);
                    }
                }
                new_image(vm, CursorImage { width: w, height: h, hotspot: [w / 2, h / 2], rgba, defined: false })
            }
            ("CreateIconIndirect", [p]) => {
                // ICONINFO: fIcon, xHotspot, yHotspot, hbmMask, hbmColor
                let b: [u8; 20] = read_fixed(vm, *p).ok_or(998u32)?;
                let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
                if w(3) == 0 {
                    return Err(INVALID_PARAMETER);
                }
                from_bitmaps(vm, w(4), w(3), [w(1), w(2)], w(0) != 0)
            }
            ("CreateIconFromResource" | "CreateIconFromResourceEx", [bits, size, icon, _ver, rest @ ..]) => {
                let data = read_bytes(vm, *bits, word(*size)? as usize)?;
                let is_icon = word(*icon)? != 0;
                // a cursor resource starts with its hotspot
                let (hotspot, body) = if is_icon { (None, &data[..]) } else {
                    let hx = u32::from(u16::from_le_bytes([data[0], data[1]]));
                    let hy = u32::from(u16::from_le_bytes([data[2], data[3]]));
                    (Some([hx, hy]), &data[4..])
                };
                let (w, h, rgba) = win::icon_rgba(body)?;
                let (w, h, rgba) = match rest {
                    [cx, cy, _flags] if word(*cx)? != 0 && word(*cy)? != 0 && (word(*cx)? != w || word(*cy)? != h) => {
                        let (tw, th) = (word(*cx)?, word(*cy)?);
                        let mut out = Vec::with_capacity((tw * th * 4) as usize);
                        for y in 0..th {
                            for x in 0..tw {
                                let i = (((y * h / th) * w + x * w / tw) * 4) as usize;
                                out.extend_from_slice(&rgba[i..i + 4]);
                            }
                        }
                        (tw, th, out)
                    }
                    _ => (w, h, rgba),
                };
                new_image(vm, CursorImage { width: w, height: h, hotspot: hotspot.unwrap_or([w / 2, h / 2]), rgba, defined: false })
            }
            ("CopyIcon", [h]) => {
                let h = word(*h)?;
                match image(vm, h)? {
                    Some(img) => new_image(vm, img),
                    None => Ok(h),
                }
            }
            ("CopyImage", [h, kind, cx, cy, flags]) => {
                let (h, kind, cx, cy, flags) = (word(*h)?, word(*kind)?, word(*cx)?, word(*cy)?, word(*flags)?);
                match kind {
                    0 => {
                        // IMAGE_BITMAP: a copy, resized when cx/cy are given
                        let b = state(vm).map_err(|_| 8u32)?;
                        let src = b.win32_ui.gdi.bitmap(h)?.clone();
                        let s = src.load(&mut b.win32_memory)?;
                        let (w, hh) = (if cx == 0 { src.width } else { cx }, if cy == 0 { src.height } else { cy });
                        // LR_CREATEDIBSECTION 0x2000 / LR_MONOCHROME 1
                        let bpp = if flags & 1 != 0 { 1 } else { 32 };
                        let n = b.win32_ui.gdi.create_bitmap(w, hh, bpp, None)?;
                        let mut d = raster::Surface { width: w, height: hh, pixels: vec![0; (w * hh) as usize] };
                        for y in 0..hh {
                            for x in 0..w {
                                d.pixels[(y * w + x) as usize] = s.get((x * src.width / w) as i32, (y * src.height / hh) as i32).unwrap_or(0);
                            }
                        }
                        b.win32_ui.gdi.bitmap_mut(n)?.save(&mut b.win32_memory, &d)?;
                        // LR_COPYDELETEORG 8
                        if flags & 8 != 0 {
                            let _ = b.win32_ui.gdi.delete_object(h, &mut b.win32_memory);
                        }
                        Ok(n)
                    }
                    1 | 2 => {
                        let Some(img) = image(vm, h)? else { return Ok(h) };
                        let (w, hh) = (if cx == 0 { img.width } else { cx }, if cy == 0 { img.height } else { cy });
                        let mut rgba = Vec::with_capacity((w * hh * 4) as usize);
                        for y in 0..hh {
                            for x in 0..w {
                                let i = (((y * img.height / hh) * img.width + x * img.width / w) * 4) as usize;
                                rgba.extend_from_slice(&img.rgba[i..i + 4]);
                            }
                        }
                        let hotspot = [img.hotspot[0] * w / img.width.max(1), img.hotspot[1] * hh / img.height.max(1)];
                        let n = new_image(vm, CursorImage { width: w, height: hh, hotspot, rgba, defined: false })?;
                        if flags & 8 != 0 {
                            state(vm).map_err(|_| 8u32)?.win32_ui.cursors.remove(&h);
                        }
                        Ok(n)
                    }
                    _ => Err(INVALID_PARAMETER),
                }
            }
            ("DestroyIcon" | "DestroyCursor", [h]) => {
                let h = word(*h)?;
                if h & 0xffff_0000 == win::SYSTEM_ICON || h & 0xffff_0000 == win::SYSTEM_CURSOR {
                    return Ok(1); // shared images are not destroyed
                }
                let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
                if ui.user.cursor == h && name == "DestroyCursor" {
                    return Err(5); // the current cursor cannot be destroyed
                }
                ui.cursors.remove(&h).map(|_| 1).ok_or(1402)
            }
            ("GetIconInfo" | "GetIconInfoExA" | "GetIconInfoExW", [h, p]) => {
                let h = word(*h)?;
                let img = match image(vm, h)? {
                    Some(i) => i,
                    None => CursorImage { width: 32, height: 32, hotspot: [16, 16], rgba: vec![0; 32 * 32 * 4], defined: false },
                };
                let cursor = h & 0xffff_0000 == win::SYSTEM_CURSOR || img.hotspot != [img.width / 2, img.height / 2];
                let (color, mask) = to_bitmaps(vm, &img)?;
                let head = [u32::from(!cursor), img.hotspot[0], img.hotspot[1], mask, color];
                if name == "GetIconInfo" {
                    let b: Vec<u8> = head.iter().flat_map(|v| v.to_le_bytes()).collect();
                    return store(vm, *p, &b).then_some(1).ok_or(998);
                }
                // ICONINFOEX: cbSize, ICONINFO, wResID, szModName[260], szResName[260]
                let size = if wide { 1064 } else { 544 };
                let cb = u32::from_le_bytes(read_fixed(vm, *p).ok_or(998u32)?);
                if cb as usize != size {
                    return Err(INVALID_PARAMETER);
                }
                let mut b = vec![0u8; size];
                b[..4].copy_from_slice(&cb.to_le_bytes());
                for (i, v) in head.iter().enumerate() {
                    b[4 + i * 4..8 + i * 4].copy_from_slice(&v.to_le_bytes());
                }
                let id = if h & 0xffff_0000 == win::SYSTEM_ICON || h & 0xffff_0000 == win::SYSTEM_CURSOR { h & 0xffff } else { 0 };
                b[24..26].copy_from_slice(&(id as u16).to_le_bytes());
                store(vm, *p, &b).then_some(1).ok_or(998)
            }
            ("LookupIconIdFromDirectory" | "LookupIconIdFromDirectoryEx", [dir, _icon, rest @ ..]) => {
                let head = read_bytes(vm, *dir, 6)?;
                let count = usize::from(u16::from_le_bytes([head[4], head[5]]));
                let data = read_bytes(vm, *dir, 6 + count * 14)?;
                let size = match rest {
                    [cx, cy, _flags] => [word(*cx)?, word(*cy)?],
                    _ => [0, 0],
                };
                let i = pick_entry(&data, true, size)?;
                // GRPICONDIRENTRY: ... nID at offset 12
                Ok(u32::from(u16::from_le_bytes([data[6 + i * 14 + 12], data[6 + i * 14 + 13]])))
            }
            ("LoadCursorFromFileA" | "LoadCursorFromFileW", [path]) => {
                let form = vm.str_new(b"l");
                let n = if wide { "LoadImageW" } else { "LoadImageA" };
                // LR_LOADFROMFILE 0x10 | LR_DEFAULTSIZE 0x40
                let r = win::invoke(vm, n, form, &[Value::Int(0), *path, Value::Int(2), Value::Int(0), Value::Int(0), Value::Int(0x50)]).map_err(|_| 1235u32)?;
                Ok(super::dword(r).unwrap_or(0))
            }
            ("PrivateExtractIconsA" | "PrivateExtractIconsW", [file, index, cx, cy, icons, ids, n, _flags]) => {
                let path = text(vm, *file, wide)?;
                let n = word(*n)?;
                let found = extract_icons(vm, &path, signed(*index)?, n.max(1), [word(*cx)? & 0xffff, word(*cy)? & 0xffff])?;
                if null(*icons) {
                    return Ok(found.len() as u32);
                }
                for (i, (h, id)) in found.iter().enumerate() {
                    super::memory::store_at(vm, *icons, i as u32 * 4, &h.to_le_bytes())?;
                    if !null(*ids) {
                        super::memory::store_at(vm, *ids, i as u32 * 4, &id.to_le_bytes())?;
                    }
                }
                Ok(found.len() as u32)
            }
            ("PrivateExtractIconExA" | "PrivateExtractIconExW", [file, index, large, small, n]) => {
                let path = text(vm, *file, wide)?;
                let (index, n) = (signed(*index)?, word(*n)?);
                if index == -1 {
                    return Ok(extract_icons(vm, &path, 0, u32::MAX, [32, 32])?.len() as u32);
                }
                let big = extract_icons(vm, &path, index, n, [32, 32])?;
                let little = extract_icons(vm, &path, index, n, [16, 16])?;
                for (i, (h, _)) in big.iter().enumerate() {
                    if !null(*large) {
                        super::memory::store_at(vm, *large, i as u32 * 4, &h.to_le_bytes())?;
                    }
                }
                for (i, (h, _)) in little.iter().enumerate() {
                    if !null(*small) {
                        super::memory::store_at(vm, *small, i as u32 * 4, &h.to_le_bytes())?;
                    }
                }
                Ok(big.len() as u32)
            }
            _ => Err(INVALID_PARAMETER),
        }
    };
    let result = run(vm);
    win::flush(vm)?;
    let b = state(vm)?;
    let n = match result {
        Ok(n) => n,
        Err(code) => {
            b.wininet.set_last_error(code);
            match name {
                "PrivateExtractIconsA" | "PrivateExtractIconsW" => u32::MAX,
                _ => 0,
            }
        }
    };
    let signed_form = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    Ok(Value::Int(if signed_form { i64::from(n as i32) } else { i64::from(n) }))
}

/// Icons of a module file's RT_GROUP_ICON resources: (handle, resource id).
fn extract_icons(vm: &mut Vm, path: &str, index: i32, n: u32, size: [u32; 2]) -> R<Vec<(u32, u32)>> {
    let image = super::kernel::image_for_file(vm, path)?;
    let img = crysirror_win32::pe::Image::parse(&image)?;
    let groups = img.names(&crysirror_win32::pe::Key::Id(14))?;
    let mut out = Vec::new();
    let selected: Vec<_> = if index < 0 {
        groups.into_iter().filter(|k: &crysirror_win32::pe::Key| matches!(k, crysirror_win32::pe::Key::Id(id) if u32::from(*id) == index.unsigned_abs())).collect()
    } else {
        groups.into_iter().skip(index as usize).take(n as usize).collect()
    };
    for key in selected {
        let r = img.find(&crysirror_win32::pe::Key::Id(14), &key, None)?;
        let dir = img.data(r.rva, r.size)?;
        let i = pick_entry(&dir, true, size)?;
        let id = u16::from_le_bytes([dir[6 + i * 14 + 12], dir[6 + i * 14 + 13]]);
        let r = img.find(&crysirror_win32::pe::Key::Id(3), &crysirror_win32::pe::Key::Id(id), None)?;
        let data = img.data(r.rva, r.size)?;
        let (w, h, rgba) = win::icon_rgba(&data)?;
        let handle = new_image(vm, CursorImage { width: w, height: h, hotspot: [w / 2, h / 2], rgba, defined: false })?;
        let rid = match key {
            crysirror_win32::pe::Key::Id(v) => u32::from(v),
            _ => 0,
        };
        out.push((handle, rid));
    }
    Ok(out)
}

fn tab_stops(vm: &mut Vm, n: i32, p: Value) -> R<Vec<i32>> {
    if n <= 0 || null(p) {
        return Ok(Vec::new());
    }
    let b = read_bytes(vm, p, n as usize * 4)?;
    Ok(b.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap())).collect())
}

/// Text with tabs expanded to stops (one stop repeats; none uses eight
/// average characters); returns (width, height).
fn tabbed(vm: &mut Vm, hdc: u32, t: &str, x: i32, y: i32, stops: &[i32], origin: i32, draw: bool) -> R<(i32, i32)> {
    let b = state(vm).map_err(|_| 8u32)?;
    let font = b.win32_ui.gdi.font_of(hdc)?;
    let m = gtext::Fonts::metrics(&mut HostFonts(b), &font)?;
    let next_stop = |pos: i32| -> i32 {
        let rel = pos - origin;
        match stops {
            [] => origin + (rel / (8 * m.ave_width.max(1)) + 1) * 8 * m.ave_width.max(1),
            [one] => {
                let s = one.abs().max(1);
                origin + (rel / s + 1) * s
            }
            many => many.iter().map(|s| origin + s.abs()).find(|&s| s > pos).unwrap_or(pos + m.ave_width.max(1)),
        }
    };
    let mut pos = x;
    for (i, part) in t.split('\t').enumerate() {
        if i > 0 {
            pos = next_stop(pos);
        }
        if part.is_empty() {
            continue;
        }
        let w = gtext::Fonts::extent(&mut HostFonts(state(vm).map_err(|_| 8u32)?), &font, part)?;
        if draw {
            let old = std::mem::replace(&mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi.dc_mut(hdc)?.text_align, 0);
            let r = text_out(vm, hdc, pos, y, part);
            state(vm).map_err(|_| 8u32)?.win32_ui.gdi.dc_mut(hdc)?.text_align = old;
            r?;
        }
        pos += w;
    }
    Ok((pos - x, m.height))
}

/// Move surface pixels by (dx, dy) inside the scroll rectangle, clipped;
/// returns the exposed rectangle's bounds.
fn scroll_surface(vm: &mut Vm, hdc: u32, dx: i32, dy: i32, scroll: Option<[i32; 4]>, clip: Option<[i32; 4]>) -> R<[i32; 4]> {
    with_surface(vm, hdc, |s, _, _| {
        let full = [0, 0, s.width as i32, s.height as i32];
        let sr = scroll.unwrap_or(full);
        let cr = clip.unwrap_or(full);
        let src = s.pixels.clone();
        let inside = |r: [i32; 4], x: i32, y: i32| x >= r[0] && y >= r[1] && x < r[2] && y < r[3];
        for y in cr[1].max(0)..cr[3].min(s.height as i32) {
            for x in cr[0].max(0)..cr[2].min(s.width as i32) {
                let (sx, sy) = (x - dx, y - dy);
                if inside(sr, sx, sy) && inside(full, sx, sy) {
                    s.pixels[(y * s.width as i32 + x) as usize] = src[(sy * s.width as i32 + sx) as usize];
                }
            }
        }
        // the strip uncovered by the move
        let mut e = sr;
        if dx > 0 {
            e[2] = (sr[0] + dx).min(sr[2]);
        } else if dx < 0 {
            e[0] = (sr[2] + dx).max(sr[0]);
        }
        if dy > 0 {
            e[3] = (sr[1] + dy).min(sr[3]);
        } else if dy < 0 {
            e[1] = (sr[3] + dy).max(sr[1]);
        }
        if dx == 0 && dy == 0 {
            e = [0; 4];
        }
        Ok([e[0].max(cr[0]), e[1].max(cr[1]), e[2].min(cr[2]), e[3].min(cr[3])])
    })
}

/// DrawFrameControl (DFC_CAPTION 1, MENU 2, SCROLL 3, BUTTON 4, POPUPMENU 5).
fn frame_control(vm: &mut Vm, hdc: u32, r: [i32; 4], kind: u32, st: u32) -> R<u32> {
    let pushed = st & 0x200 != 0;
    let checked = st & 0x400 != 0;
    let inactive = st & 0x100 != 0;
    let glyph = if inactive { sys(vm, 17) } else { sys(vm, 18) }; // GRAYTEXT / BTNTEXT
    match kind {
        4 => {
            let style = st & 0xff;
            match style {
                // DFCS_BUTTONCHECK 0, RADIO 4 and their image forms
                0 | 1 | 4 | 8 => {
                    let size = (r[2] - r[0]).min(r[3] - r[1]).min(13);
                    let b = [r[0], r[1] + (r[3] - r[1] - size) / 2, r[0] + size, r[1] + (r[3] - r[1] - size) / 2 + size];
                    let window = sys(vm, 5);
                    edge(vm, hdc, b, 0xa, 0xf | 0x800)?;
                    with_surface(vm, hdc, |s, _, _| {
                        fill_rect(s, [b[0] + 2, b[1] + 2, b[2] - 2, b[3] - 2], window);
                        if checked {
                            if style & 4 != 0 {
                                fill_rect(s, [b[0] + 4, b[1] + 4, b[2] - 4, b[3] - 4], glyph);
                            } else {
                                for i in 0..((b[2] - b[0]) - 6).max(0) {
                                    let x = b[0] + 3 + i;
                                    let y = if i < 3 { b[1] + 6 + i } else { b[1] + 8 - (i - 2) };
                                    fill_rect(s, [x, y, x + 1, y + 2], glyph);
                                }
                            }
                        }
                        Ok(())
                    })?;
                }
                _ => {
                    // DFCS_BUTTONPUSH 0x10
                    edge(vm, hdc, r, if pushed { 0xa } else { 0x5 }, 0xf | 0x800)?;
                }
            }
        }
        1 | 3 | 5 | 2 => {
            if kind != 2 && kind != 5 {
                edge(vm, hdc, r, if pushed { 0xa } else { 0x5 }, 0xf | 0x800)?;
            }
            let (cx, cy) = ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2);
            let k = ((r[2] - r[0]).min(r[3] - r[1]) / 4).max(2);
            let part = st & 0xff;
            with_surface(vm, hdc, |s, _, _| {
                let mut line = |a: [i32; 2], b: [i32; 2]| {
                    let steps = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).max(1);
                    for i in 0..=steps {
                        let x = a[0] + (b[0] - a[0]) * i / steps;
                        let y = a[1] + (b[1] - a[1]) * i / steps;
                        fill_rect(s, [x, y, x + 2, y + 1], glyph);
                    }
                };
                match (kind, part) {
                    (1, 0) => {
                        line([cx - k, cy - k], [cx + k, cy + k]);
                        line([cx + k, cy - k], [cx - k, cy + k]);
                    }
                    (1, 1) => fill_rect(s, [cx - k, cy + k - 2, cx + k, cy + k], glyph),
                    (1, 2) => {
                        line([cx - k, cy - k], [cx + k, cy - k]);
                        line([cx - k, cy + k], [cx + k, cy + k]);
                        line([cx - k, cy - k], [cx - k, cy + k]);
                        line([cx + k, cy - k], [cx + k, cy + k]);
                    }
                    (3, 0) | (2, 0) => line([cx - k, cy + k / 2], [cx + k, cy + k / 2]),
                    (3, 1) => {
                        line([cx - k, cy - k / 2], [cx, cy + k / 2]);
                        line([cx, cy + k / 2], [cx + k, cy - k / 2]);
                    }
                    (3, 2) => {
                        line([cx + k / 2, cy - k], [cx - k / 2, cy]);
                        line([cx - k / 2, cy], [cx + k / 2, cy + k]);
                    }
                    (3, 3) | (2, 0x01) | (5, _) => {
                        line([cx - k / 2, cy - k], [cx + k / 2, cy]);
                        line([cx + k / 2, cy], [cx - k / 2, cy + k]);
                    }
                    _ => {
                        line([cx - k, cy], [cx - k / 3, cy + k]);
                        line([cx - k / 3, cy + k], [cx + k, cy - k]);
                    }
                }
                Ok(())
            })?;
        }
        _ => return Err(INVALID_PARAMETER),
    }
    Ok(1)
}

/// GrayString and DrawState: draw text, an icon, a bitmap or the result of
/// an output callback, grayed (DSS_DISABLED) or dithered as requested.
fn gray_or_state(vm: &mut Vm, name: &str, args: &[Value], wide: bool) -> Result<u32> {
    let w = |i: usize| args.get(i).and_then(|v| super::dword(*v)).unwrap_or(0);
    let s = |i: usize| w(i) as i32;
    let gray = name.starts_with("GrayString");
    // GrayString(hdc, brush, proc, data, count, x, y, cx, cy)
    // DrawState(hdc, brush, proc, data, wparam, x, y, cx, cy, flags)
    let (hdc, proc_, data, count) = (w(0), w(2), w(3), w(4));
    let (x, y, cx, cy) = (s(5), s(6), s(7), s(8));
    let flags = if gray { 1 | 0x20 } else { w(9) };
    let kind = flags & 0xf;
    let before = state(vm)?.win32_ui.gdi.dc(hdc).ok().cloned();
    let Some(dc) = before else {
        state(vm)?.wininet.set_last_error(INVALID_HANDLE);
        return Ok(0);
    };
    let disabled = flags & 0x20 != 0;
    let r = match kind {
        // DST_COMPLEX 0 / GrayString with a procedure: the callback draws
        0 if proc_ != 0 => super::guest::call(vm, proc_, &[hdc, data, if gray { count } else { w(4) }, cx as u32, cy as u32])?,
        // DST_TEXT 1, DST_PREFIXTEXT 2
        1 | 2 => {
            let len = if gray { count as i32 } else { w(4) as i32 };
            let t = if len <= 0 {
                text(vm, Value::Int(data.into()), wide).unwrap_or_default()
            } else {
                super::gdi::counted(vm, Value::Int(data.into()), len, wide).unwrap_or_default()
            };
            let t = if kind == 2 { t.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&") } else { t };
            if disabled {
                // embossed: highlight offset by one, then shadow
                let (hi, sh) = (gdi::colorref(sys(vm, 20)), gdi::colorref(sys(vm, 16)));
                for (dx, c) in [(1, hi), (0, sh)] {
                    if let Ok(d) = state(vm)?.win32_ui.gdi.dc_mut(hdc) {
                        d.text_color = c;
                        d.bk_mode = 1;
                    }
                    let _ = text_out(vm, hdc, x + dx, y + dx, &t);
                }
                if let Ok(d) = state(vm)?.win32_ui.gdi.dc_mut(hdc) {
                    d.text_color = dc.text_color;
                    d.bk_mode = dc.bk_mode;
                }
                1
            } else {
                u32::from(text_out(vm, hdc, x, y, &t).is_ok())
            }
        }
        // DST_ICON 3
        3 => match image(vm, data) {
            Ok(Some(img)) => u32::from(draw_rgba(vm, hdc, [x, y], [cx as u32, cy as u32], &img, true).is_ok()),
            _ => 1,
        },
        // DST_BITMAP 4
        4 => {
            let shadow = sys(vm, 16);
            let ok = (|| -> R<()> {
                let b = state(vm).map_err(|_| 8u32)?;
                let bm = b.win32_ui.gdi.bitmap(data)?.clone();
                let src = bm.load(&mut b.win32_memory)?;
                let (cw, ch) = (if cx == 0 { bm.width as i32 } else { cx }, if cy == 0 { bm.height as i32 } else { cy });
                with_surface(vm, hdc, |s, _, _| {
                    for yy in 0..ch {
                        for xx in 0..cw {
                            if let Some(p) = src.get(xx, yy) {
                                s.set(x + xx, y + yy, if disabled { if p == 0 { shadow } else { s.get(x + xx, y + yy).unwrap_or(0) } } else { p });
                            }
                        }
                    }
                    Ok(())
                })
            })();
            u32::from(ok.is_ok())
        }
        _ => 0,
    };
    Ok(r)
}

/// UpdateLayeredWindow: [hwnd, pptDst, psize, hdcSrc, pptSrc, crKey,
/// pblend, dwFlags]. The source pixels become the window's content with
/// ULW_ALPHA (2) per-pixel or constant alpha and ULW_COLORKEY (1).
pub(super) fn update_layered(vm: &mut Vm, a: &[Value; 8]) -> R<u32> {
    let h = word(a[0])?;
    let w = u(vm)?.window(h)?.clone();
    if w.ex_style & 0x0008_0000 == 0 {
        return Err(INVALID_PARAMETER);
    }
    let flags = word(a[7])?;
    if !null(a[1]) {
        let p = win::point_at(vm, a[1])?;
        let parent = w.parent;
        let o = u(vm)?.client_origin(parent)?;
        u(vm)?.set_pos(h, Some([p[0] - o[0], p[1] - o[1]]), None, None)?;
    }
    if !null(a[2]) {
        let s = win::point_at(vm, a[2])?;
        u(vm)?.set_pos(h, None, Some(s), None)?;
    }
    let src_dc = word(a[3])?;
    if src_dc == 0 {
        return Ok(1);
    }
    let size = u(vm)?.client_rect(h)?;
    let sp = if null(a[4]) { [0, 0] } else { win::point_at(vm, a[4])? };
    let key = gdi::rgb(word(a[5])?);
    // BLENDFUNCTION: op, flags, SourceConstantAlpha, AlphaFormat (AC_SRC_ALPHA 1)
    let blend: [u8; 4] = if null(a[6]) { [0, 0, 255, 0] } else { read_fixed(vm, a[6]).ok_or(998u32)? };
    let (constant, per_pixel) = (u32::from(blend[2]), blend[3] & 1 != 0 && flags & 2 != 0);
    let b = state(vm).map_err(|_| 8u32)?;
    let bm = super::gdi::target(b, src_dc)?;
    let bitmap = b.win32_ui.gdi.bitmap(bm)?.clone();
    let surface = bitmap.load(&mut b.win32_memory)?;
    // the alpha channel comes from 32-bit DIB bits
    let alpha: Option<Vec<u8>> = (per_pixel && bitmap.bpp == 32).then(|| match &bitmap.store {
        gdi::Store::Host(d) => d.clone(),
        gdi::Store::Guest(addr) => {
            let mut v = vec![0u8; (bitmap.stride * bitmap.height) as usize];
            let _ = b.win32_memory.read(*addr, &mut v);
            v
        }
    });
    let (cw, ch) = (size[2].max(1) as u32, size[3].max(1) as u32);
    let mut rgba = Vec::with_capacity((cw * ch * 4) as usize);
    for y in 0..ch as i32 {
        for x in 0..cw as i32 {
            let (sx, sy) = (sp[0] + x, sp[1] + y);
            let p = surface.get(sx, sy).unwrap_or(0) & 0xff_ffff;
            let mut a_ = 255u32;
            if let Some(al) = &alpha && sx >= 0 && sy >= 0 && (sx as u32) < bitmap.width && (sy as u32) < bitmap.height {
                let row = if bitmap.top_down { sy as u32 } else { bitmap.height - 1 - sy as u32 };
                a_ = u32::from(al[(row * bitmap.stride + sx as u32 * 4 + 3) as usize]);
            }
            if flags & 1 != 0 && p == key {
                a_ = 0;
            }
            if flags & 2 != 0 {
                a_ = a_ * constant / 255;
            }
            // premultiplied source colors become straight alpha
            let un = |c: u32| if per_pixel && a_ > 0 { (c * 255 / a_.max(1)).min(255) } else { c };
            rgba.extend_from_slice(&[un(p >> 16 & 0xff) as u8, un(p >> 8 & 0xff) as u8, un(p & 0xff) as u8, a_ as u8]);
        }
    }
    b.win32_screen.layered.insert(h, ([cw, ch], rgba));
    super::screen::window_changed(vm, h).map_err(|_| 8u32)?;
    Ok(1)
}

/// PrintWindow: the window's surface copied into a DC (PW_CLIENTONLY 1).
pub(super) fn print_window(vm: &mut Vm, h: u32, hdc: u32, _flags: u32) -> R<u32> {
    let b = state(vm).map_err(|_| 8u32)?;
    b.win32_ui.user.window(h)?;
    let Some(bm) = b.win32_ui.gdi.surface(h) else {
        // a window that never drew shows its class background
        let bg = b.win32_ui.user.class_of(h)?.background;
        let c = b.win32_ui.user.client_rect(h)?;
        if bg != 0 {
            win::fill(vm, hdc, c, bg)?;
        }
        return Ok(1);
    };
    let src = b.win32_ui.gdi.bitmap(bm)?.clone().load(&mut b.win32_memory)?;
    with_surface(vm, hdc, |s, _, _| {
        for y in 0..src.height as i32 {
            for x in 0..src.width as i32 {
                if let Some(p) = src.get(x, y) {
                    s.set(x, y, p);
                }
            }
        }
        Ok(1)
    })
}
