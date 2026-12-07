// SPDX-License-Identifier: MPL-2.0
//! RPG Maker MV and MZ. The game's own core scripts and plugins run on Boa
//! in a worker thread; the browser and PIXI APIs they use are provided by
//! CrySirror (`shim/*.js` over the natives in `host.rs`), and frames are
//! presented as retained layers.
pub mod audio;
pub mod canvas;
pub mod host;

use anyhow::{Context, Result, ensure};
use crysirror_core::{
    Error,
    image_processing::RgbaImage,
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::layer_presenter::{Draw, Frame as PFrame, Presenter, SnapshotReply};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    Mv,
    Mz,
}
impl Profile {
    pub fn name(self) -> &'static str {
        match self {
            Profile::Mv => "mv",
            Profile::Mz => "mz",
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub profile: Profile,
    /// Folder holding index.html (`""` or `"www"`).
    #[serde(default)]
    pub root: String,
    pub width: u32,
    pub height: u32,
}

pub enum Event {
    Frame(PFrame),
    Snapshot(PFrame, SnapshotReply),
    Tick,
    Audio(audio::Action),
    End(Result<()>),
}

const WHITE: u32 = 0x3fff_fff0;

/// Converts the frame's draw records into presenter layers.
pub fn build_frame(b: &mut host::Bridge, draws: Vec<host::DrawRec>, filters: Vec<[f32; 8]>, size: [u32; 2]) -> Result<PFrame> {
    thread_local! {
        static CACHE: std::cell::RefCell<HashMap<u32, (u64, Arc<RgbaImage>)>> = Default::default();
    }
    let client = b.client;
    let mut out = Vec::with_capacity(draws.len());
    CACHE.with(|cache| -> Result<()> {
        let mut cache = cache.borrow_mut();
        cache.retain(|id, _| *id == WHITE || b.canvases.contains_key(id) || b.images.contains_key(id));
        for (n, d) in draws.into_iter().enumerate() {
            let (id, version, pixels) = match d.kind {
                0 => {
                    let Some(c) = b.canvases.get(&d.id) else { continue };
                    if c.surface.width == 0 || c.surface.height == 0 {
                        continue;
                    }
                    let entry = match cache.get(&d.id) {
                        Some((v, p)) if *v == c.version => p.clone(),
                        _ => {
                            let p = Arc::new(RgbaImage::new(client, [c.surface.width, c.surface.height], c.surface.rgba.clone().into())?);
                            cache.insert(d.id, (c.version, p.clone()));
                            p
                        }
                    };
                    (d.id, c.version, entry)
                }
                1 => {
                    let Some(i) = b.images.get(&d.id) else { continue };
                    let entry = match cache.get(&d.id) {
                        Some((_, p)) => p.clone(),
                        None => {
                            let p = Arc::new(RgbaImage::new(client, [i.width, i.height], i.rgba.clone().into())?);
                            cache.insert(d.id, (0, p.clone()));
                            p
                        }
                    };
                    (d.id, 0, entry)
                }
                _ => {
                    let entry = cache.entry(WHITE).or_insert_with(|| (0, Arc::new(RgbaImage::new(client, [1, 1], vec![255u8; 4].into()).expect("white")))).1.clone();
                    (WHITE, 0, entry)
                }
            };
            let [iw, ih] = pixels_size(&pixels);
            let [sx, sy, sw, sh] = d.src;
            if sw <= 0. || sh <= 0. || d.alpha <= 0. {
                continue;
            }
            let [a, bb, c, dd, tx, ty] = d.m;
            if !(a * dd - bb * c).is_normal() {
                continue;
            }
            let uv = if d.kind == 2 { [0., 0., 1., 1.] } else { [sx / iw as f32, sy / ih as f32, (sx + sw) / iw as f32, (sy + sh) / ih as f32] };
            let mut style = json!({"transform": {"local_matrix": [a, bb, 0., 0., c, dd, 0., 0., 0., 0., 1., 0., tx, ty, 0., 1.]}});
            match d.blend {
                1 => style["blend"] = json!("add"),
                2 => style["blend"] = json!("multiply"),
                3 => style["blend"] = json!("screen"),
                4 => style["blend"] = json!("subtract"),
                _ => {}
            }
            let mut filter = serde_json::Map::new();
            let tint = d.tint & 0xff_ffff;
            if tint != 0xff_ffff {
                filter.insert("multiply".into(), json!([((tint >> 16) & 255) as f32 / 255., ((tint >> 8) & 255) as f32 / 255., (tint & 255) as f32 / 255.]));
            }
            if let Some(f) = usize::try_from(d.filter).ok().and_then(|i| filters.get(i)) {
                let m = filter.get("multiply").and_then(|v| v.as_array()).map(|v| [v[0].as_f64().unwrap_or(1.) as f32, v[1].as_f64().unwrap_or(1.) as f32, v[2].as_f64().unwrap_or(1.) as f32]).unwrap_or([1.; 3]);
                filter.insert("multiply".into(), json!([m[0] * f[0], m[1] * f[1], m[2] * f[2]]));
                if f[3] != 0. || f[4] != 0. || f[5] != 0. {
                    filter.insert("add".into(), json!([f[3], f[4], f[5]]));
                }
                if f[6] > 0. {
                    filter.insert("mono".into(), json!(f[6].min(1.)));
                    filter.insert("luma_weights".into(), json!([0.299, 0.587, 0.114]));
                }
            }
            if !filter.is_empty() {
                style["filter"] = serde_json::Value::Object(filter);
            }
            if let Some(cl) = d.clip {
                style["viewport_clip"] = json!(cl);
            }
            if d.repeat {
                style["sampling"] = json!({"linear": false, "address_u": "repeat", "address_v": "repeat"});
            }
            out.push(Draw {
                id: n as u32 + 1,
                bitmap: id,
                version,
                pixels,
                rect: [0, 0, sw.round().max(1.) as i32, sh.round().max(1.) as i32],
                uv,
                order: [0, n as i32],
                opacity: (d.alpha.clamp(0., 1.) * 255.).round() as u8,
                style: Some(style),
            });
        }
        Ok(())
    })?;
    Ok(PFrame { rule: None, size, freeze: false, frozen_alpha: 0, brightness: 255, rate: 60, draws: out })
}
fn pixels_size(p: &Arc<RgbaImage>) -> [u32; 2] {
    use crysirror_core::image_processing::ImageResource;
    p.size()
}

/// Reads index.html: the order of `<script src>` tags. Libraries that the
/// shim replaces are skipped.
pub fn entry_scripts(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    while let Some(p) = lower[i..].find("<script") {
        let start = i + p;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        let tag = &html[start..end];
        if let Some(src) = attr(tag, "src") {
            out.push(src);
        }
        i = end;
    }
    out
}
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let p = lower.find(&format!("{name}="))?;
    let rest = &tag[p + name.len() + 1..];
    let q = rest.chars().next()?;
    if q == '"' || q == '\'' {
        rest[1..].split(q).next().map(str::to_owned)
    } else {
        rest.split([' ', '>']).next().map(str::to_owned)
    }
}
/// Libraries replaced by CrySirror's own implementations.
pub fn replaced_library(src: &str) -> bool {
    let name = src.rsplit('/').next().unwrap_or(src).to_ascii_lowercase();
    ["pixi.js", "pixi.min.js", "pixi-tilemap.js", "pixi-picture.js", "fpsmeter.js", "iphone-inline-video.browser.js", "effekseer.min.js", "vorbisdecoder.js", "pixi-filters.js"].contains(&name.as_str())
}

