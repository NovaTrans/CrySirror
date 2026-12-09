// SPDX-License-Identifier: MPL-2.0
//! What guest code puts on the screen over the game window: GDI drawing on
//! windows and the screen, the DirectDraw primary surface and overlays.
//!
//! Above the RGSS frame, in this order:
//!
//! 1. the main layer: pixels changed through the game window's own DC and
//!    by primary-surface writes clipped to it;
//! 2. every visible guest window above the game window in z-order, as its
//!    surface, clipped to its ancestors' client areas (so windows above
//!    hide what is below them) and to its window region; a layered window
//!    applies its color key and constant alpha, or shows the per-pixel
//!    alpha content given to UpdateLayeredWindow;
//! 3. the top layer: pixels changed through the screen DC and by unclipped
//!    primary writes (on the desktop above every window), and in DirectDraw
//!    exclusive full-screen mode the whole primary surface, scaled;
//! 4. visible DirectDraw overlays (scanned out above the display).
//!
//! On Windows the RGSS Player's next frame overwrites what was drawn on its
//! window and the screen region it covers, but not other windows or
//! overlays. So `Graphics.update` shows the two transient layers once if
//! they changed since the last presented frame, then clears them; window
//! surfaces and overlays stay. Guest code running its own loop without
//! returning to the script presents frames itself: DirectDraw Flip and
//! WaitForVerticalBlank, and Sleep, waits and message-queue waits while
//! something is unshown, at most once per frame period. Those frames repeat
//! the last RGSS frame underneath.
//!
//! After each RGSS frame the screen under the game window is that frame:
//! while guest code holds a windowed primary surface or a game-window or
//! screen DC surface, the frame (composed off-screen, without the layers)
//! is written into them, so reading the screen returns it and a guest
//! drawing the same pixels every frame still changes them.
use super::state;
use crate::display::{Draw, Frame};
use anyhow::Result;
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use crysirror_core::state::ClientId;
use crysirror_ruby::Vm;
use crysirror_win32::gdi::{Target, raster};
use crysirror_win32::user32;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Draw identities above every RGSS draw (RGSS viewport overlays use z up
/// to 2147483600).
const MAIN_LAYER: u32 = 0x7fff_ff00;
const TOP_LAYER: u32 = 0x7fff_ff01;
const WINDOW_BASE: u32 = 0x7ff0_0000;
pub(super) const OVERLAY_BASE: u32 = 0x7fe0_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_EX_LAYERED: u32 = 0x0008_0000;

#[derive(Default)]
struct Layer {
    size: [u32; 2],
    rgba: Vec<u8>,
    written: bool,
    version: u64,
}

impl Layer {
    fn ensure(&mut self, canvas: [u32; 2]) {
        if self.size != canvas {
            self.size = canvas;
            self.rgba = vec![0; canvas[0] as usize * canvas[1] as usize * 4];
            self.written = false;
        }
    }
    fn put(&mut self, x: i32, y: i32, rgb: u32) {
        if x < 0 || y < 0 || x as u32 >= self.size[0] || y as u32 >= self.size[1] {
            return;
        }
        let i = (y as usize * self.size[0] as usize + x as usize) * 4;
        self.rgba[i..i + 4].copy_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255]);
        self.written = true;
    }
    fn clear(&mut self) {
        if self.written {
            self.rgba.iter_mut().for_each(|v| *v = 0);
            self.written = false;
        }
    }
    fn draw(&mut self, client: ClientId, id: u32, order: [i32; 2]) -> Result<Option<Draw>> {
        if !self.written {
            return Ok(None);
        }
        self.version += 1;
        let pixels = RgbaImage::new(client, self.size, Arc::from(self.rgba.clone()))?;
        Ok(Some(full(id, self.version, Arc::new(pixels), self.size, order)))
    }
}

fn full(id: u32, version: u64, pixels: Arc<RgbaImage>, size: [u32; 2], order: [i32; 2]) -> Draw {
    Draw { extra: Vec::new(), id, bitmap: id, version, pixels, rect: [0, 0, size[0] as i32, size[1] as i32], uv: [0., 0., 1., 1.], order, opacity: 255, style: None }
}

/// A guest window's surface as last converted.
struct WindowImage {
    dirty: bool,
    version: u64,
    image: Option<Arc<RgbaImage>>,
}

