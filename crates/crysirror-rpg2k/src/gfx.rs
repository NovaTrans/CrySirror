// SPDX-License-Identifier: MPL-2.0
//! Draw lists for the shared layer presenter, mutable canvases for window
//! contents, windowskin windows and system-graphic text.
use crate::assets::{Image, next_image_id};
use crysirror_core::{image_processing::RgbaImage, state::ClientId};
use crysirror_image::{
    ImageSurface,
    bitmap::{BitmapRect, BlitOptions, PixelMath, StretchOptions},
};
use crysirror_runtime::layer_presenter::Draw;
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

pub const SCREEN_W: i32 = 320;
pub const SCREEN_H: i32 = 240;

/// Mutable RGBA surface published by version.
pub struct Canvas {
    pub id: u32,
    pub version: u64,
    pub surface: ImageSurface,
    frozen: RefCell<Option<(u64, Arc<RgbaImage>)>>,
}
impl Canvas {
    pub fn new(w: u32, h: u32) -> Self {
        let surface = ImageSurface::filled(w.max(1), h.max(1), [0; 4]).expect("canvas size");
        Self { id: next_image_id(), version: 1, surface, frozen: RefCell::new(None) }
    }
    pub fn width(&self) -> u32 {
        self.surface.width
    }
    pub fn height(&self) -> u32 {
        self.surface.height
    }
    pub fn clear(&mut self) {
        self.surface.rgba.fill(0);
        self.version += 1;
    }
    pub fn fill(&mut self, r: [i32; 4], c: [u8; 4]) {
        if r[2] > 0 && r[3] > 0 {
            let _ = self.surface.fill_rect(BitmapRect::new(r[0], r[1], r[2] as u32, r[3] as u32), c);
            self.version += 1;
        }
    }
    pub fn blit(&mut self, src: &ImageSurface, s: [i32; 4], dx: i32, dy: i32, opacity: u8) {
        if s[2] <= 0 || s[3] <= 0 {
            return;
        }
        let _ = self.surface.blit(src, BlitOptions {
            source_rect: BitmapRect::new(s[0], s[1], s[2] as u32, s[3] as u32),
            destination: [dx, dy],
            opacity,
            mode: PixelMath::SourceOver,
            color_key: None,
        });
        self.version += 1;
    }
    pub fn stretch(&mut self, src: &ImageSurface, s: [i32; 4], d: [i32; 4], opacity: u8) {
        if s[2] <= 0 || s[3] <= 0 || d[2] <= 0 || d[3] <= 0 {
            return;
        }
        let _ = self.surface.stretch_blit(src, StretchOptions {
            source_rect: BitmapRect::new(s[0], s[1], s[2] as u32, s[3] as u32),
            destination: BitmapRect::new(d[0], d[1], d[2] as u32, d[3] as u32),
            opacity,
            mode: PixelMath::SourceOver,
            sampling: Default::default(),
            color_key: None,
        });
        self.version += 1;
    }
    /// Repeats `s` over `d`, phase aligned to the destination origin.
    pub fn tile(&mut self, src: &ImageSurface, s: [i32; 4], d: [i32; 4], opacity: u8) {
        if s[2] <= 0 || s[3] <= 0 {
            return;
        }
        let mut y = 0;
        while y < d[3] {
            let mut x = 0;
            let h = s[3].min(d[3] - y);
            while x < d[2] {
                let w = s[2].min(d[2] - x);
                self.blit(src, [s[0], s[1], w, h], d[0] + x, d[1] + y, opacity);
                x += s[2];
            }
            y += s[3];
        }
    }
    pub fn pixels(&self, client: ClientId) -> Arc<RgbaImage> {
        let mut f = self.frozen.borrow_mut();
        if let Some((v, p)) = f.as_ref()
            && *v == self.version
        {
            return p.clone();
        }
        let p = Arc::new(RgbaImage::new(client, [self.surface.width, self.surface.height], self.surface.rgba.clone().into()).expect("canvas layout"));
        *f = Some((self.version, p.clone()));
        p
    }
}