struct Worker {
    cancelled: Arc<AtomicBool>,
    input: SyncSender<host::Input>,
    events: Receiver<Event>,
    waiting: bool,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub struct Adapter {
    client: ClientId,
    config: Config,
    worker: Option<Worker>,
    presenter: Presenter,
    audio: audio::Audio,
    ended: bool,
    frames: u64,
    next_time: u64,
    pressed: u64,
    error: Option<String>,
}

impl Adapter {
    fn start(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let storage = h.storage(self.client)?;
        let root = self.config.root.clone();
        let index = VfsPath::new(Mount::Asset, &if root.is_empty() { "index.html".into() } else { format!("{root}/index.html") })?;
        let html = String::from_utf8_lossy(&crysirror_resource::io::read_all(storage.open_read(&index)?.as_ref(), 1 << 20)?).into_owned();
        let mut scripts = Vec::new();
        for src in entry_scripts(&html) {
            if replaced_library(&src) {
                continue;
            }
            let p = VfsPath::new(Mount::Asset, &if root.is_empty() { src.clone() } else { format!("{root}/{src}") })?;
            let bytes = crysirror_resource::io::read_all(storage.open_read(&p).with_context(|| format!("script {src}"))?.as_ref(), host::MAX_FILE)?;
            scripts.push((src, String::from_utf8_lossy(&bytes).into_owned()));
        }
        ensure!(!scripts.is_empty(), "index.html has no scripts");
        h.request_canvas_size(self.client, [self.config.width, self.config.height])?;
        let (send_input, recv_input) = mpsc::sync_channel(1);
        let (send_event, recv_event) = mpsc::sync_channel(4);
        let cancelled = Arc::new(AtomicBool::new(false));
        let bridge = host::Bridge {
            client: self.client,
            storage,
            meta: h.image_metadata(self.client).ok(),
            measure: h.text_measurement(self.client).ok(),
            fonts: h.font_library(self.client).ok(),
            events: send_event.clone(),
            input: recv_input,
            cancelled: cancelled.clone(),
            root,
            canvases: HashMap::new(),
            images: HashMap::new(),
            audio: HashMap::new(),
            next_id: 0,
            frame: 0,
            last_input: host::Input { down: 0, pressed: 0, pointer: [0, 0] },
            glyph_cache: HashMap::new(),
            font_alias: HashMap::new(),
            profile: self.config.profile,
        };
        std::thread::Builder::new()
            .name("rmmv-js".into())
            .stack_size(64 << 20)
            .spawn(move || {
                let result = host::run(bridge, scripts);
                let _ = send_event.send(Event::End(result));
            })?;
        self.worker = Some(Worker { cancelled, input: send_input, events: recv_event, waiting: false });
        Ok(())
    }