#[derive(Default)]
pub(in crate::bridge) struct Screen {
    main: Layer,
    top: Layer,
    windows: BTreeMap<u32, WindowImage>,
    /// Overlay draws by overlay surface object (set by directx.rs).
    overlays: BTreeMap<u32, Draw>,
    /// Something changed since the last presented frame.
    unshown: bool,
    last_present: Option<Instant>,
    /// DirectDraw exclusive full-screen display mode in effect.
    pub(super) exclusive: bool,
    last: Option<(Frame, crate::Location)>,
    /// UpdateLayeredWindow content: client size and straight-alpha RGBA.
    pub(super) layered: BTreeMap<u32, ([u32; 2], Vec<u8>)>,
}

pub(super) fn canvas(b: &crate::bridge::Bridge) -> [u32; 2] {
    if b.win32_ui.canvas == [0, 0] { [640, 480] } else { b.win32_ui.canvas }
}

/// Screen point to canvas point through the game window's client area.
pub(super) fn mapper(b: &crate::bridge::Bridge) -> impl Fn(i32, i32) -> (i32, i32) + use<> {
    let c = canvas(b);
    let origin = b.win32_ui.user.client_origin(user32::MAIN).unwrap_or([0, 0]);
    let client = b.win32_ui.user.client_rect(user32::MAIN).map(|r| [r[2].max(1), r[3].max(1)]).unwrap_or([c[0] as i32, c[1] as i32]);
    move |x, y| {
        (
            ((i64::from(x - origin[0]) * i64::from(c[0])).div_euclid(i64::from(client[0]))) as i32,
            ((i64::from(y - origin[1]) * i64::from(c[1])).div_euclid(i64::from(client[1]))) as i32,
        )
    }
}

fn visible(user: &user32::User, mut h: u32) -> bool {
    for _ in 0..64 {
        match user.window(h) {
            Ok(w) if w.style & WS_VISIBLE == 0 => return false,
            Ok(w) if w.parent == 0 || w.parent == user32::DESKTOP => return true,
            Ok(w) => h = w.parent,
            Err(_) => return false,
        }
    }
    false
}

/// A window's client area in screen coordinates, clipped by its ancestors'.
fn clipped_client(user: &user32::User, h: u32) -> Option<[i32; 4]> {
    let area = |h: u32| -> Option<[i32; 4]> {
        let o = user.client_origin(h).ok()?;
        let c = user.client_rect(h).ok()?;
        Some([o[0], o[1], o[0] + c[2], o[1] + c[3]])
    };
    let mut r = area(h)?;
    let mut x = h;
    for _ in 0..64 {
        let p = user.window(x).ok()?.parent;
        if p == 0 || p == user32::DESKTOP {
            break;
        }
        let a = area(p)?;
        r = [r[0].max(a[0]), r[1].max(a[1]), r[2].min(a[2]), r[3].min(a[3])];
        x = p;
    }
    (r[2] > r[0] && r[3] > r[1]).then_some(r)
}

/// A GDI operation changed a window or screen DC's surface from `before`
/// to `after`. The game window and the screen take the changed pixels into
/// their layers; another window's surface is shown whole.
pub(super) fn window_drawn(vm: &mut Vm, target: Target, before: &[u32], after: &raster::Surface) -> Result<()> {
    let b = state(vm)?;
    let (layer_main, origin) = match target {
        Target::Memory => return Ok(()),
        Target::Screen => (false, [0, 0]),
        Target::Window(h) if h == user32::MAIN => (true, b.win32_ui.user.client_origin(h).unwrap_or([0, 0])),
        Target::Window(h) => {
            let w = b.win32_screen.windows.entry(h).or_insert(WindowImage { dirty: true, version: 0, image: None });
            w.dirty = true;
            b.win32_screen.unshown = true;
            return Ok(());
        }
    };
    let c = canvas(b);
    let map = mapper(b);
    let screen = &mut b.win32_screen;
    let layer = if layer_main { &mut screen.main } else { &mut screen.top };
    layer.ensure(c);
    let w = after.width as usize;
    for (i, (&old, &new)) in before.iter().zip(&after.pixels).enumerate() {
        if old != new {
            let (x, y) = map(origin[0] + (i % w) as i32, origin[1] + (i / w) as i32);
            layer.put(x, y, new);
            screen.unshown = true;
        }
    }
    Ok(())
}

