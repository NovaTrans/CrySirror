// SPDX-License-Identifier: MPL-2.0
//! DirectDraw COM methods for guest code; DirectSound (dsound.rs) and
//! DirectInput (dinput.rs) objects share the object table here.
//! Surfaces keep their pixels in guest memory. Writes that reach the primary
//! surface (Blt, BltFast, Lock/Unlock, GetDC/ReleaseDC, Flip) go to the
//! screen layer over the game window (`screen.rs`): in windowed mode the
//! changed pixels at their desktop position, in exclusive full-screen mode
//! the whole surface. Flip and WaitForVerticalBlank present a frame. Overlay
//! surfaces (RGB or YUY2/UYVY) are shown with UpdateOverlay, with color keys
//! and z-order; 8-bit primaries follow their palette. DirectSound is in
//! `dsound.rs`. Input devices read the host keyboard, pointer and controller
//! observations.
use super::{
    crt,
    guest::{self, Return},
    state,
};
use anyhow::Result;
use crysirror_ruby::Vm;
use crysirror_win32::gdi::raster;
use std::collections::BTreeMap;

const DD_OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;
const DDERR_INVALIDPARAMS: u32 = 0x8007_0057;
const DDERR_UNSUPPORTED: u32 = 0x8000_4001;
const DDERR_NOTFOUND: u32 = 0x8876_00ff;
const DDERR_NOTLOCKED: u32 = 0x8876_0248;
const DDERR_SURFACEBUSY: u32 = 0x8876_01ae;
const DDERR_NOCLIPPERATTACHED: u32 = 0x8876_0205;
const DDERR_NOPALETTEATTACHED: u32 = 0x8876_0207;
const DDERR_NOCOLORKEY: u32 = 0x8876_00d7;
const DDERR_NOTFLIPPABLE: u32 = 0x8876_0230;

#[derive(Clone, Default)]
pub(super) struct Surface {
    width: u32,
    height: u32,
    bpp: u32,
    pitch: u32,
    bits: u32,
    caps: u32,
    back: u32,
    palette: u32,
    clipper: u32,
    key: Option<[u32; 2]>,
    /// Destination and source overlay color keys (DDCKEY_DESTOVERLAY,
    /// DDCKEY_SRCOVERLAY).
    dest_overlay_key: Option<[u32; 2]>,
    src_overlay_key: Option<[u32; 2]>,
    locked: bool,
    dc: u32,
    masks: [u32; 4],
    /// FourCC of a YUV surface (YUY2, UYVY), 0 for RGB/palette surfaces.
    fourcc: u32,
}

const YUY2: u32 = u32::from_le_bytes(*b"YUY2");
const UYVY: u32 = u32::from_le_bytes(*b"UYVY");
const DDERR_INVALIDPIXELFORMAT: u32 = 0x8876_0091;
const DDERR_CANTCREATEDC: u32 = 0x8876_00a1;
const DDERR_OVERLAYNOTVISIBLE: u32 = 0x8876_0241;
const DDERR_NOTAOVERLAYSURFACE: u32 = 0x8876_0244;
/// DDSCAPS_OVERLAY
const OVERLAY: u32 = 0x80;

/// A shown overlay: source rectangle on the overlay surface, destination
/// rectangle on the primary surface, and its color keys.
#[derive(Clone)]
struct Overlay {
    src: [i32; 4],
    dest: [i32; 4],
    target: u32,
    dest_key: Option<[u32; 2]>,
    src_key: Option<[u32; 2]>,
}

#[derive(Clone)]
pub(super) enum Kind {
    Draw { mode: [u32; 3], hwnd: u32, coop: u32 },
    Surface(Surface),
    Palette(Vec<[u8; 4]>),
    Clipper(u32),
    Sound(super::dsound::Device),
    Buffer(Box<super::dsound::SoundBuf>),
    /// A capture device (true: created as DirectSoundCaptureCreate8).
    Capture(bool),
    CaptureBuffer(Box<super::dsound::CaptureBuf>),
    FullDuplex,
    Input,
    InputDevice(Box<super::dinput::Device>),
}

#[derive(Default)]
pub(in crate::bridge) struct DirectX {
    /// COM object address -> state id; state id -> object.
    pub(super) objects: BTreeMap<u32, u32>,
    pub(super) states: BTreeMap<u32, (Kind, u32)>,
    pub(super) next: u32,
    /// Primary-surface pixels before a Lock or GetDC (object -> top-left and
    /// pixels), compared at Unlock/ReleaseDC.
    before: BTreeMap<u32, ([i32; 2], raster::Surface)>,
    /// Shown overlays by overlay surface object; `overlay_order` front first.
    overlays: BTreeMap<u32, Overlay>,
    overlay_order: Vec<u32>,
    overlay_version: u64,
}

/// DDSCAPS_PRIMARYSURFACE
const PRIMARY: u32 = 0x200;

