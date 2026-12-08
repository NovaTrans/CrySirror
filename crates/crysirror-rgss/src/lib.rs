// SPDX-License-Identifier: MPL-2.0
mod bridge;
mod display;
mod movie;
mod keys;
mod ruby_host;
mod scripts;
mod sound;
mod wave;
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{ClientStorage, HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_resource::io::read_all;
use crysirror_ruby::{Step, Value, Vm};
use serde::Deserialize;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, SyncSender},
};
use std::time::Duration;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    version: u8,
    scripts: String,
    #[serde(default, rename = "standard_rtp")]
    _standard_rtp: bool,
    #[serde(default)]
    archive: bool,
}

#[derive(Clone)]
struct Assets {
    storage: Arc<dyn ClientStorage>,
    archive: bool,
}
impl Assets {
    fn resolve(&self, relative: &str, extensions: &[&str]) -> Result<VfsPath> {
        let validated = VfsPath::new(Mount::Asset, &relative.replace('\\', "/"))?;
        let roots = if self.archive {
            &["rgss-archive/", ""][..]
        } else {
            &[""][..]
        };
        for root in roots {
            for ext in std::iter::once("").chain(extensions.iter().copied()) {
                let path = VfsPath::new(
                    Mount::Asset,
                    &format!("{root}{}{ext}", validated.relative()),
                )?;
                if self.storage.exists(&path) {
                    return Ok(path);
                }
            }
        }
        anyhow::bail!("RGSS asset missing: {}", validated.relative())
    }
    fn read(&self, path: &VfsPath, limit: usize) -> Result<Vec<u8>> {
        let reader = self.storage.open_read(path)?;
        read_all(reader.as_ref(), limit as u64)
    }
}

enum Event {
    Ready,
    Http(crysirror_core::service::HttpRequest, SyncSender<crysirror_core::Result<Box<dyn crysirror_core::service::HttpRequestJob>>>),
    WatchKeys(SyncSender<Arc<std::sync::Mutex<keys::Keys>>>),
    /// Shared observation of the presenting window, refreshed every step.
    WatchWindow(SyncSender<Arc<std::sync::Mutex<WindowView>>>),
    /// Shared UI commands (title, window geometry, cursor, dialogs).
    Ui(Vec<serde_json::Value>),
    /// Retained UI events of one widget subtree (dialog results).
    UiEvents(u32, SyncSender<Vec<serde_json::Value>>),
    /// Retained state of one owned widget (text field contents).
    UiWidget(u32, SyncSender<serde_json::Value>),
    ToggleFullscreen,
    Resize([u32; 2]),
    ResetFrameClock,
    AudioPosition(u32, SyncSender<i64>),
    /// Transport state of one channel (Win32 multimedia devices).
    AudioInfo(u32, SyncSender<Option<crysirror_core::service::AudioPlaybackInfo>>),
    Movie(VfsPath, [u32; 2]),
    MidiBank(SyncSender<Arc<dyn crysirror_core::service::MidiBankPreparation>>),
    /// Audio input (DirectSound capture): availability, open at a rate (an
    /// id, or None without a granted input), drain frames, close.
    CaptureAvailable(SyncSender<bool>),
    CaptureOpen(u32, SyncSender<Option<u32>>),
    CaptureRead(u32, SyncSender<Vec<[f32; 2]>>),
    CaptureClose(u32),
    Frame(display::Frame, Location),
    Sound(sound::Action),
    Snapshot(display::Frame, display::SnapshotReply),
    Slice,
    End(Result<()>),
}
/// The host's window as last observed by the session.
#[derive(Clone, Debug, Default)]
pub(crate) struct WindowView {
    pub geometry: Option<crysirror_core::service::WindowGeometry>,
    pub focused: Option<bool>,
    pub minimized: Option<bool>,
    pub display: Option<crysirror_core::service::DisplayInfo>,
}