/// A window's shape, layered attributes or layered content changed.
pub(super) fn window_changed(vm: &mut Vm, h: u32) -> Result<()> {
    let s = &mut state(vm)?.win32_screen;
    if let Some(w) = s.windows.get_mut(&h) {
        w.dirty = true;
    }
    if !state(vm)?.win32_ui.user.windows.contains_key(&h) {
        state(vm)?.win32_screen.layered.remove(&h);
    }
    state(vm)?.win32_screen.unshown = true;
    Ok(())
}

/// Pixels of a windowed DirectDraw primary surface (the desktop) reached the
/// display: `surface` holds a rectangle at desktop point `at`, `changed`
/// selects pixels. A clipper's window (`clip`) limits them to its client
/// area; the game window's clipper puts them under other windows.
pub(super) fn primary_drawn(vm: &mut Vm, surface: &raster::Surface, at: [i32; 2], clip: Option<u32>, changed: impl Fn(usize) -> bool) -> Result<()> {
    let b = state(vm)?;
    let c = canvas(b);
    let map = mapper(b);
    let area = match clip {
        Some(h) if h != 0 => {
            if !visible(&b.win32_ui.user, h) {
                return Ok(());
            }
            clipped_client(&b.win32_ui.user, h)
        }
        _ => Some([i32::MIN, i32::MIN, i32::MAX, i32::MAX]),
    };
    let Some(area) = area else { return Ok(()) };
    let screen = &mut b.win32_screen;
    let layer = if clip == Some(user32::MAIN) { &mut screen.main } else { &mut screen.top };
    layer.ensure(c);
    let w = surface.width as usize;
    for (i, &px) in surface.pixels.iter().enumerate() {
        let (sx, sy) = (at[0] + (i % w) as i32, at[1] + (i / w) as i32);
        if changed(i) && sx >= area[0] && sy >= area[1] && sx < area[2] && sy < area[3] {
            let (x, y) = map(sx, sy);
            layer.put(x, y, px);
            screen.unshown = true;
        }
    }
    Ok(())
}

/// Exclusive full-screen mode: the whole primary surface (display size
/// `surface`) becomes the top layer, scaled to the canvas.
pub(super) fn primary_fullscreen(vm: &mut Vm, surface: &raster::Surface) -> Result<()> {
    let b = state(vm)?;
    let c = canvas(b);
    let screen = &mut b.win32_screen;
    screen.top.ensure(c);
    let (sw, sh) = (surface.width.max(1) as usize, surface.height.max(1) as usize);
    if surface.pixels.len() < sw * sh {
        return Ok(());
    }
    for y in 0..c[1] as usize {
        for x in 0..c[0] as usize {
            let px = surface.pixels[(y * sh / c[1] as usize) * sw + x * sw / c[0] as usize];
            screen.top.put(x as i32, y as i32, px);
        }
    }
    screen.unshown = true;
    Ok(())
}

/// Overlay presentation changed (shown, hidden, moved or redrawn).
pub(super) fn set_overlay(vm: &mut Vm, object: u32, draw: Option<Draw>) -> Result<()> {
    let s = &mut state(vm)?.win32_screen;
    match draw {
        Some(d) => s.overlays.insert(object, d),
        None => s.overlays.remove(&object),
    };
    s.unshown = true;
    Ok(())
}

/// Leave or enter exclusive mode; the transient layers are dropped.
pub(super) fn reset(vm: &mut Vm, exclusive: bool) -> Result<()> {
    let s = &mut state(vm)?.win32_screen;
    s.exclusive = exclusive;
    s.main.clear();
    s.top.clear();
    Ok(())
}