/// Surface rows `rect` decoded to 0x00RRGGBB (8-bit through its palette).
fn decode(vm: &mut Vm, s: &Surface, rect: [i32; 4]) -> Result<raster::Surface> {
    let [x0, y0, x1, y1] = clip(s, rect);
    if s.fourcc != 0 {
        let rows = (y1 - y0).max(0) as usize;
        let mut data = vec![0u8; rows * s.pitch as usize];
        state(vm)?.win32_memory.read(s.bits + y0 as u32 * s.pitch, &mut data).map_err(|e| anyhow::anyhow!("surface pixels ({e})"))?;
        let order = if s.fourcc == UYVY { crysirror_image::packed_yuv::PackedYuv::Uyvy } else { crysirror_image::packed_yuv::PackedYuv::Yuy2 };
        let all = crysirror_image::packed_yuv::packed_yuv_to_rgb(&data, s.width as usize, rows, s.pitch as usize, order);
        let cw = (x1 - x0).max(0) as usize;
        let pixels = all.chunks(s.width.max(1) as usize).flat_map(|r| r[x0 as usize..x0 as usize + cw].to_vec()).collect();
        return Ok(raster::Surface { width: cw as u32, height: rows as u32, pixels });
    }
    let palette = palette_of(vm, s.palette)?;
    let b = state(vm)?;
    let view = crysirror_win32::gdi::Bitmap {
        width: s.width, height: (y1 - y0).max(0) as u32, bpp: s.bpp as u16, planes: 1, stride: s.pitch, top_down: true,
        dib: true, palette, masks: (s.bpp >= 16).then_some([s.masks[0], s.masks[1], s.masks[2]]),
        store: crysirror_win32::gdi::Store::Guest(s.bits + y0 as u32 * s.pitch), selected: None,
    };
    let rows = if y1 > y0 { view.load(&mut b.win32_memory).map_err(|e| anyhow::anyhow!("surface pixels ({e})"))? } else { raster::Surface { width: s.width, height: 0, pixels: vec![] } };
    let (w, cw) = (s.width as usize, (x1 - x0).max(0) as usize);
    let pixels = rows.pixels.chunks(w.max(1)).flat_map(|r| r[x0 as usize..x0 as usize + cw].to_vec()).collect();
    Ok(raster::Surface { width: cw as u32, height: (y1 - y0).max(0) as u32, pixels })
}
fn clip(s: &Surface, r: [i32; 4]) -> [i32; 4] {
    let (w, h) = (s.width as i32, s.height as i32);
    [r[0].clamp(0, w), r[1].clamp(0, h), r[2].clamp(0, w), r[3].clamp(0, h)]
}
fn palette_of(vm: &mut Vm, palette: u32) -> Result<Vec<u32>> {
    let d = dx(vm)?;
    Ok(match d.objects.get(&palette).and_then(|id| d.states.get(id)) {
        Some((Kind::Palette(p), _)) => p.iter().map(|c| u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2])).collect(),
        // no palette attached: the system palette's static colors (the
        // first and last ten entries), the rest black
        _ => {
            let d = crysirror_win32::gdi::DEFAULT_COLORS;
            (0..256).map(|i| if i < 10 { d[i] } else if i >= 246 { d[i - 236] } else { 0 }).collect()
        }
    })
}
/// Part of a windowed primary surface (the desktop) under the game window.
fn visible_rect(vm: &mut Vm) -> Result<[i32; 4]> {
    let u = &state(vm)?.win32_ui.user;
    let o = u.client_origin(crysirror_win32::user32::MAIN).unwrap_or([0, 0]);
    let c = u.client_rect(crysirror_win32::user32::MAIN).unwrap_or([0, 0, 640, 480]);
    Ok([o[0], o[1], o[0] + c[2], o[1] + c[3]])
}
fn exclusive(vm: &mut Vm) -> Result<bool> {
    Ok(state(vm)?.win32_screen.exclusive)
}
/// Pixels of primary rect `r` reached the display; `before` (same rect)
/// selects the changed ones, else all of them.
fn shown(vm: &mut Vm, s: &Surface, r: [i32; 4], before: Option<&raster::Surface>) -> Result<()> {
    if s.caps & OVERLAY != 0 {
        return refresh_overlays(vm, Some(s.bits));
    }
    if s.caps & PRIMARY == 0 {
        return Ok(());
    }
    refresh_overlays(vm, None)?;
    if exclusive(vm)? {
        let all = decode(vm, s, [0, 0, s.width as i32, s.height as i32])?;
        return super::screen::primary_fullscreen(vm, &all);
    }
    let v = visible_rect(vm)?;
    let r = clip(s, [r[0].max(v[0]), r[1].max(v[1]), r[2].min(v[2]), r[3].min(v[3])]);
    if r[2] <= r[0] || r[3] <= r[1] {
        return Ok(());
    }
    let after = decode(vm, s, r)?;
    let clip = clipper_window(vm, s.clipper)?;
    match before {
        Some(b) if b.width == after.width && b.height == after.height => {
            super::screen::primary_drawn(vm, &after, [r[0], r[1]], clip, |i| b.pixels[i] != after.pixels[i])
        }
        _ => super::screen::primary_drawn(vm, &after, [r[0], r[1]], clip, |_| true),
    }
}
/// After an RGSS frame: the desktop under the game window shows it, so
/// windowed primary surfaces hold the frame there (`rgba`, canvas size).
/// Returns whether a windowed primary surface exists.
pub(super) fn sync_primaries(vm: &mut Vm, rgba: Option<(&[u8], [u32; 2])>) -> Result<bool> {
    if exclusive(vm)? {
        return Ok(false);
    }
    let surfaces: Vec<Surface> = dx(vm)?.states.values().filter_map(|(k, _)| match k {
        Kind::Surface(s) if s.caps & PRIMARY != 0 && s.bpp >= 16 => Some(s.clone()),
        _ => None,
    }).collect();
    let Some((rgba, size)) = rgba else { return Ok(!surfaces.is_empty()) };
    let v = visible_rect(vm)?;
    for s in &surfaces {
        let r = clip(s, v);
        if r[2] <= r[0] || r[3] <= r[1] {
            continue;
        }
        let rows = [0, r[1], s.width as i32, r[3]];
        let mut px = decode(vm, s, rows)?;
        let (cw, ch) = ((v[2] - v[0]).max(1), (v[3] - v[1]).max(1));
        for y in r[1]..r[3] {
            let cy = ((y - v[1]) * size[1] as i32 / ch) as usize;
            for x in r[0]..r[2] {
                let cx = ((x - v[0]) * size[0] as i32 / cw) as usize;
                let i = (cy * size[0] as usize + cx) * 4;
                px.pixels[(y - r[1]) as usize * s.width as usize + x as usize] = u32::from(rgba[i]) << 16 | u32::from(rgba[i + 1]) << 8 | u32::from(rgba[i + 2]);
            }
        }
        let palette = palette_of(vm, s.palette)?;
        let b = state(vm)?;
        let mut view = crysirror_win32::gdi::Bitmap {
            width: s.width, height: px.height, bpp: s.bpp as u16, planes: 1, stride: s.pitch, top_down: true,
            dib: true, palette, masks: Some([s.masks[0], s.masks[1], s.masks[2]]),
            store: crysirror_win32::gdi::Store::Guest(s.bits + r[1] as u32 * s.pitch), selected: None,
        };
        view.save(&mut b.win32_memory, &px).map_err(|e| anyhow::anyhow!("surface pixels ({e})"))?;
    }
    refresh_overlays(vm, None)?;
    Ok(true)
}

/// The window of a clipper attached to a surface (None: no clipper, or a
/// clipper without a window).
fn clipper_window(vm: &mut Vm, clipper: u32) -> Result<Option<u32>> {
    let d = dx(vm)?;
    Ok(match d.objects.get(&clipper).and_then(|id| d.states.get(id)) {
        Some((Kind::Clipper(h), _)) if *h != 0 => Some(*h),
        _ => None,
    })
}

/// Re-render shown overlays: those whose front surface has `bits` (None:
/// every overlay keyed on its destination, after the primary changed).
fn refresh_overlays(vm: &mut Vm, bits: Option<u32>) -> Result<()> {
    let list: Vec<u32> = dx(vm)?.overlay_order.clone();
    for o in list {
        let Some(sf) = surface_of(vm, o)? else { continue };
        let ov = dx(vm)?.overlays[&o].clone();
        if bits.map_or(ov.dest_key.is_some(), |b| b == sf.bits) {
            render_overlay(vm, o)?;
        }
    }
    Ok(())
}

/// Draw a shown overlay: its source rectangle scaled into its destination
/// rectangle (display coordinates), where the primary pixel matches the
/// destination key and the overlay pixel does not match the source key.
fn render_overlay(vm: &mut Vm, object: u32) -> Result<()> {
    let Some(ov) = dx(vm)?.overlays.get(&object).cloned() else {
        return super::screen::set_overlay(vm, object, None);
    };
    let (Some(src), Some(target)) = (surface_of(vm, object)?, surface_of(vm, ov.target)?) else { return Ok(()) };
    let pixels = decode(vm, &src, ov.src)?;
    let raw_src: Option<Vec<u32>> = match ov.src_key {
        Some(_) if src.fourcc == 0 => {
            let r = clip(&src, ov.src);
            let mut v = Vec::new();
            for y in r[1]..r[3] {
                for x in r[0]..r[2] {
                    v.push(read_px(vm, &src, x as u32, y as u32));
                }
            }
            Some(v)
        }
        _ => None,
    };
    let exclusive = exclusive(vm)?;
    let b = state(vm)?;
    let canvas = super::screen::canvas(b);
    let map = super::screen::mapper(b);
    let to_canvas = |x: i32, y: i32| -> (i32, i32) {
        if exclusive {
            (x * canvas[0] as i32 / target.width.max(1) as i32, y * canvas[1] as i32 / target.height.max(1) as i32)
        } else {
            map(x, y)
        }
    };
    let d = ov.dest;
    let (cx0, cy0) = to_canvas(d[0], d[1]);
    let (cx1, cy1) = to_canvas(d[2], d[3]);
    let (cw, ch) = (cx1 - cx0, cy1 - cy0);
    if cw <= 0 || ch <= 0 || pixels.width == 0 || pixels.height == 0 {
        return super::screen::set_overlay(vm, object, None);
    }
    let (sw, sh) = (pixels.width as i32, pixels.height as i32);
    let (dw, dh) = (d[2] - d[0], d[3] - d[1]);
    let mut rgba = vec![0u8; (cw * ch * 4) as usize];
    for y in 0..ch {
        for x in 0..cw {
            // the display pixel under this canvas pixel, then the source pixel
            let (tx, ty) = (d[0] + x * dw / cw, d[1] + y * dh / ch);
            if let Some(k) = ov.dest_key {
                if tx < 0 || ty < 0 || tx as u32 >= target.width || ty as u32 >= target.height {
                    continue;
                }
                let v = read_px(vm, &target, tx as u32, ty as u32);
                if v < k[0] || v > k[1] {
                    continue;
                }
            }
            let (sx, sy) = ((tx - d[0]) * sw / dw.max(1), (ty - d[1]) * sh / dh.max(1));
            let i = (sy.clamp(0, sh - 1) * sw + sx.clamp(0, sw - 1)) as usize;
            if let (Some(k), Some(raw)) = (ov.src_key, &raw_src)
                && raw[i] >= k[0]
                && raw[i] <= k[1]
            {
                continue;
            }
            let p = pixels.pixels[i];
            let at = ((y * cw + x) * 4) as usize;
            rgba[at..at + 4].copy_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, 255]);
        }
    }
    let client = state(vm)?.client;
    let z = dx(vm)?.overlay_order.iter().rev().position(|&o| o == object).unwrap_or(0) as i32;
    let image = crysirror_core::image_processing::RgbaImage::new(client, [cw as u32, ch as u32], std::sync::Arc::from(rgba))?;
    let id = super::screen::OVERLAY_BASE + (object & 0xfffff);
    let version = {
        let d = dx(vm)?;
        d.overlay_version += 1;
        d.overlay_version
    };
    let draw = crate::display::Draw { extra: Vec::new(),
        id, bitmap: id, version, pixels: std::sync::Arc::new(image), rect: [cx0, cy0, cw, ch], uv: [0., 0., 1., 1.],
        order: [i32::MAX, 1 + z], opacity: 255, style: None,
    };
    super::screen::set_overlay(vm, object, Some(draw))
}

