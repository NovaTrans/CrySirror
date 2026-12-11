//! LiveMaker command executor and component model.
//!
//! Evidence references are to the runtime embedded in 102 Processing v1.02
//! (`102.exe` up to the archive at 0x1EE800, sha256 3c69c369…; static IDA
//! analysis only) unless a handler says "chart evidence" (how the game's own
//! LiveNovel charts use an operation) or "inferred". Unimplemented commands,
//! functions and properties fail with their name and the chart position.
//!
//! Execution model: one interpreter thread with a frame stack. A waiting
//! command (`Wait`, `Flip`, `TextIns` with wait, `MovieStop` with wait)
//! keeps its state on its frame and is ticked once per step
//! (`TComWait` 0x1983D0 begin / 0x198428 tick). Component events (message
//! box playback, timers, mouse) are queued and run as handler frames between
//! commands, one handler at a time, unless the top frame's waiting command
//! set `StopEvent` (`TComWait` slot 4 = 0x19849C).
use crate::expr::{self, Env, Func};
use crate::lsb::{Args, Command, Expr, Kind, LabelRef, Script};
use crate::props::p;
use crate::tpword::{TpWord, VarName, Wd};
use crate::value::{self, LValue, Value, Var, VarType, Vars};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

const MAX_FRAMES: usize = 1024;
const MAX_OBJECTS: usize = 16384;
const MAX_EVENTS: usize = 4096;

/// Normalized page key: `\` → `/`, ASCII lower case, `.lsc` → `.lsb`.
pub fn page_key(name: &str) -> String {
    let mut k = name.replace('\\', "/").to_ascii_lowercase();
    if let Some(stem) = k.strip_suffix(".lsc") {
        k = format!("{stem}.lsb");
    }
    k
}

/// LT_* class numbers (102 Processing executable, LT_NONE table at 0x1c429c).
/// These numbers are independent of the object's creation opcode.
const COMPONENT_TYPES: &[(i32, Kind)] = &[
    (2, Kind::BoxNew), (3, Kind::Button), (4, Kind::Cinema), (5, Kind::EditNew),
    (6, Kind::FireNew), (8, Kind::ImgNew), (9, Kind::Caption), (11, Kind::MemoNew),
    (12, Kind::Menu), (13, Kind::MesNew), (14, Kind::ParticleNew), (15, Kind::Timer),
    (16, Kind::Movie), (17, Kind::Sound), (18, Kind::MapImgNew), (19, Kind::WaveNew),
    (20, Kind::TileNew), (21, Kind::SliderNew), (22, Kind::ScrollbarNew),
    (23, Kind::GaugeNew), (24, Kind::CgCaption), (25, Kind::PrevMenuNew),
    (26, Kind::PropMotion), (27, Kind::SaveCabinet),
];

/// What the host gives the machine synchronously.
pub trait Platform {
    fn set_wallpaper(&mut self,_:&str,_:u8,_:[u32;2],_:crysirror_core::service::WallpaperPlacement)->Result<Option<bool>>{Ok(Some(false))}
    fn extract(&mut self, _: &[String], _: bool, _: Option<&str>) -> Result<Option<bool>> { bail!("file extraction unavailable") }
    fn capture_screen(&mut self, _: u8, _: [u32; 2]) -> Result<Option<Arc<[u8]>>> { bail!("screen capture unavailable") }
    fn install_guest_image(&mut self, _: &str, _: &[u8]) -> Result<()> { bail!("guest image presenter unavailable") }
    fn host_action(&mut self,_:crate::host_action::Action)->Result<Option<crate::host_action::Reply>>{bail!("platform has no desktop interaction provider")}
    fn read_selected(&mut self,_:&str)->Result<Option<Vec<u8>>>{Ok(None)}
    /// Pixel size of an image resource, or None when it cannot be decoded.
    fn image_size(&mut self, source: &str) -> Option<[i32; 2]>;
    /// Source-frame cursor for a playing sound in a save slot.
    fn sound_frame(&mut self, object: &str) -> Result<u64>;
    /// Whether the sound started for this object is still producing audio.
    fn sound_playing(&mut self, object: &str) -> bool;
    /// A text resource (CP932), None when absent.
    fn read_text(&mut self, path: &str) -> Result<Option<String>>;
    /// A binary resource, None when absent.
    fn read_bytes(&mut self, path: &str) -> Result<Option<Vec<u8>>>;
    /// Writable per-game data (save slots, status values).
    fn remove_save(&mut self, _: &str) -> Result<()> { bail!("save file removal unavailable") }
    fn write_save(&mut self, name: &str, data: &[u8]) -> Result<()>;
    /// Movie state of an object: None when no movie runs for it, otherwise
    /// (still playing, picture size when known).
    fn movie(&mut self, object: &str) -> Option<(bool, Option<[i32; 2]>)>;
    /// Width in pixels of one text line at a font size.
    fn text_width(&mut self, size: i32, text: &str) -> i32;
    fn list_slots(&mut self) -> Result<Vec<i32>>;
    fn read_save(&mut self, name: &str) -> Result<Option<Vec<u8>>>;
    fn exists(&mut self, path: &str) -> bool;
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Item {
    Char(char),
    /// Style of the following characters until the next marker (a change of
    /// `TDecorate`, reader 0x157DBC): +8 font colour (−1 default), +28 font
    /// name, +36 ruby over the run. Zero display time.
    Style(Style),
    /// Per-glyph speed (`TWdReal` +44) of the following glyphs: after a
    /// glyph the reveal waits TEXTDELAY·speed/256 ms, or −speed ms for a
    /// negative speed (reveal loop 0x15E958). Zero display time.
    Speed(i32),
    /// `<DIV>`: horizontal alignment of the following lines (0 left,
    /// 1 centre, 2 right).
    Align(u8),
    /// Indent: wrapped lines continue at the current x; Undent ends it.
    Indent(bool),
    Break,
    Image(String),
    /// Event name (system marker stripped) and its arguments.
    Event(Vec<String>),
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Style {
    pub color: Option<i32>,
    pub font: String,
    pub ruby: String,
}

fn default_speed() -> i32 {
    50
}

// Read tracking at 0x136d44/0x137fxx uses chart, command index and
// page-in-command. Status is independent of the save slot being replayed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
struct ReadPage { chart: String, command: usize, page: usize }

/// `TLiveMes` playback state (chart evidence for the protocol: INDEX/COUNT
/// pages, TEXTPAUSED, TEXTDELAY, ONPLAYSTART/ONPLAYING/ONNOTIFY/ONPLAYEND/
/// ONIDLE; timing inferred).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Mes {
    pub pages: Vec<Vec<Item>>,
    #[serde(default)]
    pub(crate) history_view: Option<crate::history::View>,
    #[serde(default)]
    read_keys: Vec<Option<ReadPage>>,
    pub page: usize,
    /// Items of the current page already processed.
    pub pos: usize,
    pub playing: bool,
    clock: f64,
    /// Current glyph speed (`Item::Speed`), 50 by default.
    #[serde(default = "default_speed")]
    speed: i32,
}
impl Mes {
    fn clear(&mut self) {
        *self = Mes::default();
    }
    pub fn visible(&self) -> Vec<&Item> {
        self.pages.get(self.page).map(|p| p[..self.pos.min(p.len())].iter().collect()).unwrap_or_default()
    }
    fn page_text(&self) -> String {
        let mut s = String::new();
        for item in self.pages.get(self.page).into_iter().flatten() {
            match item {
                Item::Char(c) => s.push(*c),
                Item::Break => s.push_str("\r\n"),
                _ => {}
            }
        }
        s
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Parent {
    Screen(u8),
    Object(u32),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Motion {
    pub prop: u8,
    from: f64,
    to: f64,
    time: u64,
    elapsed: u64,
    kind: i32,
}

/// One component object.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Object {
    pub kind: Kind,
    pub name: String,
    pub serial: u32,
    pub parent: Parent,
    /// Properties by 0-based runtime index.
    pub props: BTreeMap<u8, Value>,
    pub image_size: Option<[i32; 2]>,
    #[serde(default)]
    pub caption_widths: Vec<i32>,
    pub mes: Option<Mes>,
    #[serde(default)]
    pub gauge: Option<crate::gauge::Gauge>,
    #[serde(default)]
    pub(crate) map_areas: Vec<crate::image_map::Area>,
    #[serde(default)]
    pub(crate) range_sheets: crate::range_control::Sheets,
    timer: u64,
    /// Menu item states by item name: (enabled, selected, checked).
    pub items: BTreeMap<String, (bool, bool, bool)>,
    /// Hidden menu items.
    pub hidden: std::collections::BTreeSet<String>,
    /// Preview menu buttons and the hovered button.
    pub menu: Option<crate::lpm::PrevMenu>,
    /// LiveCinema timeline and its position in 1/60 s frames.
    pub cinema: Option<(crate::lcm::Cinema, f64)>,
    pub hover: Option<usize>,
    /// Property motions of a `TLivePropMotion` object: (target serial, motion).
    pub motions: Vec<(u32, Motion)>,
    /// TLiveWave phase (+204, 0..255) and its millisecond remainder (+208).
    #[serde(default)]
    pub wave: (i32, i64),
    /// TLiveFire heat buffer (rebuilt after a load).
    #[serde(skip)]
    pub fire: Option<crate::fire::Fire>,
    /// TLiveParticle emitter state (restarts after a load).
    #[serde(skip)]
    pub emitter: Option<crate::particle::Emitter>,
    /// TLiveBlurImage copies (0x12C42C/0x129AB0): (properties, age ms,
    /// initial alpha), oldest first; plus the delay clock.
    #[serde(skip)]
    pub ghosts: Vec<(BTreeMap<u8, Value>, i64, i32)>,
    #[serde(skip)]
    ghost_clock: i64,
    /// Particle and fire tracks of a cinema, by track index (created while
    /// the track runs, freed outside it: apply 0x155AB8/0x156D84 → slot 776).
    #[serde(skip)]
    pub track_fx: BTreeMap<usize, TrackFx>,
}

pub enum TrackFx {
    Particles(crate::particle::Emitter, Option<Box<crate::lcm::Cinema>>),
    Fire(crate::fire::Fire),
}
impl Clone for TrackFx {
    fn clone(&self) -> Self {
        match self {
            TrackFx::Particles(e, c) => TrackFx::Particles(e.clone(), c.clone()),
            TrackFx::Fire(f) => TrackFx::Fire(f.clone()),
        }
    }
}
impl std::fmt::Debug for TrackFx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self { TrackFx::Particles(..) => "Particles", TrackFx::Fire(_) => "Fire" })
    }
}
impl Object {
    /// An unnamed drawing-only object (particle pictures).
    pub fn transient(kind: Kind, parent: Parent, props: BTreeMap<u8, Value>) -> Self {
        Self::new(kind, String::new(), u32::MAX, parent, props)
    }
    fn new(kind: Kind, name: String, serial: u32, parent: Parent, props: BTreeMap<u8, Value>) -> Self {
        Self {
            kind,
            name,
            serial,
            parent,
            props,
            image_size: None,
            caption_widths: Vec::new(),
            mes: None,
            gauge: None,
            range_sheets: Default::default(),
            map_areas:Vec::new(),
            timer: 0,
            items: BTreeMap::new(),
            hidden: Default::default(),
            menu: None,
            cinema: None,
            hover: None,
            motions: Vec::new(),
            wave: (0, 0),
            fire: None,
            emitter: None,
            ghosts: Vec::new(),
            ghost_clock: 0,
            track_fx: BTreeMap::new(),
        }
    }
    pub fn prop(&self, id: u8) -> Option<&Value> {
        self.props.get(&id)
    }
    pub fn int(&self, id: u8, default: i32) -> i32 {
        self.prop(id).map_or(default, Value::as_int)
    }
    pub fn flag(&self, id: u8, default: bool) -> bool {
        self.prop(id).map_or(default, Value::truthy)
    }
    pub fn str(&self, id: u8) -> String {
        self.prop(id).map(Value::as_str).unwrap_or_default()
    }
    pub fn is_visual(&self) -> bool {
        !matches!(self.kind, Kind::Sound | Kind::Timer | Kind::PropMotion)
    }
    pub fn caption_text(&self) -> String {
        self.str(p::TEXT).replace("\r\n", "\n").replace("\\n", "\n")
    }
    fn measure_caption(&mut self, host: &mut dyn Platform) {
        let size = self.int(p::FONTHEIGHT, 16).clamp(4, 512);
        self.caption_widths = self.caption_text().split('\n').map(|line| host.text_width(size, line)).collect();
        let lines = self.caption_widths.len() as i32;
        let pitch = size.saturating_add(self.int(p::LINESPACE, 0));
        self.image_size = Some([
            self.caption_widths.iter().copied().max().unwrap_or(0).saturating_add(self.int(p::MARGINX, 0).saturating_mul(2)),
            size.saturating_add((lines - 1).saturating_mul(pitch)).saturating_add(self.int(p::MARGINY, 0).saturating_mul(2)),
        ]);
    }
    pub(crate) fn range_value(&self) -> i32 {
        let min = self.int(p::MIN,0);
        let max = self.int(p::MAX,0);
        let raw = self.int(p::VALUE,0);
        if raw < min { min } else { raw.min(max) }
    }

    pub(crate) fn is_range(&self) -> bool { matches!(self.kind,Kind::SliderNew|Kind::ScrollbarNew) }
    fn gauge_size(&self) -> [i32;2] {
        let [w,h] = self.image_size.unwrap_or([0,0]);
        let mut size = [w/2,h];
        let bar = self.int(p::BARSIZE,0);
        if bar > 0 { size[usize::from(self.flag(p::ORIENTATION,false))] = bar; }
        size
    }
    /// Offset of a picture's zoomed box from LEFT/TOP: PLUS minus the
    /// zoomed (flip-mirrored) OFFSET point, as drawn (rotation is not part of
    /// the hit box).
    pub fn draw_shift(&self) -> [i32; 2] {
        if !matches!(self.kind, Kind::ImgNew | Kind::Button) {
            return [0, 0];
        }
        let Some([iw, ih]) = self.image_size else { return [0, 0] };
        let [zx, zy] = self.zoom();
        let mut o = [self.int(p::OFFSETX, 0), self.int(p::OFFSETY, 0)];
        if self.flag(p::FLIPH, false) { o[0] = iw - 1 - o[0]; }
        if self.flag(p::FLIPV, false) { o[1] = ih - 1 - o[1]; }
        [
            self.int(p::PLUSX, 0) - (f64::from(o[0]) * zx).round() as i32,
            self.int(p::PLUSY, 0) - (f64::from(o[1]) * zy).round() as i32,
        ]
    }
    /// ZOOMX/ZOOMY as native positions use them, 256 = 1: Trunc(FLOATZOOM·256)
    /// for images, tiles, labels and fire (0x12A7A8, 0x135330, 0x131AC4),
    /// 256 for every other control (0x172B38).
    pub fn zoom256(&self) -> [i32; 2] {
        if matches!(self.kind, Kind::ImgNew | Kind::Button | Kind::TileNew | Kind::Caption | Kind::FireNew) {
            self.zoom().map(|z| (z * 256.0).trunc().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32)
        } else {
            [256, 256]
        }
    }
    /// The picture of an image-class control (vmt +0x2F8), mirrored by FLIPH/FLIPV.
    fn picture(&self) -> Option<[i32; 2]> {
        if matches!(self.kind, Kind::ImgNew | Kind::Button | Kind::TileNew) { self.image_size } else { None }
    }
    /// FLOATZOOMX/Y (+320/+330), 1.0 when unset.
    pub fn zoom(&self) -> [f64; 2] {
        [p::FLOATZOOMX, p::FLOATZOOMY].map(|k| self.prop(k).map_or(1.0, Value::as_float))
    }
    /// FLOATANGLE in radians (+216).
    pub fn angle(&self) -> f64 {
        self.prop(p::FLOATANGLE).map_or(0.0, Value::as_float)
    }
    /// Images take their size from the picture times the zoom, at least 1
    /// (0x12A248).
    fn zoomed(&self, axis: usize) -> Option<i32> {
        if self.kind == Kind::FireNew {
            // 0x131B80/0x131C1C: ORIGWIDTH/HEIGHT × zoom, at least 1.
            let orig = self.int(if axis == 0 { p::ORIGWIDTH } else { p::ORIGHEIGHT }, 0);
            return Some(((f64::from(orig) * self.zoom()[axis]).round() as i32).max(1));
        }
        let size = self.image_size?[axis];
        if !matches!(self.kind, Kind::ImgNew | Kind::Button) {
            return Some(size);
        }
        Some(((f64::from(size) * self.zoom()[axis]).round() as i32).max(1))
    }
    pub fn width(&self) -> i32 {
        if self.is_range() { return crate::range_control::Geometry::new(self).size[0]; }
        if self.kind == Kind::GaugeNew { return self.gauge_size()[0]; }
        if self.kind == Kind::CgCaption { return crate::cgcaption::extent(self)[0]; }
        self.prop(p::WIDTH).map(Value::as_int).or(self.zoomed(0)).unwrap_or(0)
    }
    pub fn height(&self) -> i32 {
        if self.is_range() { return crate::range_control::Geometry::new(self).size[1]; }
        if self.kind == Kind::GaugeNew { return self.gauge_size()[1]; }
        if self.kind == Kind::CgCaption { return crate::cgcaption::extent(self)[1]; }
        self.prop(p::HEIGHT).map(Value::as_int).or(self.zoomed(1)).unwrap_or(0)
    }
}

/// One axis of `Machine::screen_pos` for `o` under `parent` placed at `base`.
fn box_axis(o: &Object, parent: Option<&Object>, base: i32, axis: usize) -> i32 {
    let (left, offset, plus, flip) = if axis == 0 {
        (o.int(p::LEFT, 0), o.int(p::OFFSETX, 0), o.int(p::PLUSX, 0), o.flag(p::FLIPH, false))
    } else {
        (o.int(p::TOP, 0), o.int(p::OFFSETY, 0), o.int(p::PLUSY, 0), o.flag(p::FLIPV, false))
    };
    if o.kind == Kind::TileNew {
        return base.saturating_add(left);
    }
    let flip = flip && o.picture().is_some();
    let z = i64::from(o.zoom256()[axis]);
    let rotated = o.angle() != 0.0 && matches!(o.kind, Kind::ImgNew | Kind::Button);
    let poszoomed = o.flag(p::POSZOOMED, false) && !rotated;
    let (left, offset, plus) = (i64::from(left), i64::from(offset), i64::from(plus));
    if poszoomed {
        if let (Some(po), Some(own)) = (parent, o.picture()) {
            if let Some(pic) = po.picture().filter(|_| i64::from(po.zoom256()[axis]) == z) {
                let shown = if axis == 0 { po.width() } else { po.height() };
                if shown > 0 {
                    let s = ((f64::from(pic[axis]) / f64::from(shown) * 65536.0).trunc() as i64).max(1);
                    let v = if flip { (i64::from(pic[axis]) - (left - offset) - i64::from(own[axis])) << 16 } else { (left - offset) << 16 };
                    let q = v / s + i64::from(v % s > 0x7FFF);
                    return (i64::from(base) + q + plus).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                }
            }
        }
    }
    let zoffset = if z == 256 { offset } else { z * offset / 256 };
    let size = i64::from(if axis == 0 { o.width() } else { o.height() });
    let shift = if flip { size - 1 - zoffset } else { zoffset };
    let left = if poszoomed { z * left / 256 } else { left };
    (i64::from(base) + left - shift + plus).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Command state kept while a waiting command is in progress.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
enum Pending {
    /// `TComWait`: condition, remaining ms (0 = condition only), first-tick
    /// skip counter.
    Wait { calc: Expr, remaining: i64, skip: u32, stop: bool },
    Flip { stop: bool },
    /// TextIns with wait: until the box stops playing its last page.
    Text { object: String, stop: bool },
    /// MovieStop with wait: until the fade time has passed.
    Time { until: u64, stop: bool },
}
impl Pending {
    fn stop(&self) -> bool {
        match self {
            Pending::Wait { stop, .. } | Pending::Flip { stop } | Pending::Text { stop, .. } | Pending::Time { stop, .. } => *stop,
        }
    }
}

#[derive(Clone, Debug)]
struct Frame {
    page: String,
    script: Arc<Script>,
    pc: usize,
    level: usize,
    pending: Option<Pending>,
    /// Caller's `@ParamStr` and `@Sender`, restored on return.
    saved_params: Vec<String>,
    saved_sender: String,
    result: Option<String>,
    event: bool,
}

/// Audio work for the adapter.
#[derive(Clone, Debug, PartialEq)]
pub enum Sound {
    Play { object: String, source: String, looping: bool, volume: i32, start_frame: u64 },
    /// Movie component playback through the shared media service.
    Movie { object: String, source: String, looping: bool, volume: i32 },
    Stop { object: String, fade_ms: u32 },
    Volume { object: String, volume: i32 },
}

/// One screen transition in progress (`TComFlip`, 0x19B124/0x19B638).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Flip {
    pub serial: u32,
    pub wipe: i32,
    pub time: u64,
    pub elapsed: u64,
    pub reverse: bool,
    pub from: u8,
    delete: bool,
    /// Wipe parameters 1/2 (0x19AEA8 +52/+56) and the mask source (+60).
    #[serde(default)]
    pub params: [i32; 2],
    #[serde(default)]
    pub source: String,
}

#[derive(Clone, Copy, Debug)]
pub struct Input {
    pub left_click: bool,
    pub right_click: bool,
    pub left_released: bool,
    pub right_released: bool,
    pub left_down: bool,
    pub right_down: bool,
    pub pointer: [i32; 2],
    /// Windows virtual-key state; 256 = wheel down, 257 = wheel up
    /// (inferred from chart use beside the advance and history keys).
    pub keys_down: [bool; 258],
    pub keys_clicked: [bool; 258],
}
impl Default for Input {
    fn default() -> Self {
        Self {
            left_click: false,
            right_click: false,
            left_released: false,
            right_released: false,
            left_down: false,
            right_down: false,
            pointer: [0, 0],
            keys_down: [false; 258],
            keys_clicked: [false; 258],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Yield {
    Budget,
    Frame,
    Halted,
}

#[derive(Clone, Debug)]
struct Event {
    sender: String,
    handler: String,
    params: Vec<String>,
}

#[derive(Default)]
struct PointerState {
    hover: Option<u32>,
    captured: [Option<u32>; 2],
    range_hold: Option<crate::range_control::Hold>,
    position: Option<[i32; 2]>,
}

pub struct Machine {
    pages: BTreeMap<String, Arc<Script>>,
    frames: Vec<Frame>,
    pub vars: Vars,
    sys: BTreeMap<String, Value>,
    temp_target: Option<LValue>,
    var_stack: Vec<Vec<(LValue, Value)>>,
    params: Vec<String>,
    sender: String,
    pub objects: BTreeMap<String, Object>,
    constructing: Option<Object>,
    memory_files:BTreeMap<String,Arc<[u8]>>,
    temporary_exports:BTreeMap<String,Arc<[u8]>>,
    yielding_commands:BTreeMap<String,BTreeSet<usize>>,
    journal:Option<expr::EvalJournal>,
    suspended:bool,
    next_serial: u32,
    pub primary: u8,
    pub flip: Option<Flip>,
    flip_serial: u32,
    pub sounds: Vec<Sound>,
    events: VecDeque<Event>,
    histories: BTreeMap<String, crate::history::Log>,
    read_pages: BTreeSet<ReadPage>,
    /// Last committed read mark and its message box (written as the pending
    /// mark of the status section, 0x13AEB8).
    last_read: Option<(ReadPage, String)>,

    random: u64,
    pub now: u64,
    dt: u64,
    start: u64,
    pub input: Input,
    pointer_state: PointerState,
    pub executed: u64,
    updates: u64,
    halted: bool,
    /// LPB exit chart, run by the engine destructor (0x1964B8 → 0x195054)
    /// after Terminate (0x19DBA8 posts WM_CLOSE) or a window close.
    pub exit_page: Option<String>,
    last_at: Option<(String, usize)>,
    closing: Option<bool>,
    pub screen: [i32; 2],
    pub display_modes: Vec<crysirror_win32::user32::extra::DisplayMode>,
    pub title: String,
    pub db: crate::db::Db,
    /// Persisted status values loaded at boot (scope 3 / project settings).
    status_store: BTreeMap<String, Value>,
    captions: BTreeMap<i32, String>,
}

/// One call level in a save.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct SavedFrame {
    page: String,
    pc: usize,
    level: usize,
    pending: Option<Pending>,
    saved_params: Vec<String>,
    saved_sender: String,
    result: Option<String>,
    event: bool,
}

/// CrySirror save slot (not LiveMaker's own save layout).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct SaveState {
    #[serde(default)]
    sound_frames: BTreeMap<String, u64>,
    #[serde(default)]
    clock_ms: Option<u64>,
    format: String,
    caption: String,
    frames: Vec<SavedFrame>,
    vars: Vec<Var>,
    sys: BTreeMap<String, Value>,
    #[serde(default)]
    temp_target: Option<LValue>,
    #[serde(default)]
    var_stack: Vec<Vec<(LValue, Value)>>,
    params: Vec<String>,
    sender: String,
    objects: Vec<Object>,
    next_serial: u32,
    primary: u8,
    flip: Option<Flip>,
    db: crate::db::Db,
    #[serde(default)]
    history: Vec<String>,
    #[serde(default)]
    histories: BTreeMap<String,crate::history::Log>,
    #[serde(default)]
    history_max: BTreeMap<String, i32>,
}
const SAVE_FORMAT: &str = "crysirror-livemaker-save-2";
/// Slot files: `SLOT_MAGIC`, then bincode 1.3 (`DefaultOptions`, varint
/// integers) of `SaveState`, at most `MAX_SLOT_BYTES`.
const SLOT_MAGIC: &[u8; 8] = b"CSLMSAV2";
const MAX_SLOT_BYTES: u64 = 256 << 20;

fn slot_file(slot: i32) -> String {
    format!("slot{slot:05}.sav")
}

fn slot_codec() -> impl bincode::Options {
    use bincode::Options;
    bincode::DefaultOptions::new().with_limit(MAX_SLOT_BYTES)
}

fn encode_slot(state: &SaveState) -> Result<Vec<u8>> {
    use bincode::Options;
    let mut out = SLOT_MAGIC.to_vec();
    slot_codec().serialize_into(&mut out, state).context("encode LiveMaker save slot")?;
    Ok(out)
}

fn decode_slot(bytes: &[u8]) -> Result<SaveState> {
    use bincode::Options;
    let body = bytes.strip_prefix(SLOT_MAGIC.as_slice()).context("not a CrySirror LiveMaker save slot")?;
    let state: SaveState = slot_codec().deserialize(body).context("decode LiveMaker save slot")?;
    ensure!(state.format == SAVE_FORMAT, "save slot has format {}", state.format);
    Ok(state)
}

#[derive(Debug)]
pub(crate) struct AwaitHost;
impl std::fmt::Display for AwaitHost {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str("LiveMaker is waiting for the host")}}
impl std::error::Error for AwaitHost {}