    fn tick(&mut self, h: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        if self.ended {
            return Ok(VmYield::Halted);
        }
        if self.worker.is_none() {
            self.start(h)?;
        }
        self.audio.poll(self.client, h)?;
        if !self.presenter.finish_snapshot(self.client, h)? {
            return Ok(VmYield::BudgetExhausted);
        }
        self.pressed |= input.buttons_pressed;
        let w = self.worker.as_mut().unwrap();
        if w.waiting {
            w.input.send(host::Input { down: input.buttons_down, pressed: std::mem::take(&mut self.pressed), pointer: [input.pointer_x, input.pointer_y] })?;
            w.waiting = false;
        }
        // One worker frame per host frame: wait for it, handling the audio and
        // snapshot requests the worker makes while it runs.
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let w = self.worker.as_mut().unwrap();
            let event = match w.events.recv_timeout(Duration::from_millis(2)) {
                Ok(e) => e,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if std::time::Instant::now() > deadline {
                        return Ok(VmYield::BudgetExhausted);
                    }
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            match event {
                Event::Audio(a) => self.audio.submit(self.client, h, a)?,
                Event::Snapshot(frame, reply) => {
                    // The capture completes on host frames; the worker waits for it.
                    self.presenter.begin_snapshot(self.client, h, frame, reply)?;
                    return Ok(VmYield::BudgetExhausted);
                }
                Event::End(r) => {
                    self.ended = true;
                    if let Err(e) = &r {
                        self.error = Some(format!("{e:#}"));
                    }
                    r?;
                    return Ok(VmYield::Halted);
                }
                Event::Frame(frame) => {
                    self.presenter.present(self.client, h, frame)?;
                    self.worker.as_mut().unwrap().waiting = true;
                    return Ok(self.pace(h));
                }
                Event::Tick => {
                    self.worker.as_mut().unwrap().waiting = true;
                    return Ok(self.pace(h));
                }
            }
        }
    }
    fn pace(&mut self, h: &mut dyn HostServices) -> VmYield {
        self.frames += 1;
        let now = h.now_ms();
        if self.next_time == 0 || now.saturating_sub(self.next_time) > 100 {
            self.next_time = now;
        }
        self.next_time += if self.frames % 3 == 0 { 16 } else { 17 };
        VmYield::WaitUntil(self.next_time)
    }
}

impl VmAdapter for Adapter {
    fn preparation_pending(&self) -> bool {
        false
    }
    fn engine_id(&self) -> &'static str {
        "rmmv"
    }
    fn snapshot_schema(&self) -> u32 {
        0
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"profile": self.config.profile.name(), "frames": self.frames, "error": self.error})).unwrap_or_default()
    }
    fn step(&mut self, h: &mut dyn HostServices, input: InputFrame, _budget: u32) -> crysirror_core::Result<VmYield> {
        self.tick(h, input).map_err(|e| Error::Io(format!("{e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("RPG Maker MV/MZ VM snapshot; the game's own save files are supported"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("RPG Maker MV/MZ VM snapshot"))
    }
}

struct Factory;
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &crysirror_runtime::model::ClientSpec) -> Result<Box<dyn VmAdapter>> {
        let config: Config = serde_json::from_value(spec.config.clone()).context("RPG Maker MV/MZ configuration")?;
        ensure!((1..=8192).contains(&config.width) && (1..=8192).contains(&config.height), "canvas size");
        Ok(Box::new(Adapter { client, config, worker: None, presenter: Presenter::default(), audio: Default::default(), ended: false, frames: 0, next_time: 0, pressed: 0, error: None }))
    }
}
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register("rmmv", Arc::new(Factory))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn index_html_script_order_and_replaced_libraries() {
        let html = r#"<html><body><script type="text/javascript" src="js/libs/pixi.js"></script>
<script src='js/rpg_core.js'></script><script type="text/javascript" src="js/main.js"></script></body></html>"#;
        let s = entry_scripts(html);
        assert_eq!(s, ["js/libs/pixi.js", "js/rpg_core.js", "js/main.js"]);
        assert!(replaced_library(&s[0]) && !replaced_library(&s[1]));
    }
}