struct Worker {
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    input: SyncSender<InputFrame>,
    events: Receiver<Event>,
    waiting: bool,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
    }
}
#[derive(Default, Clone, PartialEq, serde::Serialize, Debug)]
struct Location {
    battle_phase: Option<i64>,
    party_gold: Option<i64>,
    scene: Option<String>,
    map: Option<i64>,
    x: Option<i64>,
    y: Option<i64>,
}
struct Adapter {
    location: Location,
    fullscreen_toggles: u32,
    preparing: bool,
    audio: sound::Audio,
    movie: Option<movie::Movie>,
    keys: Option<Arc<std::sync::Mutex<keys::Keys>>>,
    window: Option<Arc<std::sync::Mutex<WindowView>>>,
    client: ClientId,
    config: Config,
    worker: Option<Worker>,
    display: display::Presenter,
    next_time: u64,
    period_remainder: u64,
    ended: bool,
    pressed: u64,
    started: std::time::Instant,
    first_image_ms: Option<u64>,
    frames: u64,
    masked_frames: u64,
    /// Open audio input streams by id (Event::CaptureOpen).
    captures: std::collections::BTreeMap<u32, Box<dyn crysirror_core::service::AudioCaptureStream>>,
    next_capture: u32,
}
fn execute(config: Config, bridge: bridge::Bridge) -> Result<()> {
    let scripts = bridge.assets.resolve(&config.scripts, &[])?;
    let pack = bridge.assets.read(&scripts, scripts::MAX_PACK)?;
    let sections = scripts::unpack(&pack)?;
    let mut vm = Vm::with_mrblib()?;
    vm.dialect = dialect(config.version);
    vm.gc_stress = std::env::var_os("CRYSIRROR_RUBY_GC_STRESS").is_some();
    vm.set_host(Box::new(ruby_host::RubyHost(bridge.assets.clone(),config.version)));
    crysirror_ruby::compat::install(&mut vm).map_err(|e| anyhow::anyhow!("RGSS Ruby library: {}", vm.describe_error(&e)))?;
    vm.output_sink = Some(|_| {});
    // Ruby Thread runs on mruby-task: the scheduler's tick follows real time
    // (advanced per frame, see bridge "frame"), and a main program blocked in
    // join/sleep waits on the host clock.
    vm.task_external_clock(true);
    vm.sleep_hook = Some(|us| std::thread::sleep(std::time::Duration::from_micros(us.min(1_000_000))));
    vm.global_set("$rgss_version", Value::Int(config.version.into()));
    bridge::install(&mut vm, bridge)?;
    let count = sections.len();
    let mut rows = Vec::with_capacity(count);
    for section in sections {
        let name = vm.str_new(section.label);
        let packed = vm.str_new(section.compressed);
        vm.str_set_binary(packed, true);
        let decoded = vm.str_new(&section.source);
        rows.push(vm.ary_new(vec![Value::Int(section.id), name, packed, decoded]));
    }
    drop(pack);
    let table = vm.ary_new(rows);
    let root = table.obj().context("RGSS script array")?;
    vm.gc_register(root);
    vm.global_set("$RGSS_SCRIPTS", table);
    for (name, source) in [
        ("RGSS host", include_bytes!("rgss.rb").as_slice()),
        ("RGSS Marshal", include_bytes!("marshal.rb").as_slice()),
        (
            "RGSS windows and maps",
            include_bytes!("map_window.rb").as_slice(),
        ),
        ("RGSS tile shapes", include_bytes!("autotile.rb").as_slice()),
        ("RGSS map records", include_bytes!("map_data.rb").as_slice()),
        ("RGSS database", include_bytes!("database.rb").as_slice()),
        ("RGSS platform", include_bytes!("platform.rb").as_slice()),
        ("RGSS1 graphics", include_bytes!("xp.rb").as_slice()),
    ] {
        // The adapter's own library is written for the VM's native dialect.
        run_section(&mut vm, name, source, crysirror_ruby::Dialect::Mruby)?;
    }
    bridge::state(&mut vm)?.exchange(Event::Ready)?;
    for index in 0..count {
        let row = vm
            .ary(table)
            .and_then(|rows| rows.get(index))
            .and_then(|v| vm.ary(v.get()))
            .context("invalid live RGSS script row")?;
        let bytes = vm
            .str_bytes(row.get(3).context("missing decoded script")?.get())
            .context("decoded script must be a string")?;
        ensure!(bytes.len() <= 4 << 20, "RGSS live section size limit");
        let source = bytes.to_vec();
        let name = vm
            .str_bytes(row.get(1).context("missing script label")?.get())
            .context("script label must be a string")?;
        let name = match std::str::from_utf8(name) {
            Ok(s) => s.to_owned(),
            Err(_) => encoding_rs::SHIFT_JIS
                .decode_without_bom_handling(name)
                .0
                .into_owned(),
        };
        run_section(&mut vm, &name, &source, dialect(config.version))?;
    }
    vm.gc_unregister(root);
    Ok(())
}
/// RGSS1 and RGSS2 embed Ruby 1.8.1; RGSS3 embeds Ruby 1.9.2.
pub(crate) fn dialect(version: u8) -> crysirror_ruby::Dialect {
    if version >= 3 {
        crysirror_ruby::Dialect::Ruby19
    } else {
        crysirror_ruby::Dialect::Ruby18
    }
}

