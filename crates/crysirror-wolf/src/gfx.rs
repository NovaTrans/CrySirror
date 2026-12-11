// SPDX-License-Identifier: MPL-2.0
//! Assets under the game's `Data` folder, decoded images, mutable canvases,
//! draw lists for the shared layer presenter and glyph masks from the host
//! font service at any size.
use anyhow::{Context, Result};
use crysirror_core::{
    image_processing::RgbaImage,
    path::{Mount, VfsPath},
    service::ClientStorage,
    state::ClientId,
};
use crysirror_image::{
    ImageSurface,
    bitmap::{BitmapRect, BlitOptions, PixelMath, StretchOptions},
};
use crysirror_runtime::layer_presenter::Draw;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

static NEXT_IMAGE: AtomicU32 = AtomicU32::new(1);
pub fn next_image_id() -> u32 {
    NEXT_IMAGE.fetch_add(1, Ordering::Relaxed) & 0x3fff_ffff
}

pub const MAX_FILE: u64 = 64 << 20;

/// A decoded image with a stable resource id.
pub struct Image {
    pub id: u32,
    pub surface: ImageSurface,
    pub pixels: Arc<RgbaImage>,
}
impl Image {
    pub fn new(client: ClientId, surface: ImageSurface) -> Result<Rc<Self>> {
        let pixels = Arc::new(RgbaImage::new(client, [surface.width, surface.height], surface.rgba.clone().into())?);
        Ok(Rc::new(Self { id: next_image_id(), surface, pixels }))
    }
    pub fn width(&self) -> u32 {
        self.surface.width
    }
    pub fn height(&self) -> u32 {
        self.surface.height
    }
}

/// Files of the game, found case-insensitively below the game folder.
pub struct Assets {
    pub client: ClientId,
    pub storage: Arc<dyn ClientStorage>,
    index: RefCell<HashMap<String, HashMap<String, String>>>,
    images: RefCell<HashMap<String, Option<Rc<Image>>>>,
}

impl Assets {
    pub fn new(client: ClientId, storage: Arc<dyn ClientStorage>) -> Self {
        Self { client, storage, index: Default::default(), images: Default::default() }
    }
    fn listing(&self, dir: &str) -> HashMap<String, String> {
        if let Some(l) = self.index.borrow().get(dir) {
            return l.clone();
        }
        let mut map = HashMap::new();
        if let Ok(names) = self.storage.list(Mount::Asset, dir) {
            for n in names {
                let file = n.rsplit('/').next().unwrap_or(&n).to_owned();
                let full = if dir.is_empty() { file.clone() } else { format!("{dir}/{file}") };
                map.insert(file.to_lowercase(), full);
            }
        }
        self.index.borrow_mut().insert(dir.to_owned(), map.clone());
        map
    }
    /// `path` relative to the game folder (`/` or `\` separated).
    pub fn find(&self, path: &str) -> Option<VfsPath> {
        let path = path.replace('\\', "/");
        if path.is_empty() || path.split('/').any(|p| p == "..") {
            return None;
        }
        let mut current = String::new();
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
        for (i, part) in parts.iter().enumerate() {
            let actual = self.listing(&current).get(&part.to_lowercase())?.clone();
            if i + 1 == parts.len() {
                return VfsPath::new(Mount::Asset, &actual).ok();
            }
            current = actual;
        }
        None
    }
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let p = self.find(path).with_context(|| format!("missing {path}"))?;
        let reader = self.storage.open_read(&p)?;
        crysirror_resource::io::read_all(reader.as_ref(), MAX_FILE)
    }
    /// A file under `Data/`.
    pub fn data(&self, path: &str) -> Result<Vec<u8>> {
        self.read(&format!("Data/{path}"))
    }
    /// An image under `Data/` (cached; missing images are logged once).
    pub fn image(&self, path: &str) -> Option<Rc<Image>> {
        if path.is_empty() {
            return None;
        }
        let key = path.to_lowercase().replace('\\', "/");
        if let Some(i) = self.images.borrow().get(&key) {
            return i.clone();
        }
        let loaded = self.data(path).and_then(|b| Ok(crysirror_image::decode_standard(&b)?)).and_then(|s| Image::new(self.client, s));
        let image = match loaded {
            Ok(i) => Some(i),
            Err(e) => {
                log::warn!("WOLF: image {path}: {e:#}");
                None
            }
        };
        let mut cache = self.images.borrow_mut();
        if cache.len() > 512 {
            cache.retain(|_, v| v.as_ref().is_none_or(|i| Rc::strong_count(i) > 1));
        }
        cache.insert(key, image.clone());
        image
    }
    pub fn audio(&self, path: &str) -> Option<VfsPath> {
        self.find(&format!("Data/{path}"))
    }
}