/// The draws above the RGSS frame. An RGSS frame clears the transient layers
/// after showing their unshown changes.
fn compose(b: &mut crate::bridge::Bridge, rgss: bool) -> Result<Vec<Draw>> {
    let client = b.client;
    let c = canvas(b);
    let map = mapper(b);
    let show = !rgss || b.win32_screen.unshown;
    let mut out = Vec::new();
    {
        let screen = &mut b.win32_screen;
        screen.main.ensure(c);
        screen.top.ensure(c);
        if show && let Some(d) = screen.main.draw(client, MAIN_LAYER, [i32::MAX - 2, 0])? {
            out.push(d);
        }
    }
    // windows above the game window, bottom first
    let user = &b.win32_ui.user;
    let gdi = &b.win32_ui.gdi;
    let stacking = user.stacking();
    let above = stacking.iter().position(|&h| h == user32::MAIN).map_or(&stacking[..], |i| &stacking[i + 1..]);
    let screen = &mut b.win32_screen;
    screen.windows.retain(|h, _| user.windows.contains_key(h));
    for (k, &h) in above.iter().enumerate() {
        if !visible(user, h) {
            continue;
        }
        // UpdateLayeredWindow content stands in for a surface never drawn to
        let bm = gdi.surface(h);
        if bm.is_none() && !screen.layered.contains_key(&h) {
            continue;
        }
        let Some(area) = clipped_client(user, h) else { continue };
        let Ok(win) = user.window(h) else { continue };
        let layered = win.ex_style & WS_EX_LAYERED != 0;
        let per_pixel = screen.layered.get(&h).filter(|_| layered);
        // a layered window shows nothing until its attributes or content are set
        if layered && win.ext.layered.is_none() && per_pixel.is_none() {
            continue;
        }
        let entry = screen.windows.entry(h).or_insert(WindowImage { dirty: true, version: 0, image: None });
        if entry.dirty || entry.image.is_none() {
            let (size, mut rgba) = match per_pixel {
                Some((size, rgba)) => (*size, rgba.clone()),
                None => {
                    let Some(Ok(bitmap)) = bm.map(|bm| gdi.bitmap(bm)) else { continue };
                    let Ok(surface) = bitmap.load(&mut b.win32_memory) else { continue };
                    let key = win.ext.layered.filter(|l| layered && l.flags & 1 != 0).map(|l| crysirror_win32::gdi::rgb(l.key));
                    let rgba: Vec<u8> = surface.pixels.iter().flat_map(|&p| [(p >> 16) as u8, (p >> 8) as u8, p as u8, if key == Some(p & 0x00ff_ffff) { 0 } else { 255 }]).collect();
                    ([surface.width.max(1), surface.height.max(1)], rgba)
                }
            };
            // the window region (window coordinates) hides what lies outside it
            if let Some(region) = &win.ext.region {
                let o = user.client_origin(h).unwrap_or([0, 0]);
                let (dx, dy) = (o[0] - win.rect[0], o[1] - win.rect[1]);
                for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
                    let (x, y) = ((i % size[0] as usize) as i32 + dx, (i / size[0] as usize) as i32 + dy);
                    if !region.contains(x, y) {
                        px[3] = 0;
                    }
                }
            }
            entry.image = Some(Arc::new(RgbaImage::new(client, size, Arc::from(rgba))?));
            entry.version += 1;
            entry.dirty = false;
        }
        let opacity = win.ext.layered.filter(|l| layered && l.flags & 2 != 0).map_or(255, |l| l.alpha);
        let image = entry.image.clone().unwrap();
        let [iw, ih] = image.size();
        let o = user.client_origin(h).unwrap_or([0, 0]);
        let (x0, y0) = map(area[0], area[1]);
        let (x1, y1) = map(area[2], area[3]);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let uv = [
            (area[0] - o[0]) as f32 / iw as f32,
            (area[1] - o[1]) as f32 / ih as f32,
            (area[2] - o[0]) as f32 / iw as f32,
            (area[3] - o[1]) as f32 / ih as f32,
        ];
        let id = WINDOW_BASE + (h & 0xffff);
        out.push(Draw { extra: Vec::new(), id, bitmap: id, version: entry.version, pixels: image, rect: [x0, y0, x1 - x0, y1 - y0], uv, order: [i32::MAX - 1, k as i32], opacity, style: None });
    }
    if show && let Some(d) = screen.top.draw(client, TOP_LAYER, [i32::MAX, 0])? {
        out.push(d);
    }
    out.extend(screen.overlays.values().cloned());
    if rgss {
        screen.main.clear();
        screen.top.clear();
    }
    screen.unshown = false;
    Ok(out)
}

/// An RGSS frame: add the guest's screen content above its draws and keep a
/// copy for frames presented from inside guest code.
pub(in crate::bridge) fn rgss_frame(b: &mut crate::bridge::Bridge, frame: &mut Frame, location: &crate::Location) -> Result<()> {
    b.win32_screen.last = Some((
        Frame { rule: None, size: frame.size, freeze: false, frozen_alpha: frame.frozen_alpha, brightness: frame.brightness, rate: frame.rate, draws: frame.draws.clone() },
        location.clone(),
    ));
    let extra = compose(b, true)?;
    frame.draws.extend(extra);
    b.win32_screen.last_present = Some(Instant::now());
    Ok(())
}