/// A source of pixels for a draw.
pub enum Src<'a> {
    Image(&'a Image),
    Canvas(&'a Canvas),
}
impl Src<'_> {
    fn size(&self) -> (u32, u32) {
        match self {
            Src::Image(i) => (i.width(), i.height()),
            Src::Canvas(c) => (c.width(), c.height()),
        }
    }
}

#[derive(Clone, Default)]
pub struct Style {
    pub blend: Option<&'static str>,
    /// Tone (r, g, b, gray) in RPG Maker percent, 100 neutral.
    pub tone: Option<[i32; 4]>,
    /// Flash colour (r, g, b) 0..31 and strength 0..31.
    pub flash: Option<[i32; 4]>,
    pub angle: f32,
    pub zoom: [f32; 2],
    pub clip: Option<[i32; 4]>,
    pub flip_x: bool,
    pub wave: Option<(i32, f32)>,
}
impl Style {
    pub fn plain() -> Self {
        Self { zoom: [1., 1.], ..Default::default() }
    }
    fn json(&self, rect: [i32; 4]) -> Option<Value> {
        let mut v = serde_json::Map::new();
        if let Some(b) = self.blend {
            v.insert("blend".into(), json!(b));
        }
        let mut filter = serde_json::Map::new();
        if let Some([r, g, b, gray]) = self.tone
            && [r, g, b, gray] != [100; 4]
        {
            // Values below 100 scale the channel, above add toward white;
            // gray below 100 desaturates.
            let mul = [r, g, b].map(|c| (c.min(100) as f32 / 100.).max(0.));
            let add = [r, g, b].map(|c| ((c - 100).max(0) as f32 / 100.).min(1.));
            filter.insert("multiply".into(), json!(mul));
            filter.insert("add".into(), json!(add));
            filter.insert("mono".into(), json!(((100 - gray).max(0) as f32 / 100.).min(1.)));
            filter.insert("luma_weights".into(), json!([0.299, 0.587, 0.114]));
        }
        if let Some([r, g, b, s]) = self.flash
            && s > 0
        {
            filter.insert("color".into(), json!([r as f32 / 31., g as f32 / 31., b as f32 / 31.]));
            filter.insert("color_rate".into(), json!((s as f32 / 31.).min(1.)));
        }
        if !filter.is_empty() {
            v.insert("filter".into(), Value::Object(filter));
        }
        if self.angle != 0. || self.zoom != [1., 1.] || self.flip_x {
            let sx = if self.flip_x { -self.zoom[0] } else { self.zoom[0] };
            v.insert(
                "transform".into(),
                json!({"rotate": self.angle, "scale_x": sx, "scale_y": self.zoom[1], "pivot_x": rect[2] as f32 / 2., "pivot_y": rect[3] as f32 / 2.}),
            );
        }
        if let Some(c) = self.clip {
            v.insert("viewport_clip".into(), json!(c));
        }
        (!v.is_empty()).then_some(Value::Object(v))
    }
}