fn run_section(vm: &mut Vm, name: &str, source: &[u8], dialect: crysirror_ruby::Dialect) -> Result<()> {
    bridge::state(vm)?.check_open()?;
    if source.is_empty() {
        return Ok(());
    }
    let opts = crysirror_ruby::compile::Options { filename: name, dialect, ..Default::default() };
    let code = crysirror_ruby::compile::compile(source, &opts)
        .map_err(|e| anyhow::anyhow!("RGSS compile section {name:?}: {e}"))?;
    let entry = vm.load(&code)?;
    vm.start(entry);
    loop {
        match vm.step(32768) {
            Ok(Step::Finished(_)) => return Ok(()),
            Ok(Step::Paused) => bridge::state(vm)?.exchange(Event::Slice)?,
            Err(e) => {
                let msg = vm.describe_error(&e);
                let mut trace = Vec::new();
                if let crysirror_ruby::VmError::Raise(exc) = e {
                    let mid = vm.intern("backtrace");
                    if let Ok(lines) = vm.funcall(exc, mid, &[], Value::Nil)
                        && let Some(arr) = vm.ary(lines)
                    {
                        for v in arr.iter().take(12) {
                            if let Some(s) = vm.str_bytes(v.get()) {
                                trace.push(String::from_utf8_lossy(s).into_owned());
                            }
                        }
                    }
                }
                anyhow::bail!("RGSS section {name:?}: {msg} [{}]", trace.join(" <- "));
            }
        }
    }
}

