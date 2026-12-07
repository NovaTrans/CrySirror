// SPDX-License-Identifier: MPL-2.0
//! Worker side: the Boa context running the game's scripts and the native
//! `__cs(op, ...)` entry the browser layer (`shim/*.js`) calls for files,
//! images, canvas raster, text, storage, audio and frame submission.
use crate::canvas::{Canvas, Composite, parse_color};
use crate::{Event, Profile};
use anyhow::{Context as _, Result, anyhow, bail};
use boa_engine::object::builtins::{JsArray, JsArrayBuffer};
use boa_engine::{Context, JsError, JsNativeError, JsObject, JsResult, JsValue, NativeFunction, Source, js_string};
use crysirror_core::{
    image_processing::{GlyphImageSpec, ImageProcessState, ImageResource},
    path::{Mount, VfsPath},
    service::{ClientStorage, FontLibrary, Glyph, ImageMetadata, TextMeasurement},
    state::ClientId,
};
use crysirror_image::ImageSurface;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, SyncSender},
};

pub const MAX_FILE: u64 = 256 << 20;

/// One JS-visible drawable record of a frame.
#[derive(Clone, Debug)]
pub struct DrawRec {
    pub kind: u8,
    pub id: u32,
    pub src: [f32; 4],
    pub m: [f32; 6],
    pub alpha: f32,
    pub blend: u8,
    pub tint: u32,
    pub filter: i32,
    pub clip: Option<[f32; 4]>,
    /// The source rectangle repeats the whole image (tiling sprites).
    pub repeat: bool,
}
pub const REC: usize = 21;

pub struct Input {
    pub down: u64,
    pub pressed: u64,
    pub pointer: [i32; 2],
}

pub struct Bridge {
    pub client: ClientId,
    pub storage: Arc<dyn ClientStorage>,
    pub meta: Option<Arc<dyn ImageMetadata>>,
    pub measure: Option<Arc<dyn TextMeasurement>>,
    pub fonts: Option<Arc<dyn FontLibrary>>,
    pub events: SyncSender<Event>,
    pub input: Receiver<Input>,
    pub cancelled: Arc<AtomicBool>,
    pub root: String,
    pub canvases: HashMap<u32, Canvas>,
    pub images: HashMap<u32, Arc<ImageSurface>>,
    pub audio: HashMap<u32, Arc<[u8]>>,
    pub next_id: u32,
    pub frame: u64,
    pub last_input: Input,
    pub glyph_cache: HashMap<(String, u32, char), Arc<(Vec<u8>, usize, usize, f32, f32)>>,
    pub font_alias: HashMap<String, String>,
    pub profile: Profile,
}

thread_local! {
    static BRIDGE: RefCell<Option<Bridge>> = const { RefCell::new(None) };
}
pub fn with<R>(f: impl FnOnce(&mut Bridge) -> Result<R>) -> Result<R> {
    BRIDGE.with(|b| {
        let mut slot = b.borrow_mut();
        let br = slot.as_mut().ok_or_else(|| anyhow!("browser bridge not installed"))?;
        f(br)
    })
}