fn may_yield(e:&Expr)->bool{
    e.entries.iter().any(|entry|matches!(entry.func,Some(0x7d|0x87..=0x89|0x94..=0x97|0xa6..=0xa8)))
}

fn truthy_or(e:&Expr,cx:&mut Ctx<'_>,default:bool)->Result<bool>{
    Ok(cx.eval_or(e,Value::Flag(default))?.truthy())
}

/// The machine borrowed together with the host for one step.
struct Ctx<'a> {
    m: &'a mut Machine,
    host: &'a mut dyn Platform,
}

impl Machine {
    pub fn new(pages: BTreeMap<String, Arc<Script>>, entry: &str, screen: [i32; 2]) -> Result<Self> {
        let yielding_commands=pages.iter().map(|(key,chart)|{
            let indices=chart.commands.iter().enumerate().filter_map(|(pc,c)|{
                c.args.expressions().iter().any(|e|may_yield(e)).then_some(pc)
            }).collect();
            (key.clone(),indices)
        }).collect();
        let mut m = Self {
            pages,
            frames: Vec::new(),
            vars: Vars::default(),
            sys: BTreeMap::new(),
            params: Vec::new(),
            sender: String::new(),
            objects: BTreeMap::new(),
            constructing: None,
            memory_files:BTreeMap::new(), temporary_exports:BTreeMap::new(),
            yielding_commands,journal:None,suspended:false,
            next_serial: 1,
            primary: 0,
            flip: None,
            flip_serial: 0,
            sounds: Vec::new(),
            events: VecDeque::new(),
            histories: BTreeMap::from([(String::new(),Default::default())]),
            read_pages: Default::default(),
            last_read: None,

            random: 0x2545_F491_4F6C_DD1D,
            now: 0,
            dt: 0,
            start: 0,
            input: Input::default(),
            pointer_state: PointerState::default(),
            executed: 0,
            updates: 0,
            halted: false,
            exit_page: None,
            last_at: None,
            closing: None,
            screen,
            display_modes: Vec::new(),
            title: String::new(),
            db: crate::db::Db::default(),
            status_store: BTreeMap::new(),
            captions: BTreeMap::new(),
            temp_target: None,
            var_stack: Vec::new(),
        };
        m.push_frame(entry, 0, Vec::new(), None, false)?;
        Ok(m)
    }

    /// Project system settings are global, value-keeping variables.
    pub fn declare_status(&mut self, name: &str, value: Value) -> Result<()> {
        let ty = match &value {
            Value::Int(_) => VarType::Int,
            Value::Float(_) => VarType::Float,
            Value::Flag(_) => VarType::Flag,
            _ => VarType::Str,
        };
        if self.vars.iter().any(|v| v.keep && v.name.eq_ignore_ascii_case(name)) {
            // Already restored from save.dat.
            return Ok(());
        }
        let value = self.status_store.get(name).cloned().map_or(value, |v| v.coerce(ty));
        self.vars.push(Var { name: name.into(), ty, value, private: false, level: None, keep: true })
    }

    /// The status section of the original `save.dat`: persistent variables
    /// become variables at once (0x187184 creates them; a later VarNew of a
    /// persistent name keeps the value), then read marks, `@CGDither` and
    /// persistent tables.
    pub fn load_native_status(&mut self, s: &crate::native_save::Status) -> Result<()> {
        for v in &s.vars {
            let ty = VarType::from_param(v.ty)?;
            let value = if v.dims.is_empty() && v.values.len() == 1 { v.values[0].clone() } else { Value::Array(v.values.clone()) };
            let existing = self.vars.iter().position(|x| x.keep && x.name.eq_ignore_ascii_case(&v.name));
            if let Some(i) = existing {
                self.vars.remove(i);
            }
            self.vars.push(Var { name: v.name.clone(), ty, value, private: false, level: None, keep: true })?;
        }
        self.read_pages = s
            .marks
            .charts
            .iter()
            .flat_map(|(chart, marks)| marks.iter().map(move |(command, page)| ReadPage { chart: page_key(chart), command: *command as usize, page: *page as usize }))
            .collect();
        self.sys.insert("@cgdither".into(), Value::Flag(s.cg_dither));
        self.db.tables.retain(|t| !t.keep);
        for t in &s.tables {
            self.db.tables.push(t.to_table()?);
        }
        Ok(())
    }

    /// Current status in the original layout.
    pub fn native_status(&self) -> Result<crate::native_save::Status> {
        use crate::native_save::{NativeTable, NativeVar, ReadMarks, Status};
        let vars = self
            .vars
            .iter()
            .filter(|v| v.keep)
            .map(|v| {
                let ty = match v.ty { VarType::Int => 1, VarType::Float => 2, VarType::Flag => 3, VarType::Str => 4 };
                let (dims, values) = match &v.value {
                    // One-dimensional arrays (inferred: our arrays have no
                    // declared bounds).
                    Value::Array(a) => (vec![a.len() as u32], a.clone()),
                    other => (Vec::new(), vec![other.clone()]),
                };
                NativeVar { ty, name: v.name.clone(), dims, values, keep: true, reserved: 0, level: -1, private: false }
            })
            .collect();
        let mut charts: Vec<(String, Vec<(u32, u32)>)> = Vec::new();
        for r in &self.read_pages {
            let mark = (r.command as u32, r.page as u32);
            match charts.last_mut() {
                Some((c, marks)) if *c == r.chart => marks.push(mark),
                _ => charts.push((r.chart.clone(), vec![mark])),
            }
        }
        let (pending_command, pending_page, pending_box) =
            self.last_read.as_ref().map_or((0, 0, String::new()), |(r, b)| (r.command as i32, r.page as i32, b.clone()));
        Ok(Status {
            vars,
            marks: ReadMarks { charts, pending_chart: String::new(), pending_command, pending_page, pending_box },
            cg_dither: self.sys.get("@cgdither").is_some_and(Value::truthy),
            tables: self.db.tables.iter().filter(|t| t.keep).map(NativeTable::from_table).collect::<Result<_>>()?,
        })
    }

    /// Rewrite the status entry of `save.dat` (0x1965CC), keeping the slots.
    fn write_status_file(&mut self, host: &mut dyn Platform) -> Result<()> {
        use crate::native_save as ns;
        let status = ns::write_status(&self.native_status()?)?;
        let old = host.read_save(ns::FILE)?;
        let file = ns::put_entry(old.as_deref(), ns::STATUS_ENTRY, &status)?;
        host.write_save(ns::FILE, &file)
    }

    /// Status values saved by an earlier CrySirror session (JSON object; read
    /// only when no `save.dat` exists).
    pub fn load_status(&mut self, bytes: &[u8]) -> Result<()> {
        self.status_store = serde_json::from_slice(bytes).context("LiveMaker status file")?;
        Ok(())
    }
    pub(crate) fn load_read_pages(&mut self, bytes:&[u8]) -> Result<()> {
        self.read_pages = serde_json::from_slice(bytes).context("LiveMaker read flags")?;
        Ok(())
    }


    pub fn system_value(&self, name: &str) -> Option<&Value> {
        self.sys.get(name)
    }
    pub fn set_system_value(&mut self, name: &str, value: Value) {
        self.sys.insert(name.into(), value);
    }
    pub fn halted(&self) -> bool {
        self.halted
    }
    /// Start shutdown: the exit chart runs, then status values are written
    /// and the machine halts.
    pub fn close(&mut self) {
        if self.closing.is_none() && !self.halted {
            self.closing = Some(false);
        }
    }
    /// The page and command of the last executed command (diagnostics).
    pub fn last_position(&self) -> Option<String> {
        self.last_at.as_ref().map(|(page, pc)| format!("{page}:{pc}"))
    }
    pub fn depth(&self) -> usize {
        self.frames.len()
    }
    pub fn position(&self) -> Option<(&str, usize)> {
        self.frames.last().map(|f| (f.page.as_str(), f.pc))
    }
    pub fn stack(&self) -> Vec<String> {
        self.frames.iter().map(|f| format!("{}:{}{}", f.page, f.pc, if f.event { "*" } else { "" })).collect()
    }
    pub fn global(&self, name: &str) -> Option<&Value> {
        self.vars.find(name, 0).map(|i| &self.vars.get(i).value)
    }
    fn level(&self) -> usize {
        self.frames.len()
    }

    fn script(&self, page: &str) -> Result<Arc<Script>> {
        self.pages.get(&page_key(page)).cloned().with_context(|| format!("LiveMaker page '{page}' is not in the project"))
    }

    fn push_frame(&mut self, page: &str, label: u32, params: Vec<String>, result: Option<String>, event: bool) -> Result<()> {
        ensure!(self.frames.len() < MAX_FRAMES, "LiveMaker call depth limit");
        let script = self.script(page)?;
        ensure!((label as usize) <= script.commands.len(), "LiveMaker label {label} outside '{page}'");
        let saved_params = std::mem::replace(&mut self.params, params);
        let level = self.frames.len() + 1;
        self.frames.push(Frame {
            page: page_key(page),
            script,
            pc: label as usize,
            level,
            pending: None,
            saved_params,
            saved_sender: self.sender.clone(),
            result,
            event,
        });
        Ok(())
    }

    /// Return from the top frame (`Exit` or running off the chart).
    fn pop_frame(&mut self) -> Result<()> {
        let frame = self.frames.pop().context("return without a frame")?;
        self.vars.drop_level(frame.level);
        self.params = frame.saved_params;
        self.sender = frame.saved_sender;
        if let Some(target) = frame.result.filter(|r| !r.is_empty()) {
            let value = self.sys.get("@result").cloned().unwrap_or(Value::Str(String::new()));
            let lv = self.parse_target(&target)?;
            self.write_var(&lv, value)?;
        }
        Ok(())
    }

    /// A Call result target: `name` or `name[index]` with a variable or
    /// integer index (chart evidence: `result=s[i]`).
    fn parse_target(&mut self, text: &str) -> Result<LValue> {
        let Some(open) = text.find('[') else { return Ok(LValue::var(text)) };
        let name = text[..open].trim().to_owned();
        let mut index = Vec::new();
        let mut rest = &text[open..];
        while let Some(stripped) = rest.strip_prefix('[') {
            let close = stripped.find(']').context("result index without ]")?;
            let inner = stripped[..close].trim();
            let v = if inner.chars().all(|c| c.is_ascii_digit() || c == '-') && !inner.is_empty() {
                value::parse_int(inner).unwrap_or(0)
            } else {
                self.read_var(inner)?.as_int()
            };
            index.push(v);
            rest = &stripped[close + 1..];
        }
        Ok(LValue { name, index })
    }

    /// `page.lsc` or `page.lsc:label name` handler reference → (page, index).
    fn resolve_handler(&self, handler: &str) -> Result<(String, u32)> {
        let lower = handler.to_ascii_lowercase();
        let (page, label) = match lower.rfind(".lsc:").or_else(|| lower.rfind(".lsb:")) {
            Some(i) => (&handler[..i + 4], Some(&handler[i + 5..])),
            None => (handler, None),
        };
        let script = self.script(page)?;
        let index = match label {
            None | Some("") => 0,
            Some(name) => script
                .commands
                .iter()
                .position(|c| c.kind == Kind::Label && matches!(&c.args, Args::Name(n) if n == name))
                .with_context(|| format!("label '{name}' not in '{page}'"))? as u32,
        };
        Ok((page.to_owned(), index))
    }

    fn goto(&mut self, target: &LabelRef) -> Result<()> {
        let page = if target.page.is_empty() { self.frames.last().context("no frame")?.page.clone() } else { target.page.clone() };
        let script = self.script(&page)?;
        ensure!((target.label as usize) <= script.commands.len(), "LiveMaker label {} outside '{page}'", target.label);
        let frame = self.frames.last_mut().context("no frame")?;
        frame.page = page_key(&page);
        frame.script = script;
        frame.pc = target.label as usize;
        Ok(())
    }
    /// TComPCReset.Execute (0x19d944). AllClear discards every return
    /// address and its locals, even when called by the only event frame.
    fn restart_at(&mut self, target: &LabelRef) -> Result<()> {
        let page = if target.page.is_empty() {
            self.frames.last().context("reset outside a chart")?.page.clone()
        } else { target.page.clone() };
        let script = self.script(&page)?;
        ensure!(target.label as usize <= script.commands.len(), "reset label outside '{page}'");
        for f in self.frames.drain(..) { self.vars.drop_level(f.level); }
        self.params.clear();
        self.sender.clear();
        self.events.clear();
        self.push_frame(&page, target.label, Vec::new(), None, false)
    }

    /// Loop exits past the chart end (`end=4294967295` when the loop is the
    /// chart's last block) continue at the end of the chart.
    fn set_pc(&mut self, pc: usize) -> Result<()> {
        let frame = self.frames.last_mut().context("no frame")?;
        frame.pc = pc.min(frame.script.commands.len());
        Ok(())
    }

    // ------------------------------------------------------------ variables

    fn read_var(&mut self, name: &str) -> Result<Value> {
        if name.eq_ignore_ascii_case("@temp") && let Some(target) = self.temp_target.clone() {
            return Ok(value::element(&self.read_var(&target.name)?, &target.index));
        }
        if name.starts_with('@') {
            return self.read_system(name);
        }
        let level = self.level();
        let i = self.vars.find(name, level).with_context(|| format!("variable '{name}' is not declared"))?;
        Ok(self.vars.get(i).value.clone())
    }

    fn write_var(&mut self, target: &LValue, value: Value) -> Result<()> {
        if target.name.eq_ignore_ascii_case("@temp") && let Some(mut bound) = self.temp_target.clone() {
            bound.index.extend_from_slice(&target.index);
            return self.write_var(&bound, value);
        }
        if target.name.starts_with('@') {
            return self.write_system(target, value);
        }
        let level = self.level();
        let i = self.vars.find(&target.name, level).with_context(|| format!("assignment to undeclared variable '{}'", target.name))?;
        let var = self.vars.get_mut(i);
        let ty = var.ty;
        if target.index.is_empty() {
            var.value = value.coerce(ty);
        } else {
            value::set_element(&mut var.value, &target.index, value.coerce(ty), &ty.default_value())?;
        }
        Ok(())
    }

    /// System variables (`@` table at 0x1C3920, 51 entries). Writable ones
    /// keep their last value; reads of the others are computed.
    pub(crate) fn range_paints(&self,o:&Object)->Vec<(u8,[i32;4],[f64;4])>{
        let geometry=crate::range_control::Geometry::new(o);
        let (x,y)=self.origin(o);
        let hovered=self.pointer_state.hover.filter(|id|*id==o.serial).and_then(|_|geometry.hit([self.input.pointer[0].saturating_sub(x),self.input.pointer[1].saturating_sub(y)]));
        let held=self.pointer_state.range_hold.filter(|h|h.object==o.serial).map(|h|h.part);
        geometry.paints(hovered,held)
    }

    pub(crate) fn history_count(&self, name: &str) -> i32 {
        self.histories.get(name).map_or(0,|log|log.count())
    }

    fn read_system(&mut self, name: &str) -> Result<Value> {
        let key = name.to_ascii_lowercase();
        let i = &self.input;
        let t = time_parts(self.now);
        Ok(match key.as_str() {
            "@result" | "@temp" | "@activecompo" | "@cgdither" | "@soundon" | "@fullscr" | "@cursor" | "@title" | "@textdelay"
            | "@midiport" | "@displaymodeindex" | "@keyrepeat" | "@selstr" | "@selindex" => match self.sys.get(&key) {
                Some(v) => v.clone(),
                None => match key.as_str() {
                    "@result" | "@temp" | "@activecompo" | "@cursor" | "@title" | "@midiport" | "@selstr" => Value::Str(String::new()),
                    "@cgdither" | "@fullscr" | "@keyrepeat" => Value::Flag(false),
                    "@soundon" => Value::Flag(true),
                    "@selindex" | "@displaymodeindex" => Value::Int(-1),
                    _ => Value::Int(0),
                },
            },
            "@lclick" => Value::Flag(i.left_click),
            "@rclick" => Value::Flag(i.right_click),
            "@lpush" => Value::Flag(i.left_down),
            "@rpush" => Value::Flag(i.right_down),
            "@mousex" => Value::Int(i.pointer[0]),
            "@mousey" => Value::Int(i.pointer[1]),
            "@wheeldown" => Value::Flag(i.keys_clicked[256]),
            "@wheelup" => Value::Flag(i.keys_clicked[257]),
            "@keypush" => Value::Array(i.keys_down.iter().map(|b| Value::Flag(*b)).collect()),
            "@keyclick" => Value::Array(i.keys_clicked.iter().map(|b| Value::Flag(*b)).collect()),
            "@paramcount" => Value::Int(self.params.len() as i32),
            "@paramstr" => Value::Array(self.params.iter().map(|s| Value::Str(s.clone())).collect()),
            "@sender" => Value::Str(self.sender.clone()),
            "@scrwidth" => Value::Int(self.screen[0]),
            "@scrheight" => Value::Int(self.screen[1]),
            "@tickcount" => Value::Int((self.now - self.start) as i32),
            "@pctickcount" => Value::Int(self.now as i32),
            "@updatecount" => Value::Int(self.updates as i32),
            "@year" => Value::Int(t.0),
            "@month" => Value::Int(t.1),
            "@day" => Value::Int(t.2),
            "@hour" => Value::Int(t.3),
            "@min" => Value::Int(t.4),
            "@sec" => Value::Int(t.5),
            "@week" => Value::Int(t.6),
            "@pi" => Value::Float(std::f64::consts::PI),
            "@1hour" => Value::Float(1.0 / 24.0),
            "@1min" => Value::Float(1.0 / 1440.0),
            "@1sec" => Value::Float(1.0 / 86400.0),
            "@historycount" => Value::Int(self.history_count("")),
            "@historymaxcount" => Value::Int(self.histories.get("").map_or(0,|h|h.max_pages)),
            "@stackcount" => Value::Int(self.frames.len().saturating_sub(1) as i32),
            "@isdebug" => Value::Flag(false),
            "@displaymodecount" => Value::Int(self.display_modes.len() as i32),
            "@fonts" | "@fixedfonts" => Value::Array(vec![Value::Str("ＭＳ ゴシック".into()), Value::Str("ＭＳ 明朝".into())]),
            "@midiports" => Value::Array(Vec::new()),
            _ => bail!("system variable {name} is not implemented"),
        })
    }

    fn write_system(&mut self, target: &LValue, value: Value) -> Result<()> {
        let key = target.name.to_ascii_lowercase();
        match key.as_str() {
            "@historymaxcount" => {
                self.histories.entry(String::new()).or_default().max_pages=value.as_int();
                Ok(())
            }
            "@result" | "@temp" | "@activecompo" | "@cgdither" | "@soundon" | "@fullscr" | "@cursor" | "@title" | "@textdelay"
            | "@midiport" | "@displaymodeindex" | "@keyrepeat" | "@selstr" | "@selindex" => {
                if key == "@title" {
                    self.title = value.as_str();
                }
                let slot = self.sys.entry(key).or_insert(Value::Str(String::new()));
                value::set_element(slot, &target.index, value, &Value::Str(String::new()))
            }
            "@paramstr" if target.index.len() == 1 => {
                let i = usize::try_from(target.index[0]).ok().filter(|i| *i < 4096).context("@ParamStr index")?;
                while self.params.len() <= i {
                    self.params.push(String::new());
                }
                self.params[i] = value.as_str();
                Ok(())
            }
            _ => bail!("system variable {} is read-only or not implemented", target.name),
        }
    }

    // ------------------------------------------------------------ objects

    fn find_by_serial(&self, serial: u32) -> Option<&Object> {
        self.objects.values().find(|o| o.serial == serial)
    }

    /// Root screen of an object, following object parents.
    pub fn root_screen(&self, o: &Object) -> Option<u8> {
        let mut parent = o.parent.clone();
        for _ in 0..64 {
            match parent {
                Parent::Screen(s) => return Some(s),
                Parent::Object(id) => parent = self.find_by_serial(id)?.parent.clone(),
            }
        }
        None
    }
    fn in_cabinet(&self, o: &Object) -> bool {
        let mut parent = o.parent.clone();
        for _ in 0..64 {
            match parent {
                Parent::Screen(_) => return false,
                Parent::Object(id) => match self.find_by_serial(id) {
                    Some(po) if po.kind == Kind::SaveCabinet => return true,
                    Some(po) => parent = po.parent.clone(),
                    None => return false,
                },
            }
        }
        false
    }
    /// Where a component is drawn from. Images and buttons: the anchor of
    /// 0x12AB9C — the parent's screen position plus LEFT/TOP (Round(LEFT ·
    /// FLOATZOOM) with POSZOOMED, unrotated), before PLUS and the picture
    /// offset (`Object::draw_shift`). Tiles: parent plus LEFT/TOP
    /// (0x12EC10). Everything else: its box (`screen_pos`).
    pub fn origin(&self, o: &Object) -> (i32, i32) {
        match o.kind {
            Kind::ImgNew | Kind::Button => {
                let [px, py] = self.parent_screen(o);
                let (l, t) = (o.int(p::LEFT, 0), o.int(p::TOP, 0));
                let [zx, zy] = o.zoom();
                if o.flag(p::POSZOOMED, false) && o.angle() == 0.0 {
                    (px.saturating_add((f64::from(l) * zx).round_ties_even() as i32), py.saturating_add((f64::from(t) * zy).round_ties_even() as i32))
                } else {
                    (px.saturating_add(l), py.saturating_add(t))
                }
            }
            _ => {
                let [x, y] = self.screen_pos(o);
                (x, y)
            }
        }
    }
    fn parent_screen(&self, o: &Object) -> [i32; 2] {
        match &o.parent {
            Parent::Object(id) => self.find_by_serial(*id).map_or([0, 0], |po| self.screen_pos(po)),
            Parent::Screen(_) => [0, 0],
        }
    }
    /// The native screen position of a component's box (0x17451C/0x1747CC,
    /// used by the bounds rect 0x1729B0): the parent's screen position, plus
    /// LEFT (z·LEFT/256 with POSZOOMED, z the integer zoom `zoom256`), minus
    /// the zoomed OFFSET (WIDTH − 1 − z·OFFSET/256 when flipped), plus PLUS.
    /// With POSZOOMED inside a pictured parent (not a screen) of the same
    /// integer zoom, the box is placed on the parent's picture grid instead:
    /// (LEFT − OFFSET)·2^16 / s rounded (remainder > 0x7FFF), s =
    /// max(1, Trunc(parent picture / parent WIDTH · 2^16)), mirrored in the
    /// parent picture when flipped. Tiles: parent plus LEFT/TOP (0x12EC10).
    pub fn screen_pos(&self, o: &Object) -> [i32; 2] {
        let mut chain = vec![o];
        let mut parent = o.parent.clone();
        while chain.len() < 64 {
            let Parent::Object(id) = parent else { break };
            let Some(po) = self.find_by_serial(id) else { break };
            chain.push(po);
            parent = po.parent.clone();
        }
        let mut pos = [0i32, 0];
        let mut above: Option<&Object> = None;
        for c in chain.into_iter().rev() {
            pos = [0, 1].map(|axis| box_axis(c, above, pos[axis], axis));
            above = Some(c);
        }
        pos
    }
    /// Visible and opacity-multiplied through the parent chain.
    pub fn shown(&self, o: &Object) -> Option<u8> {
        let mut alpha = o.int(p::ALPHA, 255).clamp(0, 255) as u32;
        if !o.flag(p::VISIBLE, true) {
            return None;
        }
        let mut parent = o.parent.clone();
        for _ in 0..64 {
            match parent {
                Parent::Screen(_) => return Some(alpha as u8),
                Parent::Object(id) => {
                    let po = self.find_by_serial(id)?;
                    if po.kind == Kind::SaveCabinet || !po.flag(p::VISIBLE, true) {
                        return None;
                    }
                    alpha = alpha * po.int(p::ALPHA, 255).clamp(0, 255) as u32 / 255;
                    parent = po.parent.clone();
                }
            }
        }
        None
    }
    /// Objects of a screen in drawing order (children after their parent;
    /// siblings by PRIORITY, then creation; inferred).
    pub fn draw_order(&self, screen: u8) -> Vec<&Object> {
        let mut children: BTreeMap<Option<u32>, Vec<&Object>> = BTreeMap::new();
        for o in self.objects.values() {
            match o.parent {
                Parent::Screen(s) if s == screen => children.entry(None).or_default().push(o),
                Parent::Object(id) => children.entry(Some(id)).or_default().push(o),
                _ => {}
            }
        }
        for list in children.values_mut() {
            list.sort_by_key(|o| (o.int(p::PRIORITY, 0), o.serial));
        }
        let mut out = Vec::new();
        let mut stack: Vec<&Object> = children.get(&None).map(|l| l.iter().rev().copied().collect()).unwrap_or_default();
        while let Some(o) = stack.pop() {
            out.push(o);
            if let Some(kids) = children.get(&Some(o.serial)) {
                stack.extend(kids.iter().rev().copied());
            }
        }
        out
    }