/// Remember a primary rect before guest code may change it.
fn remember(vm: &mut Vm, this: u32, s: &Surface, r: [i32; 4]) -> Result<()> {
    if s.caps & PRIMARY == 0 || exclusive(vm)? {
        return Ok(());
    }
    let v = visible_rect(vm)?;
    let r = clip(s, [r[0].max(v[0]), r[1].max(v[1]), r[2].min(v[2]), r[3].min(v[3])]);
    if r[2] > r[0] && r[3] > r[1] {
        let px = decode(vm, s, r)?;
        dx(vm)?.before.insert(this, ([r[0], r[1]], px));
    }
    Ok(())
}
/// Report the changes since `remember`.
fn changed_since(vm: &mut Vm, this: u32, s: &Surface) -> Result<()> {
    if s.caps & OVERLAY != 0 {
        return refresh_overlays(vm, Some(s.bits));
    }
    if s.caps & PRIMARY == 0 {
        return Ok(());
    }
    match dx(vm)?.before.remove(&this) {
        Some((at, px)) => {
            let r = [at[0], at[1], at[0] + px.width as i32, at[1] + px.height as i32];
            shown(vm, s, r, Some(&px))
        }
        None if exclusive(vm)? => shown(vm, s, [0, 0, 0, 0], None),
        None => Ok(()),
    }
}

pub(super) fn r(vm: &mut Vm, a: u32) -> Result<u32> {
    guest::read(vm, a)
}
pub(super) fn w(vm: &mut Vm, a: u32, v: u32) -> Result<()> {
    guest::write(vm, a, v)
}
pub(super) fn arg(vm: &mut Vm, i: u32) -> Result<u32> {
    // [esp] is the return address, [esp+4] this, then the arguments.
    let esp = guest::esp(vm)?;
    r(vm, esp + 4 + i * 4)
}
pub(super) fn dx(vm: &mut Vm) -> Result<&mut DirectX> {
    Ok(&mut state(vm)?.win32_dx)
}

const IIDS: &[(&str, [u8; 16])] = &[
    ("IUnknown", [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46]),
    ("IDirectDraw", [0x80, 0xdb, 0x14, 0x6c, 0x33, 0xa7, 0xce, 0x11, 0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60]),
    ("IDirectDraw2", [0xe0, 0xf3, 0xa6, 0xb3, 0x43, 0x2b, 0xcf, 0x11, 0xa2, 0xde, 0x00, 0xaa, 0x00, 0xb9, 0x33, 0x56]),
    ("IDirectDraw7", [0xc0, 0x5e, 0xe6, 0x15, 0x9c, 0x3b, 0xd2, 0x11, 0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b]),
    ("IDirectDrawSurface", [0x81, 0xdb, 0x14, 0x6c, 0x33, 0xa7, 0xce, 0x11, 0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60]),
    ("IDirectDrawSurface2", [0x85, 0x58, 0x80, 0x57, 0xec, 0x6e, 0xcf, 0x11, 0x94, 0x41, 0xa8, 0x23, 0x03, 0xc1, 0x0e, 0x27]),
    ("IDirectDrawSurface3", [0x00, 0x4e, 0x04, 0xda, 0xb2, 0x69, 0xd0, 0x11, 0xa1, 0xd5, 0x00, 0xaa, 0x00, 0xb8, 0xdf, 0xbb]),
    ("IDirectDrawSurface7", [0x80, 0x5a, 0x67, 0x06, 0x9b, 0x3b, 0xd2, 0x11, 0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b]),
];

fn dll_of(interface: &str) -> &'static str {
    if interface.starts_with("IDirectDraw") {
        "ddraw.dll"
    } else if interface.starts_with("IDirectSound") {
        "dsound.dll"
    } else if interface.contains('8') || interface == "IClassFactory" {
        "dinput8.dll"
    } else {
        "dinput.dll"
    }
}

/// Create a COM object for `interface` over a state (new when None).
pub(super) fn object(vm: &mut Vm, interface: &'static str, kind: Option<Kind>, share: Option<u32>) -> Result<u32> {
    let address = crt::com_object(vm, dll_of(interface), interface, 0).map_err(|e| anyhow::anyhow!("COM object ({e})"))?;
    let d = dx(vm)?;
    let id = match share {
        Some(id) => id,
        None => {
            d.next += 1;
            d.states.insert(d.next, (kind.expect("new COM state"), 0));
            d.next
        }
    };
    d.states.get_mut(&id).unwrap().1 += 1;
    d.objects.insert(address, id);
    Ok(address)
}

/// Register an object created by a DirectX creation export.
pub(in crate::bridge) fn adopt(vm: &mut Vm, address: u32, interface: &str) -> Result<()> {
    let kind = match interface {
        "IDirectDraw" | "IDirectDraw7" => Kind::Draw { mode: [0, 0, 0], hwnd: 0, coop: 0 },
        "IDirectDrawClipper" => Kind::Clipper(0),
        "IDirectSound" => super::dsound::device_kind(false),
        "IDirectSound8" => super::dsound::device_kind(true),
        _ => Kind::Input,
    };
    let d = dx(vm)?;
    d.next += 1;
    d.states.insert(d.next, (kind, 1));
    d.objects.insert(address, d.next);
    Ok(())
}

fn surface_of(vm: &mut Vm, this: u32) -> Result<Option<Surface>> {
    let d = dx(vm)?;
    let Some(id) = d.objects.get(&this) else { return Ok(None) };
    Ok(match &d.states[id].0 {
        Kind::Surface(s) => Some(s.clone()),
        _ => None,
    })
}
fn with_surface(vm: &mut Vm, this: u32, f: impl FnOnce(&mut Surface)) -> Result<()> {
    let d = dx(vm)?;
    if let Some(id) = d.objects.get(&this).copied()
        && let Kind::Surface(s) = &mut d.states.get_mut(&id).unwrap().0
    {
        f(s);
    }
    Ok(())
}

fn screen(vm: &mut Vm) -> [u32; 2] {
    state(vm).map(|b| b.win32_ui.user.screen).unwrap_or([1920, 1080])
}

