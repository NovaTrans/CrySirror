// SPDX-License-Identifier: MPL-2.0
//! Worker side: the Boa context running the game's scripts and the native
//! `__cs(op, ...)` entry the browser layer (`shim/*.js`) calls for files,
//! images, canvas raster, text, storage, audio and frame submission.
use crysirror_image::canvas2d::{Canvas2d, Source};
use crate::{Event, Profile};
use anyhow::{Context as _, Result, anyhow, bail};
use boa_engine::object::builtins::{JsArray, JsArrayBuffer};
use boa_engine::{Context, JsError, JsNativeError, JsObject, JsResult, JsValue, NativeFunction, Source as JsSource, js_string};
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
    pub clip: Option<[f32; 4]>,
    /// The source rectangle repeats the whole image (tiling sprites).
    pub repeat: bool,
    /// Stable layer key of this record.
    pub key: u32,
    /// Key of the record owning the destination target, if not the screen.
    pub output: Option<u32>,
    /// Index of this frame's program presenting a target (kind 3).
    pub program: Option<usize>,
}
pub const REC: usize = 25;
/// A filter program of the frame: GLSL source and std140 parameter words.
pub struct ProgramRec {
    pub glsl: String,
    pub params: Vec<u32>,
}

pub struct Input {
    pub down: u64,
    pub pressed: u64,
    pub pointer: [i32; 2],
}

/// A decoded image: straight pixels for presentation and the premultiplied
/// draw source.
pub struct Img {
    pub surface: Arc<ImageSurface>,
    pub source: Source,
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
    pub canvases: HashMap<u32, Canvas2d>,
    pub images: HashMap<u32, Img>,
    pub audio: HashMap<u32, Arc<[u8]>>,
    pub next_id: u32,
    pub frame: u64,
    pub last_input: Input,
    pub glyph_cache: HashMap<(String, u32, char), Arc<(Vec<u8>, usize, usize, f32, f32)>>,
    pub font_alias: HashMap<String, String>,
    pub profile: Profile,
    pub fs: crate::fs::Overlay,
    /// The project's screen size in pixels.
    pub screen: [u32; 2],
    /// MZ's Effekseer context.
    pub efk: crate::effects::Effects,
}