/// One frame of draws in submission order.
pub struct Frame {
    pub client: ClientId,
    pub draws: Vec<Draw>,
}
impl Frame {
    pub fn new(client: ClientId) -> Self {
        Self { client, draws: Vec::new() }
    }
    /// Draws `s` of the source at `dst` (x, y, w, h). `z` orders major layers.
    pub fn draw(&mut self, src: Src<'_>, s: [i32; 4], dst: [i32; 4], z: i32, opacity: u8, style: Option<&Style>) {
        if opacity == 0 || s[2] <= 0 || s[3] <= 0 || dst[2] <= 0 || dst[3] <= 0 {
            return;
        }
        let (w, h) = src.size();
        let (bitmap, version, pixels) = match src {
            Src::Image(i) => (i.id, 0, i.pixels.clone()),
            Src::Canvas(c) => (c.id, c.version, c.pixels(self.client)),
        };
        let uv = [s[0] as f32 / w as f32, s[1] as f32 / h as f32, (s[0] + s[2]) as f32 / w as f32, (s[1] + s[3]) as f32 / h as f32];
        let id = self.draws.len() as u32 + 1;
        self.draws.push(Draw { extra: Vec::new(),
            id,
            bitmap,
            version,
            pixels,
            rect: dst,
            uv,
            order: [z, id as i32],
            opacity,
            style: style.and_then(|s| s.json(dst)),
        });
    }
    pub fn image(&mut self, img: &Image, s: [i32; 4], x: i32, y: i32, z: i32, opacity: u8) {
        self.draw(Src::Image(img), s, [x, y, s[2], s[3]], z, opacity, None);
    }
    pub fn canvas(&mut self, c: &Canvas, s: [i32; 4], x: i32, y: i32, z: i32, opacity: u8) {
        self.draw(Src::Canvas(c), s, [x, y, s[2], s[3]], z, opacity, None);
    }
}

/// Character width in the 12-pixel font: half-width forms take 6 pixels.
pub fn char_width(c: char) -> i32 {
    let u = c as u32;
    if u < 0x80 || (0xff61..=0xff9f).contains(&u) || (0xa0..0x2e80).contains(&u) && !(0x2000..0x2bff).contains(&u) {
        6
    } else {
        12
    }
}
pub fn text_width(s: &str) -> i32 {
    s.chars().map(char_width).sum()
}

const GLYPH_CANVAS: u32 = 20;

/// Centres the inked columns in a `cell`-wide mask, narrowing wider glyphs
/// with a box filter so every character keeps the editor's fixed pitch.
fn fit_cell(alpha: &[u8], w: usize, h: usize, cell: usize) -> GlyphMask {
    let col_ink = |x: usize| (0..h).any(|y| alpha[y * w + x] > 0);
    let first = (0..w).find(|&x| col_ink(x));
    let mut bits = vec![0u8; cell * h];
    if let Some(first) = first {
        let last = (0..w).rev().find(|&x| col_ink(x)).unwrap_or(first);
        let ink = last - first + 1;
        if ink <= cell {
            let off = (cell - ink) / 2;
            for y in 0..h {
                for x in 0..ink {
                    bits[y * cell + off + x] = alpha[y * w + first + x];
                }
            }
        } else {
            for y in 0..h {
                for x in 0..cell {
                    let a = first + x * ink / cell;
                    let b = (first + (x + 1) * ink / cell).max(a + 1).min(last + 1);
                    let sum: u32 = (a..b).map(|sx| u32::from(alpha[y * w + sx])).sum();
                    let max = (a..b).map(|sx| alpha[y * w + sx]).max().unwrap_or(0);
                    bits[y * cell + x] = ((sum / (b - a) as u32) as u8).max(max / 2 + max / 4);
                }
            }
        }
    }
    GlyphMask { w: cell as i32, h: h as i32, bits }
}