    pub(crate) fn set_editor_text(&mut self, id: u32, text: &str) {
        if let Some(o) = self.objects.values_mut().find(|o| o.serial == id) {
            let text = if o.kind == Kind::MemoNew { text.replace("\r\n","\n").replace('\n',"\r\n") } else { text.to_owned() };
            o.props.insert(p::TEXT,Value::Str(text));
        }
    }

    pub(crate) fn editor_requested_focus(&self) -> Option<u32> {
        let name = self.sys.get("@activecompo")?.as_str();
        self.objects.get(&name).map(|o| o.serial)
    }

    pub(crate) fn editor_focus(&mut self, previous: Option<u32>, next: Option<u32>) {
        let name = next.and_then(|id|self.find_by_serial(id)).map(|o|o.name.clone());
        let was_editor = self.editor_requested_focus()==previous;
        if name.is_some() || was_editor {
            self.sys.insert("@activecompo".into(),Value::Str(name.unwrap_or_default()));
        }
    }

    pub(crate) fn editor_keys(&mut self,id:u32,input:&Input) {
        let Some(o)=self.find_by_serial(id) else {return};
        let handler=o.str(p::ONNOTIFY);
        if handler.is_empty() {return;}
        let text=o.str(p::TEXT);
        let sender=o.name.clone();
        for (key,&pressed) in input.keys_clicked[..256].iter().enumerate().skip(8) {
            if pressed && self.events.len()<MAX_EVENTS {
                self.events.push_back(Event{sender:sender.clone(),handler:handler.clone(),params:vec![key.to_string(),text.clone()]});
            }
        }
    }

    pub(crate) fn button_image(&self, button: &Object) -> String {
        let hovered = self.pointer_state.hover == Some(button.serial);
        let pressed = self.pointer_state.captured[0] == Some(button.serial) && hovered;
        let property = if pressed || button.flag(p::SELECTED,false) {
            p::PRESSEDSOURCE
        } else if hovered {
            p::HOVERSOURCE
        } else {
            p::SOURCE
        };
        let path = button.str(property);
        if path.is_empty() { button.str(p::SOURCE) } else { path }
    }

    fn set_button_flag(&mut self, name: &str, prop: u8, value: bool) {
        let button = &self.objects[name];
        let parent = button.parent.clone();
        let group = button.int(p::GROUPINDEX,0);
        if prop == p::SELECTED && value && group == 0 { return; }
        for o in self.objects.values_mut().filter(|o| o.kind == Kind::Button && o.parent == parent && o.int(p::GROUPINDEX,0) == group) {
            if o.name == name || prop == p::ALLOWALLUP {
                o.props.insert(prop,Value::Flag(value));
            } else if value {
                o.props.insert(p::SELECTED,Value::Flag(false));
            }
        }
    }

    /// Resolve a PARENT value (0x178820).
    fn resolve_parent(&self, value: &str) -> Parent {
        match value {
            "" => Parent::Screen(self.primary),
            "\u{1}" => Parent::Screen(self.primary ^ 1),
            "\u{1}BASE0" => Parent::Screen(0),
            "\u{1}BASE1" => Parent::Screen(1),
            name => match self.objects.get(name) {
                Some(o) if o.is_visual() => Parent::Object(o.serial),
                _ => Parent::Screen(self.primary),
            },
        }
    }
    fn parent_name(&self, o: &Object) -> String {
        match o.parent {
            Parent::Screen(s) if s == self.primary => String::new(),
            Parent::Screen(_) => "\u{1}".into(),
            Parent::Object(id) => self.find_by_serial(id).map(|po| po.name.clone()).unwrap_or_default(),
        }
    }

    fn list_components(&self, ty: i32, parent_name: Option<&str>, recursive: bool) -> Vec<String> {
        let parent = match parent_name {
            None | Some("ALL") => None,
            Some("" | "\u{1}" | "\u{1}BASE0" | "\u{1}BASE1") => Some(self.resolve_parent(parent_name.unwrap())),
            Some(name) => match self.objects.get(name) {
                Some(o) => Some(Parent::Object(o.serial)),
                None => return Vec::new(),
            },
        };
        let mut list = Vec::new();
        for o in self.objects.values() {
            if o.name.starts_with('\u{1}') || ty != 0 && !COMPONENT_TYPES.contains(&(ty, o.kind)) {
                continue;
            }
            if let Some(wanted) = &parent {
                let mut current = &o.parent;
                let mut depth = 0;
                while current != wanted && recursive && depth < self.objects.len() {
                    let Parent::Object(id) = current else { break };
                    let Some(ancestor) = self.find_by_serial(*id) else { break };
                    current = &ancestor.parent;
                    depth += 1;
                }
                if current != wanted { continue; }
            }
            list.push(o);
        }
        list.sort_by_key(|o| o.serial);
        list.into_iter().map(|o| o.name.clone()).collect()
    }

    /// Free an object and its children.
    fn delete(&mut self, name: &str) {
        let Some(o) = self.objects.remove(name) else { return };
        if matches!(o.kind, Kind::Sound | Kind::Movie) {
            self.sounds.push(Sound::Stop { object: name.into(), fade_ms: 0 });
        }
        if let Some((cinema, _)) = &o.cinema {
            for i in 0..cinema.tracks.len() {
                self.sounds.push(Sound::Stop { object: format!("{name}\u{1}track{i}"), fade_ms: 0 });
            }
        }
        let kids: Vec<String> = self.objects.values().filter(|c| c.parent == Parent::Object(o.serial)).map(|c| c.name.clone()).collect();
        for k in kids {
            self.delete(&k);
        }
    }

    /// Visual controls rename an existing same-named object to `name_N`
    /// (0x176080); other components replace it (0x172A00).
    fn make_room(&mut self, name: &str, visual: bool) {
        let Some(existing) = self.objects.get(name) else { return };
        if !(visual && existing.is_visual()) {
            self.delete(name);
            return;
        }
        let mut stem = name.to_owned();
        if let Some(i) = stem.rfind('_') {
            if stem[i + 1..].parse::<i32>().is_ok_and(|n| n >= 2) {
                stem.truncate(i);
            }
        }
        let mut n = 2;
        let fresh = loop {
            let candidate = format!("{stem}_{n}");
            if !self.objects.contains_key(&candidate) {
                break candidate;
            }
            n += 1;
        };
        let mut o = self.objects.remove(name).unwrap();
        o.name = fresh.clone();
        o.props.insert(p::NAME, Value::Str(fresh.clone()));
        self.objects.insert(fresh, o);
    }

    // ------------------------------------------------------------ stepping

    /// Run one frame: update components, dispatch events, run commands.
    pub fn step(&mut self, now: u64, input: Input, budget: u32, host: &mut dyn Platform) -> Result<Yield> {
        if self.halted {
            return Ok(Yield::Halted);
        }
        if self.updates == 0 {
            self.start = now;
            self.now = now;
        }
        self.dt = now.saturating_sub(self.now);
        self.now = now;
        self.updates += 1;
        self.input = input;
        let mut cx = Ctx { m: self, host };
        if !cx.m.suspended { cx.update_components()?; cx.mouse_events(); }
        let outcome = cx.run(budget)?;
        Ok(outcome)
    }
}

/// (year, month, day, hour, minute, second, weekday 1 = Sunday) of a
/// millisecond clock counted from 1970 (UTC).
fn time_parts(ms: u64) -> (i32, i32, i32, i32, i32, i32, i32) {
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil(days);
    (y as i32, m as i32, d as i32, (rem / 3600) as i32, (rem / 60 % 60) as i32, (rem % 60) as i32, ((days + 4).rem_euclid(7) + 1) as i32)
}
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// A menu item given by name or by index.
fn item_name(o: &Object, key: &Value) -> Option<String> {
    let buttons = &o.menu.as_ref()?.buttons;
    match key {
        Value::Int(i) => buttons.get(usize::try_from(*i).ok()?).map(|b| b.name.clone()),
        other => {
            let s = other.as_str();
            if buttons.iter().any(|b| b.name == s) {
                Some(s)
            } else {
                crate::value::parse_int(&s).and_then(|i| buttons.get(usize::try_from(i).ok()?)).map(|b| b.name.clone())
            }
        }
    }
}

/// `TWipe*` classes by Flip wipe id (factory 0x165450).
pub const WIPES: [&str; 39] = [
    "None", "Fade", "BlindH", "BlindV", "CurtainH", "CurtainV", "ScrollH", "ScrollV", "Grid", "GridH", "GridV", "Dither", "White",
    "Black", "Flash", "Mosaic", "SudareH", "SudareV", "Spot", "Shadow", "ShadowWhite", "ShadowBlack", "Small", "Big", "Ripple",
    "BlurWhite", "BlurBlack", "TwistH", "TwistV", "Crack", "Zoomin", "Clockhand", "RubberH", "RubberV", "Fan", "WFan", "Circle",
    "BlockCoil", "BlockRandom",
];

fn is_motion(source: &str) -> bool {
    source.len() > 4 && source[source.len() - 4..].eq_ignore_ascii_case(".lmt")
}

/// The integer zoom and angle properties are views of the float ones
/// (setters 0x12A7C8/0x12A810 divide by 256, 0x12AA40 maps 255 to 2π).
fn canonical(prop: u8, value: Value) -> (u8, Value) {
    match prop {
        p::ZOOMX => (p::FLOATZOOMX, Value::Float(value.as_float() / 256.0)),
        p::ZOOMY => (p::FLOATZOOMY, Value::Float(value.as_float() / 256.0)),
        p::ANGLE => (p::FLOATANGLE, Value::Float(value.as_float() / 255.0 * std::f64::consts::TAU)),
        _ => (prop, value),
    }
}

fn default_prop(prop: u8) -> Value {
    match prop {
        p::VISIBLE => Value::Flag(true),
        // Constructor defaults (0x198A04 ALPHA, TLiveImage BRIGHTNESS).
        p::ALPHA | p::BRIGHTNESS => Value::Int(255),
        p::SOURCE | p::TEXT | p::TAG | p::FONTNAME | p::PARENT => Value::Str(String::new()),
        _ => Value::Int(0),
    }
}

