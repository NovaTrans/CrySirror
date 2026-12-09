// SPDX-License-Identifier: MPL-2.0
//! GDI32 regions and DC clipping over `crysirror_win32::gdi::region`.
//! Region handles are GDI objects; a DC's clip region is a copy in device
//! coordinates that limits every drawing call on that DC.
use super::{
    gdi::with_surface,
    kernel::{R, word},
    memory::{read_bytes, read_fixed, store},
    null, state,
};
use anyhow::Result;
use crysirror_ruby::{Value, Vm};
use crysirror_win32::gdi::{
    self, Gdi, Object,
    region::{self, Op, Region},
};

const INVALID_PARAMETER: u32 = 87;
const INVALID_HANDLE: u32 = 6;

pub(super) const EXPORTS: &[&str] = &[
    "CreateRectRgn", "CreateRectRgnIndirect", "CreateEllipticRgn", "CreateEllipticRgnIndirect", "CreateRoundRectRgn",
    "CreatePolygonRgn", "CreatePolyPolygonRgn", "CombineRgn", "EqualRgn", "OffsetRgn", "GetRgnBox", "PtInRegion",
    "RectInRegion", "SetRectRgn", "GetRegionData", "ExtCreateRegion", "FillRgn", "FrameRgn", "InvertRgn", "PaintRgn",
    "SelectClipRgn", "ExtSelectClipRgn", "GetClipRgn", "GetClipBox", "IntersectClipRect", "ExcludeClipRect",
    "OffsetClipRgn", "GetRandomRgn", "RectVisible", "GetMetaRgn", "SetMetaRgn",
];

fn g(vm: &mut Vm) -> R<&mut Gdi> {
    Ok(&mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi)
}
fn signed(v: Value) -> R<i32> {
    word(v).map(|n| n as i32)
}
fn rect_at(vm: &mut Vm, v: Value) -> R<[i32; 4]> {
    let b: [u8; 16] = read_fixed(vm, v).ok_or(998u32)?;
    Ok(std::array::from_fn(|i| i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())))
}
fn put_rect(vm: &mut Vm, v: Value, r: [i32; 4]) -> R<()> {
    let b: Vec<u8> = r.iter().flat_map(|x| x.to_le_bytes()).collect();
    store(vm, v, &b).then_some(()).ok_or(998)
}

/// The region object behind a handle.
pub(super) fn get(gdi: &Gdi, h: u32) -> R<Region> {
    match gdi.get(h) {
        Some(Object::Region(r)) => Ok(r.clone()),
        _ => Err(INVALID_HANDLE),
    }
}
pub(super) fn set(gdi: &mut Gdi, h: u32, r: Region) -> R<u32> {
    match gdi.get_mut(h) {
        Some(Object::Region(x)) => {
            *x = r;
            Ok(x.kind())
        }
        _ => Err(INVALID_HANDLE),
    }
}
pub(super) fn create(vm: &mut Vm, r: Region) -> R<u32> {
    g(vm)?.insert(Object::Region(r))
}

fn points(vm: &mut Vm, p: Value, n: usize) -> R<Vec<[i32; 2]>> {
    if n > 1 << 20 {
        return Err(INVALID_PARAMETER);
    }
    let b = read_bytes(vm, p, n * 8)?;
    Ok(b.chunks_exact(8).map(|c| [i32::from_le_bytes(c[..4].try_into().unwrap()), i32::from_le_bytes(c[4..].try_into().unwrap())]).collect())
}

/// The visible area a DC draws to (its surface), clipped.
fn visible(vm: &mut Vm, hdc: u32) -> R<Region> {
    let (w, h, clip) = with_surface(vm, hdc, |s, dc, _| Ok((s.width as i32, s.height as i32, dc.clip.clone())))?;
    let all = Region::rect([0, 0, w, h]);
    Ok(clip.map_or(all.clone(), |c| c.combine(&all, Op::And)))
}