fn pixel_format(s: &Surface) -> [u8; 32] {
    let (bpp, masks) = (s.bpp, s.masks);
    let mut pf = [0u8; 32];
    // DDPF_FOURCC, DDPF_PALETTEINDEXED8|DDPF_RGB, DDPF_RGB (|DDPF_ALPHAPIXELS)
    let flags: u32 = if s.fourcc != 0 { 4 } else if bpp == 8 { 0x60 } else if masks[3] != 0 { 0x41 } else { 0x40 };
    let masks = if s.fourcc != 0 { [0; 4] } else { masks };
    for (i, v) in [32, flags, s.fourcc, bpp, masks[0], masks[1], masks[2], masks[3]].iter().enumerate() {
        pf[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    pf
}
fn default_masks(bpp: u32) -> [u32; 4] {
    match bpp {
        16 => [0xf800, 0x07e0, 0x001f, 0],
        24 | 32 => [0xff_0000, 0xff00, 0xff, 0],
        _ => [0; 4],
    }
}

fn write_desc(vm: &mut Vm, desc: u32, s: &Surface) -> Result<()> {
    let size = r(vm, desc)?;
    if size != 108 && size != 124 {
        return Ok(());
    }
    let mut b = vec![0u8; size as usize];
    b[..4].copy_from_slice(&size.to_le_bytes());
    // DDSD_CAPS|HEIGHT|WIDTH|PITCH|PIXELFORMAT|LPSURFACE
    b[4..8].copy_from_slice(&(0x1u32 | 2 | 4 | 8 | 0x1000 | 0x800).to_le_bytes());
    b[8..12].copy_from_slice(&s.height.to_le_bytes());
    b[12..16].copy_from_slice(&s.width.to_le_bytes());
    b[16..20].copy_from_slice(&s.pitch.to_le_bytes());
    b[20..24].copy_from_slice(&u32::from(s.back != 0).to_le_bytes());
    b[36..40].copy_from_slice(&if s.locked { s.bits } else { 0 }.to_le_bytes());
    if let Some(k) = s.key {
        b[64..72].copy_from_slice(&[k[0].to_le_bytes(), k[1].to_le_bytes()].concat());
    }
    b[72..104].copy_from_slice(&pixel_format(s));
    b[104..108].copy_from_slice(&s.caps.to_le_bytes());
    state(vm)?.win32_memory.write(desc, &b).map_err(|e| anyhow::anyhow!("DDSURFACEDESC ({e})"))
}

fn new_surface(vm: &mut Vm, interface: &'static str, width: u32, height: u32, format: (u32, [u32; 4], u32), caps: u32) -> Result<u32> {
    let (bpp, masks, fourcc) = format;
    let pitch = (width * bpp / 8 + 3) & !3;
    let bits = state(vm)?.win32_memory.alloc(0, (pitch * height).max(4), 0x3000, 4).map_err(|e| anyhow::anyhow!("surface memory ({e})"))?;
    let s = Surface { width, height, bpp, pitch, bits, caps, masks, fourcc, ..Default::default() };
    object(vm, interface, Some(Kind::Surface(s)), None)
}

/// 0x00RRGGBB in an RGB surface's pixel format.
fn encode_px(s: &Surface, rgb: u32) -> u32 {
    let pack = |c: u32, mask: u32| -> u32 {
        if mask == 0 {
            return 0;
        }
        let (shift, bits) = (mask.trailing_zeros(), mask.count_ones());
        let v = if bits >= 8 { c << (bits - 8) } else { c >> (8 - bits) };
        (v << shift) & mask
    };
    pack(rgb >> 16 & 0xff, s.masks[0]) | pack(rgb >> 8 & 0xff, s.masks[1]) | pack(rgb & 0xff, s.masks[2])
}

fn read_px(vm: &mut Vm, s: &Surface, x: u32, y: u32) -> u32 {
    let bytes = s.bpp / 8;
    let mut b = [0u8; 4];
    let _ = state(vm).map(|st| st.win32_memory.read(s.bits + y * s.pitch + x * bytes, &mut b[..bytes as usize]));
    u32::from_le_bytes(b)
}
fn write_px(vm: &mut Vm, s: &Surface, x: u32, y: u32, v: u32) {
    let bytes = s.bpp / 8;
    let _ = state(vm).map(|st| st.win32_memory.write(s.bits + y * s.pitch + x * bytes, &v.to_le_bytes()[..bytes as usize]));
}

fn rect(vm: &mut Vm, p: u32, s: &Surface) -> Result<[i32; 4]> {
    if p == 0 {
        return Ok([0, 0, s.width as i32, s.height as i32]);
    }
    Ok([r(vm, p)? as i32, r(vm, p + 4)? as i32, r(vm, p + 8)? as i32, r(vm, p + 12)? as i32])
}

/// Blt/BltFast with nearest stretching and optional source color key.
fn blt(vm: &mut Vm, dst: &Surface, d: [i32; 4], src: Option<(&Surface, [i32; 4])>, fill: Option<u32>, key: Option<[u32; 2]>) -> Result<u32> {
    let (dw, dh) = (d[2] - d[0], d[3] - d[1]);
    if dw <= 0 || dh <= 0 {
        return Ok(DD_OK);
    }
    // Copy the source first so overlapping blits read unmodified pixels.
    let source: Option<(Vec<u32>, i32, i32)> = match src {
        Some((s, sr)) => {
            let (sw, sh) = (sr[2] - sr[0], sr[3] - sr[1]);
            if sw <= 0 || sh <= 0 {
                return Ok(DDERR_INVALIDPARAMS);
            }
            let mut px = Vec::with_capacity((sw * sh) as usize);
            if s.fourcc != 0 && s.fourcc != dst.fourcc {
                // a YUV source blitted to RGB converts each pixel
                let rgb = decode(vm, s, sr)?;
                let (cw, ch) = (rgb.width as i32, rgb.height as i32);
                let c = clip(s, sr);
                for y in sr[1]..sr[3] {
                    for x in sr[0]..sr[2] {
                        let (lx, ly) = (x - c[0], y - c[1]);
                        let inside = lx >= 0 && ly >= 0 && lx < cw && ly < ch;
                        px.push(if inside { encode_px(dst, rgb.pixels[(ly * cw + lx) as usize]) } else { 0 });
                    }
                }
            } else {
                for y in sr[1]..sr[3] {
                    for x in sr[0]..sr[2] {
                        px.push(if x >= 0 && y >= 0 && (x as u32) < s.width && (y as u32) < s.height { read_px(vm, s, x as u32, y as u32) } else { 0 });
                    }
                }
            }
            Some((px, sw, sh))
        }
        None => None,
    };
    for y in 0..dh {
        for x in 0..dw {
            let (tx, ty) = (d[0] + x, d[1] + y);
            if tx < 0 || ty < 0 || tx as u32 >= dst.width || ty as u32 >= dst.height {
                continue;
            }
            let v = match (&source, fill) {
                (Some((px, sw, sh)), _) => {
                    let v = px[((y * sh / dh) * sw + x * sw / dw) as usize];
                    if key.is_some_and(|k| v >= k[0] && v <= k[1]) {
                        continue;
                    }
                    v
                }
                (None, Some(c)) => c,
                _ => continue,
            };
            write_px(vm, dst, tx as u32, ty as u32, v);
        }
    }
    Ok(DD_OK)
}

pub(super) fn release(vm: &mut Vm, this: u32) -> Result<u32> {
    let refs = r(vm, this + 4)?.saturating_sub(1);
    w(vm, this + 4, refs)?;
    if refs == 0 {
        let d = dx(vm)?;
        if let Some(id) = d.objects.remove(&this) {
            let entry = d.states.get_mut(&id).unwrap();
            entry.1 -= 1;
            if entry.1 == 0 {
                let (kind, _) = d.states.remove(&id).unwrap();
                match kind {
                    Kind::Surface(s) => {
                        let d = dx(vm)?;
                        if d.overlays.remove(&this).is_some() {
                            d.overlay_order.retain(|&o| o != this);
                            super::screen::set_overlay(vm, this, None)?;
                        }
                        let _ = state(vm)?.win32_memory.free(s.bits, 0, 0x8000);
                    }
                    Kind::Draw { .. } => super::screen::reset(vm, false)?,
                    k @ (Kind::Buffer(_) | Kind::CaptureBuffer(_)) => super::dsound::released(vm, &k)?,
                    _ => {}
                }
            }
        }
    }
    Ok(refs)
}

/// Execute one COM method. Returns Some when control leaves the level.
pub(super) fn call(vm: &mut Vm, interface: &'static str, method: &str) -> Result<Option<Return>> {
    let this = arg(vm, 0)?;
    let argc = argument_count(interface, method);
    if interface.starts_with("IDirectSound") {
        return super::dsound::call(vm, interface, method);
    }
    if interface.starts_with("IDirectInput") || interface == "IClassFactory" {
        return super::dinput::call(vm, interface, method);
    }
    let a = |vm: &mut Vm, i: u32| arg(vm, i + 1);
    let result: u32 = match method {
        "QueryInterface" => {
            let (iid, out) = (a(vm, 0)?, a(vm, 1)?);
            let mut id = [0u8; 16];
            state(vm)?.win32_memory.read(iid, &mut id).map_err(|e| anyhow::anyhow!("IID ({e})"))?;
            let Some((name, _)) = IIDS.iter().find(|(_, g)| *g == id) else {
                w(vm, out, 0)?;
                return finish(vm, E_NOINTERFACE, argc);
            };
            let share = dx(vm)?.objects.get(&this).copied();
            let target: &'static str = if *name == "IUnknown" { interface } else { name };
            let compatible = target.starts_with("IDirectDrawSurface") == interface.starts_with("IDirectDrawSurface")
                && (target.starts_with("IDirectDraw") || target == interface);
            if !compatible {
                w(vm, out, 0)?;
                return finish(vm, E_NOINTERFACE, argc);
            }
            let o = object(vm, target, None, share)?;
            w(vm, out, o)?;
            DD_OK
        }
        "AddRef" => {
            let n = r(vm, this + 4)? + 1;
            w(vm, this + 4, n)?;
            n
        }
        "Release" => release(vm, this)?,
        // ---- IDirectDraw*
        "SetCooperativeLevel" if interface.starts_with("IDirectDraw") => {
            let (hwnd, flags) = (a(vm, 0)?, a(vm, 1)?);
            if let Some(id) = dx(vm)?.objects.get(&this).copied()
                && let (Kind::Draw { hwnd: h, coop, .. }, _) = dx(vm)?.states.get_mut(&id).unwrap()
            {
                *h = hwnd;
                *coop = flags;
            }
            // DDSCL_FULLSCREEN | DDSCL_EXCLUSIVE: the primary is the display
            super::screen::reset(vm, flags & 0x11 == 0x11)?;
            DD_OK
        }
        "SetDisplayMode" => {
            let (width, height, bpp) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            if !matches!(bpp, 8 | 16 | 24 | 32) || width == 0 || height == 0 {
                DDERR_INVALIDPARAMS
            } else {
                if let Some(id) = dx(vm)?.objects.get(&this).copied()
                    && let (Kind::Draw { mode, .. }, _) = dx(vm)?.states.get_mut(&id).unwrap()
                {
                    *mode = [width, height, bpp];
                }
                DD_OK
            }
        }
        "RestoreDisplayMode" => {
            if let Some(id) = dx(vm)?.objects.get(&this).copied()
                && let (Kind::Draw { mode, .. }, _) = dx(vm)?.states.get_mut(&id).unwrap()
            {
                *mode = [0; 3];
            }
            super::screen::reset(vm, false)?;
            DD_OK
        }
        "GetDisplayMode" => {
            let desc = a(vm, 0)?;
            let id = dx(vm)?.objects.get(&this).copied();
            let mode = match id.map(|i| dx(vm).map(|d| d.states[&i].0.clone())).transpose()? {
                Some(Kind::Draw { mode, .. }) if mode[0] != 0 => mode,
                _ => {
                    let [sw, sh] = screen(vm);
                    [sw, sh, 32]
                }
            };
            let s = Surface { width: mode[0], height: mode[1], bpp: mode[2], pitch: mode[0] * mode[2] / 8, masks: default_masks(mode[2]), ..Default::default() };
            write_desc(vm, desc, &s)?;
            DD_OK
        }
        "EnumDisplayModes" => {
            let (desc_template, context, callback) = (a(vm, 1)?, a(vm, 2)?, a(vm, 3)?);
            let _ = desc_template;
            let size = if interface == "IDirectDraw7" { 124 } else { 108 };
            let desc = guest::esp(vm)?.wrapping_sub(0x400) & !15;
            for (width, height) in [(640, 480), (800, 600), (1024, 768), (1280, 720), (1280, 1024), (1920, 1080)] {
                for bpp in [8, 16, 32] {
                    w(vm, desc, size)?;
                    let s = Surface { width, height, bpp, pitch: width * bpp / 8, masks: default_masks(bpp), ..Default::default() };
                    write_desc(vm, desc, &s)?;
                    match guest::call_regs(vm, callback, &[desc, context], &[])? {
                        Return::Value(0) => return finish(vm, DD_OK, argc),
                        Return::Value(_) => {}
                        unwound => return Ok(Some(unwound)),
                    }
                }
            }
            DD_OK
        }
        "GetCaps" if interface.starts_with("IDirectDraw") && !interface.contains("Surface") => {
            for p in [a(vm, 0)?, a(vm, 1)?] {
                if p != 0 {
                    let size = r(vm, p)?;
                    let mut b = vec![0u8; size.clamp(4, 380) as usize];
                    b[..4].copy_from_slice(&size.to_le_bytes());
                    // DDCAPS: BLT, BLTSTRETCH, COLORKEY, OVERLAY, OVERLAYFOURCC,
                    // OVERLAYSTRETCH, PALETTE, BLTCOLORFILL; color keys for
                    // blits and overlays; 8-bit palettes; video memory; four
                    // visible overlays; two FourCC codes.
                    let caps: u32 = 0x40 | 0x200 | 0x40_0000 | 0x800 | 0x2000 | 0x200_0000 | 0x8000 | 0x400_0000;
                    let ckey: u32 = 0x200 | 0x80 | 0x1_0000;
                    for (at, v) in [(4, caps), (12, ckey), (24, 4u32), (60, 256 << 20), (64, 192 << 20), (68, 4), (76, 2)] {
                        if b.len() >= at + 4 {
                            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
                        }
                    }
                    if b.len() >= 76 {
                        let visible = dx(vm)?.overlays.len() as u32;
                        b[72..76].copy_from_slice(&visible.to_le_bytes());
                    }
                    state(vm)?.win32_memory.write(p, &b).map_err(|e| anyhow::anyhow!("DDCAPS ({e})"))?;
                }
            }
            DD_OK
        }
        "GetAvailableVidMem" => {
            let (total, free) = (a(vm, 1)?, a(vm, 2)?);
            if total != 0 {
                w(vm, total, 256 << 20)?;
            }
            if free != 0 {
                w(vm, free, 192 << 20)?;
            }
            DD_OK
        }
        "WaitForVerticalBlank" => {
            super::screen::vblank(vm)?;
            DD_OK
        }
        "GetMonitorFrequency" => {
            let p_ = a(vm, 0)?;
            w(vm, p_, 60)?;
            DD_OK
        }
        "GetScanLine" => {
            let p_ = a(vm, 0)?;
            w(vm, p_, 0)?;
            DD_OK
        }
        "GetVerticalBlankStatus" => {
            let p_ = a(vm, 0)?;
            w(vm, p_, 0)?;
            DD_OK
        }
        "TestCooperativeLevel" | "RestoreAllSurfaces" | "FlipToGDISurface" | "Compact" | "Initialize" => DD_OK,
        "CreateClipper" => {
            let out = a(vm, 1)?;
            let o = object(vm, "IDirectDrawClipper", Some(Kind::Clipper(0)), None)?;
            w(vm, out, o)?;
            DD_OK
        }
        "CreatePalette" => {
            let (flags, entries, out) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            let n = if flags & 4 != 0 { 256 } else if flags & 2 != 0 { 16 } else if flags & 1 != 0 { 2 } else { 256 };
            let mut raw = vec![0u8; n * 4];
            state(vm)?.win32_memory.read(entries, &mut raw).map_err(|e| anyhow::anyhow!("palette ({e})"))?;
            let pal = raw.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
            let o = object(vm, "IDirectDrawPalette", Some(Kind::Palette(pal)), None)?;
            w(vm, out, o)?;
            DD_OK
        }
        "CreateSurface" => {
            let (desc, out) = (a(vm, 0)?, a(vm, 1)?);
            let size = r(vm, desc)?;
            let flags = r(vm, desc + 4)?;
            let caps = r(vm, desc + 104)?;
            let surface_interface: &'static str = match interface {
                "IDirectDraw7" => "IDirectDrawSurface7",
                _ => "IDirectDrawSurface",
            };
            let primary = caps & 0x200 != 0;
            let mode = {
                let id = dx(vm)?.objects.get(&this).copied();
                match id.map(|i| dx(vm).map(|d| d.states[&i].0.clone())).transpose()? {
                    Some(Kind::Draw { mode, .. }) if mode[0] != 0 => mode,
                    _ => {
                        let [sw, sh] = screen(vm);
                        [sw, sh, 32]
                    }
                }
            };
            let (width, height) = if primary { (mode[0], mode[1]) } else { (r(vm, desc + 12)?, r(vm, desc + 8)?) };
            // DDSD_PIXELFORMAT: DDPF_FOURCC (YUY2, UYVY) or DDPF_RGB with masks
            let format = if flags & 0x1000 != 0 && !primary {
                let (pf, fourcc, bits) = (r(vm, desc + 76)?, r(vm, desc + 80)?, r(vm, desc + 84)?);
                if pf & 4 != 0 {
                    if fourcc != YUY2 && fourcc != UYVY {
                        return finish(vm, DDERR_INVALIDPIXELFORMAT, argc);
                    }
                    Some((16, [0; 4], fourcc))
                } else {
                    let bpp = bits.max(8);
                    if !matches!(bpp, 8 | 16 | 24 | 32) {
                        return finish(vm, DDERR_INVALIDPIXELFORMAT, argc);
                    }
                    let given = [r(vm, desc + 88)?, r(vm, desc + 92)?, r(vm, desc + 96)?, if pf & 1 != 0 { r(vm, desc + 100)? } else { 0 }];
                    Some((bpp, if given[..3] == [0; 3] { default_masks(bpp) } else { given }, 0))
                }
            } else {
                None
            };
            let format = format.unwrap_or((mode[2], default_masks(mode[2]), 0));
            if size != 108 && size != 124 || width == 0 || height == 0 {
                DDERR_INVALIDPARAMS
            } else {
                let o = new_surface(vm, surface_interface, width, height, format, caps | if primary { 0x10 | 0x4000 } else { 0x800 })?;
                let backs = if flags & 0x20 != 0 { r(vm, desc + 20)? } else { 0 };
                let mut prev = o;
                for _ in 0..backs.min(3) {
                    let b = new_surface(vm, surface_interface, width, height, format, 0x4 | 0x10 | (caps & OVERLAY))?;
                    let bb = b;
                    with_surface(vm, prev, |s| s.back = bb)?;
                    prev = b;
                }
                w(vm, out, o)?;
                DD_OK
            }
        }
        // ---- IDirectDrawSurface*
        "Lock" => {
            let (rect_p, desc) = (a(vm, 0)?, a(vm, 1)?);
            match surface_of(vm, this)? {
                Some(s) if s.locked => DDERR_SURFACEBUSY,
                Some(mut s) => {
                    s.locked = true;
                    let rr = rect(vm, rect_p, &s)?;
                    let mut view = s.clone();
                    view.bits = s.bits + rr[1] as u32 * s.pitch + rr[0] as u32 * s.bpp / 8;
                    write_desc(vm, desc, &view)?;
                    with_surface(vm, this, |x| x.locked = true)?;
                    remember(vm, this, &s, rr)?;
                    DD_OK
                }
                None => DDERR_INVALIDPARAMS,
            }
        }
        "Unlock" => match surface_of(vm, this)? {
            Some(s) if s.locked => {
                with_surface(vm, this, |x| x.locked = false)?;
                changed_since(vm, this, &s)?;
                DD_OK
            }
            Some(_) => DDERR_NOTLOCKED,
            None => DDERR_INVALIDPARAMS,
        },
        "GetSurfaceDesc" => {
            let desc = a(vm, 0)?;
            match surface_of(vm, this)? {
                Some(s) => {
                    write_desc(vm, desc, &s)?;
                    DD_OK
                }
                None => DDERR_INVALIDPARAMS,
            }
        }
        "GetPixelFormat" => {
            let pf = a(vm, 0)?;
            match surface_of(vm, this)? {
                Some(s) => {
                    state(vm)?.win32_memory.write(pf, &pixel_format(&s)).map_err(|e| anyhow::anyhow!("pixel format ({e})"))?;
                    DD_OK
                }
                None => DDERR_INVALIDPARAMS,
            }
        }
        "GetCaps" if interface.contains("Surface") => {
            let caps = a(vm, 0)?;
            let c = surface_of(vm, this)?.map(|s| s.caps).unwrap_or(0);
            w(vm, caps, c)?;
            if interface == "IDirectDrawSurface7" {
                for k in 1..4 {
                    w(vm, caps + k * 4, 0)?;
                }
            }
            DD_OK
        }
        "GetAttachedSurface" => {
            let out = a(vm, 1)?;
            match surface_of(vm, this)? {
                Some(s) if s.back != 0 => {
                    let n = r(vm, s.back + 4)? + 1;
                    w(vm, s.back + 4, n)?;
                    w(vm, out, s.back)?;
                    DD_OK
                }
                _ => DDERR_NOTFOUND,
            }
        }
        "Flip" => match surface_of(vm, this)? {
            Some(s) if s.back != 0 => {
                // Exchange the front and back buffers' memory.
                let back = surface_of(vm, s.back)?.unwrap_or_default();
                let (front_bits, back_bits) = (s.bits, back.bits);
                with_surface(vm, this, |x| x.bits = back_bits)?;
                with_surface(vm, s.back, |x| x.bits = front_bits)?;
                let front = Surface { bits: back_bits, ..s };
                shown(vm, &front, [0, 0, front.width as i32, front.height as i32], None)?;
                super::screen::present(vm, true)?;
                DD_OK
            }
            _ => DDERR_NOTFLIPPABLE,
        },
        "Blt" => {
            let (dr, src, sr, flags, fx) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?, a(vm, 3)?, a(vm, 4)?);
            let Some(dst) = surface_of(vm, this)? else { return finish(vm, DDERR_INVALIDPARAMS, argc) };
            let d = rect(vm, dr, &dst)?;
            let mut keyed = false;
            let result = if flags & 0x400 != 0 {
                // DDBLT_COLORFILL: DDBLTFX.dwFillColor at offset 80.
                let color = r(vm, fx + 80)?;
                blt(vm, &dst, d, None, Some(color), None)?
            } else {
                match surface_of(vm, src)? {
                    Some(s) => {
                        let srect = rect(vm, sr, &s)?;
                        let key = if flags & 0x8000 != 0 { s.key } else if flags & 0x10000 != 0 { Some([r(vm, fx + 84)?, r(vm, fx + 88)?]) } else { None };
                        keyed = key.is_some();
                        if keyed {
                            remember(vm, this, &dst, d)?;
                        }
                        let res = blt(vm, &dst, d, Some((&s, srect)), None, key)?;
                        if key.is_some() {
                            changed_since(vm, this, &dst)?;
                        }
                        res
                    }
                    None => DDERR_INVALIDPARAMS,
                }
            };
            // an unkeyed blit writes the whole destination rectangle
            if result == DD_OK && !keyed {
                shown(vm, &dst, d, None)?;
            }
            result
        }
        "BltFast" => {
            let (x, y, src, sr, trans) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?, a(vm, 3)?, a(vm, 4)?);
            match (surface_of(vm, this)?, surface_of(vm, src)?) {
                (Some(dst), Some(s)) => {
                    let srect = rect(vm, sr, &s)?;
                    let d = [x as i32, y as i32, x as i32 + srect[2] - srect[0], y as i32 + srect[3] - srect[1]];
                    let key = if trans & 1 != 0 { s.key } else { None };
                    if key.is_some() {
                        remember(vm, this, &dst, d)?;
                    }
                    let res = blt(vm, &dst, d, Some((&s, srect)), None, key)?;
                    if key.is_some() {
                        changed_since(vm, this, &dst)?;
                    } else {
                        shown(vm, &dst, d, None)?;
                    }
                    res
                }
                _ => DDERR_INVALIDPARAMS,
            }
        }
        "SetColorKey" => {
            let (flags, key) = (a(vm, 0)?, a(vm, 1)?);
            let value = if key == 0 { None } else { Some([r(vm, key)?, r(vm, key + 4)?]) };
            if flags & 8 != 0 || flags & 2 != 0 {
                with_surface(vm, this, |s| s.key = value)?;
            }
            if flags & 4 != 0 {
                with_surface(vm, this, |s| s.dest_overlay_key = value)?;
                refresh_overlays(vm, None)?;
            }
            if flags & 0x10 != 0 {
                with_surface(vm, this, |s| s.src_overlay_key = value)?;
            }
            DD_OK
        }
        "GetColorKey" => {
            let key = a(vm, 1)?;
            match surface_of(vm, this)?.and_then(|s| s.key) {
                Some(k) => {
                    w(vm, key, k[0])?;
                    w(vm, key + 4, k[1])?;
                    DD_OK
                }
                None => DDERR_NOCOLORKEY,
            }
        }
        "SetPalette" => {
            let p = a(vm, 0)?;
            with_surface(vm, this, |s| s.palette = p)?;
            if let Some(s) = surface_of(vm, this)?
                && s.caps & PRIMARY != 0
                && s.bpp == 8
                && exclusive(vm)?
            {
                shown(vm, &s, [0, 0, s.width as i32, s.height as i32], None)?;
            }
            DD_OK
        }
        "GetPalette" => {
            let out = a(vm, 0)?;
            match surface_of(vm, this)?.map(|s| s.palette).filter(|&p| p != 0) {
                Some(p) => {
                    w(vm, out, p)?;
                    DD_OK
                }
                None => DDERR_NOPALETTEATTACHED,
            }
        }
        "SetClipper" => {
            let c = a(vm, 0)?;
            with_surface(vm, this, |s| s.clipper = c)?;
            DD_OK
        }
        "GetClipper" => {
            let out = a(vm, 0)?;
            match surface_of(vm, this)?.map(|s| s.clipper).filter(|&c| c != 0) {
                Some(c) => {
                    w(vm, out, c)?;
                    DD_OK
                }
                None => DDERR_NOCLIPPERATTACHED,
            }
        }
        "GetDC" => {
            let out = a(vm, 0)?;
            match surface_of(vm, this)? {
                Some(s) if s.fourcc != 0 => DDERR_CANTCREATEDC,
                Some(s) if s.bpp >= 16 => {
                    let b = state(vm)?;
                    let bitmap = crysirror_win32::gdi::Bitmap {
                        width: s.width, height: s.height, bpp: s.bpp as u16, planes: 1, stride: s.pitch, top_down: true,
                        dib: true, palette: Vec::new(), masks: Some([s.masks[0], s.masks[1], s.masks[2]]),
                        store: crysirror_win32::gdi::Store::Guest(s.bits), selected: None,
                    };
                    let hb = b.win32_ui.gdi.insert(crysirror_win32::gdi::Object::Bitmap(bitmap)).map_err(|e| anyhow::anyhow!("GDI ({e})"))?;
                    let dc = b.win32_ui.gdi.create_dc(crysirror_win32::gdi::Target::Memory).map_err(|e| anyhow::anyhow!("GDI ({e})"))?;
                    b.win32_ui.gdi.select(dc, hb).map_err(|e| anyhow::anyhow!("GDI ({e})"))?;
                    with_surface(vm, this, |x| x.dc = dc)?;
                    w(vm, out, dc)?;
                    remember(vm, this, &s, [0, 0, s.width as i32, s.height as i32])?;
                    DD_OK
                }
                Some(_) => DDERR_UNSUPPORTED,
                None => DDERR_INVALIDPARAMS,
            }
        }
        "ReleaseDC" => {
            let hdc = a(vm, 0)?;
            let b = state(vm)?;
            if let Ok(dc) = b.win32_ui.gdi.dc(hdc) {
                let bm = dc.bitmap;
                let _ = b.win32_ui.gdi.delete_dc(hdc);
                let _ = b.win32_ui.gdi.delete_object(bm, &mut b.win32_memory);
            }
            with_surface(vm, this, |x| x.dc = 0)?;
            if let Some(s) = surface_of(vm, this)? {
                changed_since(vm, this, &s)?;
            }
            DD_OK
        }
        "GetFourCCCodes" => {
            let (count, codes) = (a(vm, 0)?, a(vm, 1)?);
            if count == 0 {
                return finish(vm, DDERR_INVALIDPARAMS, argc);
            }
            if codes != 0 {
                let n = r(vm, count)?.min(2);
                for (i, c) in [YUY2, UYVY].iter().take(n as usize).enumerate() {
                    w(vm, codes + i as u32 * 4, *c)?;
                }
            }
            w(vm, count, 2)?;
            DD_OK
        }
        "UpdateOverlay" => {
            let (src_rect, dest, dest_rect, flags, fx) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?, a(vm, 3)?, a(vm, 4)?);
            let Some(src) = surface_of(vm, this)? else { return finish(vm, DDERR_INVALIDPARAMS, argc) };
            if src.caps & OVERLAY == 0 {
                return finish(vm, DDERR_NOTAOVERLAYSURFACE, argc);
            }
            if flags & 0x200 != 0 {
                // DDOVER_HIDE
                let d = dx(vm)?;
                d.overlays.remove(&this);
                d.overlay_order.retain(|&o| o != this);
                super::screen::set_overlay(vm, this, None)?;
                return finish(vm, DD_OK, argc);
            }
            let shown_now = dx(vm)?.overlays.contains_key(&this);
            if flags & 0x4000 == 0 && !shown_now {
                return finish(vm, DD_OK, argc);
            }
            let Some(target) = surface_of(vm, dest)? else { return finish(vm, DDERR_INVALIDPARAMS, argc) };
            let key = |vm: &mut Vm, at: u32| -> Result<[u32; 2]> { Ok([r(vm, fx + at)?, r(vm, fx + at + 4)?]) };
            let dest_key = if flags & 0x800 != 0 { Some(key(vm, 32)?) } else if flags & 0x400 != 0 { target.dest_overlay_key } else { None };
            let src_key = if flags & 0x2000 != 0 { Some(key(vm, 40)?) } else if flags & 0x1000 != 0 { src.src_overlay_key } else { None };
            let ov = Overlay { src: rect(vm, src_rect, &src)?, dest: rect(vm, dest_rect, &target)?, target: dest, dest_key, src_key };
            let d = dx(vm)?;
            if !shown_now {
                d.overlay_order.insert(0, this);
            }
            d.overlays.insert(this, ov);
            render_overlay(vm, this)?;
            DD_OK
        }
        "SetOverlayPosition" => {
            let (x, y) = (a(vm, 0)? as i32, a(vm, 1)? as i32);
            match dx(vm)?.overlays.get_mut(&this) {
                Some(ov) => {
                    let (w_, h_) = (ov.dest[2] - ov.dest[0], ov.dest[3] - ov.dest[1]);
                    ov.dest = [x, y, x + w_, y + h_];
                    render_overlay(vm, this)?;
                    DD_OK
                }
                None => DDERR_OVERLAYNOTVISIBLE,
            }
        }
        "GetOverlayPosition" => {
            let (px, py) = (a(vm, 0)?, a(vm, 1)?);
            match dx(vm)?.overlays.get(&this).map(|o| o.dest) {
                Some(d) => {
                    w(vm, px, d[0] as u32)?;
                    w(vm, py, d[1] as u32)?;
                    DD_OK
                }
                None => DDERR_OVERLAYNOTVISIBLE,
            }
        }
        "UpdateOverlayZOrder" => {
            // DDOVERZ_SENDTOFRONT 0, SENDTOBACK 1, MOVEFORWARD 2, MOVEBACKWARD 3,
            // INSERTINFRONTOF 4, INSERTINBACKOF 5
            let (flags, reference) = (a(vm, 0)?, a(vm, 1)?);
            let d = dx(vm)?;
            let Some(at) = d.overlay_order.iter().position(|&o| o == this) else { return finish(vm, DDERR_OVERLAYNOTVISIBLE, argc) };
            d.overlay_order.remove(at);
            let len = d.overlay_order.len();
            let to = match flags {
                0 => 0,
                1 => len,
                2 => at.saturating_sub(1),
                3 => (at + 1).min(len),
                4 | 5 => match d.overlay_order.iter().position(|&o| o == reference) {
                    Some(i) => i + usize::from(flags == 5),
                    None => {
                        d.overlay_order.insert(at, this);
                        return finish(vm, DDERR_INVALIDPARAMS, argc);
                    }
                },
                _ => {
                    d.overlay_order.insert(at, this);
                    return finish(vm, DDERR_INVALIDPARAMS, argc);
                }
            };
            d.overlay_order.insert(to, this);
            for o in dx(vm)?.overlay_order.clone() {
                render_overlay(vm, o)?;
            }
            DD_OK
        }
        "EnumOverlayZOrders" => {
            // DDENUMOVERLAYZ_BACKTOFRONT 0, FRONTTOBACK 1; callback(surface, desc, context)
            let (flags, context, callback) = (a(vm, 0)?, a(vm, 1)?, a(vm, 2)?);
            let mut list = dx(vm)?.overlay_order.clone();
            if flags & 1 == 0 {
                list.reverse();
            }
            let size = if interface == "IDirectDrawSurface7" { 124 } else { 108 };
            let desc = guest::esp(vm)?.wrapping_sub(0x400) & !15;
            for o in list {
                let Some(sf) = surface_of(vm, o)? else { continue };
                w(vm, desc, size)?;
                write_desc(vm, desc, &sf)?;
                match guest::call_regs(vm, callback, &[o, desc, context], &[])? {
                    Return::Value(0) => break,
                    Return::Value(_) => {}
                    unwound => return Ok(Some(unwound)),
                }
            }
            DD_OK
        }
        "AddOverlayDirtyRect" | "UpdateOverlayDisplay" => {
            render_overlay(vm, this)?;
            DD_OK
        }
        "IsLost" | "Restore" | "PageLock" | "PageUnlock" | "GetBltStatus" | "GetFlipStatus" | "SetPriority" | "SetLOD"
        | "FreePrivateData" | "ChangeUniquenessValue" => DD_OK,
        "GetUniquenessValue" | "GetPriority" | "GetLOD" => {
            let p_ = a(vm, 0)?;
            w(vm, p_, 0)?;
            DD_OK
        }
        "GetDDInterface" => {
            let p_ = a(vm, 0)?;
            w(vm, p_, 0)?;
            DD_OK
        }
        // ---- clipper and palette
        "SetHWnd" => {
            let hwnd = a(vm, 1)?;
            if let Some(id) = dx(vm)?.objects.get(&this).copied()
                && let (Kind::Clipper(h), _) = dx(vm)?.states.get_mut(&id).unwrap()
            {
                *h = hwnd;
            }
            DD_OK
        }
        "GetHWnd" => {
            let out = a(vm, 0)?;
            let h = dx(vm)?.objects.get(&this).copied().and_then(|id| match dx(vm).ok()?.states[&id].0 { Kind::Clipper(h) => Some(h), _ => None }).unwrap_or(0);
            w(vm, out, h)?;
            DD_OK
        }
        "IsClipListChanged" => {
            let p_ = a(vm, 0)?;
            w(vm, p_, 0)?;
            DD_OK
        }
        "SetEntries" | "GetEntries" => {
            let (start, count, entries) = (a(vm, 1)?, a(vm, 2)?, a(vm, 3)?);
            let id = dx(vm)?.objects.get(&this).copied();
            let Some(id) = id else { return finish(vm, DDERR_INVALIDPARAMS, argc) };
            let mut raw = vec![0u8; count.min(256) as usize * 4];
            if method == "SetEntries" {
                state(vm)?.win32_memory.read(entries, &mut raw).map_err(|e| anyhow::anyhow!("palette ({e})"))?;
                if let (Kind::Palette(p), _) = dx(vm)?.states.get_mut(&id).unwrap() {
                    for (i, c) in raw.chunks_exact(4).enumerate() {
                        if let Some(e) = p.get_mut(start as usize + i) {
                            *e = [c[0], c[1], c[2], c[3]];
                        }
                    }
                }
                // palette animation: an 8-bit exclusive primary using this
                // palette shows the new colors at once
                if exclusive(vm)? {
                    let users: Vec<Surface> = dx(vm)?.states.values().filter_map(|(k, _)| match k {
                        Kind::Surface(s) if s.caps & PRIMARY != 0 && s.bpp == 8 && s.palette == this => Some(s.clone()),
                        _ => None,
                    }).collect();
                    for s in users {
                        shown(vm, &s, [0, 0, s.width as i32, s.height as i32], None)?;
                    }
                }
            } else {
                if let (Kind::Palette(p), _) = &dx(vm)?.states[&id] {
                    for (i, c) in raw.chunks_exact_mut(4).enumerate() {
                        if let Some(e) = p.get(start as usize + i) {
                            c.copy_from_slice(e);
                        }
                    }
                }
                state(vm)?.win32_memory.write(entries, &raw).map_err(|e| anyhow::anyhow!("palette ({e})"))?;
            }
            DD_OK
        }
        _ => DDERR_UNSUPPORTED,
    };
    finish(vm, result, argc)
}