impl Bridge {
    fn alloc(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }
    fn path(&self, url: &str) -> Result<VfsPath> {
        let mut u = url.split(['?', '#']).next().unwrap_or("").replace('\\', "/");
        if let Some(rest) = u.strip_prefix("./") {
            u = rest.to_owned();
        }
        let u = percent_decode(&u);
        let rel = if self.root.is_empty() { u } else { format!("{}/{}", self.root, u) };
        Ok(VfsPath::new(Mount::Asset, &rel)?)
    }
    pub fn read(&self, url: &str) -> Result<Vec<u8>> {
        let p = self.path(url)?;
        let r = self.storage.open_read(&p).with_context(|| format!("missing {url}"))?;
        crysirror_resource::io::read_all(r.as_ref(), MAX_FILE)
    }
    fn exists(&self, url: &str) -> bool {
        self.path(url).is_ok_and(|p| self.storage.exists(&p))
    }
    pub fn exchange(&mut self, ev: Event) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            bail!("session closed");
        }
        self.events.send(ev).map_err(|_| anyhow!("session closed"))?;
        Ok(())
    }
    fn alias(&mut self, family: &str) -> String {
        if let Some(a) = self.font_alias.get(family) {
            return a.clone();
        }
        let mut alias = "default".to_owned();
        if let Some(f) = &self.fonts {
            for name in family.split(',').map(|s| s.trim().trim_matches(['"', '\''])) {
                if let Ok(Some(a)) = f.resolve_alias(name) {
                    alias = a;
                    break;
                }
            }
        }
        self.font_alias.insert(family.to_owned(), alias.clone());
        alias
    }
    /// Coverage of one character: (alpha, w, h, left, advance) at `size` px.
    fn glyph(&mut self, family: &str, size: u32, c: char) -> Result<Arc<(Vec<u8>, usize, usize, f32, f32)>> {
        let alias = self.alias(family);
        let key = (alias.clone(), size, c);
        if let Some(g) = self.glyph_cache.get(&key) {
            return Ok(g.clone());
        }
        let measure = self.measure.clone().context("host text measurement")?;
        let advance = measure.measure_simple(&alias, size as f32, &c.to_string())?.advance;
        let w = (advance.ceil() as usize + size as usize / 2 + 4).max(2);
        let h = (size as usize * 3 / 2 + 4).max(2);
        let fonts = self.fonts.clone().context("host fonts")?;
        let glyph_id = fonts.glyph_id(&alias, c).unwrap_or(0);
        let mut out = (vec![0u8; w * h], w, h, -2f32, advance);
        if glyph_id != 0 && !c.is_whitespace() {
            let meta = self.meta.clone().context("host glyph rasterizer")?;
            let mut job = meta.begin_glyph_image(GlyphImageSpec { font: alias.clone(), size: size.min(512) as u16, canvas: [w as u32, h as u32], glyphs: vec![Glyph { glyph_id, x_26_6: 2 * 64, y_26_6: (size as i32 + 2) * 64, advance_26_6: 0 }] })?;
            let image = loop {
                if self.cancelled.load(Ordering::Acquire) {
                    bail!("session closed");
                }
                match job.poll()? {
                    ImageProcessState::Ready(i) => break i,
                    ImageProcessState::Failed(e) => bail!("{e}"),
                    ImageProcessState::Pending => std::thread::sleep(std::time::Duration::from_micros(200)),
                }
            };
            out.0 = image.rgba().chunks_exact(4).map(|p| p[3]).collect();
        }
        let g = Arc::new(out);
        if self.glyph_cache.len() > 8192 {
            self.glyph_cache.clear();
        }
        self.glyph_cache.insert(key, g.clone());
        Ok(g)
    }
    fn measure_text(&mut self, family: &str, size: u32, text: &str) -> Result<f32> {
        let alias = self.alias(family);
        let m = self.measure.clone().context("host text measurement")?;
        Ok(m.measure_simple(&alias, size as f32, text)?.advance)
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn num(a: &[JsValue], i: usize) -> f64 {
    a.get(i).and_then(|v| v.as_number()).unwrap_or(0.)
}
fn s(a: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    match a.get(i) {
        Some(v) if !v.is_undefined() && !v.is_null() => Ok(v.to_string(ctx)?.to_std_string_escaped()),
        _ => Ok(String::new()),
    }
}
fn bytes_arg(a: &[JsValue], i: usize) -> Option<Vec<u8>> {
    let obj = a.get(i)?.as_object()?.clone();
    let buf = JsArrayBuffer::from_object(obj).ok()?;
    buf.data().map(|d| d.to_vec())
}
fn err(e: anyhow::Error) -> JsError {
    JsNativeError::error().with_message(format!("{e:#}")).into()
}
fn clip_arg(a: &[JsValue], i: usize) -> Option<[f64; 4]> {
    let w = num(a, i + 2);
    (a.len() > i + 3 && w >= 0. && a.get(i).is_some_and(|v| v.is_number())).then(|| [num(a, i), num(a, i + 1), w, num(a, i + 3)])
}

fn image_surface(b: &Bridge, kind: f64, id: u32) -> Option<ImageSurface> {
    if kind == 0. { b.canvases.get(&id).map(|c| c.surface.clone()) } else { b.images.get(&id).map(|i| (**i).clone()) }
}

/// Text with fill or outline at the alphabetic baseline.
#[allow(clippy::too_many_arguments)]
fn draw_text(b: &mut Bridge, id: u32, text: &str, x: f64, y: f64, family: &str, size: u32, color: [u8; 4], alpha: f64, align: &str, baseline: &str, max_width: f64, stroke: f64) -> Result<()> {
    let mut width = 0f32;
    let mut glyphs = Vec::new();
    for c in text.chars() {
        let g = b.glyph(family, size, c)?;
        width += g.4;
        glyphs.push(g);
    }
    let scale = if max_width > 0. && f64::from(width) > max_width { (max_width / f64::from(width)) as f32 } else { 1. };
    let total = width * scale;
    let mut pen = match align {
        "center" => x as f32 - total / 2.,
        "right" | "end" => x as f32 - total,
        _ => x as f32,
    };
    let base_y = match baseline {
        "top" | "hanging" => y as f32 + size as f32 * 0.8,
        "middle" => y as f32 + size as f32 * 0.35,
        "bottom" | "ideographic" => y as f32 - size as f32 * 0.2,
        _ => y as f32,
    };
    let Some(canvas) = b.canvases.get_mut(&id) else { return Ok(()) };
    for g in glyphs {
        let (mask, w, h, left, adv) = (&g.0, g.1, g.2, g.3, g.4);
        let gx = (pen + left).round() as i32;
        let gy = (base_y - size as f32 - 2.).round() as i32;
        if stroke > 0. {
            let r = (stroke / 2.).ceil().clamp(1., 32.) as usize;
            let outline = crysirror_text::glyph_coverage::disk_outline(mask, w, h, r as u8)?;
            canvas.blend_mask(&outline.pixels, outline.size[0], outline.size[1], gx - r as i32, gy - r as i32, color, alpha, None);
        } else {
            canvas.blend_mask(mask, w, h, gx, gy, color, alpha, None);
        }
        pen += adv * scale;
    }
    Ok(())
}

fn dispatch(op: &str, a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = |i: usize| num(a, i) as u32;
    match op {
        "log" => {
            let m = s(a, 1, ctx)?;
            match num(a, 0) as i32 {
                2 => log::warn!("{m}"),
                3 => log::error!("{m}"),
                _ => log::info!("{m}"),
            }
            Ok(JsValue::undefined())
        }
        "read" => {
            let url = s(a, 0, ctx)?;
            let text = s(a, 1, ctx)? == "text";
            let r = with(|b| Ok(b.read(&url).ok()));
            match r.map_err(err)? {
                None => Ok(JsValue::null()),
                Some(bytes) if text => Ok(js_string!(String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).as_ref()).into()),
                Some(bytes) => Ok(JsArrayBuffer::from_byte_block(bytes, ctx)?.into()),
            }
        }
        "exists" => {
            let url = s(a, 0, ctx)?;
            Ok(with(|b| Ok(b.exists(&url))).map_err(err)?.into())
        }
        "image" => {
            // Path or ArrayBuffer; returns [id, w, h] or null.
            let bytes = match bytes_arg(a, 0) {
                Some(b) => Some(b),
                None => {
                    let url = s(a, 0, ctx)?;
                    with(|b| Ok(b.read(&url).ok())).map_err(err)?
                }
            };
            let Some(bytes) = bytes else { return Ok(JsValue::null()) };
            let Ok(surface) = crysirror_image::decode_standard(&bytes) else { return Ok(JsValue::null()) };
            let (w, h) = (surface.width, surface.height);
            let i = with(|b| {
                let i = b.alloc();
                b.images.insert(i, Arc::new(surface));
                Ok(i)
            })
            .map_err(err)?;
            Ok(JsArray::from_iter([JsValue::from(i), JsValue::from(w), JsValue::from(h)], ctx).into())
        }
        "free" => {
            let (kind, i) = (num(a, 0), id(1));
            with(|b| {
                if kind == 0. {
                    b.canvases.remove(&i);
                } else if kind == 1. {
                    b.images.remove(&i);
                } else {
                    b.audio.remove(&i);
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "canvas" => {
            let (w, h) = (num(a, 0).clamp(0., 8192.) as u32, num(a, 1).clamp(0., 8192.) as u32);
            let i = with(|b| {
                let i = b.alloc();
                b.canvases.insert(i, Canvas::new(w, h));
                Ok(i)
            })
            .map_err(err)?;
            Ok(i.into())
        }
        "resize" => {
            let (i, w, h) = (id(0), num(a, 1).clamp(0., 8192.) as u32, num(a, 2).clamp(0., 8192.) as u32);
            with(|b| {
                if let Some(c) = b.canvases.get_mut(&i) {
                    c.resize(w, h);
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "version" => Ok(with(|b| Ok(b.canvases.get(&id(0)).map_or(0., |c| c.version as f64))).map_err(err)?.into()),
        "clear" => {
            let i = id(0);
            with(|b| {
                if let Some(c) = b.canvases.get_mut(&i) {
                    c.clear(num(a, 1), num(a, 2), num(a, 3), num(a, 4));
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "fill" => {
            // (id, x, y, w, h, color, alpha, op, [clip...])
            let i = id(0);
            let color = parse_color(&s(a, 5, ctx)?);
            let op = Composite::parse(&s(a, 7, ctx)?);
            let clip = clip_arg(a, 8);
            with(|b| {
                if let Some(c) = b.canvases.get_mut(&i) {
                    c.fill_rect(num(a, 1), num(a, 2), num(a, 3), num(a, 4), color, None, num(a, 6), op, clip);
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "grad" => {
            // (id, x, y, w, h, x0, y0, x1, y1, [t, color, ...], alpha, op)
            let i = id(0);
            let stops_obj = a.get(9).and_then(|v| v.as_object()).cloned();
            let mut stops = Vec::new();
            if let Some(o) = stops_obj {
                let arr = JsArray::from_object(o)?;
                let n = arr.length(ctx)?;
                let mut k = 0;
                while k + 1 < n {
                    let t = arr.get(k, ctx)?.to_number(ctx)?;
                    let c = arr.get(k + 1, ctx)?.to_string(ctx)?.to_std_string_escaped();
                    stops.push((t, parse_color(&c)));
                    k += 2;
                }
            }
            let g = (num(a, 5), num(a, 6), num(a, 7), num(a, 8), stops);
            let op = Composite::parse(&s(a, 11, ctx)?);
            with(|b| {
                if let Some(c) = b.canvases.get_mut(&i) {
                    c.fill_rect(num(a, 1), num(a, 2), num(a, 3), num(a, 4), [0; 4], Some(&g), num(a, 10), op, None);
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "circle" => {
            let i = id(0);
            let color = parse_color(&s(a, 4, ctx)?);
            with(|b| {
                if let Some(c) = b.canvases.get_mut(&i) {
                    c.fill_circle(num(a, 1), num(a, 2), num(a, 3), color, num(a, 5));
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "draw" => {
            // (dst, srcKind, srcId, sx, sy, sw, sh, dx, dy, dw, dh, alpha, op, smooth, [clip])
            let dst = id(0);
            let op = Composite::parse(&s(a, 12, ctx)?);
            let smooth = a.get(13).is_some_and(|v| v.to_boolean());
            let clip = clip_arg(a, 14);
            with(|b| {
                let Some(src) = image_surface(b, num(a, 1), id(2)) else { return Ok(()) };
                if let Some(c) = b.canvases.get_mut(&dst) {
                    c.draw_image(&src, [num(a, 3), num(a, 4), num(a, 5), num(a, 6)], [num(a, 7), num(a, 8), num(a, 9), num(a, 10)], num(a, 11), op, clip, smooth);
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "text" => {
            // (id, text, x, y, family, size, color, alpha, align, baseline, maxWidth, strokeWidth)
            let i = id(0);
            let text = s(a, 1, ctx)?;
            let family = s(a, 4, ctx)?;
            let color = parse_color(&s(a, 6, ctx)?);
            let align = s(a, 8, ctx)?;
            let baseline = s(a, 9, ctx)?;
            let size = num(a, 5).clamp(1., 512.) as u32;
            with(|b| draw_text(b, i, &text, num(a, 2), num(a, 3), &family, size, color, num(a, 7), &align, &baseline, num(a, 10), num(a, 11))).map_err(err)?;
            Ok(JsValue::undefined())
        }
        "measure" => {
            let family = s(a, 0, ctx)?;
            let size = num(a, 1).clamp(1., 512.) as u32;
            let text = s(a, 2, ctx)?;
            let w = with(|b| b.measure_text(&family, size, &text)).unwrap_or(text.chars().count() as f32 * size as f32 * 0.6);
            Ok(f64::from(w).into())
        }
        "getPixels" => {
            let i = id(0);
            let (x, y, w, h) = (num(a, 1) as i32, num(a, 2) as i32, num(a, 3).clamp(0., 8192.) as u32, num(a, 4).clamp(0., 8192.) as u32);
            let data = with(|b| Ok(b.canvases.get(&i).map(|c| c.get_pixels(x, y, w, h)).unwrap_or_else(|| vec![0; (w * h * 4) as usize]))).map_err(err)?;
            Ok(JsArrayBuffer::from_byte_block(data, ctx)?.into())
        }
        "putPixels" => {
            let i = id(0);
            let data = bytes_arg(a, 5).unwrap_or_default();
            with(|b| {
                if let Some(c) = b.canvases.get_mut(&i) {
                    c.put_pixels(num(a, 1) as i32, num(a, 2) as i32, num(a, 3) as u32, num(a, 4) as u32, &data);
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "tiles" => {
            // (dst, w, h, [kind, id, u, v, x, y, w, h, alpha(0..1), ...]): a tile layer
            // composed into one canvas.
            let dst = id(0);
            let (w, h) = (num(a, 1).clamp(1., 8192.) as u32, num(a, 2).clamp(1., 8192.) as u32);
            let Some(obj) = a.get(3).and_then(|v| v.as_object()).cloned() else { return Ok(JsValue::undefined()) };
            let arr = JsArray::from_object(obj)?;
            let n = arr.length(ctx)? as usize;
            let mut v = Vec::with_capacity(n);
            for k in 0..n {
                v.push(arr.get(k as u64, ctx)?.to_number(ctx)?);
            }
            with(|b| {
                let mut srcs: HashMap<(u8, u32), ImageSurface> = HashMap::new();
                for r in v.chunks_exact(9) {
                    let key = (r[0] as u8, r[1] as u32);
                    if r[0] < 2. && !srcs.contains_key(&key)
                        && let Some(s) = image_surface(b, r[0], r[1] as u32)
                    {
                        srcs.insert(key, s);
                    }
                }
                let c = b.canvases.entry(dst).or_insert_with(|| Canvas::new(w, h));
                if c.surface.width != w || c.surface.height != h {
                    c.resize(w, h);
                } else {
                    c.clear(0., 0., f64::from(w), f64::from(h));
                }
                for r in v.chunks_exact(9) {
                    if r[0] >= 2. {
                        c.fill_rect(r[4], r[5], r[6], r[7], [0, 0, 0, 255], None, r[8], Composite::SourceOver, None);
                        continue;
                    }
                    if let Some(src) = srcs.get(&(r[0] as u8, r[1] as u32)) {
                        c.draw_image(src, [r[2], r[3], r[6], r[7]], [r[4], r[5], r[6], r[7]], r[8], Composite::SourceOver, None, false);
                    }
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "hue" => {
            let i = id(0);
            let deg = num(a, 1) as i32;
            with(|b| {
                if let Some(c) = b.canvases.get_mut(&i) {
                    crysirror_image::integer_color::rotate_hue_degrees(&mut c.surface, deg);
                    c.version += 1;
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "blur" => {
            let i = id(0);
            with(|b| {
                if let Some(c) = b.canvases.get_mut(&i) {
                    box_blur(&mut c.surface, 2);
                    c.version += 1;
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "frame" | "snapshot" => {
            let draws = parse_draws(a, ctx)?;
            let filters = parse_filters(a.get(1), ctx)?;
            let (w, h) = (num(a, 2).max(1.) as u32, num(a, 3).max(1.) as u32);
            if op == "snapshot" {
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                let frame = with(|b| crate::build_frame(b, draws, filters, [w, h])).map_err(err)?;
                with(|b| b.exchange(Event::Snapshot(frame, tx))).map_err(err)?;
                let image: Arc<dyn ImageResource> = rx.recv().map_err(|_| err(anyhow!("snapshot dropped")))?;
                let [iw, ih] = image.size();
                let surface = ImageSurface { width: iw, height: ih, rgba: image.rgba().to_vec() };
                let i = with(|b| {
                    let i = b.alloc();
                    let mut c = Canvas::new(iw, ih);
                    c.surface = surface;
                    b.canvases.insert(i, c);
                    Ok(i)
                })
                .map_err(err)?;
                return Ok(i.into());
            }
            let frame = with(|b| crate::build_frame(b, draws, filters, [w, h])).map_err(err)?;
            with(|b| {
                b.exchange(Event::Frame(frame))?;
                let input = b.input.recv().map_err(|_| anyhow!("session closed"))?;
                b.frame += 1;
                b.last_input = input;
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "tick" => {
            // A frame without rendering (loading screens).
            with(|b| {
                b.exchange(Event::Tick)?;
                let input = b.input.recv().map_err(|_| anyhow!("session closed"))?;
                b.frame += 1;
                b.last_input = input;
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "input" => {
            let (down, pressed, p) = with(|b| Ok((b.last_input.down, b.last_input.pressed, b.last_input.pointer))).map_err(err)?;
            Ok(JsArray::from_iter([JsValue::from((down & 0xffff_ffff) as f64), JsValue::from((down >> 32) as f64), JsValue::from((pressed & 0xffff_ffff) as f64), JsValue::from((pressed >> 32) as f64), JsValue::from(p[0]), JsValue::from(p[1])], ctx).into())
        }
        "frameCount" => Ok(with(|b| Ok(b.frame as f64)).map_err(err)?.into()),
        "storageGet" | "storageSet" | "storageRemove" | "storageExists" => {
            let key = s(a, 0, ctx)?;
            let safe: String = key.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect();
            let path = VfsPath::new(Mount::Save, &format!("{safe}.rpgsave")).map_err(|e| err(e.into()))?;
            match op {
                "storageGet" => {
                    let r = with(|b| Ok(b.storage.read(&path).ok())).map_err(err)?;
                    Ok(r.map_or(JsValue::null(), |v| js_string!(String::from_utf8_lossy(&v).as_ref()).into()))
                }
                "storageSet" => {
                    let v = s(a, 1, ctx)?;
                    with(|b| Ok(b.storage.write_atomic(&path, v.as_bytes())?)).map_err(err)?;
                    Ok(JsValue::undefined())
                }
                "storageExists" => Ok(with(|b| Ok(b.storage.exists(&path))).map_err(err)?.into()),
                _ => {
                    let _ = with(|b| Ok(b.storage.remove(&path)?));
                    Ok(JsValue::undefined())
                }
            }
        }
        "audioRegister" => {
            let bytes = bytes_arg(a, 0).unwrap_or_default();
            let info = crate::audio::probe(&bytes);
            let i = with(|b| {
                let i = b.alloc();
                b.audio.insert(i, bytes.into());
                Ok(i)
            })
            .map_err(err)?;
            Ok(JsArray::from_iter([JsValue::from(i), JsValue::from(info.0), JsValue::from(info.1 as f64)], ctx).into())
        }
        "audio" => {
            let cmd = s(a, 0, ctx)?;
            let action = match cmd.as_str() {
                "play" => {
                    let buffer = with(|b| Ok(b.audio.get(&id(2)).cloned())).map_err(err)?;
                    let Some(bytes) = buffer else { return Ok(JsValue::undefined()) };
                    crate::audio::Action::Play { channel: id(1), bytes, looping: a.get(3).is_some_and(|v| v.to_boolean()), loop_start: num(a, 4), loop_end: num(a, 5), rate: num(a, 6) as f32, gain: num(a, 7) as f32, pan: num(a, 8) as f32, offset: num(a, 9), bus: num(a, 10) as u8 }
                }
                "gain" => crate::audio::Action::Gain { channel: id(1), gain: num(a, 2) as f32, fade: num(a, 3) as f32 },
                "stop" => crate::audio::Action::Stop { channel: id(1) },
                _ => return Ok(JsValue::undefined()),
            };
            with(|b| b.exchange(Event::Audio(action))).map_err(err)?;
            Ok(JsValue::undefined())
        }
        "profile" => Ok(js_string!(with(|b| Ok(b.profile.name())).map_err(err)?).into()),
        _ => Err(JsNativeError::typ().with_message(format!("unknown native op {op}")).into()),
    }
}

fn box_blur(s: &mut ImageSurface, r: i32) {
    let (w, h) = (s.width as i32, s.height as i32);
    let src = s.rgba.clone();
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0u32; 4];
            let mut n = 0;
            for dy in -r..=r {
                for dx in -r..=r {
                    let (px, py) = (x + dx, y + dy);
                    if px < 0 || py < 0 || px >= w || py >= h {
                        continue;
                    }
                    let i = ((py * w + px) * 4) as usize;
                    for k in 0..4 {
                        acc[k] += u32::from(src[i + k]);
                    }
                    n += 1;
                }
            }
            let i = ((y * w + x) * 4) as usize;
            for k in 0..4 {
                s.rgba[i + k] = (acc[k] / n.max(1)) as u8;
            }
        }
    }
}

fn parse_draws(a: &[JsValue], ctx: &mut Context) -> JsResult<Vec<DrawRec>> {
    let Some(obj) = a.first().and_then(|v| v.as_object()).cloned() else { return Ok(Vec::new()) };
    let arr = JsArray::from_object(obj)?;
    let n = arr.length(ctx)? as usize;
    let mut v = Vec::with_capacity(n);
    for k in 0..n {
        v.push(arr.get(k as u64, ctx)?.to_number(ctx)?);
    }
    let mut out = Vec::with_capacity(n / REC);
    for r in v.chunks_exact(REC) {
        let f = |i: usize| r[i] as f32;
        out.push(DrawRec {
            kind: r[0] as u8,
            id: r[1] as u32,
            src: [f(2), f(3), f(4), f(5)],
            m: [f(6), f(7), f(8), f(9), f(10), f(11)],
            alpha: f(12),
            blend: r[13] as u8,
            tint: r[14] as u32,
            filter: r[15] as i32,
            clip: (r[18] >= 0.).then(|| [f(16), f(17), f(18), f(19)]),
            repeat: r[20] == 1.,
        });
    }
    Ok(out)
}
fn parse_filters(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<Vec<[f32; 8]>> {
    let Some(obj) = v.and_then(|v| v.as_object()).cloned() else { return Ok(Vec::new()) };
    let arr = JsArray::from_object(obj)?;
    let n = arr.length(ctx)? as usize;
    let mut flat = Vec::with_capacity(n);
    for k in 0..n {
        flat.push(arr.get(k as u64, ctx)?.to_number(ctx)? as f32);
    }
    Ok(flat.chunks_exact(8).map(|c| c.try_into().unwrap()).collect())
}

/// Builds the browser globals and runs the game's scripts. Returns when the
/// game ends (`window.close`) or fails.
pub fn run(bridge: Bridge, entry: Vec<(String, String)>) -> Result<()> {
    BRIDGE.with(|b| *b.borrow_mut() = Some(bridge));
    let mut ctx = Context::default();
    ctx.runtime_limits_mut().set_recursion_limit(4096);
    ctx.runtime_limits_mut().set_stack_size_limit(1 << 16);
    let f = NativeFunction::from_fn_ptr(|_, args, ctx| {
        let op = args.first().map(|v| v.to_string(ctx)).transpose()?.map(|s| s.to_std_string_escaped()).unwrap_or_default();
        dispatch(&op, &args[1.min(args.len())..], ctx)
    });
    ctx.register_global_builtin_callable(js_string!("__cs"), 1, f).map_err(|e| anyhow!("{e}"))?;
    let profile = with(|b| Ok(b.profile))?;
    let mut shims: Vec<(&str, &str)> = vec![("browser.js", include_str!("shim/browser.js")), ("pixi.js", include_str!("shim/pixi.js")), ("audio.js", include_str!("shim/audio.js"))];
    if profile == Profile::Mz {
        shims.push(("pixi5.js", include_str!("shim/pixi5.js")));
    }
    // Development: load edited shims without rebuilding the player.
    let dev = std::env::var_os("CRYSIRROR_RMMV_SHIM_DIR").map(std::path::PathBuf::from);
    for (name, src) in shims {
        let text = match &dev {
            Some(d) => std::fs::read_to_string(d.join(name)).with_context(|| format!("shim {name}"))?,
            None => src.to_owned(),
        };
        eval(&mut ctx, name, &text)?;
    }
    // index.html scripts, in order; core libraries are provided by the shim.
    for (name, src) in entry {
        let quoted = serde_json::to_string(&name)?;
        eval(&mut ctx, "page", &format!("__registerScript({quoted});"))?;
        eval(&mut ctx, &name, &src)?;
        let base = name.rsplit('/').next().unwrap_or(&name).to_ascii_lowercase();
        if base == "rpg_core.js" {
            let text = match &dev {
                Some(d) => std::fs::read_to_string(d.join("mv_core.js"))?,
                None => include_str!("shim/mv_core.js").to_owned(),
            };
            eval(&mut ctx, "mv_core.js", &text)?;
        }
    }
    eval(&mut ctx, "start", "__crysirror_start();")?;
    // The event loop: timers and animation frames.
    loop {
        let r = ctx.eval(Source::from_bytes("__crysirror_loop();"));
        if let Err(e) = r {
            let msg = describe(&e, &mut ctx);
            if msg.contains("session closed") {
                return Ok(());
            }
            bail!("script error: {msg}");
        }
        let _ = ctx.run_jobs();
        if with(|b| Ok(b.cancelled.load(Ordering::Acquire)))? {
            return Ok(());
        }
    }
}

pub fn eval(ctx: &mut Context, name: &str, src: &str) -> Result<JsValue> {
    let r = ctx.eval(Source::from_bytes(src));
    let _ = ctx.run_jobs();
    r.map_err(|e| anyhow!("{name}: {}", describe(&e, ctx)))
}

fn describe(e: &JsError, ctx: &mut Context) -> String {
    let v = e.to_opaque(ctx);
    if let Some(o) = v.as_object() {
        let msg = o.get(js_string!("message"), ctx).ok().map(|m| m.display().to_string()).unwrap_or_default();
        let stack = o.get(js_string!("stack"), ctx).ok().filter(|s| !s.is_undefined()).map(|s| s.display().to_string()).unwrap_or_default();
        if !msg.is_empty() {
            return format!("{msg} {stack}");
        }
    }
    v.display().to_string()
}

/// For scripts calling back into JS from natives (not needed yet).
pub fn _call(ctx: &mut Context, f: &JsObject, args: &[JsValue]) -> JsResult<JsValue> {
    f.call(&JsValue::undefined(), args, ctx)
}