impl Ctx<'_> {
    fn queue(&mut self, sender: &str, prop: u8, params: Vec<String>) {
        let Some(o) = self.m.objects.get(sender) else { return };
        let handler = o.str(prop);
        if handler.is_empty() || self.m.events.len() >= MAX_EVENTS {
            return;
        }
        self.m.events.push_back(Event { sender: sender.into(), handler, params });
    }

    /// Message boxes, timers, motions and the screen transition.
    fn update_components(&mut self) -> Result<()> {
        let dt = self.m.dt;
        if let Some(f) = &mut self.m.flip {
            f.elapsed = (f.elapsed + dt).min(f.time);
        }
        // TLiveFire (0x1314B8): rebuilt when its buffer size changes, then
        // stepped every 40 ms while not paused.
        for o in self.m.objects.values_mut().filter(|o| o.kind == Kind::FireNew) {
            let size = [o.int(p::ORIGWIDTH, 0).clamp(0, 2048) as usize, o.int(p::ORIGHEIGHT, 0).clamp(0, 2048) as usize];
            let power = o.prop(p::POWER).map(Value::as_int);
            if o.fire.as_ref().is_none_or(|f| f.size != size) {
                let mut f = crate::fire::Fire::new(size, 4.5);
                if let Some(power) = power {
                    f.set_power(power);
                }
                o.fire = Some(f);
            }
            if !o.flag(p::PAUSED, false) && !o.flag(p::ANIPAUSED, false) {
                o.fire.as_mut().unwrap().advance(dt);
            }
        }
        // Afterimages: every BLURDELAY ms, when the picture's position,
        // frame, angle, zoom or PLUS offset changed, a copy at half its alpha
        // stays beneath it and fades out linearly over BLURSPAN ms.
        const TRACKED: [u8; 8] = [p::LEFT, p::TOP, p::INDEX, p::FLOATANGLE, p::FLOATZOOMX, p::FLOATZOOMY, p::PLUSX, p::PLUSY];
        for o in self.m.objects.values_mut().filter(|o| matches!(o.kind, Kind::ImgNew | Kind::Button)) {
            let (span, delay) = (i64::from(o.int(p::BLURSPAN, 0)), i64::from(o.int(p::BLURDELAY, 0)));
            for g in &mut o.ghosts {
                g.1 += dt as i64;
            }
            o.ghosts.retain(|g| g.1 < span);
            if span <= 0 || delay <= 0 {
                o.ghost_clock = 0;
                continue;
            }
            o.ghost_clock += dt as i64;
            if o.ghost_clock < delay {
                continue;
            }
            o.ghost_clock = 0;
            let changed = o.ghosts.last().is_none_or(|(last, _, _)| TRACKED.iter().any(|k| last.get(k) != o.props.get(k)));
            if changed && o.ghosts.len() < 256 {
                let alpha = o.int(p::ALPHA, 255).clamp(0, 255) / 2;
                o.ghosts.push((o.props.clone(), 0, alpha));
            }
        }
        // Particle/Fire tracks of TLiveCinema objects (not LiveMotion images,
        // whose tracks drive the owner instead).
        let cinemas: Vec<String> = self.m.objects.values().filter(|o| o.kind == Kind::Cinema && o.cinema.as_ref().is_some_and(|(c, _)| c.tracks.iter().any(|t| matches!(t.kind, crate::lcm::TrackKind::Particle(_) | crate::lcm::TrackKind::Fire(_))))).map(|o| o.name.clone()).collect();
        for name in cinemas {
            self.update_track_fx(&name, dt)?;
        }
        // TLiveParticle (0x133708): emit and move while not paused.
        let emitters: Vec<String> = self.m.objects.values().filter(|o| o.kind == Kind::ParticleNew && !o.flag(p::PAUSED, false)).map(|o| o.name.clone()).collect();
        for name in emitters {
            let (config, exprs, mut emitter) = {
                let o = self.m.objects.get_mut(&name).unwrap();
                let config = crate::particle::Config {
                    motion: o.int(p::PARTMOTION, 0).clamp(0, 255) as u8,
                    params: [p::PARAM, p::PARAM2, p::PARAM3].map(|k| o.prop(k).map_or(0.0, Value::as_float)),
                    preroll_ms: i64::from(o.int(p::INDEX, 0)),
                    duration_ms: i64::from(o.int(p::DURATION, 0)),
                    area: [o.width(), o.height()],
                    size: o.image_size.unwrap_or([0, 0]),
                };
                let exprs = [p::APPEARX, p::APPEARY, p::DELAY].map(|k| o.prop(k).map(Value::as_str).unwrap_or_default());
                (config, exprs, o.emitter.take().unwrap_or_default())
            };
            {
                let runner = std::cell::RefCell::new(&mut *self);
                let eval = |text: &str| -> Option<i32> {
                    if text.trim().is_empty() {
                        return None;
                    }
                    let mut r = runner.borrow_mut();
                    match expr::calc_text(text, &mut **r) {
                        Ok(v) => Some(v.as_int()),
                        Err(e) => {
                            log::warn!("ParticleNew expression '{text}': {e:#}");
                            None
                        }
                    }
                };
                let mut spawn = || crate::particle::Spawn {
                    x: eval(&exprs[0]).unwrap_or(0),
                    y: eval(&exprs[1]).unwrap_or(0),
                    interval_ms: eval(&exprs[2]),
                };
                let mut rnd = || runner.borrow_mut().random();
                emitter.update(dt, &config, &mut spawn, &mut rnd);
            }
            if let Some(o) = self.m.objects.get_mut(&name) {
                o.emitter = Some(emitter);
            }
        }
        // TLiveWave (0x132184): while not paused, the phase falls by one
        // per DELAY/256 ms, wrapping at 255.
        for o in self.m.objects.values_mut().filter(|o| o.kind == Kind::WaveNew && !o.flag(p::PAUSED, false) && !o.flag(p::ANIPAUSED, false)) {
            let delay = i64::from(o.int(p::DELAY, 2000).max(1));
            let acc = o.wave.1 + ((dt as i64) << 8);
            let steps = acc / delay;
            o.wave.1 = acc % delay;
            if steps > 0 {
                o.wave.0 = ((i64::from(o.wave.0) - steps).rem_euclid(255)) as i32;
            }
        }
        // Property motions (TLivePropMotion; linear for type 0, quadratic in
        // and out for 1 and 2 are inferred).
        let owners: Vec<String> = self.m.objects.values().filter(|o| !o.motions.is_empty() && !o.flag(p::PAUSED, false)).map(|o| o.name.clone()).collect();
        for name in owners {
            let motions = std::mem::take(&mut self.m.objects.get_mut(&name).unwrap().motions);
            let mut keep = Vec::new();
            for (target, mut mo) in motions {
                mo.elapsed = (mo.elapsed + dt).min(mo.time);
                let t = if mo.time == 0 { 1.0 } else { mo.elapsed as f64 / mo.time as f64 };
                let e = match mo.kind {
                    1 => t * t,
                    2 => 1.0 - (1.0 - t) * (1.0 - t),
                    _ => t,
                };
                let v = mo.from + (mo.to - mo.from) * e;
                if let Some(o) = self.m.objects.values_mut().find(|o| o.serial == target) {
                    let (k, v) = canonical(mo.prop, Value::Int(v.round() as i32));
                    o.props.insert(k, v);
                }
                if mo.elapsed < mo.time {
                    keep.push((target, mo));
                }
            }
            let o = self.m.objects.get_mut(&name).unwrap();
            let done = keep.is_empty();
            o.motions = keep;
            o.props.insert(p::PLAYING, Value::Flag(!done));
            // The title skip handler waits on Exists(motion_name). The
            // name expires after the final value has reached its target.
            if done {
                self.m.delete(&name);
            }
        }
        let mut idle = Vec::new();
        for o in self.m.objects.values_mut().filter(|o| o.kind == Kind::GaugeNew && !o.flag(p::PAUSED,false)) {
            let target = o.range_value();
            let limits = [o.int(p::MIN,0),o.int(p::MAX,0)];
            let delay = o.int(p::DELAY,0);
            if let Some(gauge) = &mut o.gauge { gauge.tick(target,limits,delay,dt); }
            if o.prop(p::ONIDLE).is_some() { idle.push(o.name.clone()); }
        }
        for name in idle { self.queue(&name,p::ONIDLE,Vec::new()); }
        // Timers: ONNOTIFY every DELAY ms; AUTOSCRAP frees after firing
        // (inferred from chart use of one-shot `DELAY=0 AUTOSCRAP` timers).
        let timers: Vec<String> = self.m.objects.values().filter(|o| o.kind == Kind::Timer).map(|o| o.name.clone()).collect();
        for name in timers {
            let Some(o) = self.m.objects.get_mut(&name) else { continue };
            if o.flag(p::PAUSED, false) {
                continue;
            }
            o.timer += dt;
            let delay = o.int(p::DELAY, 0).max(0) as u64;
            if o.timer >= delay {
                o.timer = 0;
                let scrap = o.flag(p::AUTOSCRAP, false);
                self.queue(&name, p::ONNOTIFY, Vec::new());
                if scrap {
                    self.m.objects.remove(&name);
                }
            }
        }
        // LiveCinema timelines advance in 1/60 s frames; sound tracks start
        // when reached; the object stops PLAYING at the end (REPEAT loops).
        // Particle emitters keep a LiveMotion only as their particles' template.
        let cinemas: Vec<String> = self.m.objects.values().filter(|o| o.cinema.is_some() && o.kind != Kind::ParticleNew).map(|o| o.name.clone()).collect();
        for name in cinemas {
            let o = self.m.objects.get_mut(&name).unwrap();
            if !o.flag(p::PLAYING, false) || o.flag(p::PAUSED, false) {
                continue;
            }
            let repeat = o.flag(p::REPEAT, false);
            let volume = o.int(p::VOLUME, 1000);
            let (cinema, pos) = o.cinema.as_mut().unwrap();
            let before = *pos;
            let now = if before < 0.0 { 0.0 } else { before + dt as f64 * 60.0 / 1000.0 };
            *pos = now;
            let length = f64::from(cinema.length());
            let mut cues = Vec::new();
            for (i, t) in cinema.tracks.iter().enumerate() {
                if let crate::lcm::TrackKind::Sound(s) = &t.kind {
                    let at = f64::from(t.start);
                    if at <= now && (before < 0.0 && at <= 0.0 || at > before) {
                        cues.push((i, s.clone()));
                    }
                }
            }
            let finished = now >= length;
            if finished {
                if repeat {
                    *pos = -1.0;
                } else {
                    o.props.insert(p::PLAYING, Value::Flag(false));
                }
            }
            for (i, s) in cues {
                let object = format!("{name}\u{1}track{i}");
                self.m.sounds.push(crate::vm::Sound::Play { object, source: s.source, looping: s.looping, volume: s.volume[0] * volume / 1000, start_frame: 0 });
            }
            if finished && !repeat {
                self.queue(&name, p::ONPLAYEND, Vec::new());
                if self.m.objects.get(&name).is_some_and(|o| o.flag(p::AUTOSCRAP, false)) {
                    self.m.delete(&name);
                }
            }
        }
        // Movies: size from the media header; PLAYING until the media ends;
        // AUTOSCRAP frees the object then (chart evidence: the circle logo
        // waits on `Exists("サークルロゴ")`).
        let movies: Vec<String> = self.m.objects.values().filter(|o| o.kind == Kind::Movie && o.flag(p::PLAYING, false)).map(|o| o.name.clone()).collect();
        for name in movies {
            let state = self.host.movie(&name);
            let o = self.m.objects.get_mut(&name).unwrap();
            if let Some((_, Some(size))) = state {
                o.image_size = Some(size);
            }
            if state.is_some_and(|(playing, _)| !playing) {
                o.props.insert(p::PLAYING, Value::Flag(false));
                let scrap = o.flag(p::AUTOSCRAP, false);
                self.queue(&name, p::ONPLAYEND, Vec::new());
                if scrap {
                    self.m.delete(&name);
                }
            }
        }
        // Sounds: AUTOSCRAP sounds free themselves when playback ends (chart
        // evidence: WAIT-mode PLAYSND waits on `Exists(sound)`).
        let sounds: Vec<String> = self
            .m
            .objects
            .values()
            .filter(|o| o.kind == Kind::Sound && o.flag(p::PLAYING, false))
            .map(|o| o.name.clone())
            .collect();
        for name in sounds {
            if !self.host.sound_playing(&name) {
                let o = self.m.objects.get_mut(&name).unwrap();
                o.props.insert(p::PLAYING, Value::Flag(false));
                if o.flag(p::AUTOSCRAP, false) {
                    self.m.delete(&name);
                }
            }
        }
        let boxes: Vec<String> = self.m.objects.values().filter(|o| o.mes.is_some()).map(|o| o.name.clone()).collect();
        for name in boxes {
            self.update_box(&name, dt);
        }
        self.update_menus();
        Ok(())
    }

    /// Preview menus: ONMAPIN when the hovered enabled button changes;
    /// a left click on it gives ONSELECT then ONPLAYEND with
    /// `[name, index]` (chart evidence: ■選択実行 labels ホバー/クリック/決定).
    fn update_menus(&mut self) {
        let input = self.m.input;
        let menus: Vec<String> = self.m.objects.values().filter(|o| o.menu.is_some()).map(|o| o.name.clone()).collect();
        for name in menus {
            let o = &self.m.objects[&name];
            let usable = self.m.shown(o).is_some() && self.m.root_screen(o) == Some(self.m.primary) && o.int(p::IGNOREMOUSE, 0) != 1;
            let (ox, oy) = self.m.origin(o);
            let mut hit = None;
            let text_menu = o.kind == Kind::Menu;
            let row = (o.width(), o.int(p::FONTHEIGHT, 16) + o.int(p::LINESPACE, 0));
            if usable {
                for (i, b) in o.menu.as_ref().unwrap().buttons.iter().enumerate() {
                    if o.hidden.contains(&b.name) {
                        continue;
                    }
                    let size = if text_menu { Some([row.0, row.1]) } else { self.host.image_size(&b.path) };
                    let Some([w, h]) = size else { continue };
                    let (x, y) = (ox + b.left, oy + b.top);
                    if input.pointer[0] >= x && input.pointer[1] >= y && input.pointer[0] < x + w && input.pointer[1] < y + h {
                        hit = Some(i);
                    }
                }
            }
            let o = self.m.objects.get_mut(&name).unwrap();
            let enabled = |o: &Object, i: usize| o.items.get(&o.menu.as_ref().unwrap().buttons[i].name).is_none_or(|s| s.0);
            let previous = o.hover;
            o.hover = hit;
            let params = |o: &Object, i: usize| vec![o.menu.as_ref().unwrap().buttons[i].name.clone(), i.to_string()];
            if let Some(i) = hit.filter(|i| Some(*i) != previous) {
                let pr = params(o, i);
                self.queue(&name, p::ONMAPIN, pr);
            }
            let o = &self.m.objects[&name];
            let (is_text, scrap, rscrap) = (o.kind == Kind::Menu, o.flag(p::AUTOSCRAP, false), o.flag(p::RCLICKSCRAP, false));
            if let Some(i) = hit.filter(|i| enabled(o, *i)) {
                if input.left_click || input.keys_clicked[13] {
                    let pr = params(o, i);
                    self.queue(&name, p::ONSELECT, pr.clone());
                    if is_text {
                        // A text menu with AUTOSCRAP closes after the choice.
                        if scrap {
                            self.m.delete(&name);
                        }
                    } else {
                        self.queue(&name, p::ONPLAYEND, pr);
                    }
                    continue;
                }
            }
            if usable && is_text && input.right_click && rscrap {
                self.m.delete(&name);
            }
        }
    }

    fn update_box(&mut self, name: &str, dt: u64) {
        let Some(o) = self.m.objects.get_mut(name) else { return };
        let paused = o.flag(p::TEXTPAUSED, false);
        let delay = o.int(p::TEXTDELAY, 0);
        let mes = o.mes.as_mut().unwrap();
        if !mes.playing || paused {
            let has_text = !mes.pages.is_empty();
            if has_text || !paused {
                self.queue(name, p::ONIDLE, Vec::new());
            }
            return;
        }
        // 0x15E958: a budget falls by the elapsed time; while it is not
        // positive the next glyph shows and its wait is added.
        let wait = |speed: i32| -> f64 {
            if speed >= 0 {
                f64::from(((delay.max(0) as u32).wrapping_mul(speed as u32)) >> 8)
            } else if delay >= 0 {
                f64::from(-speed)
            } else {
                0.0
            }
        };
        mes.clock -= dt as f64;
        let page_len = mes.pages.get(mes.page).map_or(0, Vec::len);
        let mut fired = None;
        let mut printed = String::new();
        while mes.pos < page_len {
            match &mes.pages[mes.page][mes.pos] {
                Item::Event(params) => {
                    fired = Some(params.clone());
                    mes.pos += 1;
                    // One event per update so its handler can pause the box.
                    break;
                }
                Item::Char(ch) => {
                    if mes.clock > 0.0 {
                        break;
                    }
                    mes.clock += wait(mes.speed);
                    mes.pos += 1;
                    printed.push(*ch);
                }
                Item::Image(_) => {
                    if mes.clock > 0.0 {
                        break;
                    }
                    mes.clock += wait(mes.speed);
                    printed.push('*');
                    mes.pos += 1;
                }
                Item::Speed(v) => {
                    mes.speed = *v;
                    mes.pos += 1;
                }
                Item::Align(_) | Item::Indent(_) => mes.pos += 1,
                Item::Style(_) => mes.pos += 1,
                Item::Break => mes.pos += 1,
            }
        }
        let finished = mes.pos >= page_len && fired.is_none();
        if finished {
            mes.playing = false;
            mes.clock = 0.0;
            if let Some(Some(key)) = mes.read_keys.get(mes.page) {
                self.m.read_pages.insert(key.clone());
                self.m.last_read = Some((key.clone(), name.to_owned()));
                let text = crate::history::text(&mes.pages[mes.page]);
                for log in self.m.histories.values_mut() { log.append(&text,self.host); }
            }
        }
        if !printed.is_empty() {
            self.queue(name,p::ONPLAYING,vec![printed]);
        }
        if let Some(params) = fired {
            self.queue(name, p::ONNOTIFY, params);
        }
        if finished {
            self.queue(name, p::ONPLAYEND, Vec::new());
        }
    }

    /// The compiled IM_* table at 0x1c3864 masks left and right independently.
    /// Release remains directed to the object that received the down edge.
    fn pointer_target(&self, props: &[u8], button: Option<usize>) -> Option<u32> {
        let [x,y] = self.m.input.pointer;
        self.m.draw_order(self.m.primary).into_iter().rev().find(|o| {
            let mask = o.int(p::IGNOREMOUSE,0);
            if mask == 1 || button.is_some_and(|b| mask == 2 || mask == 3 + b as i32)
                || self.m.shown(o).is_none() { return false; }
            if o.flag(p::PAUSED,false){return false;}
            if !o.is_range() && !matches!(o.kind,Kind::Button|Kind::MapImgNew) && !props.iter().any(|&id| o.prop(id).is_some_and(|v| !v.as_str().is_empty())) { return false; }
            // The bounds rect (0x1729B0): `screen_pos` and WIDTH/HEIGHT.
            let (mut x, mut y) = (x, y);
            let angle = if matches!(o.kind, Kind::ImgNew | Kind::Button) { o.angle() } else { 0.0 };
            let [l, t] = if angle != 0.0 {
                // Rotated pictures (native: the rotated buffer's bounds,
                // +144/+148, not traced) test the pointer turned back about
                // the drawing anchor (LEFT+PLUS) against the unrotated box.
                let (l, t) = self.m.origin(o);
                let (ax, ay) = (f64::from(l + o.int(p::PLUSX, 0)), f64::from(t + o.int(p::PLUSY, 0)));
                let (px, py) = (f64::from(x) - ax, f64::from(y) - ay);
                let (sin, cos) = (-angle).sin_cos();
                x = (ax + px * cos - py * sin).round() as i32;
                y = (ay + px * sin + py * cos).round() as i32;
                let [dx, dy] = o.draw_shift();
                [l.saturating_add(dx), t.saturating_add(dy)]
            } else {
                self.m.screen_pos(o)
            };
            x >= l && y >= t && x < l.saturating_add(o.width()) && y < t.saturating_add(o.height())
        }).map(|o| o.serial)
    }

    fn queue_pointer(&mut self, serial: Option<u32>, prop: u8) {
        if let Some(name) = serial.and_then(|id| self.m.find_by_serial(id)).map(|o| o.name.clone()) {
            self.queue(&name,prop,Vec::new());
        }
    }

    fn update_image_map(&mut self, old:Option<u32>, hover:Option<u32>) {
        if old!=hover {
            if let Some(o)=old.and_then(|id|self.m.find_by_serial(id)).filter(|o|o.kind==Kind::MapImgNew){
                let name=o.name.clone();
                if let Some(i)=o.hover.filter(|&i|i<o.map_areas.len()){
                    let args=vec![o.map_areas[i].name.clone(),i.to_string()];
                    self.m.objects.get_mut(&name).unwrap().hover=None;
                    self.queue(&name,p::ONMAPOUT,args);
                }
            }
        }
        let Some(o)=hover.and_then(|id|self.m.find_by_serial(id)).filter(|o|o.kind==Kind::MapImgNew) else{return};
        let (x,y)=self.m.origin(o);
        let input=self.m.input;
        let local=[input.pointer[0].saturating_sub(x),input.pointer[1].saturating_sub(y)];
        let index=o.map_areas.iter().position(|area|area.contains(local));
        let name=o.name.clone();let prev=o.hover;
        let args=|i:usize|vec![o.map_areas[i].name.clone(),i.to_string()];
        let previous=prev.filter(|&i|i<o.map_areas.len()).map(args);
        let current=index.map(args);
        let accepts=!matches!(o.int(p::IGNOREMOUSE,0),1..=3);
        if prev!=index{
            self.m.objects.get_mut(&name).unwrap().hover=index;
            if let Some(v)=previous{self.queue(&name,p::ONMAPOUT,v);}
            if let Some(v)=&current{self.queue(&name,p::ONMAPIN,v.clone());}
        }
        if input.left_click && accepts {
            if let Some(args)=current{
                self.m.sys.insert("@selstr".into(),Value::Str(args[0].clone()));
                self.m.sys.insert("@selindex".into(),Value::Int(index.unwrap() as i32));
                self.queue(&name,p::ONSELECT,args);
            }
        }
    }

    fn range_input(&mut self,target:Option<u32>,pressed:bool,released:bool) {
        use crate::range_control::{Geometry,Part};
        if pressed { self.m.pointer_state.range_hold=None; }
        let id=if pressed { target } else { self.m.pointer_state.range_hold.map(|h|h.object) };
        let Some(o)=id.and_then(|id|self.m.find_by_serial(id)).filter(|o|o.is_range() && !o.flag(p::PAUSED,false) && self.m.shown(o).is_some()) else {
            self.m.pointer_state.range_hold=None;return;
        };
        let (x,y)=self.m.origin(o);
        let point=[self.m.input.pointer[0].saturating_sub(x),self.m.input.pointer[1].saturating_sub(y)];
        let geometry=Geometry::new(o);
        let hold=if pressed {geometry.press(point,o.serial,self.m.now)}else{self.m.pointer_state.range_hold};
        let Some(mut hold)=hold else {return};
        let name=o.name.clone();
        let old=o.range_value();
        let value=if pressed || hold.part==Part::Thumb || (!released && self.m.now>=hold.repeat_at) {
            if !pressed && hold.part!=Part::Thumb {hold.repeat_at=hold.repeat_at.saturating_add(50);}
            geometry.apply(hold,point,o)
        }else{old};
        if pressed && hold.part==Part::Thumb {self.queue(&name,p::ONHOLD,Vec::new());}
        if value!=old {
            self.m.objects.get_mut(&name).unwrap().props.insert(p::VALUE,Value::Int(value));
            self.queue(&name,p::ONNOTIFY,vec![value.to_string()]);
        }
        if released && hold.part==Part::Thumb {self.queue(&name,p::ONRELEASE,Vec::new());}
        self.m.pointer_state.range_hold=(!released).then_some(hold);
    }

    fn mouse_events(&mut self) {
        let input = self.m.input;
        let hover = self.pointer_target(&[p::ONMOUSEIN,p::ONMOUSEOUT,p::ONMOUSEMOVE],None);
        let old = self.m.pointer_state.hover;
        if hover != old {
            self.queue_pointer(old,p::ONMOUSEOUT);
            self.queue_pointer(hover,p::ONMOUSEIN);
        }
        if self.m.pointer_state.position != Some(input.pointer) {
            self.queue_pointer(hover,p::ONMOUSEMOVE);
        }
        self.update_image_map(old,hover);
        self.m.pointer_state.hover = hover;
        self.m.pointer_state.position = Some(input.pointer);
        for (i,press,release,down,up) in [
            (0,input.left_click,input.left_released,p::ONLBTNDOWN,p::ONLBTNUP),
            (1,input.right_click,input.right_released,p::ONRBTNDOWN,p::ONRBTNUP),
        ] {
            if press {
                let target = self.pointer_target(&[down,up],Some(i));
                self.m.pointer_state.captured[i] = target;
                self.queue_pointer(target,down);
            }
            if i==0 && (press || release || input.left_down) {
                self.range_input(self.m.pointer_state.captured[0],press,release);
            }
            if release {
                let captured = self.m.pointer_state.captured[i].take();
                self.queue_pointer(captured,up);
                if i == 0 && captured.is_some() && captured == self.pointer_target(&[down,up],Some(i)) {
                    let button = captured.and_then(|id| self.m.find_by_serial(id)).filter(|o| o.kind == Kind::Button);
                    if let Some(o) = button {
                        let name = o.name.clone();
                        let group = o.int(p::GROUPINDEX,0);
                        let selected = o.flag(p::SELECTED,false);
                        let allow_up = o.flag(p::ALLOWALLUP,false);
                        let scrap = o.flag(p::AUTOSCRAP,false);
                        self.queue(&name,p::ONNOTIFY,Vec::new());
                        if group != 0 && (!selected || allow_up) {
                            self.m.set_button_flag(&name,p::SELECTED,!selected);
                        } else if group == 0 && scrap && self.m.objects[&name].str(p::CLICKEDSOURCE).is_empty() {
                            self.m.delete(&name);
                        }
                    }
                }
            }
        }
        for (key,event) in [(256,p::ONWHEELDOWN),(257,p::ONWHEELUP)] {
            if input.keys_clicked[key] {
                self.queue_pointer(self.pointer_target(&[event],None),event);
            }
        }
    }

    /// Events run between commands while no handler is active, and inside
    /// any waiting command without StopEvent, including a handler's own
    /// wait (chart evidence: QUAKESTOP waits on a timer whose own handler
    /// frees it).
    fn dispatch_event(&mut self) -> Result<()> {
        let top_wait = self.m.frames.last().and_then(|f| f.pending.as_ref());
        let allowed = match top_wait {
            Some(p) => !p.stop(),
            None => !self.m.frames.iter().any(|f| f.event),
        };
        if !allowed {
            return Ok(());
        }
        while let Some(ev) = self.m.events.pop_front() {
            // The sender may be gone (a one-shot timer freed itself); its
            // handler still runs with @Sender naming it.
            let (page, label) = self.m.resolve_handler(&ev.handler).with_context(|| format!("event handler of '{}'", ev.sender))?;
            self.m.push_frame(&page, label, ev.params, None, true)?;
            self.m.sender = ev.sender;
            return Ok(());
        }
        Ok(())
    }

    fn run(&mut self, budget: u32) -> Result<Yield> {
        let mut executed = 0u32;
        loop {
            if self.m.halted {
                return Ok(Yield::Halted);
            }
            if self.m.closing == Some(false) {
                self.m.closing = Some(true);
                self.m.frames.clear();
                self.m.events.clear();
                match self.m.exit_page.clone().filter(|p| !p.is_empty()) {
                    Some(page) => self.m.push_frame(&page, 0, Vec::new(), None, false)?,
                    None => {
                        self.finish_close()?;
                        return Ok(Yield::Halted);
                    }
                }
            }
            if self.m.closing == Some(true) && self.m.frames.is_empty() {
                self.finish_close()?;
                return Ok(Yield::Halted);
            }
            if !self.m.suspended && self.m.closing.is_none() { self.dispatch_event()?; }
            let Some(frame) = self.m.frames.last() else {
                // A chart may return directly after installing the screen's
                // callbacks. They must still receive host updates and input.
                if !self.m.objects.is_empty() { return Ok(Yield::Frame); }
                self.m.halted = true;
                return Ok(Yield::Halted);
            };
            if frame.pending.is_some() {
                let saved=frame.pending.as_ref().filter(|p|matches!(p,Pending::Wait{calc,..} if may_yield(calc))).cloned();
                if saved.is_some(){self.m.journal.get_or_insert_with(Default::default);}
                let result=self.tick_pending();
                if self.did_suspend(&result) {
                    self.m.frames.last_mut().unwrap().pending=saved;
                    return Ok(Yield::Frame);
                }
                if result? {continue;}
                self.drop_stale_idle();
                return Ok(Yield::Frame);
            }
            if executed >= budget.max(1) {
                self.drop_stale_idle();
                return Ok(Yield::Budget);
            }
            let frame = self.m.frames.last_mut().unwrap();
            let Some(command) = frame.script.commands.get(frame.pc).cloned() else {
                self.m.pop_frame()?;
                continue;
            };
            let at = (frame.page.clone(), frame.pc);
            frame.pc += 1;
            self.m.executed += 1;
            executed += 1;
            if command.mute {
                continue;
            }
            if self.m.yielding_commands.get(&at.0).is_some_and(|pcs|pcs.contains(&at.1)){
                self.m.journal.get_or_insert_with(Default::default);
            }
            let result=self.execute(&command);
            if self.did_suspend(&result){
                self.m.frames.last_mut().context("lost suspended frame")?.pc=at.1;
                self.m.executed-=1;
                return Ok(Yield::Frame);
            }
            result.with_context(|| format!("LiveMaker {} at {}:{}", command.kind.name(), at.0, at.1))?;
            self.m.last_at = Some(at);
        }
    }

    /// Idle notifications are regenerated every update; undelivered ones
    /// do not pile up.
    fn drop_stale_idle(&mut self) {
        let idle: Vec<String> = self.m.objects.values().filter(|o| o.mes.is_some()).map(|o| o.str(p::ONIDLE)).collect();
        self.m.events.retain(|e| !idle.contains(&e.handler));
    }

    /// Advance the top frame's waiting command; true when it finished.
    fn tick_pending(&mut self) -> Result<bool> {
        let pending = self.m.frames.last_mut().unwrap().pending.take().unwrap();
        let next = match pending {
            Pending::Wait { calc, remaining, skip, stop } => {
                // 0x198428: finished when Calc is false; with a time, after
                // one skipped tick the remaining time counts down.
                if !truthy_or(&calc, self, true)? {
                    None
                } else if remaining == 0 {
                    Some(Pending::Wait { calc, remaining, skip, stop })
                } else if skip > 0 {
                    Some(Pending::Wait { calc, remaining, skip: skip - 1, stop })
                } else {
                    let left = remaining - self.m.dt as i64;
                    (left > 0).then_some(Pending::Wait { calc, remaining: left, skip: 0, stop })
                }
            }
            Pending::Flip { stop } => {
                let f = self.m.flip.as_ref().context("flip state")?;
                if f.elapsed >= f.time {
                    self.finish_flip();
                    None
                } else {
                    Some(Pending::Flip { stop })
                }
            }
            Pending::Text { object, stop } => {
                let busy = self.m.objects.get(&object).and_then(|o| o.mes.as_ref()).is_some_and(|m| m.playing || m.page + 1 < m.pages.len());
                busy.then_some(Pending::Text { object, stop })
            }
            Pending::Time { until, stop } => (self.m.now < until).then_some(Pending::Time { until, stop }),
        };
        let done = next.is_none();
        self.m.frames.last_mut().unwrap().pending = next;
        Ok(done)
    }

    fn finish_flip(&mut self) {
        let Some(f) = self.m.flip.take() else { return };
        // 0x19B638: the incoming screen becomes primary; with Delete the
        // outgoing screen's objects other than cabinets are freed.
        self.m.primary = f.from ^ 1;
        if f.delete {
            let doomed: Vec<String> = self
                .m
                .objects
                .values()
                .filter(|o| o.parent == Parent::Screen(f.from) && o.kind != Kind::SaveCabinet)
                .map(|o| o.name.clone())
                .collect();
            for n in doomed {
                self.m.delete(&n);
            }
        }
    }

    fn eval(&mut self, e: &Expr) -> Result<Value> {
        if let Some(mut journal)=self.m.journal.take(){
            let result=journal.run(e,self);
            self.m.journal=Some(journal);
            result
        }else{expr::eval(e,self)}
    }
    fn eval_or(&mut self,e:&Expr,default:Value)->Result<Value>{
        if e.is_empty(){Ok(default)}else{self.eval(e)}
    }
    fn did_suspend<T>(&mut self,result:&Result<T>)->bool{
        self.m.suspended=result.as_ref().is_err_and(|e|e.is::<AwaitHost>());
        if self.m.suspended {
            if let Some(journal)=self.m.journal.as_mut(){journal.rewind();}
        }else{self.m.journal=None;}
        self.m.suspended
    }
    fn eval_str(&mut self, e: &Expr) -> Result<String> {
        Ok(self.eval(e)?.as_str())
    }
    fn opt_flag(&mut self, e: Option<&Expr>) -> Result<bool> {
        match e {
            Some(e) => truthy_or(e, self, false),
            None => Ok(false),
        }
    }

    fn execute(&mut self, c: &Command) -> Result<()> {
        use Kind::*;
        match (&c.args, c.kind) {
            (Args::Name(_), Label | Comment) => {}
            // The shipped Ifdef/Ifndef/Endif vtables share the base Execute
            // at 0x1933d0, which increments the program counter only.
            (Args::None, IfDef | IfNDef | EndIf) => {}
            (Args::Calc(e), Calc) => {
                self.eval(e)?;
            }
            // If/Elseif/Else chains share an indent; a false branch skips
            // its deeper-indented body (pylivemaker graph.py).
            (Args::Calc(e), If) => {
                if !truthy_or(e, self, true)? {
                    self.next_branch(c.indent)?;
                }
            }
            (Args::Calc(_), Elseif) | (Args::None, Else) => self.end_of_chain(c.indent)?,
            (Args::Jump { page, calc }, Jump) => {
                if truthy_or(calc, self, true)? {
                    self.m.goto(page)?;
                }
            }
            (Args::Call { page, result, calc, params }, Call) => {
                // 0x197EE0: parameters become `@ParamStr` strings; the
                // caller's list is restored on return.
                if truthy_or(calc, self, true)? {
                    let mut values = Vec::with_capacity(params.len());
                    for e in params {
                        values.push(self.eval(e)?.as_str());
                    }
                    let page_name = if page.page.is_empty() { self.m.frames.last().unwrap().page.clone() } else { page.page.clone() };
                    self.m.push_frame(&page_name, page.label, values, Some(result.clone()), false)?;
                }
            }
            (Args::Calc(e), Exit) => {
                // 0x198144.
                if truthy_or(e, self, true)? {
                    self.m.pop_frame()?;
                }
            }
            (Args::Wait { calc, time, stop }, Kind::Wait) => {
                // 0x1983D0: evaluate Time and StopEvent once.
                let remaining = self.eval(time)?.as_int().max(0) as i64;
                let stop = self.opt_flag(stop.as_ref())?;
                self.m.frames.last_mut().unwrap().pending = Some(Pending::Wait { calc: calc.clone(), remaining, skip: 1, stop });
            }
            (Args::VarNew { name, ty, init, scope }, VarNew) => self.var_new(name, *ty, init, *scope)?,
            (Args::VarDel { name }, VarDel) => {
                let level = self.m.level();
                if let Some(i) = self.m.vars.find(name, level) {
                    self.m.vars.remove(i);
                }
            }
            (Args::Component(props), kind) if kind.is_component() => self.create(kind, props)?,
            (Args::SetProp { obj, prop, value }, SetProp) => {
                let name = self.eval_str(obj)?;
                let prop = self.eval(prop)?.as_int();
                let value = self.eval(value)?;
                self.set_prop(&name, prop, value)?;
            }
            (Args::GetProp { obj, prop, var }, GetProp) => {
                let name = self.eval_str(obj)?;
                let prop = self.eval(prop)?.as_int();
                let value = self.get_prop(&name, prop)?;
                let lv = self.m.parse_target(var)?;
                self.m.write_var(&lv, value)?;
            }
            (Args::Target(e), MenuClose) => {
                let name = self.eval_str(e)?;
                if self.m.objects.get(&name).is_some_and(|o| matches!(o.kind, Menu | PrevMenuNew)) {
                    self.m.delete(&name);
                }
            }
            (Args::None, DoEvent) => {
                // Yield to the host message pump before resuming the chart.
                self.m.frames.last_mut().unwrap().pending = Some(Pending::Time { until: self.m.now.saturating_add(1), stop: false });
            }
            (Args::Target(e), ObjDel) => {
                let name = self.eval_str(e)?;
                self.m.delete(&name);
            }
            (Args::Target(e), TextClr) => {
                let name = self.eval_str(e)?;
                if let Some(m) = self.m.objects.get_mut(&name).and_then(|o| o.mes.as_mut()) {
                    m.clear();
                }
            }
            (Args::TextIns { text, target, hist, wait, stop }, TextIns) => self.text_ins(text, target, hist, wait, stop.as_ref())?,
            (Args::Target(e), MediaPlay) => {
                let name = self.eval_str(e)?;
                self.play(&name)?;
            }
            (Args::MovieStop { target, time, wait, stop }, MovieStop) => {
                let name = self.eval_str(target)?;
                let fade = self.eval(time)?.as_int().max(0) as u32;
                let wait = truthy_or(wait, self, false)?;
                let stop = self.opt_flag(stop.as_ref())?;
                if self.m.objects.contains_key(&name) {
                    self.m.sounds.push(crate::vm::Sound::Stop { object: name.clone(), fade_ms: fade });
                    if let Some(o) = self.m.objects.get_mut(&name) {
                        o.props.insert(p::PLAYING, Value::Flag(false));
                    }
                    if wait && fade > 0 {
                        let until = self.m.now + u64::from(fade);
                        self.m.frames.last_mut().unwrap().pending = Some(Pending::Time { until, stop });
                    }
                }
            }
            (Args::Calc(e), WhileInit) => {
                self.eval(e)?;
            }
            // While/Break: `end` is the first command after the loop;
            // WhileLoop/Continue: `start` is the While / the WhileLoop
            // (chart evidence: `While end=136` … `WhileLoop start=128` at 135).
            (Args::While { calc, end }, While) => {
                if !truthy_or(calc, self, true)? {
                    self.m.set_pc(*end as usize)?;
                }
            }
            (Args::WhileLoop { calc, start }, WhileLoop) => {
                self.eval(calc)?;
                self.m.set_pc(*start as usize)?;
            }
            (Args::Break { calc, end }, Break) => {
                if truthy_or(calc, self, true)? {
                    self.m.set_pc(*end as usize)?;
                }
            }
            (Args::Continue { calc, start }, Continue) => {
                if truthy_or(calc, self, true)? {
                    self.m.set_pc(*start as usize)?;
                }
            }
            (Args::Flip { wipe, time, reverse, act, targets, delete, param, source, stop, .. }, Flip) => {
                self.flip(wipe, time, reverse, act, targets, delete, param, source.as_ref(), stop.as_ref())?
            }
            (Args::Cabinet { components, act, targets }, SaveCabinet | LoadCabinet) => self.cabinet(c.kind, components, act, targets)?,
            (Args::PropMotion { name, obj, prop, value, time, move_type, paused }, PropMotion) => {
                self.prop_motion(name, obj, prop, value, time, move_type, paused.as_ref())?
            }
            (Args::FormatHist { name, target }, FormatHist) => {
                let source = self.eval_str(name)?;
                let format = match target { Some(e) => self.eval_str(e)?, None => String::new() };
                let layout = self.m.objects.get(&source).map(crate::history::Layout::capture).unwrap_or_default();
                self.m.histories.entry(format).or_default().layout = layout;
            }
            (Args::CallHist { target, index, count, cut_break, format }, CallHist) => {
                let name = self.eval_str(target)?;
                if let Some(dest) = self.m.objects.get(&name).filter(|o| o.mes.is_some()).map(crate::history::Layout::capture) {
                    if !index.entries.is_empty() {
                        let start = self.eval(index)?.as_int();
                        let length = self.eval_or(count,Value::Int(1))?.as_int();
                        let format = match format { Some(e) => self.eval_str(e)?, None => String::new() };
                        if self.m.histories.contains_key(&format) {
                            let cut = truthy_or(cut_break,self,false)?;
                            if let Some(view) = self.m.histories[&format].view(start,length,cut,&dest,self.host) {
                                let mes = self.m.objects.get_mut(&name).unwrap().mes.as_mut().unwrap();
                                mes.clear();
                                mes.history_view = Some(view);
                            }
                        }
                    }
                }
            }
            (Args::None, Terminate) => {
                if self.m.closing.is_some() {
                    // Terminate inside the exit chart ends it.
                    self.m.frames.clear();
                } else {
                    self.m.close();
                }
                return Ok(());
            }
            (Args::None, ClrHist) => self.m.histories.values_mut().for_each(crate::history::Log::clear),
            (Args::GameSave { no, page, label, caption }, GameSave) => {
                let slot = self.eval(no)?.as_int();
                let caption = self.eval_or(caption,Value::Str(String::new()))?.as_str();
                self.game_save(slot, page, label.unwrap_or(0), caption)?;
            }
            (Args::GameLoad { no }, GameLoad) => {
                let slot = self.eval(no)?.as_int();
                self.game_load(slot)?;
            }
            (Args::None, ClrRead) => {
                self.m.read_pages.clear();
            }
            (Args::PcReset { page, all_clear }, PcReset) => {
                if *all_clear != 0 {
                    self.m.restart_at(page)?;
                } else if let Some(first_event) = self.m.frames.iter().position(|f| f.event)
                    && first_event > 0
                {
                    // The handler returns normally; replace the interrupted
                    // continuation below it (0x19d944, stack entry +4/+8).
                    let old_page = self.m.frames[first_event-1].page.clone();
                    let dest = if page.page.is_empty() { old_page } else { page.page.clone() };
                    let script = self.m.script(&dest)?;
                    ensure!(page.label as usize <= script.commands.len(), "reset label outside '{dest}'");
                    let frame = &mut self.m.frames[first_event-1];
                    frame.page = page_key(&dest);
                    frame.script = script;
                    frame.pc = page.label as usize;
                    frame.pending = None;
                } else {
                    self.m.goto(page)?;
                }
            }
            (Args::PcReset { page, .. }, Reset) => {
                let names: Vec<String> = self.m.objects.keys().cloned().collect();
                for n in names { self.m.delete(&n); }
                self.m.vars.clear_non_keep();
                self.m.restart_at(page)?;
            }
            (_, kind) => bail!("LiveMaker command {} is not implemented", kind.name()),
        }
        Ok(())
    }

    /// GameSave: the whole interpreter state; a load resumes at `page:label`
    /// (an empty page resumes after the GameSave command).
    fn game_save(&mut self, slot: i32, page: &str, label: u32, caption: String) -> Result<()> {
        ensure!((0..100_000).contains(&slot), "save slot {slot}");
        let mut frames: Vec<SavedFrame> = self
            .m
            .frames
            .iter()
            .map(|f| SavedFrame {
                page: f.page.clone(),
                pc: f.pc,
                level: f.level,
                pending: f.pending.clone(),
                saved_params: f.saved_params.clone(),
                saved_sender: f.saved_sender.clone(),
                result: f.result.clone(),
                event: f.event,
            })
            .collect();
        if !page.is_empty() {
            let top = frames.last_mut().context("save without a frame")?;
            top.page = page_key(page);
            top.pc = label as usize;
            top.pending = None;
        }
        let mut sound_frames = BTreeMap::new();
        for o in self.m.objects.values().filter(|o| o.kind == Kind::Sound && o.flag(p::PLAYING, false)) {
            let queued = self.m.sounds.iter().rev().find_map(|s| match s {
                Sound::Play { object, start_frame, .. } if object == &o.name => Some(*start_frame),
                _ => None,
            });
            let frame = match queued { Some(frame) => frame, None => self.host.sound_frame(&o.name)? };
            sound_frames.insert(o.name.clone(), frame);
        }
        let state = SaveState {
            sound_frames,
            clock_ms: Some(self.m.now),
            format: SAVE_FORMAT.into(),
            caption: caption.clone(),
            frames,
            vars: self.m.vars.iter().filter(|v| !v.keep).cloned().collect(),
            sys: self.m.sys.clone(),
            temp_target: self.m.temp_target.clone(),
            var_stack: self.m.var_stack.clone(),
            params: self.m.params.clone(),
            sender: self.m.sender.clone(),
            objects: self.m.objects.values().cloned().collect(),
            next_serial: self.m.next_serial,
            primary: self.m.primary,
            flip: self.m.flip.clone(),
            db: self.m.db.clone(),
            history: Vec::new(),
            history_max: BTreeMap::new(),
            histories: self.m.histories.clone(),
        };
        let bytes = encode_slot(&state)?;
        self.host.write_save(&slot_file(slot), &bytes)?;
        self.m.write_status_file(self.host)?;
        self.m.captions.insert(slot, caption);
        Ok(())
    }

    /// GameLoad: replace the state with a slot; a missing slot changes
    /// nothing (inferred).
    fn game_load(&mut self, slot: i32) -> Result<()> {
        let Some(bytes) = self.host.read_save(&slot_file(slot))? else {
            log::info!("LiveMaker GameLoad {slot}: no save in this slot");
            return Ok(());
        };
        let state = decode_slot(&bytes).with_context(|| format!("save slot {slot}"))?;
        let mut frames = Vec::with_capacity(state.frames.len());
        ensure!(state.frames.len() <= MAX_FRAMES && state.objects.len() <= MAX_OBJECTS && state.primary <= 1, "invalid saved VM state");
        for mut f in state.frames {
            let script = self.m.script(&f.page)?;
            ensure!(f.pc <= script.commands.len() && f.level == frames.len() + 1, "invalid saved continuation in {}", f.page);
            if let (Some(clock), Some(Pending::Time { until, .. })) = (state.clock_ms, f.pending.as_mut()) {
                *until = self.m.now.saturating_add(until.saturating_sub(clock));
            }
            frames.push(Frame {
                page: f.page,
                script,
                pc: f.pc,
                level: f.level,
                pending: f.pending,
                saved_params: f.saved_params,
                saved_sender: f.saved_sender,
                result: f.result,
                event: f.event,
            });
        }
        let mut vars = Vars::default();
        for v in self.m.vars.iter().filter(|v| v.keep).cloned().chain(state.vars) {
            vars.push(v)?;
        }
        let mut objects = BTreeMap::new();
        let mut serials = std::collections::BTreeSet::new();
        for mut o in state.objects {
            ensure!(o.serial < state.next_serial && serials.insert(o.serial), "invalid saved component serial");
            if o.kind == Kind::Caption { o.measure_caption(self.host); }
            if o.image_size.is_some() { self.prepare_guest_image(&o.str(p::SOURCE))?; }
            ensure!(objects.insert(o.name.clone(), o).is_none(), "duplicate saved component name");
        }
        let current: Vec<_> = self.m.objects.keys().cloned().collect();
        for name in current { self.m.delete(&name); }
        self.m.vars = vars;
        self.m.frames = frames;
        self.m.sys = state.sys;
        self.m.temp_target = state.temp_target;
        self.m.var_stack = state.var_stack;
        self.m.params = state.params;
        self.m.sender = state.sender;
        self.m.objects = objects;
        self.m.next_serial = state.next_serial;
        self.m.primary = state.primary;
        self.m.flip = state.flip;
        self.m.db = state.db;
        self.m.histories = state.histories;
        if !self.m.histories.contains_key("") {
            self.m.histories.entry(String::new()).or_default().migrate(state.history,*state.history_max.get("").unwrap_or(&0));
        }
        self.m.events.clear();
        self.m.pointer_state = PointerState::default();
        let playing: Vec<String> =
            self.m.objects.values().filter(|o| o.kind == Kind::Sound && o.flag(p::PLAYING, false)).map(|o| o.name.clone()).collect();
        for name in playing {
            let o = self.m.objects.get_mut(&name).unwrap();
            let frame = if o.flag(p::REWINDONLOAD, false) { 0 } else { state.sound_frames.get(&name).copied().unwrap_or(0) };
            if o.flag(p::MUTEONLOAD, false) { o.props.insert(p::VOLUME, Value::Int(0)); }
            self.play_from(&name, frame)?;
        }
        Ok(())
    }

    fn save_caption(&mut self, slot: i32) -> Result<String> {
        if let Some(c) = self.m.captions.get(&slot) {
            return Ok(c.clone());
        }
        let caption = match self.host.read_save(&slot_file(slot))? {
            Some(bytes) => decode_slot(&bytes).with_context(|| format!("caption of save slot {slot}"))?.caption,
            None => String::new(),
        };
        self.m.captions.insert(slot, caption.clone());
        Ok(caption)
    }

    fn update_track_fx(&mut self, name: &str, dt: u64) -> Result<()> {
        let (cinema, now) = match self.m.objects.get(name).and_then(|o| o.cinema.as_ref()) {
            Some((c, pos)) => (c.clone(), pos.max(0.0)),
            None => return Ok(()),
        };
        let mut fx = std::mem::take(&mut self.m.objects.get_mut(name).unwrap().track_fx);
        let frame = now.floor() as i32;
        for (i, t) in cinema.tracks.iter().enumerate() {
            let active = frame >= t.start && frame < t.start + t.duration;
            if !active {
                fx.remove(&i);
                continue;
            }
            let f = frame - t.start;
            let span = t.duration.saturating_add(i32::from(t.has_successor));
            match &t.kind {
                crate::lcm::TrackKind::Fire(ft) => {
                    let w = crate::lcm::int_at(ft.size[0][0], ft.size[1][0], f, span).clamp(0, 2048) as usize;
                    let h = crate::lcm::int_at(ft.size[0][1], ft.size[1][1], f, span).clamp(0, 2048) as usize;
                    let entry = fx.entry(i).or_insert_with(|| TrackFx::Fire(crate::fire::Fire::new([w, h], 4.5)));
                    if let TrackFx::Fire(fire) = entry {
                        if fire.size != [w, h] {
                            *fire = crate::fire::Fire::new([w, h], 4.5);
                        }
                        fire.set_power(ft.power);
                        fire.advance(dt);
                    }
                }
                crate::lcm::TrackKind::Particle(pt) => {
                    if !fx.contains_key(&i) {
                        let template = if pt.motion_source && !pt.source.is_empty() { Some(Box::new(self.load_cinema(&pt.source)?)) } else { None };
                        if template.is_none() && !pt.source.is_empty() {
                            self.host.image_size(&pt.source);
                        }
                        fx.insert(i, TrackFx::Particles(crate::particle::Emitter::default(), template));
                    }
                    let Some(TrackFx::Particles(emitter, template)) = fx.get_mut(&i) else { continue };
                    let lerp = |p: [i32; 2]| crate::lcm::int_at(p[0], p[1], f, span);
                    let size = [lerp([pt.size[0][0], pt.size[1][0]]), lerp([pt.size[0][1], pt.size[1][1]])];
                    let picture = match template {
                        Some(c) => c.size,
                        None => self.host.image_size(&pt.source).unwrap_or([0, 0]),
                    };
                    let config = crate::particle::Config {
                        motion: pt.motion,
                        params: [0, 1, 2].map(|k| crate::lcm::float_at(pt.params[k][0], pt.params[k][1], f, span)),
                        preroll_ms: i64::from(pt.preroll),
                        duration_ms: 0,
                        area: size,
                        size: picture,
                    };
                    let ax = crate::lcm::position_at(pt.appear[0][0], pt.appear[0][1], f, span, pt.appear_ease[0]);
                    let ay = crate::lcm::position_at(pt.appear[1][0], pt.appear[1][1], f, span, pt.appear_ease[1]);
                    let (sx, sy) = (lerp(pt.spread[0]), lerp(pt.spread[1]));
                    let (ib, ir) = (lerp(pt.interval[0]), lerp(pt.interval[1]));
                    let runner = std::cell::RefCell::new(&mut *self);
                    let below = |n: i32| -> i32 { if n > 0 { (runner.borrow_mut().random() * f64::from(n)) as i32 } else { 0 } };
                    // 0x1334C4 with a record: position base + Random(range),
                    // interval base + Random(range), at least 2 ms.
                    let mut spawn = || crate::particle::Spawn { x: ax + below(sx), y: ay + below(sy), interval_ms: Some(ib + below(ir)) };
                    let mut rnd = || runner.borrow_mut().random();
                    emitter.update(dt, &config, &mut spawn, &mut rnd);
                }
                _ => {}
            }
        }
        if let Some(o) = self.m.objects.get_mut(name) {
            o.track_fx = fx;
        }
        Ok(())
    }

    fn finish_close(&mut self) -> Result<()> {
        self.m.write_status_file(self.host)?;
        self.m.halted = true;
        Ok(())
    }

    fn var_new(&mut self, name: &str, ty: u8, init: &Expr, scope: u8) -> Result<()> {
        // 0x19BB80.
        let ty = VarType::from_param(ty)?;
        let level = self.m.level();
        let private = scope == 2;
        let index = match self.m.vars.find_for_declare(name, private, level) {
            Some(i) if self.m.vars.get(i).keep => return Ok(()),
            Some(i) => i,
            None => {
                let stored = if scope == 3 { self.m.status_store.get(name).cloned() } else { None };
                self.m.vars.push(Var {
                    name: name.into(),
                    ty,
                    value: stored.clone().map_or(ty.default_value(), |v| v.coerce(ty)),
                    private,
                    level: matches!(scope, 1 | 2).then_some(level),
                    keep: scope == 3,
                })?;
                if stored.is_some() {
                    return Ok(());
                }
                self.m.vars.iter().count() - 1
            }
        };
        if !init.is_empty() {
            let v = self.eval(init)?;
            let var = self.m.vars.get_mut(index);
            var.value = v.coerce(var.ty);
        }
        Ok(())
    }

    fn next_branch(&mut self, indent: u32) -> Result<()> {
        loop {
            let frame = self.m.frames.last().context("no frame")?;
            let script = frame.script.clone();
            let mut pc = frame.pc;
            while script.commands.get(pc).is_some_and(|c| c.indent > indent) {
                pc += 1;
            }
            match script.commands.get(pc) {
                Some(c) if c.indent == indent && c.kind == Kind::Elseif => {
                    let Args::Calc(e) = &c.args else { bail!("Elseif without condition") };
                    self.m.set_pc(pc + 1)?;
                    if truthy_or(e, self, true)? {
                        return Ok(());
                    }
                }
                Some(c) if c.indent == indent && c.kind == Kind::Else => return self.m.set_pc(pc + 1),
                _ => return self.m.set_pc(pc),
            }
        }
    }

    fn end_of_chain(&mut self, indent: u32) -> Result<()> {
        let frame = self.m.frames.last().context("no frame")?;
        let commands = &frame.script.commands;
        let mut pc = frame.pc;
        while let Some(c) = commands.get(pc) {
            if c.indent > indent || (c.indent == indent && matches!(c.kind, Kind::Elseif | Kind::Else)) {
                pc += 1;
                continue;
            }
            break;
        }
        self.m.set_pc(pc)
    }

    // ------------------------------------------------------------ components

    fn create(&mut self, kind: Kind, props: &[(u8, Expr)]) -> Result<()> {
        // The source setter runs before WIDTH/HEIGHT. Retail charts read
        // ORIGHEIGHT from the object being constructed in a later expression.
        let pending=Object::new(kind,String::new(),self.m.next_serial,Parent::Screen(self.m.primary),BTreeMap::new());
        let outer=self.m.constructing.replace(pending);
        let result=self.evaluate_component_properties(kind,props);
        let pending=std::mem::replace(&mut self.m.constructing,outer).context("lost component initializer")?;
        result?;
        self.create_values(kind,pending.props)
    }

    fn evaluate_component_properties(&mut self,kind:Kind,props:&[(u8,Expr)])->Result<()> {
        let mut ordered:Vec<_>=props.iter().filter(|(_,e)|!e.is_empty()).collect();
        if self.m.frames.last().is_some_and(|frame|frame.script.version==117){
            ordered.sort_by_key(|(id,_)|crate::props::LM3_INIT_ORDER.iter().position(|n|n==id).unwrap_or(usize::MAX));
        }
        for (id,e) in ordered {
            let value=self.eval(e)?;
            if *id == p::SOURCE && matches!(kind,Kind::ImgNew|Kind::Button|Kind::TileNew|Kind::MapImgNew|Kind::MesNew|Kind::CgCaption|Kind::GaugeNew|Kind::SliderNew|Kind::ScrollbarNew) {
                self.prepare_guest_image(&value.as_str())?;
            }
            let obj=self.m.constructing.as_mut().context("component initializer")?;
            match *id {
                p::NAME => obj.name=value.as_str(),
                p::SOURCE if matches!(kind,Kind::ImgNew|Kind::Button|Kind::TileNew|Kind::MapImgNew|Kind::MesNew|Kind::CgCaption|Kind::GaugeNew|Kind::SliderNew|Kind::ScrollbarNew)=>{
                    let source=value.as_str();
                    if !source.is_empty() && !is_motion(&source){obj.image_size=self.host.image_size(&source);}
                }
                _=>{}
            }
            obj.props.insert(*id,value);
        }
        Ok(())
    }

    fn create_values(&mut self, kind: Kind, values: BTreeMap<u8,Value>) -> Result<()> {
        let mut values: BTreeMap<u8, Value> = values.into_iter().map(|(k, v)| canonical(k, v)).collect();
        ensure!(self.m.objects.len() < MAX_OBJECTS, "LiveMaker object limit");
        ensure!(
            matches!(
                kind,
                Kind::BoxNew | Kind::ImgNew | Kind::TileNew | Kind::MapImgNew | Kind::MesNew | Kind::Timer | Kind::Sound | Kind::Button | Kind::Caption | Kind::EditNew | Kind::MemoNew | Kind::CgCaption | Kind::GaugeNew | Kind::SliderNew | Kind::ScrollbarNew | Kind::PrevMenuNew | Kind::Cinema | Kind::Movie | Kind::Menu | Kind::WaveNew | Kind::FireNew | Kind::ParticleNew
            ),
            "LiveMaker component {} is not implemented",
            kind.name()
        );
        let name = values.get(&p::NAME).map(Value::as_str).unwrap_or_default();
        // 0x198A04 default: ALPHA 255.
        values.entry(p::ALPHA).or_insert(Value::Int(255));
        let parent_text = values.get(&p::PARENT).map(Value::as_str).unwrap_or_default();
        let parent = self.m.resolve_parent(&parent_text);
        let visual = !matches!(kind, Kind::Sound | Kind::Timer);
        let named = !name.is_empty();
        let serial = self.m.next_serial;
        let next_serial = serial.checked_add(1).context("LiveMaker component serial exhausted")?;
        // Unnamed controls (Caption labels) get a unique internal name.
        let name = if name.is_empty() { format!("\u{1}#{serial}") } else { name };
        let source = values.get(&p::SOURCE).map(Value::as_str).unwrap_or_default();
        let image_size = match kind {
            // A particle shows its SOURCE picture; a LiveMotion source
            // (0x133338 creates a TLiveMotion per particle) is not drawn yet.
            Kind::ParticleNew if is_motion(&source) => None,
            Kind::ImgNew | Kind::TileNew | Kind::MapImgNew | Kind::Button | Kind::CgCaption | Kind::GaugeNew | Kind::SliderNew | Kind::ScrollbarNew | Kind::MesNew | Kind::ParticleNew if !source.is_empty() && !is_motion(&source) => self.host.image_size(&source),
            _ => None,
        };
        let mut o = Object::new(kind, name.clone(), serial, parent, values);
        o.image_size = image_size;
        if kind == Kind::Caption { o.measure_caption(self.host); }
        if kind==Kind::MapImgNew {
            o.map_areas=self.load_image_map(&o.str(p::MAPSOURCE))?;
            let hover=o.str(p::HOVERSOURCE);
            if !hover.is_empty(){self.host.image_size(&hover);}
        }
        if o.is_range() {
            for prop in [p::THUMBSOURCE,p::BUTTONSOURCE] {
                let source=o.str(prop);
                let size=if source.is_empty(){[0,0]}else{self.host.image_size(&source).unwrap_or_default()};
                if prop==p::THUMBSOURCE{o.range_sheets.thumb=size;}else{o.range_sheets.arrows=size;}
            }
        }
        if kind == Kind::GaugeNew {
            let mut gauge = crate::gauge::Gauge::default();
            gauge.change(0,o.range_value(),o.int(p::DURATION,0));
            o.gauge = Some(gauge);
        }
        o.mes = (kind == Kind::MesNew).then(Mes::default);
        // An image whose source is a LiveMotion file (`*.lmt`, the
        // LiveCinema layout under the second signature of 0x154CB4) plays
        // that timeline as its picture (chart use: CHANGECG …赤顔.lmt then
        // WAITPLAY).
        // A particle emitter with a LiveMotion source keeps the timeline as
        // the template every particle plays (0x133338 creates a TLiveMotion).
        if kind == Kind::ParticleNew && is_motion(&source) {
            let cinema = self.load_cinema(&source)?;
            o.image_size = Some(cinema.size);
            o.cinema = Some((cinema, 0.0));
        }
        if (kind == Kind::Cinema || (is_motion(&source) && matches!(kind, Kind::ImgNew | Kind::Button))) && !source.is_empty() {
            let cinema = self.load_cinema(&source)?;
            o.image_size = Some(cinema.size);
            let playing = !o.flag(p::PAUSED, false);
            o.props.insert(p::PLAYING, Value::Flag(playing));
            o.cinema = Some((cinema, -1.0));
        }
        if kind == Kind::Menu {
            // TLiveMenu: one row per TEXT line; size from the widest row
            // and FONTHEIGHT + LINESPACE per row (inferred layout).
            let rows: Vec<String> = o.str(p::TEXT).split("\r\n").filter(|r| !r.is_empty()).map(str::to_owned).collect();
            let size = o.int(p::FONTHEIGHT, 16).max(1);
            let pitch = size + o.int(p::LINESPACE, 0);
            let (mx, my) = (o.int(p::MARGINX, 0), o.int(p::MARGINY, 0));
            let width = rows.iter().map(|r| self.host.text_width(size, r)).max().unwrap_or(0) + 2 * mx;
            let height = pitch * rows.len() as i32 + 2 * my;
            o.props.entry(p::WIDTH).or_insert(Value::Int(width));
            o.props.insert(p::ORIGWIDTH, Value::Int(width));
            o.props.insert(p::ORIGHEIGHT, Value::Int(height));
            o.props.entry(p::HEIGHT).or_insert(Value::Int(height));
            let buttons = rows
                .iter()
                .enumerate()
                .map(|(i, r)| crate::lpm::MenuButton { name: r.clone(), left: mx, top: my + pitch * i as i32, ..Default::default() })
                .collect();
            o.menu = Some(crate::lpm::PrevMenu { background: String::new(), size: [width, height], buttons });
        }
        if kind == Kind::PrevMenuNew && !source.is_empty() {
            let menu = self.load_menu(&source)?;
            o.image_size = Some(menu.size);
            o.menu = Some(menu);
        }
        if named { self.m.make_room(&name, visual); }
        self.m.next_serial = next_serial;
        self.m.objects.insert(name.clone(), o);
        if kind == Kind::Button {
            for id in [p::ALLOWALLUP,p::SELECTED] {
                if let Some(v) = self.m.objects[&name].props.get(&id) {
                    self.m.set_button_flag(&name,id,v.truthy());
                }
            }
        }
        if kind == Kind::Menu {
            self.queue(&name, p::ONOPENING, Vec::new());
        }
        if matches!(kind, Kind::Sound | Kind::Movie) && !self.m.objects[&name].flag(p::PAUSED, false) {
            self.play(&name)?;
        }
        Ok(())
    }

    fn guest_bytes(&mut self,path:&str)->Result<Option<Arc<[u8]>>>{
        use crate::guest_file::File;
        Ok(match File::parse(path){
            Some(File::Memory(name))=>self.m.memory_files.get(&name).cloned(),
            Some(File::Saved(name))=>self.host.read_save(&name)?.map(Arc::from),
            Some(File::TemporaryExport(name))=>self.m.temporary_exports.get(&name).cloned(),
            None if path.contains(':')=>self.host.read_selected(path)?.map(Arc::from),
            None=>{
                if let Some(bytes)=self.exported_bytes(path)? {Some(bytes)} else {self.host.read_bytes(path)?.map(Arc::from)}
            },
        })
    }

    fn exported_bytes(&mut self, path: &str) -> Result<Option<Arc<[u8]>>> {
        let Some(name) = crate::guest_file::export_name(path) else {return Ok(None)};
        if let Some(bytes) = self.m.temporary_exports.get(&name) {return Ok(Some(bytes.clone()))}
        Ok(self.host.read_save(&name)?.map(Arc::from))
    }

    fn prepare_guest_image(&mut self, path: &str) -> Result<()> {
        let bytes = if path.contains(':') {self.guest_bytes(path)?} else {self.exported_bytes(path)?};
        if let Some(data) = bytes { self.host.install_guest_image(path, &data)?; }
        Ok(())
    }

    fn guest_text(&mut self,path:&str)->Result<Option<String>>{
        if !path.contains(':'){return self.host.read_text(path);}
        self.guest_bytes(path)?.map(|b|crate::lsb::cp932(&b)).transpose()
    }

    fn put_guest_file(&mut self,file:crate::guest_file::File,bytes:Arc<[u8]>)->Result<()>{
        match file{
            crate::guest_file::File::Memory(name)=>{self.m.memory_files.insert(name,bytes);}
            crate::guest_file::File::Saved(name)=>{
                self.host.write_save(&name,&bytes)?;
                self.m.temporary_exports.remove(&name);
            }
            crate::guest_file::File::TemporaryExport(name)=>{
                self.host.remove_save(&name)?;
                self.m.temporary_exports.insert(name,bytes);
            }
        }
        Ok(())
    }

    fn load_image_map(&mut self, source:&str)->Result<Vec<crate::image_map::Area>>{
        if source.is_empty(){return Ok(Vec::new());}
        let bytes=self.guest_bytes(source)?.with_context(||format!("image map '{source}' not found"))?;
        crate::image_map::parse(&bytes).with_context(||format!("image map '{source}'"))
    }

    fn load_menu(&mut self, source: &str) -> Result<crate::lpm::PrevMenu> {
        let bytes=self.guest_bytes(source)?.with_context(||format!("preview menu '{source}' not found"))?;
        let dir=source.rfind(['\\','/']).map_or("",|i|&source[..=i]);
        let menu=crate::lpm::read(&bytes,dir).with_context(||format!("preview menu '{source}'"))?;
        for b in &menu.buttons {
            for path in [&b.path,&b.hover,&b.disabled,&b.disabled_hover,&b.down,&b.down_hover] {
                if !path.is_empty(){self.host.image_size(path);}
            }
        }
        Ok(menu)
    }

    fn load_cinema(&mut self, source: &str) -> Result<crate::lcm::Cinema> {
            let bytes = self.guest_bytes(source)?.with_context(|| format!("LiveCinema '{source}' not found"))?;
            let dir = source.rfind(['\\', '/']).map_or(String::new(), |i| source[..=i].to_owned());
            let cinema = crate::lcm::parse(&bytes, &dir).with_context(|| format!("LiveCinema '{source}'"))?;
            for t in &cinema.tracks {
                if let Some(img) = t.kind.image() {
                    if !img.source.is_empty() {
                        self.host.image_size(&img.source);
                    }
                }
            }
        Ok(cinema)
    }

    fn play(&mut self, name: &str) -> Result<()> { self.play_from(name, 0) }

    fn play_from(&mut self, name: &str, start_frame: u64) -> Result<()> {
        let Some(o) = self.m.objects.get_mut(name) else { return Ok(()) };
        let source = o.str(p::SOURCE);
        if source.is_empty() || !matches!(o.kind, Kind::Sound | Kind::Movie) {
            return Ok(());
        }
        o.props.insert(p::PLAYING, Value::Flag(true));
        let looping = o.flag(p::REPEAT, false);
        let volume = o.int(p::VOLUME, 1000);
        let object = name.to_owned();
        self.m.sounds.push(if o.kind == Kind::Movie {
            Sound::Movie { object, source, looping, volume }
        } else {
            Sound::Play { object, source, looping, volume, start_frame }
        });
        Ok(())
    }

    fn set_prop(&mut self, name: &str, prop: i32, value: Value) -> Result<()> {
        let prop = u8::try_from(prop).ok().filter(|p| (*p as usize) < crate::props::COUNT).context("property index")?;
        let (prop, value) = canonical(prop, value);
        if prop == p::PARTMOTION {
            if let Some(e) = self.m.objects.get_mut(name).and_then(|o| o.emitter.as_mut()) {
                e.reset();
            }
        }
        if prop == p::POWER {
            if let Some(f) = self.m.objects.get_mut(name).and_then(|o| o.fire.as_mut()) {
                f.set_power(value.as_int());
            }
        }
        // Chart evidence: SetProp on a missing object is common and silent
        // (name label / face objects that were never created).
        if !self.m.objects.contains_key(name) {
            return Ok(());
        }
        match prop {
            p::NAME => {
                let new = value.as_str();
                if new != name {
                    let visual = self.m.objects[name].is_visual();
                    self.m.make_room(&new, visual);
                    let mut o = self.m.objects.remove(name).unwrap();
                    o.name = new.clone();
                    o.props.insert(p::NAME, Value::Str(new.clone()));
                    self.m.objects.insert(new, o);
                }
            }
            p::PARENT => {
                let parent = self.m.resolve_parent(&value.as_str());
                let o = self.m.objects.get_mut(name).unwrap();
                o.parent = parent;
                o.props.insert(prop, value);
            }
            p::VALUE | p::MIN | p::MAX if self.m.objects[name].kind == Kind::GaugeNew => {
                let o = self.m.objects.get_mut(name).unwrap();
                if o.int(prop,0) != value.as_int() {
                    let old = o.range_value();
                    o.props.insert(prop,value);
                    let to = o.range_value();
                    let duration = o.int(p::DURATION,0);
                    let gauge = o.gauge.as_mut().context("gauge state")?;
                    if prop == p::VALUE { gauge.change(old,to,duration); } else { gauge.settle(to); }
                }
            }
            p::SELECTED | p::ALLOWALLUP if self.m.objects[name].kind == Kind::Button => {
                self.m.set_button_flag(name,prop,value.truthy());
            }
            p::INDEX if self.m.objects[name].mes.is_some() => {
                let o = self.m.objects.get_mut(name).unwrap();
                let m = o.mes.as_mut().unwrap();
                let page = usize::try_from(value.as_int()).unwrap_or(0);
                if page < m.pages.len() && page != m.page {
                    m.page = page;
                    m.pos = 0;
                    m.playing = true;
                    m.clock = 0.0;
                    let read = m.read_keys.get(page).and_then(Option::as_ref).is_some_and(|k| self.m.read_pages.contains(k));
                    self.queue(name, p::ONPLAYSTART, vec![u8::from(read).to_string()]);
                }
            }
            p::MAPSOURCE if self.m.objects[name].kind==Kind::MapImgNew => {
                let areas=self.load_image_map(&value.as_str())?;
                let o=self.m.objects.get_mut(name).unwrap();
                o.map_areas=areas;o.hover=None;o.props.insert(prop,value);
            }
            p::THUMBSOURCE | p::BUTTONSOURCE if self.m.objects[name].is_range() => {
                let source=value.as_str();
                let size=if source.is_empty(){[0,0]}else{self.host.image_size(&source).unwrap_or_default()};
                let o=self.m.objects.get_mut(name).unwrap();
                if prop==p::THUMBSOURCE{o.range_sheets.thumb=size;}else{o.range_sheets.arrows=size;}
                o.props.insert(prop,value);
            }
            p::SOURCE if self.m.objects[name].kind == Kind::PrevMenuNew => {
                let src=value.as_str();
                let menu=if src.is_empty(){None}else{Some(self.load_menu(&src)?)};
                let o=self.m.objects.get_mut(name).unwrap();
                o.props.insert(prop,value);
                o.image_size=menu.as_ref().map(|m|m.size);
                o.menu=menu;
                o.hover=None;
                o.items.clear();
                o.hidden.clear();
            }
            p::SOURCE if self.m.objects[name].kind == Kind::Cinema
                || (matches!(self.m.objects[name].kind, Kind::ImgNew | Kind::Button) && (is_motion(&value.as_str()) || self.m.objects[name].cinema.is_some())) =>
            {
                let source = value.as_str();
                let cinema_kind = self.m.objects[name].kind == Kind::Cinema;
                let loaded = if source.is_empty() || (!cinema_kind && !is_motion(&source)) { None } else { Some(self.load_cinema(&source)?) };
                if loaded.is_none() && !cinema_kind && !source.is_empty() {
                    // Back from a motion to a still picture.
                    self.prepare_guest_image(&source)?;
                }
                let still = if loaded.is_none() && !cinema_kind && !source.is_empty() { self.host.image_size(&source) } else { None };
                let o = self.m.objects.get_mut(name).unwrap();
                o.props.insert(prop, value);
                o.image_size = loaded.as_ref().map(|c| c.size).or(still);
                o.cinema = loaded.map(|c| (c, -1.0));
                let playing = o.cinema.is_some() && !o.flag(p::PAUSED, false);
                o.props.insert(p::PLAYING, Value::Flag(playing));
            }
            p::SOURCE => {
                let src = value.as_str();
                let kind = self.m.objects[name].kind;
                self.prepare_guest_image(&src)?;
                let size = if matches!(kind, Kind::ImgNew | Kind::TileNew | Kind::MapImgNew | Kind::Button | Kind::CgCaption | Kind::GaugeNew | Kind::SliderNew | Kind::ScrollbarNew | Kind::MesNew) && !src.is_empty() { self.host.image_size(&src) } else { None };
                let o = self.m.objects.get_mut(name).unwrap();
                o.props.insert(prop, value);
                o.image_size = size;
                if kind == Kind::Sound {
                    self.play(name)?;
                }
            }
            p::TEXT | p::FONTHEIGHT | p::LINESPACE | p::MARGINX | p::MARGINY if self.m.objects[name].kind == Kind::Caption => {
                let o = self.m.objects.get_mut(name).unwrap();
                o.props.insert(prop, value);
                o.measure_caption(self.host);
            }
            p::VOLUME if self.m.objects[name].kind == Kind::Sound => {
                let v = value.as_int();
                self.m.objects.get_mut(name).unwrap().props.insert(prop, value);
                self.m.sounds.push(Sound::Volume { object: name.into(), volume: v });
            }
            _ => {
                self.m.objects.get_mut(name).unwrap().props.insert(prop, value);
            }
        }
        Ok(())
    }

    fn get_prop(&mut self, name: &str, prop: i32) -> Result<Value> {
        let prop = u8::try_from(prop).ok().filter(|p| (*p as usize) < crate::props::COUNT).context("property index")?;
        let pending=self.m.constructing.as_ref().filter(|o|!name.is_empty() && o.name==name);
        let Some(o) = pending.or_else(||self.m.objects.get(name)) else {
            // Chart evidence: probing absent objects reads as empty.
            return Ok(Value::Str(String::new()));
        };
        Ok(match prop {
            p::COMPOTYPE => Value::Int(COMPONENT_TYPES.iter().find(|(_,k)| *k == o.kind).map_or(0, |(id,_)| *id)),
            p::NAME => Value::Str(o.name.clone()),
            p::PARENT => Value::Str(self.m.parent_name(o)),
            p::ORIGWIDTH | p::ORIGHEIGHT if o.image_size.is_some() => Value::Int(o.image_size.unwrap()[usize::from(prop == p::ORIGHEIGHT)]),
            p::WIDTH => Value::Int(o.width()),
            p::HEIGHT => Value::Int(o.height()),
            // 0x12A7A8/0x12A7F0: ZOOMX/Y = round(FLOATZOOM·256);
            // 0x12AA10: ANGLE = round(FLOATANGLE·255/2π).
            p::ZOOMX | p::ZOOMY => Value::Int((o.zoom()[usize::from(prop == p::ZOOMY)] * 256.0).round() as i32),
            p::ANGLE => Value::Int((o.angle() * 255.0 / std::f64::consts::TAU).round() as i32),
            p::VALUE if o.kind == Kind::GaugeNew || o.is_range() => Value::Int(o.range_value()),
            p::PLAYING if o.kind == Kind::GaugeNew => Value::Flag(o.gauge.as_ref().is_some_and(|g| g.playing())),
            p::PLAYING if o.kind == Kind::Sound => {
                let playing = o.flag(p::PLAYING, false) && self.host.sound_playing(name);
                if !playing {
                    if let Some(o) = self.m.objects.get_mut(name) {
                        o.props.insert(p::PLAYING, Value::Flag(false));
                    }
                }
                Value::Flag(playing)
            }
            p::PLAYING if o.mes.is_some() => Value::Flag(o.mes.as_ref().unwrap().playing),
            p::PLAYING if o.cinema.is_some() || o.kind == Kind::Movie => Value::Flag(o.flag(p::PLAYING, false)),
            p::INDEX if o.mes.is_some() => Value::Int(o.mes.as_ref().unwrap().page as i32),
            p::COUNT if o.mes.is_some() => Value::Int(o.mes.as_ref().unwrap().pages.len() as i32),
            p::COUNT if o.menu.is_some() => Value::Int(o.menu.as_ref().unwrap().buttons.len() as i32),
            p::TEXT if o.mes.is_some() => Value::Str(o.mes.as_ref().unwrap().page_text()),
            _ => match o.prop(prop) {
                Some(v) => v.clone(),
                None => default_prop(prop),
            },
        })
    }

    fn text_ins(&mut self, text: &TpWord, target: &Expr, hist: &Expr, wait: &Expr, stop: Option<&Expr>) -> Result<()> {
        let name = self.eval_str(target)?;
        ensure!(self.m.objects.get(&name).is_some_and(|o| o.mes.is_some()), "TextIns target '{name}' is not a message box");
        let record = truthy_or(hist, self, true)?;
        let wait = truthy_or(wait, self, false)?;
        let stop = self.opt_flag(stop)?;
        let mut pages: Vec<Vec<Item>> = vec![Vec::new()];
        let mut current_deco = i32::MIN;
        let mut current_speed = i32::MIN;
        for wd in &text.body {
            let cur = pages.last_mut().unwrap();
            match wd {
                Wd::Char { ch, decorator, real } => {
                    let speed = real.text_speed as i32;
                    if speed != current_speed || cur.is_empty() {
                        current_speed = speed;
                        cur.push(Item::Speed(speed));
                    }
                    if *decorator != current_deco || cur.iter().all(|i| matches!(i, Item::Speed(_))) {
                        current_deco = *decorator;
                        let d = usize::try_from(*decorator).ok().and_then(|i| text.decorators.get(i));
                        let style = d.map_or_else(Style::default, |d| Style {
                            color: (d.words[0] != u32::MAX).then_some(d.words[0] as i32),
                            font: d.unk8.clone(),
                            ruby: d.ruby.clone(),
                        });
                        cur.push(Item::Style(style));
                    }
                    cur.push(Item::Char(*ch));
                }
                Wd::Return { break_type: 0, .. } => cur.push(Item::Break),
                // Any non-zero break type ends the page in the layout pass
                // (TWdOpeReturn type getter, vtable +188, tested `!= 0`
                // before the new-page call 0x159880); pages advance by the
                // chart's click handler (INDEX/COUNT).
                Wd::Return { .. } => pages.push(Vec::new()),
                Wd::Event { event, .. } => {
                    let mut parts: Vec<String> = event.split("\r\n").map(str::to_owned).collect();
                    if let Some(first) = parts.first_mut() {
                        *first = first.trim_start_matches('\u{1}').to_owned();
                    }
                    cur.push(Item::Event(parts));
                }
                Wd::Img { src, .. } => {
                    // Size the inline picture for the layout.
                    self.host.image_size(src);
                    cur.push(Item::Image(src.clone()));
                }
                Wd::Var { name: VarName::Name(n), .. } => {
                    let v = self.m.read_var(n)?.as_str();
                    cur.extend(v.chars().map(Item::Char));
                }
                Wd::Var { name: VarName::Expr(e), .. } => cur.extend(self.eval(e)?.as_str().chars().map(Item::Char)),
                Wd::Div { align, .. } => cur.push(Item::Align(*align)),
                Wd::Indent { .. } => cur.push(Item::Indent(true)),
                Wd::Undent { .. } => cur.push(Item::Indent(false)),
                Wd::Skipped(_) => {}
            }
        }
        if pages.len() > 1 && pages.last().is_some_and(Vec::is_empty) {
            pages.pop();
        }
        let frame = self.m.frames.last().context("TextIns outside a chart")?;
        let key = |page| record.then(|| ReadPage { chart:frame.page.clone(), command:frame.pc.saturating_sub(1),page });
        let o = self.m.objects.get_mut(&name).unwrap();
        let m = o.mes.as_mut().unwrap();
        m.history_view = None;
        let idle_at_end = m.pages.is_empty() || (!m.playing && m.page + 1 >= m.pages.len() && m.pos >= m.pages.get(m.page).map_or(0, Vec::len));
        let first_new = m.pages.len();
        m.read_keys.resize(first_new,None);
        m.read_keys.extend((0..pages.len()).map(key));
        m.pages.extend(pages);
        if idle_at_end {
            m.page = first_new.min(m.pages.len().saturating_sub(1));
            m.pos = 0;
            m.playing = true;
            m.clock = 0.0;
            let read = m.read_keys[m.page].as_ref().is_some_and(|k| self.m.read_pages.contains(k));
            self.queue(&name,p::ONPLAYSTART,vec![u8::from(read).to_string()]);
        }
        if wait {
            self.m.frames.last_mut().unwrap().pending = Some(Pending::Text { object: name, stop });
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    fn flip(&mut self, wipe: &Expr, time: &Expr, reverse: &Expr, act: &Expr, targets: &[Expr], delete: &Expr, param: &[Expr; 2], source: Option<&Expr>, stop: Option<&Expr>) -> Result<()> {
        // 0x19B124: wipe 0..0x26 (larger reads as 0), time ≥ 1.
        let mut wipe_id = self.eval_or(wipe,Value::Int(0))?.as_int();
        if !(0..=0x26).contains(&wipe_id) {
            wipe_id = 0;
        }
        let ms = self.eval_or(time,Value::Int(1))?.as_int().max(1);
        let reverse = truthy_or(reverse, self, false)?;
        let act = self.eval_or(act,Value::Int(0))?.as_int();
        let mut listed = Vec::new();
        for t in targets {
            let v = self.eval_or(t,Value::Str(String::new()))?.as_str();
            listed.extend(v.split("\r\n").filter(|s| !s.is_empty()).map(str::to_owned));
        }
        let delete = truthy_or(delete, self, false)?;
        let params = [self.eval_or(&param[0], Value::Int(0))?.as_int(), self.eval_or(&param[1], Value::Int(0))?.as_int()];
        // Only the Shadow wipe reads the mask source (0x168CBC); the
        // LiveNovel system passes its source to every wipe.
        let source = match source {
            Some(s) => self.eval_or(s, Value::Str(String::new()))?.as_str(),
            None => String::new(),
        };
        ensure!(wipe_id != 19 || !source.is_empty(), "Flip wipe Shadow without a mask source");
        let stop = self.opt_flag(stop)?;
        // 0x19AFF0: Act 0 moves every primary root that is not listed;
        // Act 1 only the listed ones. Moved objects join the incoming screen.
        let from = self.m.primary;
        let movers: Vec<String> = self
            .m
            .objects
            .values()
            .filter(|o| o.parent == Parent::Screen(from))
            .filter(|o| {
                let found = listed.iter().any(|n| n == &o.name);
                if act == 1 { found } else { act == 0 && !found }
            })
            .map(|o| o.name.clone())
            .collect();
        for n in movers {
            if let Some(o) = self.m.objects.get_mut(&n) {
                o.parent = Parent::Screen(from ^ 1);
            }
        }
        self.m.flip_serial += 1;
        let duration = if wipe_id == 0 { 0 } else { ms as u64 };
        self.m.flip = Some(Flip { serial: self.m.flip_serial, wipe: wipe_id, time: duration, elapsed: 0, reverse, from, delete, params, source });
        self.m.frames.last_mut().unwrap().pending = Some(Pending::Flip { stop });
        Ok(())
    }

    fn cabinet(&mut self, kind: Kind, components: &[(u8, Expr)], act: &Expr, targets: &[Expr]) -> Result<()> {
        let mut name = String::new();
        for (id, e) in components {
            if *id == p::NAME && !e.is_empty() {
                name = self.eval_str(e)?;
            } else if !e.is_empty() {
                self.eval(e)?;
            }
        }
        // 0x19BFF0: default = Act; a listed name gives !Act.
        let act = truthy_or(act, self, false)?;
        let mut listed = Vec::new();
        for t in targets {
            listed.push(self.eval_or(t,Value::Str(String::new()))?.as_str());
        }
        let matches = |n: &str| if listed.iter().any(|l| l == n) { !act } else { act };
        let back = self.m.primary ^ 1;
        if kind == Kind::SaveCabinet {
            // 0x19C098: create the cabinet on demand, move matching roots
            // of the back screen into it, free it when empty.
            if !self.m.objects.get(&name).is_some_and(|o| o.kind == Kind::SaveCabinet) {
                self.m.make_room(&name, true);
                let serial = self.m.next_serial;
                self.m.next_serial += 1;
                let props = BTreeMap::from([(p::NAME, Value::Str(name.clone()))]);
                self.m.objects.insert(name.clone(), Object::new(Kind::SaveCabinet, name.clone(), serial, Parent::Screen(0), props));
            }
            let cab = self.m.objects[&name].serial;
            let movers: Vec<String> =
                self.m.objects.values().filter(|o| o.parent == Parent::Screen(back) && o.serial != cab && matches(&o.name)).map(|o| o.name.clone()).collect();
            for n in movers {
                self.m.objects.get_mut(&n).unwrap().parent = Parent::Object(cab);
            }
        } else {
            // 0x19C268: matching children return to the back screen.
            let Some(cab) = self.m.objects.get(&name).filter(|o| o.kind == Kind::SaveCabinet).map(|o| o.serial) else { return Ok(()) };
            let movers: Vec<String> = self.m.objects.values().filter(|o| o.parent == Parent::Object(cab) && matches(&o.name)).map(|o| o.name.clone()).collect();
            for n in movers {
                self.m.objects.get_mut(&n).unwrap().parent = Parent::Screen(back);
            }
        }
        if let Some(serial) = self.m.objects.get(&name).filter(|o| o.kind == Kind::SaveCabinet).map(|o| o.serial) {
            if !self.m.objects.values().any(|o| o.parent == Parent::Object(serial)) {
                self.m.objects.remove(&name);
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn prop_motion(&mut self, name: &Expr, obj: &Expr, prop: &Expr, value: &Expr, time: &Expr, kind: &Expr, paused: Option<&Expr>) -> Result<()> {
        let motion_name = self.eval_or(name,Value::Str(String::new()))?.as_str();
        let obj = self.eval_str(obj)?;
        let prop = u8::try_from(self.eval(prop)?.as_int()).ok().filter(|p| (*p as usize) < crate::props::COUNT).context("PropMotion property")?;
        let to = self.eval(value)?.as_float();
        let time = self.eval_or(time,Value::Int(0))?.as_int().max(0) as u64;
        let kind = self.eval_or(kind,Value::Int(0))?.as_int();
        let paused = self.opt_flag(paused)?;
        let Some(target) = self.m.objects.get(&obj) else { return Ok(()) };
        let serial = target.serial;
        let from = match prop {
            // Integer views of the float zoom/angle (see `canonical`).
            p::ZOOMX | p::ZOOMY => target.zoom()[usize::from(prop == p::ZOOMY)] * 256.0,
            p::ANGLE => target.angle() * 255.0 / std::f64::consts::TAU,
            _ => target.prop(prop).map_or_else(|| default_prop(prop).as_float(), Value::as_float),
        };
        if time == 0 && !paused {
            self.m.objects.get_mut(&obj).unwrap().props.insert(prop, Value::Int(to.round() as i32));
            return Ok(());
        }
        let owner = if motion_name.is_empty() { format!("\u{1}motion#{serial}#{prop}") } else { motion_name };
        self.m.make_room(&owner, false);
        let s = self.m.next_serial;
        self.m.next_serial += 1;
        let mut o = Object::new(Kind::PropMotion, owner.clone(), s, Parent::Screen(self.m.primary), BTreeMap::from([(p::PLAYING, Value::Flag(!paused)), (p::PAUSED, Value::Flag(paused))]));
        o.motions = vec![(serial, Motion { prop, from, to, time, elapsed: 0, kind })];
        self.m.objects.insert(owner, o);
        Ok(())
    }
}

impl Env for Ctx<'_> {
    fn read(&mut self, name: &str) -> Result<Value> {
        self.m.read_var(name)
    }
    fn write(&mut self, target: &LValue, value: Value) -> Result<()> {
        self.m.write_var(target, value)
    }
    fn call(&mut self, func: Func, args: &[Value], refs: &[Option<LValue>]) -> Result<Value> {
        let s = |i: usize| args.get(i).map(Value::as_str).with_context(|| format!("{} argument {}", func.name(), i + 1));
        let n = |i: usize| args.get(i).map_or(0, Value::as_int);
        let out = |i: usize| refs.get(i).cloned().flatten().with_context(|| format!("{} argument {} must be a variable", func.name(), i + 1));
        Ok(match func {
            Func::GetCinemaProp | Func::SetCinemaProp => {
                let clip = s(1)?;
                let Some((cinema,_)) = self.m.objects.get_mut(&s(0)?).and_then(|o| o.cinema.as_mut()) else { return Ok(Value::Str(String::new())) };
                let Some(index) = cinema.tracks.iter().position(|t| t.name == clip) else { return Ok(Value::Str(String::new())) };
                let property = n(2);
                if func == Func::GetCinemaProp {
                    cinema.get(index,property)?
                } else {
                    let value = args.get(3).context("SetCinemaProp requires a value")?;
                    let track = &mut cinema.tracks[index];
                    track.set(property,value)?;
                    if property == 65 && matches!(track.kind, crate::lcm::TrackKind::Image(_)) {
                        self.host.image_size(&value.as_str());
                    }
                    Value::Str(String::new())
                }
            }
            Func::GetProp => self.get_prop(&s(0)?, n(1))?,
            Func::SetProp => {
                let value = args.get(2).cloned().context("SetProp value")?;
                self.set_prop(&s(0)?, n(1), value)?;
                Value::Flag(true)
            }
            Func::Exists => Value::Flag(self.m.objects.contains_key(&s(0)?)),
            Func::VarExists | Func::GetVarType => {
                // The argument is a variable name string (chart use:
                // `VarExists("メッセージスクロールバー")`) or a variable.
                let name = match refs.first().cloned().flatten() {
                    Some(r) if !matches!(args.first(), Some(Value::Str(s)) if !s.is_empty()) => r.name,
                    _ => s(0)?,
                };
                let level = self.m.level();
                let found = self.m.vars.find(&name, level);
                if func == Func::VarExists {
                    Value::Flag(found.is_some())
                } else {
                    Value::Int(found.map_or(0, |i| self.m.vars.get(i).ty.code()))
                }
            }
            // Two-argument GetVisible / three-argument SetVisible address a
            // menu item by name or index (chart use on the choice menu).
            Func::GetVisible if args.len() >= 2 => {
                let o = self.m.objects.get(&s(0)?);
                let item = o.and_then(|o| item_name(o, &args[1]));
                Value::Flag(o.is_some_and(|o| item.as_ref().is_some_and(|i| !o.hidden.contains(i))))
            }
            Func::GetVisible => Value::Flag(self.m.objects.get(&s(0)?).is_some_and(|o| o.flag(p::VISIBLE, true))),
            Func::SetVisible if args.len() >= 3 => {
                let flag = args[2].truthy();
                if let Some(o) = self.m.objects.get_mut(&s(0)?) {
                    if let Some(item) = item_name(o, &args[1]) {
                        if flag {
                            o.hidden.remove(&item);
                        } else {
                            o.hidden.insert(item);
                        }
                    }
                }
                Value::Flag(true)
            }
            Func::SetVisible => {
                self.set_prop(&s(0)?, i32::from(p::VISIBLE), Value::Flag(args.get(1).is_some_and(Value::truthy)))?;
                Value::Flag(true)
            }
            Func::GetGroupIndex => {
                let o = self.m.objects.get(&s(0)?);
                let group = o.and_then(|o| {
                    let item = item_name(o, &args[1])?;
                    o.menu.as_ref()?.buttons.iter().find(|b| b.name == item).map(|b| b.group)
                });
                Value::Int(group.unwrap_or(0))
            }
            Func::GetArraySize => Value::Int(match args.first() {
                Some(Value::Array(a)) => a.len() as i32,
                Some(Value::Str(s)) if s.is_empty() => 0,
                Some(_) => 1,
                None => 0,
            }),
            Func::ArrayToString => {
                let sep = args.get(1).map_or_else(|| "\r\n".to_owned(), Value::as_str);
                Value::Str(args.first().map(Value::as_array).unwrap_or_default().iter().map(Value::as_str).collect::<Vec<_>>().join(&sep))
            }
            Func::IndexOfStr => {
                let needle = s(1)?;
                Value::Int(args.first().map(Value::as_array).unwrap_or_default().iter().position(|v| v.as_str() == needle).map_or(-1, |i| i as i32))
            }
            Func::StringToArray => {
                // StringToArray(text, array [, separator]); default lines.
                let text = s(0)?;
                let sep = args.get(2).map(Value::as_str).filter(|s| !s.is_empty()).unwrap_or_else(|| "\r\n".into());
                let parts: Vec<Value> = if text.is_empty() { Vec::new() } else { text.split(sep.as_str()).map(|x| Value::Str(x.to_owned())).collect() };
                let count = parts.len() as i32;
                self.m.write_var(&out(1)?, Value::Array(parts))?;
                Value::Int(count)
            }
            Func::SetArray => {
                let size = usize::try_from(n(1)).unwrap_or(0).min(1 << 16);
                let target = out(0)?;
                let level = self.m.level();
                let fill = if target.name.starts_with('@') {
                    Value::Str(String::new())
                } else {
                    self.m.vars.find(&target.name, level).map_or(Value::Str(String::new()), |i| self.m.vars.get(i).ty.default_value())
                };
                self.m.write_var(&target, Value::Array(vec![fill; size]))?;
                Value::Int(size as i32)
            }
            Func::FillMem => {
                // FillMem(array, value): every element; a scalar takes the value.
                let target = out(0)?;
                let value = args.get(1).cloned().unwrap_or(Value::Int(0));
                let filled = match args.first() {
                    Some(Value::Array(a)) if !a.is_empty() => Value::Array(vec![value; a.len()]),
                    _ => value,
                };
                self.m.write_var(&target, filled)?;
                Value::Flag(true)
            }
            Func::CopyMem | Func::CopyArray => {
                let value = args.get(1).cloned().unwrap_or(Value::Str(String::new()));
                self.m.write_var(&out(0)?, value)?;
                Value::Flag(true)
            }
            Func::AddArray => {
                let mut a = args.first().map(Value::as_array).unwrap_or_default();
                match args.get(1) {
                    Some(Value::Array(more)) => a.extend(more.iter().cloned()),
                    Some(v) => a.push(v.clone()),
                    None => {}
                }
                let count = a.len() as i32;
                self.m.write_var(&out(0)?, Value::Array(a))?;
                Value::Int(count)
            }
            Func::InsertArray => {
                let mut a = args.first().map(Value::as_array).unwrap_or_default();
                let at = usize::try_from(n(1)).unwrap_or(0).min(a.len());
                a.insert(at, args.get(2).cloned().unwrap_or(Value::Str(String::new())));
                self.m.write_var(&out(0)?, Value::Array(a))?;
                Value::Flag(true)
            }
            Func::DeleteArray => {
                let mut a = args.first().map(Value::as_array).unwrap_or_default();
                let at = usize::try_from(n(1)).unwrap_or(0).min(a.len());
                let count = usize::try_from(args.get(2).map_or(1, Value::as_int)).unwrap_or(0).min(a.len() - at);
                a.drain(at..at + count);
                self.m.write_var(&out(0)?, Value::Array(a))?;
                Value::Flag(true)
            }
            Func::TrimArray => {
                let mut a = args.first().map(Value::as_array).unwrap_or_default();
                a.retain(|v| !v.as_str().is_empty());
                self.m.write_var(&out(0)?, Value::Array(a))?;
                Value::Flag(true)
            }
            Func::AssignTemp => {
                let target = self.m.parse_target(&s(0)?)?;
                let ok = !target.name.eq_ignore_ascii_case("@temp") && self.m.read_var(&target.name).is_ok();
                if ok { self.m.temp_target = Some(target); }
                Value::Flag(ok)
            }
            Func::PushVar => {
                ensure!(self.m.var_stack.len() < MAX_FRAMES, "variable stack limit");
                let mut group = Vec::new();
                for arg in args {
                    let target = self.m.parse_target(&arg.as_str())?;
                    let value = value::element(&self.m.read_var(&target.name)?, &target.index);
                    group.push((target, value));
                }
                self.m.var_stack.push(group);
                Value::Flag(true)
            }
            Func::PopVar => {
                let Some(group) = self.m.var_stack.last().cloned() else { return Ok(Value::Flag(false)) };
                for (target, value) in group { self.m.write_var(&target, value)?; }
                self.m.var_stack.pop();
                Value::Flag(true)
            }
            Func::ListSaveCaption => {
                let (names, numbers) = (out(0)?, out(1)?);
                let slots = self.host.list_slots()?;
                let mut captions = Vec::new();
                for &slot in &slots { captions.push(Value::Str(self.save_caption(slot)?)); }
                let count = slots.len();
                self.m.write_var(&names, Value::Array(captions))?;
                self.m.write_var(&numbers, Value::Array(slots.into_iter().map(Value::Int).collect()))?;
                Value::Int(count as i32)
            }
            Func::GetDisplayMode => {
                let Some(mode) = usize::try_from(n(0)).ok().and_then(|i| self.m.display_modes.get(i)) else {
                    return Ok(Value::Flag(false));
                };
                let values = [mode.width,mode.height,mode.bpp,mode.frequency];
                for (i,v) in values.into_iter().enumerate() { self.m.write_var(&out(1+i)?,Value::Int(v as i32))?; }
                Value::Flag(true)
            }
            Func::DeleteStack => {
                // 0x18f1xx, function case -99: remove a suspended return
                // entry and rebase the owner level of every later local.
                let Some(i) = usize::try_from(n(0)).ok().filter(|i| *i < self.m.frames.len().saturating_sub(1)) else {
                    return Ok(Value::Flag(false));
                };
                let removed = self.m.frames.remove(i);
                self.m.vars.remove_level(removed.level);
                let successor = &mut self.m.frames[i];
                successor.saved_params = removed.saved_params;
                successor.saved_sender = removed.saved_sender;
                successor.result = removed.result;
                for f in &mut self.m.frames[i..] { f.level -= 1; }
                Value::Flag(true)
            }
            Func::CreateObject => {
                let Some(&(_,kind)) = COMPONENT_TYPES.iter().find(|(id,_)| *id == n(0)) else { return Ok(Value::Flag(false)) };
                let mut props = BTreeMap::from([(p::NAME, Value::Str(s(1)?))]);
                if let Some(parent) = args.get(2) { props.insert(p::PARENT,parent.clone()); }
                self.create_values(kind,props)?;
                Value::Flag(true)
            }
            Func::DeleteObject => {
                let name = s(0)?;
                let present = self.m.objects.contains_key(&name);
                self.m.delete(&name);
                Value::Flag(present)
            }
            Func::IndexOfMenu | Func::GetItem => {
                let menu = self.m.objects.get(&s(0)?).and_then(|o| o.menu.as_ref());
                if func == Func::GetItem {
                    Value::Str(menu.and_then(|m| m.buttons.get(usize::try_from(n(1)).ok()?)).map(|b| b.name.clone()).unwrap_or_default())
                } else {
                    let item = s(1)?;
                    Value::Int(menu.and_then(|m| m.buttons.iter().position(|b| b.name == item)).map_or(-1, |i| i as i32))
                }
            }
            Func::ListCompo => {
                let parent = args.get(2).map(Value::as_str);
                let list = self.m.list_components(n(1), parent.as_deref(), args.get(3).is_some_and(Value::truthy));
                let names: Vec<Value> = list.into_iter().map(Value::Str).collect();
                let count = names.len() as i32;
                self.m.write_var(&out(0)?, Value::Array(names))?;
                Value::Int(count)
            }
            Func::InPrimary => {
                let name = s(0)?;
                Value::Flag(self.m.objects.get(&name).is_some_and(|o| !self.m.in_cabinet(o) && self.m.root_screen(o) == Some(self.m.primary)))
            }
            Func::InCabinet => Value::Flag(self.m.objects.get(&s(0)?).is_some_and(|o| self.m.in_cabinet(o))),
            Func::ToScreenX | Func::ToScreenY | Func::ToClientX | Func::ToClientY => {
                let name = s(0)?;
                let Some(o) = self.m.objects.get(&name) else { return Ok(Value::Int(n(1))) };
                let [x, y] = self.m.screen_pos(o);
                let base = if matches!(func, Func::ToScreenX | Func::ToClientX) { x } else { y };
                Value::Int(if matches!(func, Func::ToScreenX | Func::ToScreenY) { n(1) + base } else { n(1) - base })
            }
            Func::Calc => expr::calc_text(&s(0)?, self)?,
            Func::LoadTextFile => {
                let path = s(1)?;
                let text = self.guest_text(&path)?.with_context(|| format!("LoadTextFile: '{path}' not found"))?;
                let lines: Vec<Value> = text.lines().map(|l| Value::Str(l.to_owned())).collect();
                let count = lines.len() as i32;
                self.m.write_var(&out(0)?, Value::Array(lines))?;
                Value::Int(count)
            }
            Func::OpenUrl | Func::Alert | Func::SelectOpenFile | Func::SelectSaveFile | Func::SelectDirectory => {
                use crate::host_action::{Action,Reply};
                use crysirror_core::service::DesktopDialogKind;
                let action=match func {
                    Func::OpenUrl=>Action::OpenUrl(s(0)?),Func::Alert=>Action::Alert(s(0)?),
                    _=>{
                        out(0)?;
                        let kind=match func{
                            Func::SelectOpenFile=>DesktopDialogKind::OpenFile,
                            Func::SelectSaveFile=>DesktopDialogKind::SaveFile,_=>DesktopDialogKind::Folder,
                        };
                        Action::Choose{kind,mask:args.get(1).map(Value::as_str).unwrap_or_default()}
                    }
                };
                match self.host.host_action(action)?.ok_or(AwaitHost)?{
                    Reply::Closed=>if func==Func::OpenUrl {Value::Int(0)}else{Value::Flag(true)},
                    Reply::Selected(Some(path))=>{self.m.write_var(&out(0)?,Value::Str(path))?;Value::Flag(true)}
                    Reply::Selected(None)=>Value::Flag(false),
                    Reply::Button(_)|Reply::InputMethod(_)=>bail!("unexpected file chooser response"),
                }
            }
            Func::GetImeOpened|Func::SetImeOpened=>{
                let name=s(0)?;
                let Some(o)=self.m.objects.get(&name) else{return Ok(Value::Flag(false))};
                let open=(func==Func::SetImeOpened).then(||args.get(1).is_some_and(Value::truthy));
                // The v117 base getter is false and setter is empty. Only Edit
                // overrides slots +680/+684; Memo inherits both base methods.
                let observed=if o.kind==Kind::EditNew{
                    match self.host.host_action(crate::host_action::Action::InputMethod(open))?.ok_or(AwaitHost)?{
                        crate::host_action::Reply::InputMethod(observed)=>observed,
                        _=>bail!("unexpected input method response"),
                    }
                }else{false};
                Value::Flag(open.map_or(observed,|requested|requested==observed))
            }
            Func::SetWallPaper=>{
                use crysirror_core::service::WallpaperPlacement::*;
                let placement=match n(1){0=>Center,1=>Tile,2=>Stretch,_=>return Ok(Value::Flag(false))};
                let path=s(0)?;
                if path.contains(':'){self.prepare_guest_image(&path)?;}
                Value::Flag(self.host.set_wallpaper(&path,self.m.primary,self.m.screen.map(|v|v as u32),placement)?.ok_or(AwaitHost)?)
            }
            Func::ExtractFile => {
                let paths: Vec<_> = args.first().context("ExtractFile source")?.as_array().iter().map(Value::as_str).collect();
                let confirm = args.get(1).is_none_or(Value::truthy);
                let dir = args.get(2).map(Value::as_str);
                Value::Flag(self.host.extract(&paths, confirm, dir.as_deref())?.ok_or(AwaitHost)?)
            }
            Func::SaveScreen => {
                use crate::guest_file::File;
                let path = s(0)?;
                let filename = path.rsplit(':').next().unwrap_or("");
                if !filename.to_ascii_lowercase().ends_with(".gal") || filename.contains(['/', '\\']) {
                    return Ok(Value::Flag(false));
                }
                let mut size = self.m.screen;
                for (axis, value) in size.iter_mut().enumerate() {
                    let requested = n(axis + 1);
                    if requested != 0 { *value = requested; }
                }
                if size.iter().any(|v| *v <= 0 || *v > 8192) || i64::from(size[0]) * i64::from(size[1]) > 16 * 1024 * 1024 {
                    return Ok(Value::Flag(false));
                }
                let file = if path.contains(':') {
                    let Some(file) = File::parse(&path) else { return Ok(Value::Flag(false)); };
                    file
                } else {
                    let Some(name) = crate::guest_file::export_name(&path) else { return Ok(Value::Flag(false)); };
                    if n(4) == 1 { File::TemporaryExport(name) } else { File::Saved(name) }
                };
                let screen = self.m.primary ^ u8::from(args.get(3).is_some_and(Value::truthy));
                let bytes = self.host.capture_screen(screen, size.map(|v| v as u32))?.ok_or(AwaitHost)?;
                self.put_guest_file(file, bytes)?;
                Value::Flag(true)
            }
            Func::CopyFile => {
                let src=s(0)?;let dest=s(1)?;
                if crate::guest_file::File::parse(&src).is_none(){return Ok(Value::Flag(false));}
                let Some(dest)=crate::guest_file::File::parse(&dest)else{return Ok(Value::Flag(false))};
                let Some(bytes)=self.guest_bytes(&src)?else{return Ok(Value::Flag(false))};
                self.put_guest_file(dest,bytes)?;
                Value::Flag(true)
            }
            Func::FileExists => {
                let path = s(0)?;
                Value::Flag(if path.contains(':'){self.guest_bytes(&path)?.is_some()}else{self.exported_bytes(&path)?.is_some() || (!path.is_empty() && self.host.exists(&path))})
            }
            Func::GetHistoryCount => Value::Int(self.m.history_count(&s(0)?)),
            Func::GetHistoryMaxCount => Value::Int(self.m.histories.get(&s(0)?).map_or(0,|h|h.max_pages)),
            Func::SetHistoryMaxCount => {
                let key = s(0)?;
                if let Some(h) = self.m.histories.get_mut(&key) { h.max_pages = n(1); }
                Value::Flag(true)
            }
            // Menu item states (chart use: `SetEnabled(menu, item, flag)`,
            // `GetSelected(@Sender, "オート")`). An absent menu is silent,
            // like SetProp on an absent object.
            Func::SetEnabled | Func::SetSelected | Func::SetCheck => {
                let (menu, flag) = (s(0)?, args.get(2).is_some_and(Value::truthy));
                if let Some(o) = self.m.objects.get_mut(&menu) {
                    let item = item_name(o, args.get(1).context("menu item")?).unwrap_or_default();
                    let state = o.items.entry(item).or_insert((true, false, false));
                    match func {
                        Func::SetEnabled => state.0 = flag,
                        Func::SetSelected => state.1 = flag,
                        _ => state.2 = flag,
                    }
                }
                Value::Flag(true)
            }
            Func::GetEnabled | Func::GetSelected | Func::GetCheck => {
                let menu = s(0)?;
                let state = self
                    .m
                    .objects
                    .get(&menu)
                    .and_then(|o| item_name(o, args.get(1)?).and_then(|i| o.items.get(&i)))
                    .copied()
                    .unwrap_or((true, false, false));
                Value::Flag(match func {
                    Func::GetEnabled => state.0,
                    Func::GetSelected => state.1,
                    _ => state.2,
                })
            }
            Func::GetSaveCaption => Value::Str(self.save_caption(n(0))?),
            f if crate::db::handles(f) => {
                let path_text = if f == Func::DBLoadTsvFile {
                    let path = s(0)?;
                    Some(self.guest_text(&path)?.with_context(|| format!("DBLoadTsvFile: '{path}' not found"))?)
                } else {
                    None
                };
                let (value, outputs) = self.m.db.call(f, args, path_text)?;
                for (i, v) in outputs {
                    self.m.write_var(&out(i)?, v)?;
                }
                value
            }
            other => bail!("LiveMaker function {} is not implemented", other.name()),
        })
    }
    fn random(&mut self) -> f64 {
        let r = &mut self.m.random;
        *r ^= *r >> 12;
        *r ^= *r << 25;
        *r ^= *r >> 27;
        (r.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Parse every `*.lsb` page.
pub fn load_pages(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> Result<BTreeMap<String, Arc<Script>>> {
    let mut pages = BTreeMap::new();
    for (name, bytes) in files {
        let script = Script::parse(&bytes).with_context(|| format!("LiveMaker page {name}"))?;
        pages.insert(page_key(&name), Arc::new(script));
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Host { files: BTreeMap<String, Vec<u8>>, sizes:BTreeMap<String,[i32;2]>, modal_polls:usize, captures:Vec<(u8,[u32;2])>, ime:bool }
    impl Platform for Host {
        fn capture_screen(&mut self, screen:u8, size:[u32;2])->Result<Option<Arc<[u8]>>>{
            self.captures.push((screen,size));
            let mut pixels = vec![255;size[0] as usize * size[1] as usize * 4];
            pixels[1]=screen;
            Ok(Some(crysirror_formats_arc::livemaker::encode_gal(size,&pixels)?.into()))
        }
        fn host_action(&mut self,action:crate::host_action::Action)->Result<Option<crate::host_action::Reply>>{
            if let crate::host_action::Action::InputMethod(open)=action{
                if let Some(set)=open {self.ime=set;}
                return Ok(Some(crate::host_action::Reply::InputMethod(self.ime)));
            }
            ensure!(action==crate::host_action::Action::Alert("hello".into()),"test alert");
            self.modal_polls+=1;
            Ok((self.modal_polls>=3).then_some(crate::host_action::Reply::Closed))
        }
        fn image_size(&mut self, path: &str) -> Option<[i32; 2]> { self.sizes.get(path).copied() }
        fn sound_frame(&mut self, _: &str) -> Result<u64> { Ok(44100) }
        fn sound_playing(&mut self, _: &str) -> bool { true }
        fn read_text(&mut self, _: &str) -> Result<Option<String>> { Ok(None) }
        fn read_bytes(&mut self, _: &str) -> Result<Option<Vec<u8>>> { Ok(None) }
        fn remove_save(&mut self, n:&str)->Result<()>{self.files.remove(n); Ok(())}
        fn write_save(&mut self, n: &str, data: &[u8]) -> Result<()> {
            self.files.insert(n.into(), data.to_vec());
            Ok(())
        }
        fn movie(&mut self, _: &str) -> Option<(bool, Option<[i32; 2]>)> { None }
        fn text_width(&mut self, size: i32, s: &str) -> i32 { s.chars().count() as i32 * size }
        fn list_slots(&mut self) -> Result<Vec<i32>> { Ok(vec![1]) }
        fn read_save(&mut self, n: &str) -> Result<Option<Vec<u8>>> { Ok(self.files.get(n).cloned()) }
        fn exists(&mut self, _: &str) -> bool { false }
    }
    fn machine() -> Result<Machine> {
        let chart = Script { version: 117, flags: 0, component_props: vec![], commands: vec![] };
        Machine::new(BTreeMap::from([("test.lsb".into(), Arc::new(chart))]), "test.lsb", [960, 540])
    }
    fn insert(m: &mut Machine, kind: Kind, name: &str, parent: Parent) -> u32 {
        let serial = m.next_serial;
        m.next_serial += 1;
        m.objects.insert(name.into(), Object::new(kind, name.into(), serial, parent, BTreeMap::new()));
        serial
    }
    #[test]
    fn screen_positions_follow_native_bounds() -> Result<()> {
        let mut m = machine()?;
        let set = |m: &mut Machine, name: &str, props: &[(u8, Value)]| {
            let o = m.objects.get_mut(name).unwrap();
            for (k, v) in props { o.props.insert(*k, v.clone()); }
        };
        // A box at (10, 20) with PLUS (3, 4) and OFFSET (1, 2): its box is
        // LEFT − OFFSET + PLUS, and a child is placed from that box.
        let parent = insert(&mut m, Kind::BoxNew, "frame", Parent::Screen(0));
        set(&mut m, "frame", &[(p::LEFT, Value::Int(10)), (p::TOP, Value::Int(20)), (p::PLUSX, Value::Int(3)), (p::PLUSY, Value::Int(4)),
            (p::OFFSETX, Value::Int(1)), (p::OFFSETY, Value::Int(2)), (p::WIDTH, Value::Int(100)), (p::HEIGHT, Value::Int(80))]);
        assert_eq!(m.screen_pos(&m.objects["frame"]), [12, 22]);
        insert(&mut m, Kind::BoxNew, "inner", Parent::Object(parent));
        set(&mut m, "inner", &[(p::LEFT, Value::Int(5)), (p::TOP, Value::Int(6))]);
        assert_eq!(m.screen_pos(&m.objects["inner"]), [17, 28]);
        // A picture at zoom 1.5 (ZOOMX = 384) with POSZOOMED: LEFT 11 →
        // 384·11/256 = 16 for the box, Round(11·1.5) = 16 (ties to even)
        // for the drawing anchor; OFFSET 3 → 384·3/256 = 4, flipped
        // WIDTH − 1 − 4 with WIDTH = Round(40·1.5) = 60.
        insert(&mut m, Kind::ImgNew, "pic", Parent::Screen(0));
        m.objects.get_mut("pic").unwrap().image_size = Some([40, 20]);
        set(&mut m, "pic", &[(p::LEFT, Value::Int(11)), (p::TOP, Value::Int(5)), (p::FLOATZOOMX, Value::Float(1.5)), (p::FLOATZOOMY, Value::Float(1.5)),
            (p::POSZOOMED, Value::Flag(true)), (p::OFFSETX, Value::Int(3))]);
        assert_eq!(m.objects["pic"].zoom256(), [384, 384]);
        assert_eq!(m.screen_pos(&m.objects["pic"])[0], 16 - 4);
        assert_eq!(m.origin(&m.objects["pic"]), (16, 8));
        set(&mut m, "pic", &[(p::FLIPH, Value::Flag(true))]);
        assert_eq!(m.screen_pos(&m.objects["pic"])[0], 16 - (60 - 1 - 4));
        // POSZOOMED inside a pictured parent of the same integer zoom sits
        // on the parent's picture grid: s = Trunc(40/60·2^16) = 43690,
        // ((LEFT − OFFSET)·2^16)/s rounded, plus the parent's box.
        let pic = m.objects["pic"].serial;
        set(&mut m, "pic", &[(p::FLIPH, Value::Flag(false))]);
        insert(&mut m, Kind::ImgNew, "child", Parent::Object(pic));
        m.objects.get_mut("child").unwrap().image_size = Some([4, 4]);
        set(&mut m, "child", &[(p::LEFT, Value::Int(7)), (p::FLOATZOOMX, Value::Float(1.5)), (p::POSZOOMED, Value::Flag(true))]);
        let v = 7i64 << 16;
        let q = (v / 43690 + i64::from(v % 43690 > 0x7FFF)) as i32;
        assert_eq!(m.screen_pos(&m.objects["child"])[0], m.screen_pos(&m.objects["pic"])[0] + q);
        Ok(())
    }

    #[test]
    fn atlas_caption_wraps_sheet_rows_and_aligns_text_rows() -> Result<()> {
        let mut m = machine()?;
        let mut host = Host::default();
        let mut cx = Ctx {m:&mut m, host:&mut host};
        let props = BTreeMap::from([
            (p::NAME, Value::Str("digits".into())),
            (p::MAPTEXT, Value::Str("012345".into())),
            (p::TEXT, Value::Str("03?2\\n5".into())),
            (p::GLYPHWIDTH,Value::Int(8)), (p::GLYPHHEIGHT,Value::Int(12)),
            (p::LINESPACE,Value::Int(2)), (p::HALIGN,Value::Int(2)),
        ]);
        cx.create_values(Kind::CgCaption,props)?;
        let o = &cx.m.objects["digits"];
        assert_eq!([o.width(),o.height()],[32,26]);
        assert_eq!(crate::cgcaption::cells(o,[24,24]), [
            ([0,0],[0,0,8,12]),([8,0],[0,12,8,12]),([24,0],[16,0,8,12]),([24,14],[16,12,8,12])
        ]);
        cx.set_prop("digits",i32::from(p::TEXT),Value::Str("1".into()))?;
        assert_eq!(cx.m.objects["digits"].width(),8);
        Ok(())
    }

    #[test]
    fn delete_stack_restores_the_remaining_callers_parameters() -> Result<()> {
        let mut m = machine()?;
        m.push_frame("test.lsb",0,vec!["middle".into()],None,false)?;
        m.push_frame("test.lsb",0,vec!["inner".into()],None,false)?;
        let mut host = Host::default();
        let mut cx = Ctx {m:&mut m,host:&mut host};
        assert_eq!(cx.call(Func::DeleteStack,&[Value::Int(2)],&[])?,Value::Flag(false));
        assert_eq!(cx.call(Func::DeleteStack,&[Value::Int(1)],&[])?,Value::Flag(true));
        assert_eq!(cx.m.frames.len(),2);
        assert_eq!(cx.m.frames[1].level,2);
        assert_eq!(cx.m.params,["inner"]);
        cx.m.pop_frame()?;
        assert!(cx.m.params.is_empty());
        Ok(())
    }

    #[test]
    fn memo_uses_shared_editor_and_preserves_native_newlines_in_callback() -> Result<()> {
        use crysirror_core::{service::HostServices,state::ClientId};
        use crysirror_runtime::{AdapterRegistry,Project,Runtime};
        use serde_json::json;
        let dir = tempfile::tempdir()?;
        let project: Project = serde_json::from_value(json!({
            "schema":2,"name":"livemaker-editor","content_revision":"1","canvas":[160,80],"assets":"assets",
            "clients":[{"name":"one","adapter":"crysirror-script-v1","game":"fixture","program":[{"op":"halt"}]}]
        }))?;
        let mut runtime = Runtime::with_asset_root(project,dir.path(),&dir.path().join("state"),AdapterRegistry::default())?;
        let mut actions=crate::host_action::Actions::default();
        let alert=crate::host_action::Action::Alert("確認".into());
        assert!(actions.poll(&mut runtime.host,ClientId(1),"default",alert.clone())?.is_none());
        runtime.tick(16,crysirror_core::service::InputFrame{buttons_pressed:crysirror_core::service::buttons::ENTER,..Default::default()})?;
        assert!(matches!(actions.poll(&mut runtime.host,ClientId(1),"default",alert)?,Some(crate::host_action::Reply::Closed)));
        let mut m=machine()?;
        let mut host=Host::default();
        let mut cx=Ctx{m:&mut m,host:&mut host};
        cx.create_values(Kind::MemoNew,BTreeMap::from([
            (p::NAME,Value::Str("editor".into())),(p::TEXT,Value::Str("名前".into())),
            (p::WIDTH,Value::Int(150)),(p::HEIGHT,Value::Int(60)),(p::ONNOTIFY,Value::Str("typed".into()))
        ]))?;
        m.write_system(&LValue::var("@ActiveCompo"),Value::Str("editor".into()))?;
        let mut editors=crate::editors::Editors::default();
        let client=ClientId(1);
        editors.publish(&mut runtime.host,client,&m,"default")?;
        runtime.host.submit_engine(client,1,&serde_json::to_vec(&json!({"ui":[{"op":"insert_text","text":"１\n次"}]}))?)?;
        let mut input=Input::default(); input.keys_clicked[13]=true;
        editors.read(&mut runtime.host,client,&mut m,&input)?;
        assert_eq!(m.objects["editor"].str(p::TEXT),"名前１\r\n次");
        let ev=m.events.pop_front().unwrap();
        assert_eq!(ev.params,["13","名前１\r\n次"]);
        Ctx{m:&mut m,host:&mut host}.set_prop("editor",i32::from(p::READONLY),Value::Flag(true))?;
        editors.publish(&mut runtime.host,client,&m,"default")?;
        assert!(runtime.host.submit_engine(client,1,&serde_json::to_vec(&json!({"ui":[{"op":"insert_text","text":"X"}]}))?).is_err());
        editors.read(&mut runtime.host,client,&mut m,&Input::default())?;
        assert_eq!(m.objects["editor"].str(p::TEXT),"名前１\r\n次");
        Ok(())
    }

    #[test]
    fn pointer_capture_uses_original_button_for_release_and_masks_are_per_button() -> Result<()> {
        let mut m=machine()?;
        let mut host=Host::default();
        let mut cx=Ctx{m:&mut m,host:&mut host};
        for (name,x) in [("a",0),("b",20)] {
            cx.create_values(Kind::Button,BTreeMap::from([
                (p::NAME,Value::Str(name.into())),(p::LEFT,Value::Int(x)),(p::WIDTH,Value::Int(20)),(p::HEIGHT,Value::Int(20)),
                (p::GROUPINDEX,Value::Int(1)), (p::ONNOTIFY,Value::Str("click".into())),
                (p::ONLBTNDOWN,Value::Str("down".into())),(p::ONLBTNUP,Value::Str("up".into())),
                (p::ONRBTNDOWN,Value::Str("right".into()))
            ]))?;
        }
        cx.m.input=Input{pointer:[1,1],left_click:true,left_down:true,..Input::default()};
        cx.mouse_events();
        cx.m.input=Input{pointer:[21,1],left_released:true,..Input::default()};
        cx.mouse_events();
        let events:Vec<_>=cx.m.events.drain(..).map(|e|(e.sender,e.handler)).collect();
        assert_eq!(events,[("a".into(),"down".into()),("a".into(),"up".into())]);
        cx.set_prop("b",i32::from(p::IGNOREMOUSE),Value::Int(4))?;
        cx.m.input=Input{pointer:[21,1],left_click:true,left_released:true,right_click:true,..Input::default()};
        cx.mouse_events();
        assert!(cx.m.objects["b"].flag(p::SELECTED,false));
        assert!(!cx.m.events.iter().any(|e|e.handler=="right"));
        cx.set_prop("a",i32::from(p::SELECTED),Value::Flag(true))?;
        assert!(!cx.m.objects["b"].flag(p::SELECTED,false));
        Ok(())
    }

    #[test]
    fn message_notifications_commit_read_state_only_at_end_and_clear_persistently() -> Result<()> {
        let mut m=machine()?;
        let mut host=Host::default();
        let id=insert(&mut m,Kind::MesNew,"msg",Parent::Screen(0));
        let key=ReadPage{chart:"test.lsb".into(),command:42,page:0};
        let o=m.objects.get_mut("msg").unwrap();
        o.props.insert(p::ONPLAYING,Value::Str("printing".into()));
        o.mes=Some(Mes{pages:vec![vec![Item::Char('日'),Item::Image("i.gal".into()),Item::Event(vec!["pause".into()]),Item::Char('月')]],
            read_keys:vec![Some(key.clone())],playing:true,..Default::default()});
        let mut cx=Ctx{m:&mut m,host:&mut host};
        cx.update_box("msg",16);
        assert_eq!(cx.m.events.pop_front().unwrap().params,["日*"]);
        assert!(cx.m.read_pages.is_empty());
        assert_eq!(cx.m.history_count(""), 0);
        cx.update_box("msg",16);
        assert_eq!(cx.m.events.pop_front().unwrap().params,["月"]);
        assert!(cx.m.read_pages.contains(&key));
        assert_eq!(cx.m.history_count(""), 1);
        cx.m.write_status_file(cx.host)?;
        let status=|host:&Host|->Result<crate::native_save::Status>{
            let entries=crate::native_save::read_file(&host.files["save.dat"])?;
            crate::native_save::read_status(crate::native_save::entry(&entries,"STATUSSAVEDATA").context("status")?)
        };
        let saved=status(&host)?;
        assert_eq!(saved.marks.charts,vec![("test.lsb".to_string(),vec![(42,0)])]);
        assert_eq!((saved.marks.pending_command,saved.marks.pending_box.as_str()),(42,"msg"));
        let mut fresh=machine()?;
        fresh.load_native_status(&saved)?;
        assert!(fresh.read_pages.contains(&key));
        let mut cx=Ctx{m:&mut fresh,host:&mut host};
        cx.execute(&Command{kind:Kind::ClrRead,indent:0,mute:false,not_update:false,line_no:1,args:Args::None})?;
        cx.m.write_status_file(cx.host)?;
        assert!(status(&host)?.marks.charts.is_empty());
        assert!(m.find_by_serial(id).is_some());
        Ok(())
    }

    #[test]
    fn ime_dispatch_uses_edit_context_and_native_base_getter_for_memo()->Result<()>{
        let mut m=machine()?;
        let mut host=Host::default();
        let mut cx=Ctx{m:&mut m,host:&mut host};
        for (name,kind) in [("edit",Kind::EditNew),("memo",Kind::MemoNew)]{
            cx.create_values(kind,BTreeMap::from([(p::NAME,Value::Str(name.into()))]))?;
        }
        let get=|cx:&mut Ctx<'_>,name:&str|cx.call(Func::GetImeOpened,&[Value::Str(name.into())],&[]);
        let set=|cx:&mut Ctx<'_>,name:&str,value|cx.call(Func::SetImeOpened,&[Value::Str(name.into()),Value::Flag(value)],&[]);
        assert_eq!(get(&mut cx,"edit")?,Value::Flag(false));
        assert_eq!(set(&mut cx,"edit",true)?,Value::Flag(true));
        assert_eq!(get(&mut cx,"edit")?,Value::Flag(true));
        assert_eq!(get(&mut cx,"memo")?,Value::Flag(false));
        assert_eq!(set(&mut cx,"memo",true)?,Value::Flag(false));
        assert_eq!(set(&mut cx,"memo",false)?,Value::Flag(true));
        assert_eq!(set(&mut cx,"missing",false)?,Value::Flag(false));
        assert_eq!(set(&mut cx,"edit",false)?,Value::Flag(true));
        Ok(())
    }
    #[test]
    fn screen_capture_honors_page_size_filename_and_scope() -> Result<()> {
        let mut m=machine()?;
        let mut host=Host::default();
        m.screen=[3,2];m.primary=1;
        let mut cx=Ctx{m:&mut m,host:&mut host};
        let save=|ctx:&mut Ctx<'_>,path:&str,width:i32,height:i32,back:bool|{
            ctx.call(Func::SaveScreen,&[Value::Str(path.into()),Value::Int(width),Value::Int(height),Value::Flag(back)],&[])
        };
        assert_eq!(save(&mut cx,"mem:Shot.gal",0,1,true)?,Value::Flag(true));
        assert_eq!(save(&mut cx,"save:front.gal",2,0,false)?,Value::Flag(true));
        assert_eq!(save(&mut cx,"bad/sub.gal",1,1,false)?,Value::Flag(false));
        assert_eq!(save(&mut cx,"bad.jpg",1,1,false)?,Value::Flag(false));
        assert_eq!(save(&mut cx,"mem:Shot.gal",-2,1,false)?,Value::Flag(false));
        assert!(cx.guest_bytes("mem:shot.GAL")?.unwrap().starts_with(b"Gale105"));
        assert!(cx.guest_bytes("save:front.gal")?.unwrap().starts_with(b"Gale105"));
        assert_eq!(host.captures,vec![(0,[3,1]),(1,[2,2])]);
        Ok(())
    }

    #[test]
    fn command_resumes_after_modal_without_repeating_the_preceding_assignment()->Result<()>{
        use crate::lsb::{Op,OpeData,Param};
        let cmd=Command{kind:Kind::Calc,indent:0,mute:false,not_update:false,line_no:1,args:Args::Calc(Expr{entries:vec![
            OpeData{op:Op::Plus,name:"n".into(),func:None,operands:vec![Param::Var("n".into()),Param::Int(1)]},
            OpeData{op:Op::Func,name:"____ok".into(),func:Some(Func::Alert as u8),operands:vec![Param::Str("hello".into())]},
            OpeData{op:Op::Plus,name:"n".into(),func:None,operands:vec![Param::Var("n".into()),Param::Int(10)]}
        ]})};
        let chart=Script{version:117,flags:0,component_props:vec![],commands:vec![cmd]};
        let mut m=Machine::new(BTreeMap::from([("test.lsb".into(),Arc::new(chart))]),"test.lsb",[160,80])?;
        m.declare_status("n",Value::Int(0))?;
        let mut host=Host::default();
        for now in [0,16]{
            assert_eq!(m.step(now,Input::default(),10,&mut host)?,Yield::Frame);
            assert_eq!(m.read_var("n")?,Value::Int(1));
        }
        assert_eq!(m.step(32,Input::default(),10,&mut host)?,Yield::Halted);
        assert_eq!(m.read_var("n")?,Value::Int(11));
        assert_eq!(m.executed,1);
        Ok(())
    }

    #[test]
    fn memory_file_copies_overwrite_and_save_files_survive_a_new_machine() ->Result<()>{
        let mut m=machine()?;let mut host=Host::default();let mut cx=Ctx{m:&mut m,host:&mut host};
        let put=|cx:&mut Ctx<'_>,text:&str|cx.put_guest_file(crate::guest_file::File::parse("mem:test.txt").unwrap(),Arc::from(text.as_bytes()));
        let cp=|cx:&mut Ctx<'_>,a:&str,b:&str|cx.call(Func::CopyFile,&[Value::Str(a.into()),Value::Str(b.into())],&[]);
        put(&mut cx,"one")?;
        assert_eq!(cp(&mut cx,"Mem:Test.TXT","Save:Slot")?,Value::Flag(true));
        put(&mut cx,"two")?;
        cp(&mut cx,"mem:test.txt","save:slot")?;
        assert_eq!(cp(&mut cx,"mem:missing","save:slot")?,Value::Flag(false));
        assert_eq!(cp(&mut cx,"mem:test.txt","save:../status.json")?,Value::Flag(false));
        let mut fresh=machine()?;let mut cx=Ctx{m:&mut fresh,host:&mut host};
        assert!(cx.guest_bytes("mem:test.txt")?.is_none());
        assert_eq!(cx.guest_text("SAVE:slot")?.as_deref(),Some("two"));
        assert_eq!(cp(&mut cx,"save:slot","mem:new.txt")?,Value::Flag(true));
        assert_eq!(cx.guest_text("mem:new.txt")?.as_deref(),Some("two"));
        Ok(())
    }

    #[test]
    fn native_constructor_exposes_source_extent_to_later_property_expressions() -> Result<()> {
        use crate::lsb::{Param,Op,OpeData};
        let mut m=machine()?;let mut host=Host::default();
        host.sizes.insert("edge.gal".into(),[4,13]);
        let mut cx=Ctx{m:&mut m,host:&mut host};
        let literal=|v|Expr{entries:vec![OpeData{op:Op::None,name:"____arg".into(),func:None,operands:vec![v]}]};
        let get=|id|Expr{entries:vec![OpeData{op:Op::Func,name:"____arg".into(),func:Some(Func::GetProp as u8),
            operands:vec![Param::Str("edge".into()),Param::Int(i32::from(id))]}]};
        cx.create(Kind::TileNew,&[(p::NAME,literal(Param::Str("edge".into()))),
            (p::SOURCE,literal(Param::Str("edge.gal".into()))),(p::LEFT,get(p::WIDTH)),
            (p::WIDTH,literal(Param::Int(160))),(p::HEIGHT,get(p::ORIGHEIGHT))])?;
        let edge=&cx.m.objects["edge"];
        assert_eq!((edge.width(),edge.height(),edge.int(p::LEFT,-1)),(160,13,160));
        Ok(())
    }

    #[test]
    fn slider_drag_keeps_its_grab_offset_and_releases_outside() -> Result<()> {
        let mut m=machine()?;let mut host=Host::default();
        let mut cx=Ctx{m:&mut m,host:&mut host};
        cx.create_values(Kind::SliderNew,BTreeMap::from([
            (p::NAME,Value::Str("slider".into())),(p::MAX,Value::Int(100)),(p::ONHOLD,Value::Str("hold".into())),
            (p::ONRELEASE,Value::Str("release".into())),(p::ONNOTIFY,Value::Str("changed".into()))
        ]))?;
        let o=cx.m.objects.get_mut("slider").unwrap();
        o.image_size=Some([200,10]);o.range_sheets.thumb=[30,10];o.range_sheets.arrows=[30,10];
        assert_eq!((o.width(),o.height()),(120,10));
        cx.m.input=Input{pointer:[7,5],left_click:true,left_down:true,..Default::default()};
        cx.mouse_events();
        assert_eq!(cx.m.objects["slider"].range_value(),0);
        cx.m.input=Input{pointer:[57,5],left_down:true,..Default::default()};
        cx.mouse_events();
        assert_eq!(cx.m.objects["slider"].range_value(),50);
        let layers=cx.m.range_paints(&cx.m.objects["slider"]);
        assert!(layers.contains(&(p::SOURCE,[10,0,50,10],[0.5,0.,0.75,1.])));
        cx.m.input=Input{pointer:[200,30],left_released:true,..Default::default()};
        cx.mouse_events();
        assert_eq!(cx.m.objects["slider"].range_value(),100);
        let handlers:Vec<_>=cx.m.events.iter().map(|e|e.handler.as_str()).collect();
        assert_eq!(handlers,["hold","changed","changed","release"]);
        Ok(())
    }

    #[test]
    fn scrollbar_pages_and_arrow_repeat_use_the_native_delay() -> Result<()> {
        let mut m=machine()?;let mut host=Host::default();
        let mut cx=Ctx{m:&mut m,host:&mut host};
        cx.create_values(Kind::ScrollbarNew,BTreeMap::from([
            (p::NAME,Value::Str("bar".into())),(p::MAX,Value::Int(100)),(p::SMALLCHANGE,Value::Int(2)),
            (p::LARGECHANGE,Value::Int(15)),(p::ORIENTATION,Value::Flag(true))
        ]))?;
        let o=cx.m.objects.get_mut("bar").unwrap();
        o.image_size=Some([20,100]);o.range_sheets.thumb=[30,10];o.range_sheets.arrows=[60,5];
        assert_eq!((o.width(),o.height()),(10,110));
        cx.m.input=Input{pointer:[5,70],left_click:true,left_released:true,..Default::default()};
        cx.mouse_events();assert_eq!(cx.m.objects["bar"].range_value(),15);
        cx.m.input=Input{pointer:[5,109],left_click:true,left_down:true,..Default::default()};
        cx.mouse_events();assert_eq!(cx.m.objects["bar"].range_value(),17);
        cx.m.input.left_click=false;
        for (now,expected) in [(299,17),(300,19),(349,19),(350,21)]{
            cx.m.now=now;cx.mouse_events();assert_eq!(cx.m.objects["bar"].range_value(),expected);
        }
        Ok(())
    }

    #[test]
    fn formatted_history_snapshots_geometry_and_clips_a_pixel_range() -> Result<()> {
        let mut m = machine()?;
        let mut host = Host::default();
        insert(&mut m, Kind::MesNew, "source", Parent::Screen(0));
        let o = m.objects.get_mut("source").unwrap();
        o.props.insert(p::WIDTH, Value::Int(16));
        o.props.insert(p::HEIGHT, Value::Int(16));
        o.props.insert(p::FONTHEIGHT, Value::Int(8));
        let layout = crate::history::Layout::capture(o);
        let mut log = crate::history::Log::default();
        log.layout = layout.clone();
        m.delete("source");
        log.max_pages = 1;
        log.append("１２３４", &mut host);
        assert_eq!(log.count(), 16);
        let view = log.view(6, 6, false, &layout, &mut host).unwrap();
        assert_eq!(view.lines, [(-6,"１２".into()),(2,"３４".into())]);
        assert_eq!(view.height, 6);
        log.append("次", &mut host);
        assert_eq!(log.count(), 8);
        assert!(log.view(8, 1, false, &layout, &mut host).is_none());
        let mut raw = crate::history::Log::default();
        raw.max_pages=2;
        for page in ["一","二","三"] { raw.append(page,&mut host); }
        assert_eq!(raw.count(),2);
        let view=raw.view(-5,5,true,&layout,&mut host).unwrap();
        assert_eq!(view.lines,[(0,"二".into()),(8,"三".into())]);
        raw.clear();
        assert_eq!(raw.count(),0);
        Ok(())
    }

    #[test]
    fn title_cleanup_only_enumerates_the_requested_class() -> Result<()> {
        let mut m = machine()?;
        let root = insert(&mut m, Kind::BoxNew, "base", Parent::Screen(0));
        let child = insert(&mut m, Kind::BoxNew, "frame", Parent::Object(root));
        insert(&mut m, Kind::MesNew, "text", Parent::Object(child));
        insert(&mut m, Kind::Sound, "bgm", Parent::Screen(0));
        insert(&mut m, Kind::Cinema, "clip", Parent::Screen(1));
        assert_eq!(m.list_components(13, Some("base"), true), ["text"]);
        assert!(m.list_components(13, Some("base"), false).is_empty());
        assert_eq!(m.list_components(0, Some(""), false), ["base","bgm"]);
        for ty in [4,16,17] {
            for n in m.list_components(ty, None, false) { m.delete(&n); }
        }
        assert_eq!(m.list_components(0,None,false), ["base","frame","text"]);
        Ok(())
    }
    #[test]
    fn named_motion_completes_after_return_and_expires() -> Result<()> {
        let mut m = machine()?;
        let target = insert(&mut m, Kind::BoxNew, "filter", Parent::Screen(0));
        insert(&mut m, Kind::PropMotion, "fade", Parent::Screen(0));
        m.objects.get_mut("fade").unwrap().motions.push((target, Motion {
            prop: p::ALPHA, from: 255.0, to: 0.0, time: 200, elapsed: 0, kind: 0,
        }));
        let mut host = Host::default();
        assert_eq!(m.step(0,Input::default(),100,&mut host)?,Yield::Frame);
        assert!(m.frames.is_empty());
        m.step(100,Input::default(),100,&mut host)?;
        assert_eq!(m.objects["filter"].int(p::ALPHA,-1),128);
        m.step(200,Input::default(),100,&mut host)?;
        assert!(!m.objects.contains_key("fade"));
        assert_eq!(m.objects["filter"].int(p::ALPHA,-1),0);
        Ok(())
    }
    #[test]
    fn slot_restores_source_position_and_relative_wait_in_fresh_vm() -> Result<()> {
        let mut m = machine()?;
        let mut host = Host::default();
        for (name, rewind) in [("music", false), ("voice", true)] {
            insert(&mut m,Kind::Sound,name,Parent::Screen(0));
            let o = m.objects.get_mut(name).unwrap();
            o.props.extend([(p::SOURCE,Value::Str(format!("{name}.ogg"))),(p::PLAYING,Value::Flag(true)),
                (p::REWINDONLOAD,Value::Flag(rewind)),(p::MUTEONLOAD,Value::Flag(rewind))]);
        }
        m.now = 5000;
        m.frames[0].pending = Some(Pending::Time {until:5500,stop:true});
        Ctx {m:&mut m,host:&mut host}.game_save(1,"",0,"slot one".into())?;
        let mut fresh = machine()?;
        fresh.now = 30;
        Ctx {m:&mut fresh,host:&mut host}.game_load(1)?;
        assert!(matches!(fresh.frames[0].pending,Some(Pending::Time{until:530,stop:true})));
        assert!(fresh.sounds.iter().any(|s|matches!(s,Sound::Play{object,start_frame:44100,..} if object=="music")));
        assert!(fresh.sounds.iter().any(|s|matches!(s,Sound::Play{object,start_frame:0,volume:0,..} if object=="voice")));
        Ok(())
    }

    #[test]
    fn zoom_and_angle_are_views_of_the_float_properties() {
        assert_eq!(canonical(p::ZOOMX, Value::Int(512)), (p::FLOATZOOMX, Value::Float(2.0)));
        assert_eq!(canonical(p::ZOOMY, Value::Int(128)), (p::FLOATZOOMY, Value::Float(0.5)));
        let (k, v) = canonical(p::ANGLE, Value::Int(255));
        assert_eq!(k, p::FLOATANGLE);
        assert!((v.as_float() - std::f64::consts::TAU).abs() < 1e-9);
        let mut o = Object::new(Kind::ImgNew, "a".into(), 1, Parent::Screen(0), BTreeMap::from([(p::FLOATZOOMX, Value::Float(1.5))]));
        o.image_size = Some([100, 41]);
        assert_eq!((o.width(), o.height()), (150, 41));
        o.props.insert(p::FLOATZOOMY, Value::Float(0.001));
        assert_eq!(o.height(), 1);
    }
}