pub(super) fn finish(vm: &mut Vm, eax: u32, argc: u32) -> Result<Option<Return>> {
    guest::finish_call(vm, eax, (argc + 1) * 4)?;
    Ok(None)
}

/// Stack arguments (excluding `this`) of each method.
fn argument_count(interface: &str, method: &str) -> u32 {
    match method {
        "AddRef" | "Release" | "Compact" | "FlipToGDISurface" | "RestoreDisplayMode" | "IsLost" | "Restore"
        | "TestCooperativeLevel" | "RestoreAllSurfaces" | "Acquire" | "Unacquire" | "Stop" => 0,
        "Initialize" => match interface {
            "IDirectInputDevice" => 3,
            "IDirectInput" | "IDirectDrawClipper" | "IDirectDrawPalette" => 2,
            i if i.contains("Surface") => 2,
            _ => 1,
        },
        "Unlock" => 1,
        "Lock" => 4,
        "GetCaps" if interface.starts_with("IDirectDraw") && !interface.contains("Surface") => 2,
        "SetDisplayMode" => if interface == "IDirectDraw" { 3 } else { 5 },
        "GetCaps" | "GetSurfaceDesc" | "GetPixelFormat" | "GetPalette" | "SetPalette" | "GetClipper" | "SetClipper"
        | "GetDC" | "ReleaseDC" | "GetDisplayMode" | "GetMonitorFrequency" | "GetScanLine" | "GetVerticalBlankStatus"
        | "GetUniquenessValue" | "GetPriority" | "SetPriority" | "GetLOD" | "SetLOD" | "GetDDInterface" | "PageLock"
        | "PageUnlock" | "SetDataFormat" | "SetEventNotification" | "GetSpeakerConfig" | "SetSpeakerConfig"
        | "IsClipListChanged" | "GetStatus" | "SetCurrentPosition" | "GetVolume" | "SetVolume" | "GetPan" | "SetPan"
        | "GetFrequency" | "SetFrequency" | "GetBltStatus" | "GetFlipStatus" | "GetHWnd" | "FreePrivateData"
        | "ChangeUniquenessValue" | "GetDeviceInfo" | "GetCapabilities" | "SetFormat" | "GetDeviceStatus"
        | "GetGDISurface" | "AddAttachedSurface" | "AddOverlayDirtyRect" | "UpdateOverlayDisplay" => 1,
        "QueryInterface" | "SetCooperativeLevel" | "WaitForVerticalBlank" | "Flip" | "SetColorKey" | "GetColorKey"
        | "GetAttachedSurface" | "SetHWnd" | "GetCurrentPosition" | "RunControlPanel" | "GetDeviceState" | "SetProperty"
        | "GetProperty" | "GetFourCCCodes" | "DuplicateSurface" | "DuplicateSoundBuffer" | "SetClipList"
        | "GetSurfaceFromDC" | "GetDeviceIdentifier" | "EvaluateMode" | "DeleteAttachedSurface"
        | "EnumAttachedSurfaces" | "GetOverlayPosition" | "SetOverlayPosition" | "UpdateOverlayZOrder"
        | "SetSurfaceDesc" => 2,
        "CreateClipper" | "CreateSurface" | "CreateDevice" | "CreateSoundBuffer" | "GetAvailableVidMem" | "Play"
        | "GetObjectInfo" | "EnumObjects" | "GetFormat" | "GetClipList" | "StartModeTest" | "BltBatch"
        | "EnumOverlayZOrders" | "GetPrivateData" => 3,
        "CreatePalette" | "EnumDisplayModes" | "GetDeviceData" | "EnumDevices" | "SetEntries" | "GetEntries"
        | "EnumSurfaces" | "SetPrivateData" => 4,
        "Blt" | "BltFast" | "UpdateOverlay" => 5,
        _ => 0,
    }
}