/// Glyph coverage masks rasterized by the host font service.
pub struct Glyphs {
    pub font: String,
    masks: HashMap<char, Rc<GlyphMask>>,
    pending: HashMap<char, crysirror_core::image_processing::ImageJob>,
    failed: std::collections::HashSet<char>,
}
pub struct GlyphMask {
    pub w: i32,
    pub h: i32,
    /// Coverage 0..=255 per pixel.
    pub bits: Vec<u8>,
}
impl Glyphs {
    pub fn new(font: String) -> Self {
        Self { font, masks: HashMap::new(), pending: HashMap::new(), failed: Default::default() }
    }
    pub fn pending(&self) -> bool {
        !self.pending.is_empty()
    }
    /// Advances rasterization; returns true when glyphs became ready.
    pub fn poll(&mut self) -> bool {
        use crysirror_core::image_processing::ImageProcessState;
        let mut changed = false;
        let mut done = Vec::new();
        for (&c, job) in self.pending.iter_mut() {
            match job.poll() {
                Ok(ImageProcessState::Pending) => {}
                Ok(ImageProcessState::Ready(img)) => {
                    let [w, h] = img.size();
                    let rgba = img.rgba();
                    let alpha: Vec<u8> = rgba.chunks_exact(4).map(|p| p[3]).collect();
                    let mask = fit_cell(&alpha, w as usize, h as usize, char_width(c) as usize);
                    self.masks.insert(c, Rc::new(mask));
                    done.push(c);
                    changed = true;
                }
                _ => {
                    self.failed.insert(c);
                    done.push(c);
                    changed = true;
                }
            }
        }
        for c in done {
            self.pending.remove(&c);
        }
        changed
    }
    pub fn get(&mut self, c: char, meta: Option<&Arc<dyn crysirror_core::service::ImageMetadata>>, fonts: Option<&Arc<dyn crysirror_core::service::FontLibrary>>) -> Option<Rc<GlyphMask>> {
        if let Some(m) = self.masks.get(&c) {
            return Some(m.clone());
        }
        if self.failed.contains(&c) || self.pending.contains_key(&c) {
            return None;
        }
        let (Some(meta), Some(fonts)) = (meta, fonts) else { return None };
        let w = char_width(c) as u32;
        let glyph_id = match fonts.glyph_id(&self.font, c) {
            Ok(id) => id,
            Err(_) => {
                self.failed.insert(c);
                return None;
            }
        };
        // Rasterize into a wide cell; the ink is fitted to the 6/12 pixel cell after.
        let _ = w;
        let spec = crysirror_core::image_processing::GlyphImageSpec {
            font: self.font.clone(),
            size: 12,
            canvas: [GLYPH_CANVAS, 12],
            glyphs: vec![crysirror_core::service::Glyph { glyph_id, x_26_6: 2 * 64, y_26_6: 10 * 64, advance_26_6: 0 }],
        };
        match meta.begin_glyph_image(spec) {
            Ok(job) => {
                self.pending.insert(c, job);
            }
            Err(e) => {
                log::warn!("glyph {c:?}: {e}");
                self.failed.insert(c);
            }
        }
        None
    }
}

