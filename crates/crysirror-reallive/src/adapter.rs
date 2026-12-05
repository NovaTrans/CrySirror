// SPDX-License-Identifier: MPL-2.0
//! Native syscall translation only. Draws, glyph reveal, UI, audio and media
//! are engine-owned services. No pixel buffer, renderer or mixer lives here.
use crate::{
    resources::Resources,
    vm::{
        Archive, Gameexe, Machine, Next, Nls, RunResult, VmEvent,
        bytecode::{Command, CommandKind},
        machine::{FrameKind, IntTarget},
    },
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{
        AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, EngineQuery, HostServices,
        InputFrame, MediaPhase, MediaRequest, PcmBus, buttons,
    },
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
/// Engine layer every scene layer hangs under (screen shake moves it).
const SCENE_ROOT: u32 = 9;
/// Canvas presented while the draw mode is manual.
const SHOWN: u32 = 1000;
mod commands;
mod extended;
mod objects;
mod cursor;
mod tone;
mod selection;
mod window_buttons;
use commands::colour as commands_colour;
use std::{collections::BTreeMap, rc::Rc, sync::Arc};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub root: String,
    #[serde(default = "font")]
    pub font_alias: String,
    #[serde(default)]
    pub encoding: Option<String>,
    #[serde(default)]
    pub start_scene: Option<i32>,
    #[serde(default)]
    pub optical_disc_check: OpticalDiscPolicy,
}
/// Native portable-host policy, separate from any disc verification result.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OpticalDiscPolicy {
    #[default]
    DisabledForNativeHost,
    Strict,
}
fn font() -> String {
    "default".into()
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        if !self.root.is_empty() {
            let p = VfsPath::new(Mount::Asset, &self.root).map_err(|e| anyhow::anyhow!("{e}"))?;
            ensure!(
                p.relative() == self.root,
                "canonical RealLive root required"
            );
        }
        ensure!(!self.font_alias.is_empty(), "font alias required");
        if let Some(n) = &self.encoding {
            n.parse::<Nls>()?;
        }
        Ok(())
    }
}
#[derive(Debug)]
enum Wait {
    Time {
        until: u64,
        cancel: bool,
    },
    Click {
        record: Option<(IntTarget, IntTarget)>,
    },
    Media {
        cancel: bool,
    },
    Audio {
        channel: u32,
    },
    /// A sound wait a click or key also ends (`PCMWAITKEY`, `koePlayExC`).
    AudioKey {
        channel: u32,
    },
    /// `ShakeScreen*Ex` / `ShakeLayers*Ex`: until the shake ended.
    ShakeEnd {
        layer: bool,
    },
    /// `grpPan` / `grpShift` / `grpSlide` running.
    Pan(extended::Pan),
    /// `PCMEVENT_WAIT`: until the event finished.
    PcmEvent(i32),
    /// `FLUSHWAIT` / `PIKACHUWAIT`: until the screen flash ends.
    Flash,
    /// `ShowBackground` / `MESSAGE_ERASE`: the windows stay hidden until a
    /// click (original `ShowBackground` long operation).
    ShowBackground,
    /// `MsgBox`: until one of the engine dialog's buttons is chosen.
    MessageBox {
        ids: Vec<u32>,
        values: Vec<i32>,
    },
    Reveal {
        layer: u32,
    },
    /// `shake(spec)`: `#SHAKE` steps `(x, y, wait ms)` played once over the
    /// whole screen (upstream `shake::Shake::offset`, pattern kind).
    Shake {
        steps: Vec<(i32, i32, i32)>,
        start: u64,
    },
    /// The window filled up: a click clears it and the rest of the text
    /// continues on the new page (upstream `PauseKind::PageFull`).
    PageFull {
        window: u32,
        rest: String,
    },
    /// `grpZoom`: `from` → `to` of DC `source` stretched onto `dest` of DC 0
    /// (upstream `longop::ZoomOp`).
    Zoom {
        source: u32,
        from: [f32; 4],
        to: [f32; 4],
        dest: [f32; 4],
        start: u64,
        time: u64,
    },
    Pause {
        kind: u16,
        window: u32,
    },
    Name {
        local: bool,
        fields: Vec<(i32, u32)>,
    },
    Choice(Box<selection::Selection>),
}
pub struct RealLiveVm {
    client: ClientId,
    config: Config,
    machine: Option<Machine>,
    resources: Option<Rc<std::cell::RefCell<Resources>>>,
    object_assets:Option<Rc<objects::ObjectAssets>>,
    tone_pool:crysirror_tasks::TaskPool,
    pending_tone:Option<tone::PendingTone>,
    tone_images:tone::ToneImages,
    image_pending:bool,
    /// Engine layers of the VM's objects, as last submitted.
    object_layers: BTreeMap<u32, Value>,
    /// Engine layers of open text-window frames.
    waku_ids: Vec<u32>,
    toolbar: window_buttons::Toolbar,
    /// Generated `#SEL` reveal rule images by style row.
    rules: BTreeMap<String, String>,
    /// Rotates SE voices over channels 32..48.
    se_serial: u32,
    /// Motion transition styles shown as crossfades, with counts.
    approximated: BTreeMap<i32, u64>,
    /// Text that did not fit the window, shown after a click on a new page.
    page_rest: Option<String>,
    wait: Option<Wait>,
    pending_audio: Option<(u64, Option<u32>)>,
    width: u32,
    height: u32,
    last_down: u64,
    button_state: [i32; 2],
    timers: [[u64; 256]; 2],
    title: String,
    menu: bool,
    syscom: BTreeMap<i32, i32>,
    window: u32,
    pen: BTreeMap<u32, [i32; 2]>,
    sizes: BTreeMap<u32, i32>,
    color: u32,
    fast_text: bool,
    hide_cursor: bool,
    cursor_definitions: std::collections::BTreeSet<i32>,
    published_cursor: Option<i32>,
    pending_cursor: Option<cursor::PendingCursor>,
    optical_disc_checks: u64,
    grp_closes: bool,
    wipe_closes: bool,
    draw_stack: Vec<String>,
    frames: u64,
    api_calls: u64,
    opcode_counts: BTreeMap<String, u64>,
    last_error: Option<String>,
    input_used: bool,
    /// Original draw mode is manual (1:30:22): the screen shows the frozen
    /// copy of DC 0 (canvas `SHOWN`) until `refresh`.
    manual: bool,
    /// State of the adopted original modules beyond the first bridge.
    ext: extended::Ext,
}
impl RealLiveVm {
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            client,
            config,
            machine: None,
            resources: None,
            object_assets:None,
            tone_pool:crysirror_tasks::TaskPool::new("reallive-tone",1,2)?,
            pending_tone:None,
            tone_images:Default::default(),
            image_pending:false,
            wait: None,
            pending_audio: None,
            width: 640,
            height: 480,
            last_down: 0,
            button_state: [0; 2],
            timers: [[0; 256]; 2],
            title: String::new(),
            menu: true,
            syscom: BTreeMap::new(),
            window: 0,
            pen: BTreeMap::new(),
            sizes: BTreeMap::new(),
            color: 0,
            fast_text: false,
            hide_cursor: false,
            cursor_definitions: Default::default(),
            published_cursor: None,
            pending_cursor: None,
            optical_disc_checks: 0,
            grp_closes: false,
            wipe_closes: false,
            draw_stack: vec![],
            frames: 0,
            api_calls: 0,
            opcode_counts: BTreeMap::new(),
            last_error: None,
            input_used: false,
            object_layers: BTreeMap::new(),
            waku_ids: Vec::new(),
            toolbar: Default::default(),
            rules: BTreeMap::new(),
            se_serial: 0,
            approximated: BTreeMap::new(),
            page_rest: None,
            manual: false,
            ext: Default::default(),
        })
    }
    fn boot(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let storage = h.storage(self.client).map_err(err)?;
        let mut r = Resources::new(storage, self.config.root.clone());
        let ini = r.file("", "Gameexe.ini")?.context("Gameexe.ini absent")?;
        let seen = r.file("", "Seen.txt")?.context("Seen.txt absent")?;
        let configured = self.config.encoding.as_deref().unwrap_or("sjis").parse()?;
        let ini_bytes = r.read(&ini)?;
        let mut exe = Gameexe::from_bytes(&ini_bytes, configured);
        let mut loose = BTreeMap::new();
        for name in r.storage.list(Mount::Asset, &r.root).map_err(err)? {
            let upper = name.to_ascii_uppercase();
            if upper.is_ascii()
                && upper.len() == 12
                && upper.starts_with("SEEN")
                && upper.ends_with(".TXT")
            {
                if let Ok(number) = upper[4..8].parse::<i32>() {
                    let path = if r.root.is_empty() {
                        name
                    } else {
                        format!("{}/{}", r.root, name)
                    };
                    loose.insert(number, r.read(&path)?);
                }
            }
        }
        let bytes = r.read(&seen)?;
        let mut archive = Archive::from_parts(
            bytes.clone(),
            loose.clone(),
            exe.str("REGNAME").unwrap_or(""),
            configured,
        )?;
        if self.config.encoding.is_none() {
            if let Some(nls) = archive.probable_encoding() {
                if nls != configured {
                    exe = Gameexe::from_bytes(&ini_bytes, nls);
                    archive =
                        Archive::from_parts(bytes, loose, exe.str("REGNAME").unwrap_or(""), nls)?;
                }
            }
        }
        let exe = Rc::new(exe);
        let archive = Rc::new(archive);
        let mut vm = Machine::new(archive, exe.clone())?;
        if let Some(s) = self.config.start_scene {
            vm.jump(s, 0)?;
        }
        let mode = exe.int("SCREENSIZE_MOD").unwrap_or(0);
        [self.width, self.height] = match mode {
            1 => [800, 600],
            2 => [1024, 768],
            3 => [1280, 960],
            4 => [1600, 1200],
            _ => [640, 480],
        };
        self.grp_closes = exe.int("GRPCOM_WINDOWCLOSE").unwrap_or(0) != 0;
        self.wipe_closes = exe.int("WAIP_WINDOWCLOSE").unwrap_or(0) != 0;
        self.resources = Some(Rc::new(std::cell::RefCell::new(r)));
        vm.sys.mouse_cursor = exe.int("MOUSE_CURSOR").unwrap_or(0);
        let mut ops = Vec::new();
        for id in 0..16 {
            ops.push(json!({"op":"create","id":id,"width":self.width,"height":self.height}));
        }
        ops.push(json!({"op":"present","id":0,"layer":0,"parent":SCENE_ROOT}));
        // One root for DC 0, objects and windows, so the whole screen can move.
        self.submit(h, json!({"layers":[{"op":"put","layer":{"id":SCENE_ROOT,"rect":[0,0,self.width,self.height],"paint":{"kind":"solid","color":[0,0,0,0]}}}]}))?;
        self.submit(h, json!({"canvases":ops}))?;
        self.install_object_assets(h, &mut vm)?;
        self.load_global(&mut vm, h)?;
        if let Some(name) = exe.str("CGTABLE_FILENAME").map(str::to_owned).filter(|n| !n.is_empty()) {
            // Absent tables leave CG mode empty, as in the original.
            match self.load_cg_table(&name) {
                Ok(table) => vm.sys.cg_table = Some(Rc::new(table)),
                Err(e) if format!("{e:#}").contains("not found") => {}
                Err(e) => return Err(e),
            }
        }
        self.machine = Some(vm);
        Ok(())
    }
    fn submit(&mut self, h: &mut dyn HostServices, batch: Value) -> Result<()> {
        if std::env::var_os("CRYSIRROR_REALLIVE_TRACE").is_some() {
            if let Some(m) = &self.machine {
                eprintln!("[reallive {}:{}] {}", m.scene_number(), m.line, batch);
            } else {
                eprintln!("[reallive] {batch}");
            }
        }
        h.submit_engine(self.client, 1, &serde_json::to_vec(&batch)?)
            .map_err(err)?;
        self.api_calls += 1;
        Ok(())
    }
    /// Manual draw mode (upstream `DrawMode::Manual`): the screen keeps the
    /// last refreshed picture. DC 0 is frozen into canvas `SHOWN`, which is
    /// presented instead; `refresh` replaces it with DC 0 (shared nodes).
    fn set_manual(&mut self, h: &mut dyn HostServices, manual: bool) -> Result<()> {
        if manual == self.manual {
            return Ok(());
        }
        self.manual = manual;
        let ops = if manual {
            vec![
                json!({"op":"create","id":SHOWN,"width":self.width,"height":self.height}),
                json!({"op":"copy","source":0,"destination":SHOWN,"rect":[0,0,self.width,self.height],"position":[0,0],"opacity":255,"replace":true}),
                json!({"op":"present","id":SHOWN,"layer":0,"parent":SCENE_ROOT}),
            ]
        } else {
            vec![json!({"op":"present","id":0,"layer":0,"parent":SCENE_ROOT})]
        };
        self.submit(h, json!({ "canvases": ops }))
    }
    fn refresh_manual(&mut self, h: &mut dyn HostServices) -> Result<()> {
        self.submit(h, json!({"canvases":[{"op":"copy","source":0,"destination":SHOWN,"rect":[0,0,self.width,self.height],"position":[0,0],"opacity":255,"replace":true}]}))
    }
    fn canvas(&mut self, h: &mut dyn HostServices, ops: Vec<Value>) -> Result<()> {
        self.submit(h, json!({"canvases":ops}))
    }
    fn layer(&mut self, h: &mut dyn HostServices, layer: Value) -> Result<()> {
        self.submit(h, json!({"layers":[{"op":"put","layer":layer}]}))
    }
    fn query(&self, h: &mut dyn HostServices, q: EngineQuery) -> Result<Value> {
        Ok(serde_json::from_slice(
            &h.query_engine(self.client, q).map_err(err)?,
        )?)
    }
    fn extent(&self, h: &mut dyn HostServices, id: i32) -> Result<[u32; 2]> {
        let v = self.query(h, EngineQuery::Canvas(u32::try_from(id)?))?;
        Ok([
            v["width"].as_u64().context("canvas width")? as u32,
            v["height"].as_u64().context("canvas height")? as u32,
        ])
    }
    fn resource(&mut self, m: &Machine, kind: &str, name: &str) -> Result<String> {
        self.resources
            .as_ref()
            .context("RealLive resources")?
            .borrow_mut()
            .find(&m.gameexe, kind, name)
    }
    fn image_layer(&self, asset: String, rect: [f32; 4], uv: Option<[f32; 4]>, alpha: u8) -> Value {
        json!({"id":0,"rect":rect,"paint":{"kind":"image","asset":asset},"uv":uv,"opacity":alpha})
    }
    fn tick_wait(
        &mut self,
        m: &mut Machine,
        h: &mut dyn HostServices,
        input: InputFrame,
    ) -> Result<bool> {
        let Some(wait) = self.wait.take() else {
            return Ok(true);
        };
        let pressed = !self.input_used
            && (input.buttons_pressed & (buttons::MOUSE_LEFT | buttons::ENTER | buttons::SPACE)
                != 0
                || input.buttons_down & buttons::MOUSE_LEFT != 0
                    && self.last_down & buttons::MOUSE_LEFT == 0);
        let wait = match wait {
            Wait::Choice(mut selection) => {
                if !self.poll_selection(m, h, input, &mut selection)? {
                    self.wait = Some(Wait::Choice(selection));
                    return Ok(false);
                }
                if let Some(rest) = self.page_rest.take() {
                    self.wait = Some(Wait::PageFull { window: self.window, rest });
                    return Ok(false);
                }
                return Ok(true);
            }
            other => other,
        };
        let done = match &wait {
            Wait::Time { until, cancel } => {
                if *cancel && pressed {
                    self.input_used = true;
                    m.store = 1;
                    true
                } else if h.now_ms() >= *until {
                    if *cancel {
                        m.store = 0;
                    }
                    true
                } else {
                    false
                }
            }
            Wait::Click { record } => {
                if pressed {
                    self.input_used = true;
                    if let Some((x, y)) = record {
                        m.set_target(*x, input.pointer_x)?;
                        m.set_target(*y, input.pointer_y)?;
                    }
                    m.store = 1;
                    true
                } else {
                    false
                }
            }
            Wait::Media { cancel } => {
                let status = match h.media_info(self.client, 0) {
                    Ok(v) => Some(v),
                    Err(Error::NotFound) => None,
                    Err(e) => return Err(err(e)),
                };
                let cancelled = status
                    .is_some_and(|s| matches!(s.phase, MediaPhase::Loading | MediaPhase::Playing))
                    && *cancel
                    && !self.input_used
                    && (input.buttons_pressed
                        & (buttons::MOUSE_LEFT
                            | buttons::MOUSE_RIGHT
                            | buttons::ENTER
                            | buttons::SPACE
                            | buttons::ESCAPE)
                        != 0);
                if status.is_none_or(|s| matches!(s.phase, MediaPhase::Ended | MediaPhase::Stopped))
                    || cancelled
                {
                    self.stop_movie(h)?;
                    self.input_used |= cancelled;
                    true
                } else if status.is_some_and(|s| s.phase == MediaPhase::Failed) {
                    // A failed decoder ends this movie only; the shared media
                    // layer already warned with the resource and its error.
                    log::warn!(
                        "RealLive movie playback failed, continuing without it: shared decoder reported a failed phase"
                    );
                    self.stop_movie(h)?;
                    true
                } else {
                    false
                }
            }
            Wait::Audio { channel } => !h.audio_playing(self.client, *channel).map_err(err)?,
            Wait::AudioKey { channel } => {
                if pressed {
                    self.input_used = true;
                    true
                } else {
                    !h.audio_playing(self.client, *channel).map_err(err)?
                }
            }
            Wait::PcmEvent(number) => !self.ext.pcm_events.contains_key(number),
            Wait::Pan(pan) => {
                let pan = pan.clone();
                let now = h.now_ms();
                let done = self.step_pan(h, &pan, now, m.sys.should_fast_forward())?;
                if done {
                    self.finish_pan(h, &pan)?;
                }
                done
            }
            Wait::ShakeEnd { layer } => {
                if *layer { self.ext.layer_shake.is_none() } else { self.ext.screen_shake.is_none() }
            }
            Wait::Flash => self.ext.flash.as_ref().is_none_or(|f| f.finished(h.now_ms())) || m.sys.should_fast_forward(),
            Wait::ShowBackground => {
                if pressed || m.sys.should_fast_forward() {
                    self.input_used |= pressed;
                    self.set_text_hidden(h, false)?;
                    true
                } else {
                    false
                }
            }
            Wait::MessageBox { ids, values } => {
                let events: Vec<crysirror_scene::ui::UiEvent> =
                    serde_json::from_value(self.query(h, EngineQuery::UiEvents)?)?;
                let pick = events
                    .iter()
                    .find(|e| matches!(e.kind.as_str(), "activate" | "click") && ids.contains(&e.widget.id))
                    .and_then(|e| ids.iter().position(|id| *id == e.widget.id));
                match pick {
                    Some(at) => {
                        m.store = values[at];
                        self.input_used = true;
                        self.close_message_box(h)?;
                        true
                    }
                    None => false,
                }
            }
            Wait::PageFull { window, rest } => {
                let automatic = self.button_pause_ready(m, h);
                if !self.input_used && (pressed || automatic) {
                    self.input_used = true;
                    self.toolbar.pause_started = None;
                    self.toolbar.chars_since_pause = 0;
                    self.clear_window(h, *window)?;
                    let rest = rest.clone();
                    // The continuation may itself fill the page again.
                    self.text(m, h, &rest)?;
                    return Ok(false);
                }
                false
            }
            Wait::Shake { steps, start } => {
                let total: u64 = steps.iter().map(|s| s.2.max(1) as u64).sum();
                let mut t = h.now_ms().saturating_sub(*start);
                let mut offset = (0, 0);
                let done = t >= total || m.sys.should_fast_forward();
                if !done {
                    for &(x, y, wait) in steps.iter() {
                        let wait = wait.max(1) as u64;
                        if t < wait {
                            offset = (x, y);
                            break;
                        }
                        t -= wait;
                    }
                }
                self.submit(h, json!({"layers":[{"op":"put","layer":{"id":SCENE_ROOT,"rect":[offset.0,offset.1,self.width,self.height],"paint":{"kind":"solid","color":[0,0,0,0]}}}]}))?;
                done
            }
            Wait::Zoom { source, from, to, dest, start, time } => {
                let t = if *time == 0 || m.sys.should_fast_forward() {
                    1.0
                } else {
                    (h.now_ms().saturating_sub(*start) as f32 / *time as f32).clamp(0., 1.)
                };
                let mix = |a: f32, b: f32| (a + (b - a) * t).round();
                let area = [mix(from[0], to[0]), mix(from[1], to[1]), mix(from[2], to[2]), mix(from[3], to[3])];
                if area[2] > 0. && area[3] > 0. {
                    let (sx, sy) = (dest[2] / area[2], dest[3] / area[3]);
                    let matrix = [sx, 0., 0., sy, dest[0] - area[0] * sx, dest[1] - area[1] * sy];
                    self.canvas(h, vec![json!({"op":"transform_copy","source":source,"destination":0,"rect":area,"matrix":matrix,"replace":true})])?;
                }
                t >= 1.
            }
            Wait::Reveal { layer } => {
                if pressed {
                    self.input_used = true;
                    let mut ops = vec![json!({"op":"complete_reveal","id":layer})];
                    if !self.query(h, EngineQuery::Layer(layer + 1))?.is_null() {
                        ops.push(json!({"op":"complete_reveal","id":layer+1}));
                    }
                    self.submit(h, json!({"layers":ops}))?;
                    true
                } else {
                    let value = self.query(h, EngineQuery::Layer(*layer))?;
                    let p: crysirror_scene::layer::Paint =
                        serde_json::from_value(value["paint"].clone())?;
                    match p {
                        crysirror_scene::layer::Paint::GlyphRun { glyphs, reveal, .. } => reveal
                            .as_ref()
                            .is_none_or(|r| r.visible_count(glyphs.len()) >= glyphs.len()),
                        _ => bail!("native text layer no longer glyph run"),
                    }
                }
            }
            Wait::Pause { kind, window } => {
                let automatic = self.button_pause_ready(m, h);
                if !self.input_used && (pressed || automatic) {
                    self.input_used = true;
                    self.toolbar.pause_started = None;
                    self.toolbar.chars_since_pause = 0;
                    self.finish_pause(m, h, *kind, *window)?;
                    true
                } else {
                    false
                }
            }
            Wait::Name { local, fields } => {
                let events: Vec<crysirror_scene::ui::UiEvent> =
                    serde_json::from_value(self.query(h, EngineQuery::UiEvents)?)?;
                let submitted = events.iter().any(|e| {
                    (e.kind == "submit" && fields.last().is_some_and(|(_, id)| *id == e.widget.id))
                        || (e.kind == "activate" && e.widget.id == commands::NAME_OK)
                });
                if submitted {
                    let mut values = vec![];
                    for (index, id) in fields {
                        let value = self.query(h, EngineQuery::UiWidget(*id))?;
                        let text = value["text"]
                            .as_str()
                            .context("native name field missing")?
                            .trim()
                            .to_string();
                        if text.is_empty() {
                            bail!("name submission requires nonempty fields");
                        }
                        values.push((*index, text));
                    }
                    for (index, text) in values {
                        m.memory.set_name(*local, index.max(0) as usize, text);
                    }
                    let mut removed: Vec<Value> = fields.iter().flat_map(|(_,id)|[json!({"op":"remove","id":id}),json!({"op":"remove","id":id+1000})]).collect();
                    removed.push(json!({"op":"remove","id":commands::NAME_OK}));
                    self.submit(h,json!({"ui":removed}))?;
                    true
                } else {
                    false
                }
            }
            Wait::Choice(_) => unreachable!("selection polled before the wait match"),
        };
        if !done {
            self.wait = Some(wait);
        } else if let Some(rest) = self.page_rest.take() {
            // The shown page was full: wait for a click before the rest.
            self.wait = Some(Wait::PageFull { window: self.window, rest });
            return Ok(false);
        }
        Ok(done)
    }
    fn poll_audio(&mut self, h: &mut dyn HostServices) -> Result<bool> {
        let Some((ticket, wait_channel)) = self.pending_audio else {
            return Ok(true);
        };
        let status = h.audio_preparation(self.client, ticket).map_err(err)?;
        match status.phase {
            AudioPreparePhase::Pending => Ok(false),
            AudioPreparePhase::Ready => {
                h.release_audio(self.client, ticket).map_err(err)?;
                self.pending_audio = None;
                if let Some(channel) = wait_channel {
                    self.wait = Some(if std::mem::take(&mut self.ext.pending_audio_key) {
                        Wait::AudioKey { channel }
                    } else {
                        Wait::Audio { channel }
                    });
                }
                self.api_calls += 1;
                Ok(true)
            }
            AudioPreparePhase::Failed => {
                let _ = h.release_audio(self.client, ticket);
                self.pending_audio = None;
                // The sound or voice never started, so the command that asked
                // for it completes as if it had ended.
                log::warn!(
                    "RealLive audio unavailable, continuing without it: {}",
                    status.error.unwrap_or_else(|| "preparation failed".into())
                );
                self.api_calls += 1;
                Ok(true)
            }
        }
    }
    fn execute(
        &mut self,
        h: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        if self.last_error.is_some() {
            bail!("RealLive cannot resume after failed service call");
        }
        if self.machine.is_none() {
            self.boot(h)?;
        }
        self.input_used = false;
        match h.media_info(self.client, 0) {
            Ok(s) if matches!(s.phase, MediaPhase::Ended | MediaPhase::Stopped) => {
                self.stop_movie(h)?
            }
            Ok(s) if s.phase == MediaPhase::Failed => {
                // The failed movie is removed like an ended one; the shared
                // media layer has already warned with the resource and error.
                log::warn!(
                    "RealLive movie playback failed, continuing without it: shared decoder reported a failed phase"
                );
                self.stop_movie(h)?
            }
            Ok(_) | Err(Error::NotFound) => {}
            Err(e) => return Err(err(e)),
        }
        for (i, bit) in [buttons::MOUSE_LEFT, buttons::MOUSE_RIGHT]
            .into_iter()
            .enumerate()
        {
            let down = input.buttons_down & bit != 0;
            let was = self.last_down & bit != 0;
            if down && !was || input.buttons_pressed & bit != 0 {
                self.button_state[i] = 1;
            }
            if !down && was {
                self.button_state[i] = 2;
            }
        }
        let mut m = self.machine.take().unwrap();
        m.begin_frame();
        m.sys.clock_ms = h.now_ms();
        m.sys.fast_forward = input.buttons_down & buttons::CTRL != 0;
        if input.buttons_pressed & buttons::MOUSE_LEFT != 0 {
            m.sys.input.clicks.push((input.pointer_x, input.pointer_y));
            m.sys.input.clicks.truncate(8);
        }
        let result = (|| {
            if !self.sync_cursor(&m, h)? {
                return Ok(VmYield::BudgetExhausted);
            }
            if self.pending_audio.is_some() {
                if !self.poll_audio(h)? {
                    return Ok(VmYield::BudgetExhausted);
                }
                // UI voice replay/queued SE can prepare audio while the
                // native PC is already paused and has no syscall to ack.
                if m.pending().is_some() { m.ack(Next::Advance)?; }
            }
            self.tick_extended(&mut m, h, input)?;
            self.restore_button_wait(&m);
            if self.tick_window_buttons(&mut m, h, input)? {
                return Ok(VmYield::BudgetExhausted);
            }
            if !self.tick_wait(&mut m, h, input)? {
                return Ok(VmYield::BudgetExhausted);
            }
            let before = m.instructions;
            while m.instructions - before < u64::from(budget) {
                let remaining = (u64::from(budget) - (m.instructions - before)) as usize;
                match m.run_budget(remaining)? {
                    RunResult::Halted => return Ok(VmYield::Halted),
                    RunResult::BudgetExhausted => break,
                    RunResult::Event(event) => {
                        let next = match event {
                            VmEvent::Command(c) => {
                                if !self.image_pending { *self.opcode_counts.entry(c.op.to_string()).or_default() += 1; }
                                self.command(&mut m, h, input, &c).with_context(|| {
                                    format!(
                                        "{} scene {} line {} parameters {:?}",
                                        c.op,
                                        m.scene_number(),
                                        m.line,
                                        c.params
                                    )
                                })?
                            }
                            VmEvent::Text(text) => {
                                self.text(&mut m, h, &text)?;
                                if self.ext.text_hidden || !self.ext.windows_off.is_empty() {
                                    self.apply_window_visibility(h)?;
                                }
                                Next::Advance
                            }
                        };
                        if self.pending_audio.is_some() || self.image_pending {
                            return Ok(VmYield::BudgetExhausted);
                        }
                        m.ack(next)?;
                        if self.wait.is_some() && !self.tick_wait(&mut m, h, input)? {
                            break;
                        }
                        if m.yield_frame {
                            break;
                        }
                    }
                }
            }
            Ok(VmYield::BudgetExhausted)
        })();
        let result = result.and_then(|y| {
            self.play_queued_se(&mut m, h)?;
            self.persist_global(&m, h)?;
            self.sync_objects(&mut m, h)?;
            self.sync_window_buttons(&m, h)?;
            self.sync_cursor(&m, h)?;
            Ok(y)
        });
        self.last_down = input.buttons_down;
        self.frames += 1;
        self.machine = Some(m);
        result
    }
}
fn err(e: Error) -> anyhow::Error {
    anyhow::anyhow!("{e}")
}
impl VmAdapter for RealLiveVm {
    fn engine_id(&self) -> &'static str {
        "reallive"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn step(
        &mut self,
        h: &mut dyn HostServices,
        i: InputFrame,
        b: u32,
    ) -> crysirror_core::Result<VmYield> {
        if b == 0 {
            return Ok(VmYield::BudgetExhausted);
        }
        match self.execute(h, i, b) {
            Ok(y) => Ok(y),
            Err(e) => {
                let message = format!("{e:#}");
                self.last_error = Some(message.clone());
                Err(Error::Io(message))
            }
        }
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("RealLive VM checkpoint not implemented"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("RealLive VM checkpoint not implemented"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&json!({"vm":"original-reallive-bytecode","frames":self.frames,"engine_api_calls":self.api_calls,"wait":format!("{:?}",self.wait),"scene":self.machine.as_ref().map(Machine::scene_number),"line":self.machine.as_ref().map(|m|m.line),"instructions":self.machine.as_ref().map(|m|m.instructions),"opcodes":self.opcode_counts,"error":self.last_error,"tone_images":{"ready":self.tone_images.ready.len(),"pending":self.image_pending},"rendering":"engine retained Canvas/Layer/GlyphRun/Ui/Media","owns_framebuffer":false,"approximated_transitions":self.approximated,"optical_disc_check":{"policy":self.config.optical_disc_check,"status":if self.optical_disc_checks > 0 {"policy-disabled"} else {"not-requested"},"calls":self.optical_disc_checks,"authentication_performed":false,"verification_result":null,"policy_continuation_store":if self.optical_disc_checks>0 {Some(1)}else{None}}})).unwrap_or_default()
    }
}
pub struct RealLiveFactory;
impl crysirror_runtime::runtime::VmFactory for RealLiveFactory {
    fn create(
        &self,
        c: ClientId,
        s: &crysirror_runtime::model::ClientSpec,
    ) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            s.program.is_empty(),
            "RealLive executes original Seen bytecode"
        );
        Ok(Box::new(RealLiveVm::new(
            c,
            serde_json::from_value(s.config.clone())?,
        )?))
    }
}
pub fn register(r: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    r.register("reallive", Arc::new(RealLiveFactory))
}
