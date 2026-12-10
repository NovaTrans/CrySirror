// SPDX-License-Identifier: MPL-2.0
//! Shared browser/NW.js script host. A game's own JavaScript runs on Boa in a
//! worker thread; the browser, NW.js and Web Audio APIs it uses are provided
//! by CrySirror (`shim/*.js` over the natives in `host.rs`), and frames are
//! presented as retained layers. An engine (`Engine`) adds the shims that
//! replace its rendering library, its own native ops and frame records.
pub mod audio;
mod ctx;
mod fs;
pub mod frame;
pub mod host;

use anyhow::{Context as _, Result, ensure};
use boa_engine::{Context, JsResult, JsValue};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::layer_presenter::{Draw, Frame as PFrame, Presenter, SnapshotReply};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use std::time::Duration;

/// The browser globals (DOM, timers, canvas, XHR, storage).
pub const BROWSER_SHIM: (&str, &str) = ("browser.js", include_str!("shim/browser.js"));
/// NW.js and Node (`require`, `process`, `nw`).
pub const NODE_SHIM: (&str, &str) = ("node.js", include_str!("shim/node.js"));
/// Web Audio over host channels.
pub const AUDIO_SHIM: (&str, &str) = ("audio.js", include_str!("shim/audio.js"));

/// One engine on the shared host.
pub trait Engine: Send + Sync + 'static {
    /// Engine id of the session (`VmAdapter::engine_id`).
    fn id(&self) -> &'static str;
    /// Profile name reported to the shims (`__cs("profile")`).
    fn profile(&self) -> &'static str;
    /// Shims evaluated before the page scripts, in order (usually starting
    /// with `BROWSER_SHIM`, `NODE_SHIM`).
    fn shims(&self) -> Vec<(&'static str, &'static str)>;
    /// Environment variable naming a directory of edited shims (development).
    fn shim_dir_var(&self) -> &'static str;
    /// A shim to evaluate right after the page script with this file name.
    fn after_script(&self, _base: &str) -> Option<(&'static str, &'static str)> {
        None
    }
    /// Page libraries the shims replace; they are not evaluated.
    fn replaced_library(&self, src: &str) -> bool;
    /// Whether inline `<script>` bodies of the page run (in page order).
    fn inline_scripts(&self) -> bool {
        false
    }
    /// The engine's worker state (`Bridge::ext`).
    fn new_state(&self) -> Box<dyn std::any::Any + Send> {
        Box::new(())
    }
    /// Native ops the engine adds; None for unknown ops.
    fn op(&self, _op: &str, _a: &[JsValue], _ctx: &mut Context) -> Option<JsResult<JsValue>> {
        None
    }
    /// A record of kind 8 or above.
    fn frame_record(&self, _b: &mut host::Bridge, _cache: &mut frame::FrameCache, _rec: &host::DrawRec, _index: usize, _programs: &[host::ProgramRec]) -> Result<Option<Draw>> {
        Ok(None)
    }
    /// After a frame's records are converted.
    fn frame_done(&self, _b: &mut host::Bridge) {}
}

pub enum Event {
    Frame(PFrame),
    Snapshot(PFrame, SnapshotReply),
    Tick,
    Audio(audio::Action),
    End(Result<()>),
}

/// A page script: an external file (`src`, text) or an inline body
/// (ordinal, text).
pub enum Script {
    Src(String, String),
    Inline(usize, String),
}

/// The page's scripts in document order: `src` values, and inline bodies
/// (as `Err(body)`).
pub fn page_scripts(html: &str) -> Vec<std::result::Result<String, String>> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    while let Some(p) = lower[i..].find("<script") {
        let start = i + p;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        let tag = &html[start..end];
        let close = lower[end..].find("</script").map_or(lower.len(), |e| end + e);
        match attr(tag, "src") {
            Some(src) => out.push(Ok(src)),
            None if end < close => out.push(Err(html[end + 1..close].to_owned())),
            None => {}
        }
        i = close.max(end);
    }
    out
}