/// A mutable RGBA surface published by version.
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
    pub fn blit(&mut self, src: &ImageSurface, s: [i32; 4], dx: i32, dy: i32) {
        if s[2] <= 0 || s[3] <= 0 {
            return;
        }
        let _ = self.surface.blit(src, BlitOptions { source_rect: BitmapRect::new(s[0], s[1], s[2] as u32, s[3] as u32), destination: [dx, dy], opacity: 255, mode: PixelMath::SourceOver, color_key: None });
        self.version += 1;
    }
    pub fn stretch(&mut self, src: &ImageSurface, s: [i32; 4], d: [i32; 4]) {
        if s[2] <= 0 || s[3] <= 0 || d[2] <= 0 || d[3] <= 0 {
            return;
        }
        let _ = self.surface.stretch_blit(src, StretchOptions { source_rect: BitmapRect::new(s[0], s[1], s[2] as u32, s[3] as u32), destination: BitmapRect::new(d[0], d[1], d[2] as u32, d[3] as u32), opacity: 255, mode: PixelMath::SourceOver, sampling: Default::default(), color_key: None });
        self.version += 1;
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
    /// Color in percent (r, g, b), 100 neutral.
    pub color: Option<[i32; 3]>,
    pub angle: f32,
    pub zoom: [f32; 2],
    /// Pivot relative to the destination rectangle (pixels).
    pub pivot: Option<[f32; 2]>,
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
        if let Some(c) = self.color
            && c != [100; 3]
        {
            let mul = c.map(|c| (c.min(100) as f32 / 100.).max(0.));
            let add = c.map(|c| ((c - 100).max(0) as f32 / 100.).min(1.));
            v.insert("filter".into(), json!({"multiply": mul, "add": add}));
        }
        if self.angle != 0. || self.zoom != [1., 1.] {
            let [px, py] = self.pivot.unwrap_or([rect[2] as f32 / 2., rect[3] as f32 / 2.]);
            v.insert("transform".into(), json!({"rotate": self.angle, "scale_x": self.zoom[0], "scale_y": self.zoom[1], "pivot_x": px, "pivot_y": py}));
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
    pub fn draw(&mut self, src: Src<'_>, s: [i32; 4], dst: [i32; 4], z: i32, opacity: u8, style: Option<&Style>) {
        let id = self.draws.len() as i32 + 1;
        self.draw_ordered(src, s, dst, [z, id], opacity, style);
    }

    /// A draw with an explicit (band, key) order.
    pub fn draw_ordered(&mut self, src: Src<'_>, s: [i32; 4], dst: [i32; 4], order: [i32; 2], opacity: u8, style: Option<&Style>) {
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
        self.draws.push(Draw { extra: Vec::new(), id, bitmap, version, pixels, rect: dst, uv, order, opacity, style: style.and_then(|s| s.json(dst)) });
    }
}

/// A glyph's coverage mask and advance.
pub struct GlyphMask {
    pub w: i32,
    pub h: i32,
    pub advance: i32,
    pub bits: Vec<u8>,
}

/// Glyph masks per (character, size) through the host font service.
pub struct Glyphs {
    pub font: String,
    masks: HashMap<(char, u32), Rc<GlyphMask>>,
    pending: HashMap<(char, u32), crysirror_core::image_processing::ImageJob>,
    failed: std::collections::HashSet<(char, u32)>,
}

/// Half-width characters advance half the size.
pub fn char_advance(c: char, size: u32) -> i32 {
    let u = c as u32;
    let half = u < 0x80 || (0xff61..=0xff9f).contains(&u);
    if half { size.div_ceil(2) as i32 } else { size as i32 }
}

impl Glyphs {
    pub fn new(font: String) -> Self {
        Self { font, masks: HashMap::new(), pending: HashMap::new(), failed: Default::default() }
    }
    pub fn pending(&self) -> bool {
        !self.pending.is_empty()
    }
    pub fn poll(&mut self) -> bool {
        use crysirror_core::image_processing::ImageProcessState;
        let mut changed = false;
        let mut done = Vec::new();
        for (&k, job) in self.pending.iter_mut() {
            match job.poll() {
                Ok(ImageProcessState::Pending) => {}
                Ok(ImageProcessState::Ready(img)) => {
                    let [w, h] = img.size();
                    let bits: Vec<u8> = img.rgba().chunks_exact(4).map(|p| p[3]).collect();
                    self.masks.insert(k, Rc::new(GlyphMask { w: w as i32, h: h as i32, advance: char_advance(k.0, k.1), bits }));
                    done.push(k);
                    changed = true;
                }
                other => {
                    if self.failed.len() < 4 {
                        log::warn!("WOLF glyph {:?} size {}: {:?}", k.0, k.1, other.err());
                    }
                    self.failed.insert(k);
                    done.push(k);
                    changed = true;
                }
            }
        }
        for k in done {
            self.pending.remove(&k);
        }
        changed
    }
    pub fn get(&mut self, c: char, size: u32, meta: Option<&Arc<dyn crysirror_core::service::ImageMetadata>>, fonts: Option<&Arc<dyn crysirror_core::service::FontLibrary>>) -> Option<Rc<GlyphMask>> {
        let k = (c, size.clamp(4, 128));
        if let Some(m) = self.masks.get(&k) {
            return Some(m.clone());
        }
        if self.failed.contains(&k) || self.pending.contains_key(&k) {
            return None;
        }
        let (Some(meta), Some(fonts)) = (meta, fonts) else { return None };
        let glyph_id = match fonts.glyph_id(&self.font, c) {
            Ok(id) => id,
            Err(e) => {
                if self.failed.len() < 4 {
                    log::warn!("WOLF glyph {c:?} in {}: {e}", self.font);
                }
                self.failed.insert(k);
                return None;
            }
        };
        let s = k.1;
        let spec = crysirror_core::image_processing::GlyphImageSpec {
            font: self.font.clone(),
            size: s as u16,
            canvas: [s + s / 4 + 2, s + s / 4],
            glyphs: vec![crysirror_core::service::Glyph { glyph_id, x_26_6: 64, y_26_6: (s as i32 * 7 / 8) * 64, advance_26_6: 0 }],
        };
        match meta.begin_glyph_image(spec) {
            Ok(job) => {
                self.pending.insert(k, job);
            }
            Err(e) => {
                log::warn!("WOLF glyph {c:?}: {e}");
                self.failed.insert(k);
            }
        }
        None
    }
    pub fn is_failed(&self, c: char, size: u32) -> bool {
        self.failed.contains(&(c, size.clamp(4, 128)))
    }
}

/// Draws a glyph mask in `rgb` at (x, y) with source-over coverage.
pub fn put_glyph(dst: &mut Canvas, m: &GlyphMask, x: i32, y: i32, rgb: [u8; 3]) {
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    for gy in 0..m.h {
        for gx in 0..m.w {
            let a = m.bits[(gy * m.w + gx) as usize];
            let (px, py) = (x + gx, y + gy);
            if a == 0 || px < 0 || py < 0 || px >= dw || py >= dh {
                continue;
            }
            let i = ((py * dw + px) * 4) as usize;
            let d = &mut dst.surface.rgba[i..i + 4];
            let sa = u32::from(a);
            let da = u32::from(d[3]);
            let oa = sa + da * (255 - sa) / 255;
            if oa == 0 {
                continue;
            }
            for k in 0..3 {
                d[k] = ((u32::from(rgb[k]) * sa + u32::from(d[k]) * da * (255 - sa) / 255) / oa) as u8;
            }
            d[3] = oa as u8;
        }
    }
    dst.version += 1;
}