/// Text drawing context: the system graphic supplies the 20 font colours and
/// the shadow; glyph masks come from [`Glyphs`].
pub struct Text<'a> {
    pub glyphs: &'a mut Glyphs,
    pub meta: Option<&'a Arc<dyn crysirror_core::service::ImageMetadata>>,
    pub fonts: Option<&'a Arc<dyn crysirror_core::service::FontLibrary>>,
    pub system: Option<&'a Image>,
    /// False when a glyph was still being rasterized; redraw later.
    pub complete: bool,
}
impl Text<'_> {
    pub fn draw(&mut self, dst: &mut Canvas, x: i32, y: i32, text: &str, color: i32) -> i32 {
        let mut cx = x;
        for c in text.chars() {
            cx += self.draw_char(dst, cx, y, c, color);
        }
        cx - x
    }
    pub fn draw_aligned(&mut self, dst: &mut Canvas, x: i32, y: i32, w: i32, text: &str, color: i32, align: i32) {
        let tw = text_width(text);
        let x = match align {
            1 => x + (w - tw) / 2,
            2 => x + w - tw,
            _ => x,
        };
        self.draw(dst, x, y, text, color);
    }
    pub fn draw_char(&mut self, dst: &mut Canvas, x: i32, y: i32, c: char, color: i32) -> i32 {
        let w = char_width(c);
        if c.is_control() || c == ' ' || c == '\u{3000}' {
            return w;
        }
        let Some(mask) = self.glyphs.get(c, self.meta, self.fonts) else {
            if !self.glyphs.failed.contains(&c) {
                self.complete = false;
            }
            return w;
        };
        let color = color.clamp(0, 19);
        let (cx, cy) = (color % 10 * 16 + 2, color / 10 * 16 + 48 + 4);
        let sys = self.system;
        let pick = |sx: i32, sy: i32| -> [u8; 4] {
            match sys {
                Some(s) => {
                    let p = s.pixel(sx.max(0) as u32, sy.max(0) as u32);
                    [p[0], p[1], p[2], 255]
                }
                None => [255, 255, 255, 255],
            }
        };
        let (dw, dh) = (dst.width() as i32, dst.height() as i32);
        // Source-over with the glyph coverage as alpha.
        let put = |px: i32, py: i32, rgb: [u8; 4], a: u8, dst: &mut Canvas| {
            if a == 0 || px < 0 || py < 0 || px >= dw || py >= dh {
                return;
            }
            let i = ((py * dw + px) * 4) as usize;
            let d = &mut dst.surface.rgba[i..i + 4];
            let sa = u32::from(a);
            let da = u32::from(d[3]);
            let oa = sa + da * (255 - sa) / 255;
            if oa == 0 {
                return;
            }
            for k in 0..3 {
                d[k] = ((u32::from(rgb[k]) * sa + u32::from(d[k]) * da * (255 - sa) / 255) / oa) as u8;
            }
            d[3] = oa as u8;
        };
        for gy in 0..mask.h {
            for gx in 0..mask.w {
                let a = mask.bits[(gy * mask.w + gx) as usize];
                if a > 0 {
                    let shadow = pick(16 + gx.min(15), 32 + gy.min(15));
                    put(x + gx + 1, y + gy + 1, shadow, a, dst);
                }
            }
        }
        for gy in 0..mask.h {
            for gx in 0..mask.w {
                let a = mask.bits[(gy * mask.w + gx) as usize];
                if a > 0 {
                    let ink = pick(cx + gx.min(13), cy + gy.min(11));
                    put(x + gx, y + gy, ink, a, dst);
                }
            }
        }
        dst.version += 1;
        w
    }
}