/// Present a frame from inside guest code: always for a flip or vertical
/// blank wait (`flip`), otherwise only with unshown changes and at most once
/// per frame period.
pub(super) fn present(vm: &mut Vm, flip: bool) -> Result<()> {
    let b = state(vm)?;
    let s = &b.win32_screen;
    let Some((last, _)) = &s.last else { return Ok(()) };
    let period = Duration::from_millis(1000 / u64::from(last.rate.max(1)));
    let due = s.last_present.is_none_or(|t| t.elapsed() >= period);
    if !(flip || (s.unshown && due)) {
        return Ok(());
    }
    let extra = compose(b, false)?;
    let (last, location) = b.win32_screen.last.as_ref().unwrap();
    let mut draws = last.draws.clone();
    draws.extend(extra);
    let frame = Frame { rule: None, size: last.size, freeze: false, frozen_alpha: last.frozen_alpha, brightness: last.brightness, rate: last.rate, draws };
    let location = location.clone();
    b.win32_screen.last_present = Some(Instant::now());
    b.exchange(crate::Event::Frame(frame, location))
}

/// WaitForVerticalBlank: present, or wait out the rest of the frame period
/// as a vertical blank would.
pub(super) fn vblank(vm: &mut Vm) -> Result<()> {
    let b = state(vm)?;
    let s = &b.win32_screen;
    if s.unshown && s.last.is_some() {
        return present(vm, true);
    }
    let rate = s.last.as_ref().map_or(60, |(f, _)| f.rate.max(1));
    let period = Duration::from_millis(1000 / u64::from(rate));
    let left = s.last_present.map_or(period, |t| period.saturating_sub(t.elapsed()));
    std::thread::sleep(left);
    state(vm)?.win32_screen.last_present = Some(Instant::now());
    Ok(())
}

/// After an RGSS frame was presented: write it into the surfaces through
/// which guest code sees the screen (see the module notes).
pub(in crate::bridge) fn sync_after_frame(vm: &mut Vm) -> Result<()> {
    let b = state(vm)?;
    let gdi_main = b.win32_ui.gdi.surface(user32::MAIN);
    let gdi_screen = b.win32_ui.gdi.surface(0);
    let primaries = super::directx::sync_primaries(vm, None)?;
    if gdi_main.is_none() && gdi_screen.is_none() && !primaries {
        return Ok(());
    }
    let b = state(vm)?;
    let Some((last, _)) = &b.win32_screen.last else { return Ok(()) };
    let frame = Frame { rule: None, size: last.size, freeze: false, frozen_alpha: last.frozen_alpha, brightness: last.brightness, rate: last.rate, draws: last.draws.clone() };
    let (reply, result) = std::sync::mpsc::sync_channel(1);
    b.exchange(crate::Event::Snapshot(frame, reply))?;
    let image = result.recv()?;
    let (size, rgba) = (image.size(), image.rgba());
    if primaries {
        super::directx::sync_primaries(vm, Some((&rgba, size)))?;
    }
    let b = state(vm)?;
    let origin = b.win32_ui.user.client_origin(user32::MAIN).unwrap_or([0, 0]);
    for (bm, at) in [(gdi_main, [0, 0]), (gdi_screen, origin)] {
        let Some(bm) = bm else { continue };
        let Ok(bitmap) = b.win32_ui.gdi.bitmap(bm) else { continue };
        let Ok(mut surface) = bitmap.load(&mut b.win32_memory) else { continue };
        let client = b.win32_ui.user.client_rect(user32::MAIN).map(|r| [r[2].max(1), r[3].max(1)]).unwrap_or([size[0] as i32, size[1] as i32]);
        let w = surface.width as i32;
        for y in 0..client[1] {
            for x in 0..client[0] {
                let (sx, sy) = (at[0] + x, at[1] + y);
                if sx < 0 || sy < 0 || sx >= w || sy >= surface.height as i32 {
                    continue;
                }
                let (cx, cy) = ((x * size[0] as i32 / client[0]) as usize, (y * size[1] as i32 / client[1]) as usize);
                let i = (cy * size[0] as usize + cx) * 4;
                surface.pixels[(sy * w + sx) as usize] = u32::from(rgba[i]) << 16 | u32::from(rgba[i + 1]) << 8 | u32::from(rgba[i + 2]);
            }
        }
        if let Ok(bitmap) = b.win32_ui.gdi.bitmap_mut(bm) {
            let _ = bitmap.save(&mut b.win32_memory, &surface);
        }
    }
    Ok(())
}