impl Adapter {
    fn tick(&mut self, h: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        if self.ended {
            return Ok(VmYield::Halted);
        }
        if self.worker.is_none() {
            let assets = Assets {
                storage: h.storage(self.client)?,
                archive: self.config.archive,
            };
            let (send_input, recv_input) = mpsc::sync_channel(1);
            let (send_event, recv_event) = mpsc::sync_channel(1);
            let config = self.config.clone();
            let meta = h.image_metadata(self.client).ok();
            let measure = h.text_measurement(self.client).ok();
            let fonts = h.font_library(self.client).ok();
            let client = self.client;
            let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let closed = cancelled.clone();
            std::thread::Builder::new()
                .name("rgss-ruby".into())
                .spawn(move || {
                    let result = (|| {
                        let first = recv_input.recv()?;
                        let bridge = bridge::Bridge::new(
                            client,
                            assets,
                            first,
                            recv_input,
                            send_event.clone(),
                            meta,
                            measure,
                            fonts,
                            closed,
                        );
                        execute(config, bridge)
                    })();
                    let _ = send_event.send(Event::End(result));
                })?;
            self.worker = Some(Worker {
                cancelled,
                input: send_input,
                events: recv_event,
                waiting: true,
            });
        }
        if let Some(window) = &self.window {
            let view = WindowView {
                geometry: h.window_geometry(self.client).unwrap_or(None),
                focused: h.window_focused(self.client).unwrap_or(None),
                minimized: h.window_minimized(self.client).unwrap_or(None),
                display: h.display_info(),
            };
            *window.lock().map_err(|_| anyhow::anyhow!("RGSS window view lock"))? = view;
        }
        if let Some(keys) = &self.keys {
            let inputs = h.input_sources(self.client)?;
            let locks = h.keyboard_locks(self.client)?.logical;
            keys.lock().map_err(|_| anyhow::anyhow!("RGSS keyboard lock"))?.observe(inputs, locks);
        }
        let w = self.worker.as_mut().unwrap();
        self.pressed |= input.buttons_pressed;
        if !self.audio.ready(self.client, h)? {
            return Ok(VmYield::BudgetExhausted);
        }
        if let Some(movie) = &mut self.movie {
            if !movie.finished(h, self.client)? {
                return Ok(VmYield::BudgetExhausted);
            }
            self.movie = None;
        }
        if !self.display.finish_snapshot(self.client, h)?
            || !self.display.finish_freeze(self.client, h)?
        {
            return Ok(VmYield::BudgetExhausted);
        }
        if w.waiting {
            w.input.send(InputFrame {
                buttons_pressed: std::mem::take(&mut self.pressed),
                ..input
            })?;
            w.waiting = false;
        }
        let event = match w.events.recv_timeout(Duration::from_millis(2)) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => return Ok(VmYield::BudgetExhausted),
            Err(e) => return Err(e.into()),
        };
        w.waiting = true;
        match event {
            Event::Resize(size) => {
                h.request_canvas_size(self.client, size)?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::Http(request, reply) => {
                reply.send(h.begin_http(self.client, request))
                    .map_err(|_| anyhow::anyhow!("RGSS HTTP worker closed"))?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::MidiBank(reply) => {
                reply.send(h.midi_bank_preparation(self.client)?).map_err(|_| anyhow::anyhow!("RGSS worker closed"))?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::Movie(path, canvas) => {
                self.movie = Some(movie::Movie::open(h, self.client, path, canvas)?);
                Ok(VmYield::BudgetExhausted)
            }
            Event::ResetFrameClock => {
                self.next_time = 0;
                self.period_remainder = 0;
                Ok(VmYield::BudgetExhausted)
            }
            Event::CaptureAvailable(reply) => {
                reply.send(h.audio_capture_available(self.client))?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::CaptureOpen(rate, reply) => {
                let id = match h.open_audio_capture(self.client, rate) {
                    Ok(stream) if self.captures.len() < 16 => {
                        self.next_capture += 1;
                        self.captures.insert(self.next_capture, stream);
                        Some(self.next_capture)
                    }
                    Ok(_) => None,
                    Err(e) => {
                        log::warn!("RGSS audio capture: {e}");
                        None
                    }
                };
                reply.send(id)?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::CaptureRead(id, reply) => {
                let mut frames = Vec::new();
                if let Some(stream) = self.captures.get_mut(&id) {
                    stream.read(h.now_ms(), &mut frames)?;
                }
                reply.send(frames)?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::CaptureClose(id) => {
                self.captures.remove(&id);
                Ok(VmYield::BudgetExhausted)
            }
            Event::AudioInfo(ch, reply) => {
                reply.send(h.audio_info(self.client, ch).unwrap_or(None))?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::AudioPosition(ch, reply) => {
                let pos = self.audio.position(self.client, h, ch)?;
                reply.send(i64::try_from(pos)?)?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::WatchKeys(reply) => {
                let keys = self.keys.get_or_insert_with(Default::default);
                reply.send(keys.clone()).map_err(|_| anyhow::anyhow!("RGSS worker closed"))?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::WatchWindow(reply) => {
                let view = self.window.get_or_insert_with(|| {
                    Arc::new(std::sync::Mutex::new(WindowView {
                        geometry: h.window_geometry(self.client).unwrap_or(None),
                        focused: h.window_focused(self.client).unwrap_or(None),
                        minimized: h.window_minimized(self.client).unwrap_or(None),
                        display: h.display_info(),
                    }))
                });
                reply.send(view.clone()).map_err(|_| anyhow::anyhow!("RGSS worker closed"))?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::Ui(ops) => {
                h.submit_engine(self.client, 1, &serde_json::to_vec(&serde_json::json!({ "ui": ops }))?)?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::UiEvents(root, reply) => {
                let bytes = h.query_engine(self.client, crysirror_core::service::EngineQuery::UiSubtreeEvents(root))?;
                let events: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap_or_default();
                reply.send(events).map_err(|_| anyhow::anyhow!("RGSS worker closed"))?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::UiWidget(id, reply) => {
                let bytes = h.query_engine(self.client, crysirror_core::service::EngineQuery::UiWidget(id)).unwrap_or_default();
                reply.send(serde_json::from_slice(&bytes).unwrap_or_default()).map_err(|_| anyhow::anyhow!("RGSS worker closed"))?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::ToggleFullscreen => {
                self.fullscreen_toggles += 1;
                let enabled = !h.window_fullscreen(self.client)?.unwrap_or(false);
                h.submit_engine(
                    self.client,
                    1,
                    &serde_json::to_vec(
                        &serde_json::json!({"ui":[{"op":"set_fullscreen","enabled":enabled}]}),
                    )?,
                )?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::Ready => {
                self.preparing = false;
                Ok(VmYield::BudgetExhausted)
            }
            Event::End(result) => {
                self.preparing = false;
                self.ended = true;
                result?;
                Ok(VmYield::Halted)
            }
            Event::Snapshot(frame, reply) => {
                self.display.begin_snapshot(self.client, h, frame, reply)?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::Sound(action) => {
                self.audio.submit(self.client, h, action)?;
                Ok(VmYield::BudgetExhausted)
            }
            Event::Slice => Ok(VmYield::BudgetExhausted),
            Event::Frame(frame, location) => {
                if let Some(rule) = &frame.rule {
                    if rule.progress == 0. {
                        log::info!(
                            "RGSS masked transition starts at host time {} ms, vague {}",
                            h.now_ms(),
                            rule.vague
                        );
                    }
                    self.masked_frames += 1;
                }
                if self.location != location {
                    log::info!("RGSS frame {} {:?}", self.frames, location);
                    self.location = location;
                }
                let rate = u64::from(frame.rate);
                let freeze = frame.freeze;
                let visible = !frame.draws.is_empty();
                self.display.present(self.client, h, frame)?;
                if visible && self.first_image_ms.is_none() {
                    self.first_image_ms = Some(self.started.elapsed().as_millis() as u64);
                }
                if freeze {
                    return Ok(VmYield::BudgetExhausted);
                }
                self.frames += 1;
                let now = h.now_ms();
                if self.next_time == 0 || now.saturating_sub(self.next_time) > 100 {
                    self.next_time = now;
                    self.period_remainder = 0;
                }
                self.period_remainder += 1000;
                self.next_time += self.period_remainder / rate;
                self.period_remainder %= rate;
                Ok(VmYield::WaitUntil(self.next_time))
            }
        }
    }
}
impl VmAdapter for Adapter {
    fn preparation_pending(&self) -> bool {
        self.preparing
    }
    fn engine_id(&self) -> &'static str {
        "rgss"
    }
    fn snapshot_schema(&self) -> u32 {
        0
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({"profile":self.config.version,"location":self.location,"fullscreen_toggles":self.fullscreen_toggles,"graphics_frames":self.frames,"masked_transition_frames":self.masked_frames,"first_visible_ms_from_adapter_creation":self.first_image_ms})).unwrap_or_default()
    }
    fn step(
        &mut self,
        h: &mut dyn HostServices,
        input: InputFrame,
        _budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        self.tick(h, input).map_err(|e| Error::Io(format!("{e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("RGSS VM snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("RGSS VM snapshot"))
    }
}
struct Factory;
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(
        &self,
        client: ClientId,
        spec: &crysirror_runtime::model::ClientSpec,
    ) -> Result<Box<dyn VmAdapter>> {
        let config: Config =
            serde_json::from_value(spec.config.clone()).context("RGSS configuration")?;
        ensure!(
            (1..=3).contains(&config.version),
            "unsupported RGSS generation"
        );
        VfsPath::new(Mount::Asset, &config.scripts)?;
        Ok(Box::new(Adapter {
            preparing: true,
            location: Default::default(),
            fullscreen_toggles: 0,
            audio: Default::default(),
            movie: None,
            keys: None,
            window: None,
            client,
            config,
            worker: None,
            display: Default::default(),
            next_time: 0,
            period_remainder: 0,
            ended: false,
            pressed: 0,
            started: std::time::Instant::now(),
            first_image_ms: None,
            frames: 0,
            masked_frames: 0,
            captures: Default::default(),
            next_capture: 0,
        }))
    }
}
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register("rgss", Arc::new(Factory))
}