/// Windowskin window: background, frame, cursor, contents and arrows.
pub struct Window {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub z: i32,
    pub visible: bool,
    pub active: bool,
    pub opacity: u8,
    pub back_opacity: u8,
    pub contents_opacity: u8,
    pub contents: Canvas,
    pub ox: i32,
    pub oy: i32,
    pub cursor: [i32; 4],
    pub pause: bool,
    pub up_arrow: bool,
    pub down_arrow: bool,
    pub border: [i32; 2],
    pub open_frames: i32,
    pub open_count: f32,
    pub open_step: f32,
    pub closing: bool,
    cursor_frame: i32,
    arrow_frame: i32,
    frame: Option<(u32, i32, i32, bool, Canvas)>,
    back: Option<Canvas>,
    cursor_cache: Option<(u32, i32, i32, [Canvas; 2])>,
}
impl Window {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            x,
            y,
            w,
            h,
            z: 100,
            visible: true,
            active: true,
            opacity: 255,
            back_opacity: 255,
            contents_opacity: 255,
            contents: Canvas::new((w - 16).max(1) as u32, (h - 16).max(1) as u32),
            ox: 0,
            oy: 0,
            cursor: [0; 4],
            pause: false,
            up_arrow: false,
            down_arrow: false,
            border: [8, 8],
            open_frames: 0,
            open_count: 0.,
            open_step: 0.,
            closing: false,
            cursor_frame: 0,
            arrow_frame: 0,
            frame: None,
            back: None,
            cursor_cache: None,
        }
    }
    pub fn resize_contents(&mut self, w: i32, h: i32) {
        if self.contents.width() as i32 != w.max(1) || self.contents.height() as i32 != h.max(1) {
            self.contents = Canvas::new(w.max(1) as u32, h.max(1) as u32);
        }
    }
    pub fn open(&mut self, frames: i32) {
        self.visible = true;
        self.closing = false;
        self.open_frames = frames;
        self.open_count = 0.;
        self.open_step = if frames > 0 { (self.h / 2) as f32 / frames as f32 } else { 0. };
    }
    pub fn close(&mut self, frames: i32) {
        if frames <= 0 {
            self.visible = false;
            return;
        }
        self.closing = true;
        self.open_frames = frames;
        self.open_count = (self.h / 2) as f32;
        self.open_step = -(self.h / 2) as f32 / frames as f32;
    }
    pub fn animating(&self) -> bool {
        self.open_frames > 0
    }
    pub fn update(&mut self) {
        if self.active {
            self.cursor_frame = (self.cursor_frame + 1) % 21;
            if self.pause || self.up_arrow || self.down_arrow {
                self.arrow_frame = (self.arrow_frame + 1) % 40;
            }
        }
        if self.open_frames > 0 {
            self.open_frames -= 1;
            self.open_count += self.open_step;
            if self.closing && self.open_frames == 0 {
                self.visible = false;
                self.closing = false;
            }
        }
    }
    fn refresh_frame(&mut self, skin: &Image, stretch: bool) {
        if self.frame.as_ref().is_some_and(|f| f.0 == skin.id && f.1 == self.w && f.2 == self.h && f.3 == stretch) {
            return;
        }
        let (w, h) = (self.w, self.h);
        let s = &skin.surface;
        let mut c = Canvas::new(w as u32, h as u32);
        // The frame is drawn over a transparent background; the background
        // is a separate draw so it can use its own opacity.
        c.tile(s, [40, 0, 16, 8], [8, 0, (w - 16).max(1), 8], 255);
        c.tile(s, [40, 24, 16, 8], [8, h - 8, (w - 16).max(1), 8], 255);
        if h > 16 {
            c.tile(s, [32, 8, 8, 16], [0, 8, 8, h - 16], 255);
            c.tile(s, [56, 8, 8, 16], [w - 8, 8, 8, h - 16], 255);
        }
        c.blit(s, [32, 0, 8, 8], 0, 0, 255);
        c.blit(s, [56, 0, 8, 8], w - 8, 0, 255);
        c.blit(s, [32, 24, 8, 8], 0, h - 8, 255);
        c.blit(s, [56, 24, 8, 8], w - 8, h - 8, 255);
        let mut back = Canvas::new(w as u32, h as u32);
        if stretch {
            back.stretch(s, [0, 0, 32, 32], [0, 0, w, h], 255);
        } else {
            back.tile(s, [0, 0, 32, 32], [0, 0, w, h], 255);
        }
        self.frame = Some((skin.id, w, h, stretch, c));
        self.back = Some(back);
    }
    fn refresh_cursor(&mut self, skin: &Image) {
        let [_, _, cw, ch] = self.cursor;
        if self.cursor_cache.as_ref().is_some_and(|c| c.0 == skin.id && c.1 == cw && c.2 == ch) {
            return;
        }
        let s = &skin.surface;
        let make = |ox: i32| {
            let mut c = Canvas::new(cw as u32, ch as u32);
            c.tile(s, [ox + 8, 8, 16, 16], [8, 8, cw - 16, ch - 16], 255);
            c.tile(s, [ox + 8, 0, 16, 8], [8, 0, cw - 16, 8], 255);
            c.tile(s, [ox + 8, 24, 16, 8], [8, ch - 8, cw - 16, 8], 255);
            c.tile(s, [ox, 8, 8, 16], [0, 8, 8, ch - 16], 255);
            c.tile(s, [ox + 24, 8, 8, 16], [cw - 8, 8, 8, ch - 16], 255);
            c.blit(s, [ox, 0, 8, 8], 0, 0, 255);
            c.blit(s, [ox + 24, 0, 8, 8], cw - 8, 0, 255);
            c.blit(s, [ox, 24, 8, 8], 0, ch - 8, 255);
            c.blit(s, [ox + 24, 24, 8, 8], cw - 8, ch - 8, 255);
            c
        };
        self.cursor_cache = Some((skin.id, cw, ch, [make(64), make(96)]));
    }
    pub fn draw(&mut self, f: &mut Frame, skin: Option<&Image>, stretch: bool) {
        if !self.visible || self.w <= 0 || self.h <= 0 {
            return;
        }
        let (x, y, w, h, z) = (self.x, self.y, self.w, self.h, self.z);
        let half = if self.open_frames > 0 { self.open_count as i32 } else { h / 2 };
        if let Some(skin) = skin {
            self.refresh_frame(skin, stretch);
            let back_op = (u32::from(self.back_opacity) * u32::from(self.opacity) / 255) as u8;
            if let Some(back) = &self.back {
                if self.open_frames > 0 {
                    f.canvas(back, [0, h / 2 - half, w, half * 2], x, y + h / 2 - half, z, back_op);
                } else {
                    f.canvas(back, [0, 0, w, h], x, y, z, back_op);
                }
            }
            if let Some((.., frame)) = &self.frame {
                if self.open_frames > 0 {
                    f.canvas(frame, [0, 0, w, 8.min(half)], x, y + h / 2 - half, z, self.opacity);
                    if half > 8 {
                        f.canvas(frame, [0, 8, 8, half * 2 - 16], x, y + h / 2 - half + 8, z, self.opacity);
                        f.canvas(frame, [w - 8, 8, 8, half * 2 - 16], x + w - 8, y + h / 2 - half + 8, z, self.opacity);
                    }
                    f.canvas(frame, [0, h - 8.min(half), w, 8.min(half)], x, y + h / 2 + half - 8.min(half), z, self.opacity);
                } else {
                    f.canvas(frame, [0, 0, w, h], x, y, z, self.opacity);
                }
            }
            if self.open_frames == 0 && self.cursor[2] > 4 && self.cursor[3] > 4 && w >= 16 && h > 16 {
                self.refresh_cursor(skin);
                let [cx, cy, cw, ch] = self.cursor;
                let [bx, by] = self.border;
                if let Some((.., cs)) = &self.cursor_cache {
                    let c = &cs[if self.cursor_frame <= 10 { 0 } else { 1 }];
                    let sx = -(cx + bx).min(0);
                    let sy = -(cy + by).min(0);
                    let sw = cw.min(w - cx - bx) - sx;
                    let sh = ch.min(h - cy - by) - sy;
                    f.canvas(c, [sx, sy, sw, sh], x + cx + bx + sx, y + cy + by + sy, z + 1, 255);
                }
            }
        }
        let [bx, by] = self.border;
        if self.open_frames == 0 && self.contents_opacity > 0 && w > 2 * bx && h > 2 * by {
            let cw = (w - 2 * bx).min(self.contents.width() as i32 - self.ox);
            let ch = (h - 2 * by).min(self.contents.height() as i32 - self.oy);
            let (sx, sy) = (self.ox.max(0), self.oy.max(0));
            let (dx, dy) = (x + bx + (-self.ox).max(0), y + by + (-self.oy).max(0));
            f.canvas(&self.contents, [sx, sy, cw - (sx - self.ox), ch - (sy - self.oy)], dx, dy, z + 2, self.contents_opacity);
        }
        if let Some(skin) = skin
            && self.open_frames == 0
        {
            let blink = self.arrow_frame < 20;
            if (self.pause && blink) || (self.down_arrow && blink) {
                f.image(skin, [40, 16, 16, 8], x + w / 2 - 8, y + h - 8, z + 3, 255);
            }
            if self.up_arrow && blink {
                f.image(skin, [40, 8, 16, 8], x + w / 2 - 8, y, z + 3, 255);
            }
        }
    }
}