/// The `src` values of the page's `<script>` tags, in order.
pub fn entry_scripts(html: &str) -> Vec<String> {
    page_scripts(html).into_iter().filter_map(|s| s.ok()).collect()
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let key = format!("{name}=");
    let p = lower.match_indices(&key).map(|(p, _)| p).find(|&p| p > 0 && lower.as_bytes()[p - 1].is_ascii_whitespace())?;
    let rest = &tag[p + key.len()..];
    let q = rest.chars().next()?;
    if q == '"' || q == '\'' {
        rest[1..].split(q).next().map(str::to_owned)
    } else {
        rest.split([' ', '>']).next().map(str::to_owned)
    }
}

/// Where the page is and how large the screen is.
#[derive(Clone)]
pub struct Page {
    /// Folder holding the page (`""` or a subfolder such as `"www"`).
    pub root: String,
    /// The page file inside `root` (`index.html`).
    pub file: String,
    pub width: u32,
    pub height: u32,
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

/// The VM adapter of a script-hosted engine.
pub struct WebAdapter {
    client: ClientId,
    engine: Arc<dyn Engine>,
    page: Page,
    worker: Option<Worker>,
    presenter: Presenter,
    audio: audio::Audio,
    ended: bool,
    frames: u64,
    next_time: u64,
    pressed: u64,
    error: Option<String>,
    /// The media surface asset of each playing video element.
    media: HashMap<u32, String>,
}

impl WebAdapter {
    pub fn new(client: ClientId, engine: Arc<dyn Engine>, page: Page) -> Result<Self> {
        ensure!((1..=8192).contains(&page.width) && (1..=8192).contains(&page.height), "canvas size");
        Ok(Self { client, engine, page, worker: None, presenter: Presenter::default(), audio: Default::default(), ended: false, frames: 0, next_time: 0, pressed: 0, error: None, media: HashMap::new() })
    }