fn paint(vm: &mut Vm, hdc: u32, rgn: &Region, brush: Option<u32>, invert: bool) -> R<u32> {
    let brush = match brush {
        Some(h) => match g(vm)?.get(h) {
            Some(Object::Brush(b)) => b.clone(),
            _ => return Err(INVALID_HANDLE),
        },
        None => g(vm)?.brush_of(hdc)?,
    };
    with_surface(vm, hdc, |s, dc, _| {
        for r in rgn.rects() {
            if invert {
                for y in r[1]..r[3] {
                    for x in r[0]..r[2] {
                        if let Some(v) = s.get(x, y) {
                            s.set(x, y, !v & 0x00ff_ffff);
                        }
                    }
                }
            } else {
                s.fill(*r, &brush, dc.brush_org, gdi::rgb(dc.bk_color), dc.bk_mode == 2, dc.rop2);
            }
        }
        Ok(1)
    })
}

pub(super) fn invoke(vm: &mut Vm, name: &str, form: Value, args: &[Value]) -> Result<Value> {
    let run = |vm: &mut Vm| -> R<u32> {
        match (name, args) {
            ("CreateRectRgn" | "CreateEllipticRgn", [l, t, r, b]) => {
                let rect = [signed(*l)?, signed(*t)?, signed(*r)?, signed(*b)?];
                create(vm, if name == "CreateRectRgn" { Region::rect(rect) } else { Region::ellipse(rect) })
            }
            ("CreateRectRgnIndirect" | "CreateEllipticRgnIndirect", [p]) => {
                let rect = rect_at(vm, *p)?;
                create(vm, if name == "CreateRectRgnIndirect" { Region::rect(rect) } else { Region::ellipse(rect) })
            }
            ("CreateRoundRectRgn", [l, t, r, b, w, h]) => {
                let rect = [signed(*l)?, signed(*t)?, signed(*r)?, signed(*b)?];
                create(vm, Region::round_rect(rect, signed(*w)?, signed(*h)?))
            }
            ("CreatePolygonRgn", [pts, n, mode]) => {
                let (n, mode) = (word(*n)? as usize, word(*mode)?);
                if n < 2 || !matches!(mode, 1 | 2) {
                    return Err(INVALID_PARAMETER);
                }
                let poly = points(vm, *pts, n)?;
                create(vm, Region::polygons(&[poly], mode))
            }
            ("CreatePolyPolygonRgn", [pts, counts, n, mode]) => {
                let (n, mode) = (word(*n)? as usize, word(*mode)?);
                if n == 0 || n > 1 << 16 || !matches!(mode, 1 | 2) {
                    return Err(INVALID_PARAMETER);
                }
                let c = read_bytes(vm, *counts, n * 4)?;
                let counts: Vec<usize> = c.chunks_exact(4).map(|x| u32::from_le_bytes(x.try_into().unwrap()) as usize).collect();
                let all = points(vm, *pts, counts.iter().sum())?;
                let mut at = 0;
                let polys: Vec<Vec<[i32; 2]>> = counts.iter().map(|&k| {
                    let p = all[at..at + k].to_vec();
                    at += k;
                    p
                }).collect();
                create(vm, Region::polygons(&polys, mode))
            }
            ("CombineRgn", [dst, a, b, mode]) => {
                let op = Op::from_mode(word(*mode)?).ok_or(INVALID_PARAMETER)?;
                let ra = get(g(vm)?, word(*a)?)?;
                let rb = if op == Op::Copy { Region::empty() } else { get(g(vm)?, word(*b)?)? };
                let out = ra.combine(&rb, op);
                set(g(vm)?, word(*dst)?, out)
            }
            ("EqualRgn", [a, b]) => {
                let (ra, rb) = (get(g(vm)?, word(*a)?)?, get(g(vm)?, word(*b)?)?);
                Ok(u32::from(ra == rb))
            }
            ("OffsetRgn", [h, dx, dy]) => {
                let mut r = get(g(vm)?, word(*h)?)?;
                r.offset(signed(*dx)?, signed(*dy)?);
                set(g(vm)?, word(*h)?, r)
            }
            ("GetRgnBox", [h, out]) => {
                let r = get(g(vm)?, word(*h)?)?;
                put_rect(vm, *out, r.bounds())?;
                Ok(r.kind())
            }
            ("PtInRegion", [h, x, y]) => Ok(u32::from(get(g(vm)?, word(*h)?)?.contains(signed(*x)?, signed(*y)?))),
            ("RectInRegion", [h, p]) => {
                let r = rect_at(vm, *p)?;
                Ok(u32::from(get(g(vm)?, word(*h)?)?.intersects(r)))
            }
            ("SetRectRgn", [h, l, t, r, b]) => {
                let rect = [signed(*l)?, signed(*t)?, signed(*r)?, signed(*b)?];
                set(g(vm)?, word(*h)?, Region::rect(rect)).map(|_| 1)
            }
            ("GetRegionData", [h, size, out]) => {
                let data = get(g(vm)?, word(*h)?)?.to_data();
                if null(*out) {
                    return Ok(data.len() as u32);
                }
                if (word(*size)? as usize) < data.len() {
                    return Err(234); // ERROR_MORE_DATA
                }
                store(vm, *out, &data).then_some(data.len() as u32).ok_or(998)
            }
            ("ExtCreateRegion", [xform, size, data]) => {
                let bytes = read_bytes(vm, *data, word(*size)? as usize)?;
                let mut r = Region::from_data(&bytes).ok_or(INVALID_PARAMETER)?;
                if !null(*xform) {
                    let m: [u8; 24] = read_fixed(vm, *xform).ok_or(998u32)?;
                    let m: [f32; 6] = std::array::from_fn(|i| f32::from_le_bytes(m[i * 4..i * 4 + 4].try_into().unwrap()));
                    r = r.transform(m);
                }
                create(vm, r)
            }
            ("FillRgn", [hdc, h, brush]) => {
                let r = get(g(vm)?, word(*h)?)?;
                paint(vm, word(*hdc)?, &r, Some(word(*brush)?), false)
            }
            ("PaintRgn" | "InvertRgn", [hdc, h]) => {
                let r = get(g(vm)?, word(*h)?)?;
                paint(vm, word(*hdc)?, &r, None, name == "InvertRgn")
            }
            ("FrameRgn", [hdc, h, brush, w, hh]) => {
                // The frame is the region minus itself shrunk by (w, h) in each direction.
                let r = get(g(vm)?, word(*h)?)?;
                let (w, hh) = (signed(*w)?.max(1), signed(*hh)?.max(1));
                let mut inner = r.clone();
                for (dx, dy) in [(w, 0), (-w, 0), (0, hh), (0, -hh)] {
                    let mut s = r.clone();
                    s.offset(dx, dy);
                    inner = inner.combine(&s, Op::And);
                }
                let frame = r.combine(&inner, Op::Diff);
                paint(vm, word(*hdc)?, &frame, Some(word(*brush)?), false)
            }
            ("SelectClipRgn", [hdc, h]) => {
                let hdc = word(*hdc)?;
                let clip = if word(*h)? == 0 { None } else { Some(get(g(vm)?, word(*h)?)?) };
                let kind = clip.as_ref().map_or(region::SIMPLEREGION, Region::kind);
                g(vm)?.dc_mut(hdc)?.clip = clip;
                Ok(kind)
            }
            ("ExtSelectClipRgn", [hdc, h, mode]) => {
                let (hdc, mode) = (word(*hdc)?, word(*mode)?);
                let op = Op::from_mode(mode).ok_or(INVALID_PARAMETER)?;
                let given = if word(*h)? == 0 { None } else { Some(get(g(vm)?, word(*h)?)?) };
                let current = g(vm)?.dc(hdc)?.clip.clone();
                let new = match (op, given) {
                    (Op::Copy, g_) => g_,
                    (_, None) => return Err(INVALID_PARAMETER),
                    (op, Some(r)) => {
                        let base = match current {
                            Some(c) => c,
                            None => visible(vm, hdc)?,
                        };
                        Some(base.combine(&r, op))
                    }
                };
                let kind = new.as_ref().map_or(region::SIMPLEREGION, Region::kind);
                g(vm)?.dc_mut(hdc)?.clip = new;
                Ok(kind)
            }
            ("GetClipRgn" | "GetMetaRgn", [hdc, h]) => {
                let clip = g(vm)?.dc(word(*hdc)?)?.clip.clone();
                match clip {
                    Some(c) if name == "GetClipRgn" => set(g(vm)?, word(*h)?, c).map(|_| 1),
                    // no meta region is ever set apart from the clip region
                    _ if name == "GetMetaRgn" => set(g(vm)?, word(*h)?, Region::empty()).map(|_| 1),
                    _ => Ok(0),
                }
            }
            ("SetMetaRgn", [hdc]) => {
                let clip = g(vm)?.dc(word(*hdc)?)?.clip.clone();
                Ok(clip.map_or(region::SIMPLEREGION, |c| c.kind()))
            }
            ("GetRandomRgn", [hdc, h, which]) => {
                // SYSRGN (4): the visible region in screen coordinates.
                let hdc = word(*hdc)?;
                let r = match word(*which)? {
                    1 | 3 => match g(vm)?.dc(hdc)?.clip.clone() {
                        Some(c) => c,
                        None => return Ok(0),
                    },
                    2 => return Ok(0),
                    4 => {
                        let mut v = visible(vm, hdc)?;
                        if let gdi::Target::Window(hwnd) = g(vm)?.dc(hdc)?.target {
                            let o = state(vm).map_err(|_| 8u32)?.win32_ui.user.client_origin(hwnd)?;
                            v.offset(o[0], o[1]);
                        }
                        v
                    }
                    _ => return Err(INVALID_PARAMETER),
                };
                set(g(vm)?, word(*h)?, r).map(|_| 1)
            }
            ("GetClipBox", [hdc, out]) => {
                let v = visible(vm, word(*hdc)?)?;
                put_rect(vm, *out, v.bounds())?;
                Ok(v.kind())
            }
            ("RectVisible", [hdc, p]) => {
                let r = rect_at(vm, *p)?;
                Ok(u32::from(visible(vm, word(*hdc)?)?.intersects(r)))
            }
            ("IntersectClipRect" | "ExcludeClipRect", [hdc, l, t, r, b]) => {
                let hdc = word(*hdc)?;
                let rect = Region::rect([signed(*l)?, signed(*t)?, signed(*r)?, signed(*b)?]);
                let base = match g(vm)?.dc(hdc)?.clip.clone() {
                    Some(c) => c,
                    None => visible(vm, hdc)?,
                };
                let new = base.combine(&rect, if name == "IntersectClipRect" { Op::And } else { Op::Diff });
                let kind = new.kind();
                g(vm)?.dc_mut(hdc)?.clip = Some(new);
                Ok(kind)
            }
            ("OffsetClipRgn", [hdc, dx, dy]) => {
                let hdc = word(*hdc)?;
                let (dx, dy) = (signed(*dx)?, signed(*dy)?);
                let dc = g(vm)?.dc_mut(hdc)?;
                match &mut dc.clip {
                    Some(c) => {
                        c.offset(dx, dy);
                        Ok(c.kind())
                    }
                    None => Ok(region::SIMPLEREGION),
                }
            }
            _ => Err(INVALID_PARAMETER),
        }
    };
    let result = run(vm);
    let b = state(vm)?;
    let n = match result {
        Ok(n) => n,
        Err(code) => {
            b.wininet.set_last_error(code);
            region::ERROR
        }
    };
    let signed_form = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    Ok(Value::Int(if signed_form { i64::from(n as i32) } else { i64::from(n) }))
}