thread_local! {
    static BRIDGE: RefCell<Option<Bridge>> = const { RefCell::new(None) };
}
pub(crate) fn with<R>(f: impl FnOnce(&mut Bridge) -> Result<R>) -> Result<R> {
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
    pub(crate) fn alloc_id(&mut self) -> u32 {
        self.alloc()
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
    pub(crate) fn glyph(&mut self, family: &str, size: u32, c: char) -> Result<Arc<(Vec<u8>, usize, usize, f32, f32)>> {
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

pub(crate) fn num(a: &[JsValue], i: usize) -> f64 {
    a.get(i).and_then(|v| v.as_number()).unwrap_or(0.)
}
pub(crate) fn s(a: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    match a.get(i) {
        Some(v) if !v.is_undefined() && !v.is_null() => Ok(v.to_string(ctx)?.to_std_string_escaped()),
        _ => Ok(String::new()),
    }
}
pub(crate) fn bytes_arg(a: &[JsValue], i: usize) -> Option<Vec<u8>> {
    let obj = a.get(i)?.as_object()?.clone();
    let buf = JsArrayBuffer::from_object(obj).ok()?;
    buf.data().map(|d| d.to_vec())
}
pub(crate) fn err(e: anyhow::Error) -> JsError {
    JsNativeError::error().with_message(format!("{e:#}")).into()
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
            let Ok(source) = Source::from_surface(&surface) else { return Ok(JsValue::null()) };
            let i = with(|b| {
                let i = b.alloc();
                b.images.insert(i, Img { surface: Arc::new(surface), source });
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
            let (w, h) = (num(a, 0).clamp(0., 16384.) as u32, num(a, 1).clamp(0., 16384.) as u32);
            let i = with(|b| {
                let i = b.alloc();
                b.canvases.insert(i, Canvas2d::new(w, h)?);
                Ok(i)
            })
            .map_err(err)?;
            Ok(i.into())
        }
        "resize" => {
            let (i, w, h) = (id(0), num(a, 1).clamp(0., 16384.) as u32, num(a, 2).clamp(0., 16384.) as u32);
            with(|b| {
                if let Some(c) = b.canvases.get_mut(&i) {
                    c.resize(w, h)?;
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "version" => Ok(with(|b| Ok(b.canvases.get(&id(0)).map_or(0., |c| c.version as f64))).map_err(err)?.into()),
        "ctx" => crate::ctx::op(a, ctx),
        "program" => {
            // A filter program's layout: [block size, [samplers], [[name,
            // int?, components, columns, count, offset, stride], ...]], or
            // the translation error.
            let src = s(a, 0, ctx)?;
            match crysirror_shaders::glsl_filter::translate(&src) {
                Ok(p) => {
                    let samplers = JsArray::from_iter(p.samplers.iter().map(|n| JsValue::from(js_string!(n.as_str()))), ctx);
                    let mut uniforms = Vec::new();
                    for u in &p.uniforms {
                        let int = u.ty == crysirror_shaders::glsl_filter::Scalar::Int;
                        uniforms.push(JsValue::from(JsArray::from_iter([JsValue::from(js_string!(u.name.as_str())), JsValue::from(u32::from(int)), JsValue::from(u.components), JsValue::from(u.columns), JsValue::from(u.count), JsValue::from(u.offset), JsValue::from(u.stride)], ctx)));
                    }
                    let uniforms = JsArray::from_iter(uniforms, ctx);
                    Ok(JsArray::from_iter([JsValue::from(p.block_size), samplers.into(), uniforms.into()], ctx).into())
                }
                Err(e) => Ok(js_string!(format!("{e:#}").as_str()).into()),
            }
        }
        "fs" => crate::fs::op(a, ctx),
        "png" => {
            let i = id(0);
            let png = with(|b| {
                let Some(c) = b.canvases.get(&i) else { return Ok(None) };
                if c.width() == 0 || c.height() == 0 {
                    return Ok(None);
                }
                Ok(Some(crysirror_image::encode_png(&ImageSurface { width: c.width(), height: c.height(), rgba: c.to_rgba() })?))
            })
            .map_err(err)?;
            Ok(match png {
                Some(p) => JsArrayBuffer::from_byte_block(p, ctx)?.into(),
                None => JsValue::null(),
            })
        }
        "measure" => {
            let family = s(a, 0, ctx)?;
            let size = num(a, 1).clamp(1., 512.) as u32;
            let text = s(a, 2, ctx)?;
            let w = with(|b| b.measure_text(&family, size, &text)).unwrap_or(text.chars().count() as f32 * size as f32 * 0.6);
            Ok(f64::from(w).into())
        }
        "color" => {
            // A CSS colour as [r, g, b, a] or null.
            let c = crysirror_image::css_color::parse(&s(a, 0, ctx)?);
            Ok(c.map_or(JsValue::null(), |c| JsArray::from_iter(c.map(JsValue::from), ctx).into()))
        }
        "tiles" => {
            // (dst, w, h, [kind, id, u, v, x, y, w, h, alpha(0..1), ...]): a tile layer
            // composed into one canvas; kind 2 is a shadow rectangle.
            let dst = id(0);
            let (w, h) = (num(a, 1).clamp(1., 16384.) as u32, num(a, 2).clamp(1., 16384.) as u32);
            let Some(obj) = a.get(3).and_then(|v| v.as_object()).cloned() else { return Ok(JsValue::undefined()) };
            let arr = JsArray::from_object(obj)?;
            let n = arr.length(ctx)? as usize;
            let mut v = Vec::with_capacity(n);
            for k in 0..n {
                v.push(arr.get(k as u64, ctx)?.to_number(ctx)?);
            }
            with(|b| {
                let mut srcs: HashMap<(u8, u32), Source> = HashMap::new();
                for r in v.chunks_exact(9) {
                    let key = (r[0] as u8, r[1] as u32);
                    if r[0] < 2. && !srcs.contains_key(&key)
                        && let Some(s) = b.source(r[0], r[1] as u32)
                    {
                        srcs.insert(key, s);
                    }
                }
                if !b.canvases.contains_key(&dst) {
                    b.canvases.insert(dst, Canvas2d::new(w, h)?);
                }
                let c = b.canvases.get_mut(&dst).unwrap();
                c.resize(w, h)?;
                c.state.smoothing = false;
                for r in v.chunks_exact(9) {
                    let [x, y, tw, th] = [r[4] as f32, r[5] as f32, r[6] as f32, r[7] as f32];
                    c.state.alpha = r[8].clamp(0., 1.) as f32;
                    if r[0] >= 2. {
                        c.state.fill = crysirror_image::canvas2d::Style::Color([0, 0, 0, 255]);
                        c.fill_rect(x, y, tw, th);
                    } else if let Some(src) = srcs.get(&(r[0] as u8, r[1] as u32)) {
                        c.draw_image(src, [r[2] as f32, r[3] as f32, tw, th], [x, y, tw, th]);
                    }
                }
                c.state.alpha = 1.;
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
                    let mut surface = ImageSurface { width: c.width(), height: c.height(), rgba: c.to_rgba() };
                    crysirror_image::integer_color::rotate_hue_degrees(&mut surface, deg);
                    c.replace_rgba(&surface.rgba)?;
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
                    let mut surface = ImageSurface { width: c.width(), height: c.height(), rgba: c.to_rgba() };
                    box_blur(&mut surface, 2);
                    c.replace_rgba(&surface.rgba)?;
                }
                Ok(())
            })
            .map_err(err)?;
            Ok(JsValue::undefined())
        }
        "frame" | "snapshot" => {
            let draws = parse_draws(a, ctx)?;
            let programs = parse_programs(a.get(1), ctx)?;
            let (w, h) = (num(a, 2).max(1.) as u32, num(a, 3).max(1.) as u32);
            if op == "snapshot" {
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                let frame = with(|b| crate::build_frame(b, draws, programs, [w, h])).map_err(err)?;
                with(|b| b.exchange(Event::Snapshot(frame, tx))).map_err(err)?;
                let image: Arc<dyn ImageResource> = rx.recv().map_err(|_| err(anyhow!("snapshot dropped")))?;
                let [iw, ih] = image.size();
                let rgba = image.rgba().to_vec();
                let i = with(|b| {
                    let i = b.alloc();
                    let mut c = Canvas2d::new(iw, ih)?;
                    c.put_image_data(&rgba, iw, ih, 0, 0, None)?;
                    b.canvases.insert(i, c);
                    Ok(i)
                })
                .map_err(err)?;
                return Ok(i.into());
            }
            let frame = with(|b| crate::build_frame(b, draws, programs, [w, h])).map_err(err)?;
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
            let path = VfsPath::new(Mount::Save, &format!(".crysirror/localStorage/{safe}")).map_err(|e| err(e.into()))?;
            match op {
                "storageGet" => {
                    let r = with(|b| Ok(b.storage.read(&path).ok())).map_err(err)?;
                    Ok(r.map_or(JsValue::null(), |v| js_string!(String::from_utf8_lossy(&v).as_ref()).into()))
                }
                "storageSet" => {
                    let v = s(a, 1, ctx)?;
                    with(|b| {
                        for dir in [".crysirror", ".crysirror/localStorage"] {
                            let _ = b.storage.create_directory(&VfsPath::new(Mount::Save, dir)?);
                        }
                        Ok(b.storage.write_atomic(&path, v.as_bytes())?)
                    })
                    .map_err(err)?;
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
        "efk" => efk_op(a, ctx),
        "profile" => Ok(js_string!(with(|b| Ok(b.profile.name())).map_err(err)?).into()),
        "screenSize" => {
            let [w, h] = with(|b| Ok(b.screen)).map_err(err)?;
            Ok(JsArray::from_iter([JsValue::from(w), JsValue::from(h)], ctx).into())
        }
        "root" => Ok(js_string!(with(|b| Ok(b.root.clone())).map_err(err)?.as_str()).into()),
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
            clip: (r[18] >= 0.).then(|| [f(16), f(17), f(18), f(19)]),
            repeat: r[20] == 1.,
            key: r[21] as u32,
            output: (r[22] >= 0.).then_some(r[22] as u32),
            program: (r[23] >= 0.).then_some(r[23] as usize),
        });
    }
    Ok(out)
}
fn parse_programs(v: Option<&JsValue>, ctx: &mut Context) -> JsResult<Vec<ProgramRec>> {
    let Some(obj) = v.and_then(|v| v.as_object()).cloned() else { return Ok(Vec::new()) };
    let arr = JsArray::from_object(obj)?;
    let n = arr.length(ctx)?;
    let mut out = Vec::with_capacity(n as usize);
    for k in 0..n {
        let Some(pair) = arr.get(k, ctx)?.as_object().cloned() else { continue };
        let pair = JsArray::from_object(pair)?;
        let glsl = pair.get(0, ctx)?.to_string(ctx)?.to_std_string_escaped();
        let mut params = Vec::new();
        if let Some(list) = pair.get(1, ctx)?.as_object().cloned() {
            let list = JsArray::from_object(list)?;
            for i in 0..list.length(ctx)? {
                params.push(list.get(i, ctx)?.to_number(ctx)? as u32);
            }
        }
        out.push(ProgramRec { glsl, params });
    }
    Ok(out)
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
    let mut shims: Vec<(&str, &str)> = vec![("browser.js", include_str!("shim/browser.js")), ("node.js", include_str!("shim/node.js")), ("pixi.js", include_str!("shim/pixi.js")), ("audio.js", include_str!("shim/audio.js"))];
    if profile == Profile::Mz {
        shims.push(("pixi5.js", include_str!("shim/pixi5.js")));
        shims.push(("mz.js", include_str!("shim/mz.js")));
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
        let r = ctx.eval(JsSource::from_bytes("__crysirror_loop();"));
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
    let r = ctx.eval(JsSource::from_bytes(src));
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

/// MZ's Effekseer runtime (effekseer.min.js over effekseer.wasm):
/// `efk(action, ...)`. Context calls pass the context id first.
fn efk_op(a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let action = s(a, 0, ctx)?;
    let undefined = |r: anyhow::Result<()>| r.map(|_| JsValue::undefined());
    match action.as_str() {
        "load" => {
            let url = s(a, 1, ctx)?;
            let scale = a.get(2).and_then(|v| v.as_number()).unwrap_or(1.) as f32;
            let r = with(|b| {
                let mut efk = std::mem::take(&mut b.efk);
                let r = efk.load(&url, scale, &|u: &str| b.read(u));
                b.efk = efk;
                Ok(r)
            })
            .map_err(err)?;
            use crate::effects::LoadOutcome;
            // [kind, value]: 0 loaded (id), 1 not found (url), 2 never, 3 trap.
            let (kind, value): (u32, JsValue) = match r {
                LoadOutcome::Loaded(id) => (0, id.into()),
                LoadOutcome::NotFound(u) => (1, js_string!(u.as_str()).into()),
                LoadOutcome::Never(m) => {
                    log::warn!("{m}");
                    (2, js_string!(m.as_str()).into())
                }
                LoadOutcome::Trap(m) => {
                    log::warn!("{m}");
                    (3, js_string!(m.as_str()).into())
                }
            };
            return Ok(JsArray::from_iter([JsValue::from(kind), value], ctx).into());
        }
        "release" => return undefined(with(|b| Ok(b.efk.release(num(a, 1) as u32)))).map_err(err),
        "create" => return Ok(with(|b| b.efk.create_context(num(a, 1).max(1.) as usize)).map_err(err)?.into()),
        "colorImages" => {
            let paths = with(|b| Ok(b.efk.color_images(num(a, 1) as u32))).map_err(err)?;
            let list: Vec<JsValue> = paths.iter().map(|p| js_string!(p.as_str()).into()).collect();
            return Ok(JsArray::from_iter(list, ctx).into());
        }
        _ => {}
    }
    let cid = num(a, 1) as u32;
    let a = &a[1..];
    // Arguments as cwrap's "number" parameters receive them: ToNumber for
    // floats (a missing one is NaN), ToInt32 of that for integers.
    let mut f = Vec::with_capacity(a.len());
    for v in a {
        f.push(if v.is_object() { f64::NAN } else { v.to_number(ctx)? });
    }
    let fl = |i: usize| f.get(i).copied().unwrap_or(f64::NAN) as f32;
    let int = |i: usize| {
        let v = f.get(i).copied().unwrap_or(f64::NAN);
        if v.is_finite() { v.trunc().rem_euclid(4_294_967_296.) as u32 as i32 } else { 0 }
    };
    let h = int(1);
    let v3 = |i: usize| glam::Vec3::new(fl(i), fl(i + 1), fl(i + 2));
    let matrix = |at: usize, ctx: &mut Context| -> JsResult<[f32; 16]> {
        let mut m = [0f32; 16];
        if let Some(o) = a.get(at).and_then(|v| v.as_object()) {
            for (i, slot) in m.iter_mut().enumerate() {
                *slot = o.get(i, ctx)?.to_number(ctx)? as f32;
            }
        }
        Ok(m)
    };
    match action.as_str() {
        "releaseContext" => undefined(with(|b| Ok(b.efk.release_context(cid)))).map_err(err),
        "play" => Ok(with(|b| b.efk.play(cid, int(1) as u32, v3(2))).map_err(err)?.into()),
        "update" | "updateHandle" | "beginUpdate" | "endUpdate" => undefined(with(|b| {
            match action.as_str() {
                "update" => b.efk.update(cid, fl(1))?,
                "updateHandle" => b.efk.update_handle(cid, h, fl(2))?,
                "beginUpdate" => b.efk.begin_update(cid)?,
                _ => b.efk.end_update(cid)?,
            }
            // Effect sounds (EffekseerSoundAL voices) on host channels.
            for action in std::mem::take(&mut b.efk.audio) {
                b.exchange(Event::Audio(action))?;
            }
            Ok(())
        }))
        .map_err(err),
        "matrix" => {
            let m = matrix(2, ctx)?;
            undefined(with(|b| b.efk.set_matrix(cid, int(1) as u32, m))).map_err(err)
        }
        "handleMatrix" => {
            // ArrayToMatrix43: the first three columns of each row.
            let m = matrix(2, ctx)?;
            let m43 = crysirror_effekseer::math::Mat43 { m: std::array::from_fn(|r| std::array::from_fn(|c| m[r * 4 + c])) };
            undefined(with(|b| Ok(b.efk.manager(cid)?.set_matrix(h, m43)))).map_err(err)
        }
        "perspective" => undefined(with(|b| b.efk.set_perspective(cid, fl(1), fl(2), fl(3), fl(4)))).map_err(err),
        "orthographic" => undefined(with(|b| b.efk.set_orthographic(cid, fl(1), fl(2), fl(3), fl(4)))).map_err(err),
        "lookAt" => undefined(with(|b| b.efk.set_look_at(cid, v3(1), v3(4), v3(7)))).map_err(err),
        "draw" => {
            let size = [num(a, 2).max(1.) as f32, num(a, 3).max(1.) as f32];
            match with(|b| b.efk.draw(cid, h, size)).map_err(err)? {
                Some((id, n)) => Ok(JsArray::from_iter([JsValue::from(id), JsValue::from(n as u32)], ctx).into()),
                None => Ok(JsValue::null()),
            }
        }
        "handles" => {
            let list = with(|b| Ok(b.efk.manager(cid)?.handles())).map_err(err)?;
            Ok(JsArray::from_iter(list.into_iter().map(JsValue::from), ctx).into())
        }
        "exists" => Ok(with(|b| Ok(b.efk.manager(cid)?.exists(h))).map_err(err)?.into()),
        "getDynamicInput" => Ok(f64::from(with(|b| Ok(b.efk.manager(cid)?.dynamic_input(h, int(2)))).map_err(err)?).into()),
        "rest" => Ok(with(|b| Ok(b.efk.manager(cid)?.rest_instance_count())).map_err(err)?.into()),
        _ => undefined(with(|b| {
            let m = b.efk.manager(cid)?;
            match action.as_str() {
                "stopAll" => m.stop_all(),
                "stop" => m.stop(h),
                "stopRoot" => m.stop_root(h),
                "location" => m.set_location(h, v3(2)),
                "rotation" => m.set_rotation(h, fl(2), fl(3), fl(4)),
                "scale" => m.set_scale(h, v3(2)),
                "speed" => m.set_speed(h, fl(2)),
                "paused" => m.set_paused(h, int(2) != 0),
                "shown" => m.set_shown(h, int(2) != 0),
                "targetLocation" => m.set_target_location(h, v3(2)),
                // effekseer.js omits the value: NaN.
                "dynamicInput" => m.set_dynamic_input(h, int(2), fl(3)),
                other => bail!("Effekseer context call {other} is not implemented"),
            }
            Ok(())
        }))
        .map_err(err),
    }
}