    fn start(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let storage = h.storage(self.client)?;
        let root = self.page.root.clone();
        let join = |rel: &str| if root.is_empty() { rel.to_owned() } else { format!("{root}/{rel}") };
        let index = VfsPath::new(Mount::Asset, &join(&self.page.file))?;
        let html = String::from_utf8_lossy(&crysirror_resource::io::read_all(storage.open_read(&index)?.as_ref(), 1 << 20)?).into_owned();
        let mut scripts = Vec::new();
        for (n, script) in page_scripts(&html).into_iter().enumerate() {
            match script {
                Ok(src) => {
                    if self.engine.replaced_library(&src) {
                        continue;
                    }
                    let p = VfsPath::new(Mount::Asset, &join(&src))?;
                    // A missing script fails to load as in a browser (an error
                    // event); the page goes on with the next one.
                    if !storage.exists(&p) {
                        log::warn!("{}: script {src} is not in the game", self.page.file);
                        continue;
                    }
                    let bytes = crysirror_resource::io::read_all(storage.open_read(&p).with_context(|| format!("script {src}"))?.as_ref(), host::MAX_FILE)?;
                    scripts.push(Script::Src(src, String::from_utf8_lossy(&bytes).into_owned()));
                }
                Err(body) if self.engine.inline_scripts() && !body.trim().is_empty() => scripts.push(Script::Inline(n, body)),
                Err(_) => {}
            }
        }
        ensure!(!scripts.is_empty(), "{} has no scripts", self.page.file);
        h.request_canvas_size(self.client, [self.page.width, self.page.height])?;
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
            videos: HashMap::new(),
            next_id: 0,
            frame: 0,
            last_input: host::Input { down: 0, pressed: 0, pointer: [0, 0] },
            glyph_cache: HashMap::new(),
            font_alias: HashMap::new(),
            ext: self.engine.new_state(),
            engine: self.engine.clone(),
            fs: Default::default(),
            screen: [self.page.width, self.page.height],
        };
        std::thread::Builder::new()
            .name(format!("{}-js", self.engine.id()))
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
                Event::Audio(audio::Action::Media(m)) => self.media(h, m)?,
                Event::Audio(a) => self.audio.submit(self.client, h, a)?,
                Event::Snapshot(mut frame, reply) => {
                    // The capture completes on host frames; the worker waits for it.
                    self.media_surfaces(&mut frame);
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
                Event::Frame(mut frame) => {
                    self.media_surfaces(&mut frame);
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
    /// A video element's playback request on the host media service.
    fn media(&mut self, h: &mut dyn HostServices, m: audio::Media) -> Result<()> {
        use crysirror_core::service::MediaRequest as R;
        match m {
            audio::Media::Play { id, asset, looping, gain, offset_ms } => {
                if self.media.remove(&id).is_some() {
                    h.media_request(self.client, R::Remove { id })?;
                }
                match h.media_request(self.client, R::Play { id, asset: asset.clone(), looping, audio: true, gain: gain.clamp(0., 4.) }) {
                    Ok(path) => {
                        self.media.insert(id, path.relative().to_owned());
                        if offset_ms > 0 {
                            h.media_request(self.client, R::Seek { id, position_ms: offset_ms })?;
                        }
                    }
                    // The element plays nothing, as a browser that fails to
                    // decode a source shows no picture.
                    Err(e) => log::error!("video {asset}: {e}"),
                }
            }
            audio::Media::Remove { id } => {
                if self.media.remove(&id).is_some() {
                    h.media_request(self.client, R::Remove { id })?;
                }
            }
            other => {
                let (id, request) = match other {
                    audio::Media::Pause { id } => (id, R::Pause { id }),
                    audio::Media::Resume { id } => (id, R::Resume { id }),
                    audio::Media::Seek { id, position_ms } => (id, R::Seek { id, position_ms }),
                    audio::Media::Gain { id, gain } => (id, R::SetGain { id, gain: gain.clamp(0., 4.) }),
                    audio::Media::Rate { id, rate, preserve_pitch } => (id, R::SetRate { id, rate: rate.clamp(0., 16.), preserve_pitch }),
                    _ => unreachable!(),
                };
                if self.media.contains_key(&id) {
                    h.media_request(self.client, request)?;
                }
            }
        }
        Ok(())
    }
    /// Video records name their element (`$media:<id>`); they draw its media
    /// surface, or nothing before its playback has started.
    fn media_surfaces(&self, frame: &mut PFrame) {
        frame.draws.retain_mut(|d| {
            let Some(asset) = d.style.as_mut().and_then(|s| s.pointer_mut("/paint/asset")) else { return true };
            let Some(id) = asset.as_str().and_then(|a| a.strip_prefix("$media:")).and_then(|v| v.parse::<u32>().ok()) else { return true };
            match self.media.get(&id) {
                Some(path) => {
                    *asset = json!(path);
                    true
                }
                None => false,
            }
        });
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

impl VmAdapter for WebAdapter {
    fn preparation_pending(&self) -> bool {
        false
    }
    fn engine_id(&self) -> &'static str {
        self.engine.id()
    }
    fn snapshot_schema(&self) -> u32 {
        0
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"profile": self.engine.profile(), "frames": self.frames, "error": self.error})).unwrap_or_default()
    }
    fn step(&mut self, h: &mut dyn HostServices, input: InputFrame, _budget: u32) -> crysirror_core::Result<VmYield> {
        self.tick(h, input).map_err(|e| Error::Io(format!("{e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("script-hosted VM snapshot; the game's own save files are supported"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("script-hosted VM snapshot"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_scripts_keep_order_and_inline_bodies() {
        let html = r#"<html><head><script type="text/javascript">window.GS = {};</script>
<script type="text/javascript" src="js/libs/pixi.js"></script>
<script src='js/rpg_core.js'></script><script type="text/javascript" src="js/main.js"></script></head></html>"#;
        let s = page_scripts(html);
        assert_eq!(s, [Err("window.GS = {};".to_owned()), Ok("js/libs/pixi.js".into()), Ok("js/rpg_core.js".into()), Ok("js/main.js".into())]);
        assert_eq!(entry_scripts(html), ["js/libs/pixi.js", "js/rpg_core.js", "js/main.js"]);
    }
}
