// SPDX-License-Identifier: MPL-2.0
//! `livemaker` player factory (adopt mode).
//!
//! Boot runs on a worker (project `*.lpb` and every `*.lsb` page through
//! the client's scoped storage); then each frame steps [`Machine`] and
//! presents its primary screen as shared engine layers. Images decode
//! through the shared `livemaker/gal(x)`/PNG/JPEG decoders, archives through
//! the shared `livemaker/vf` reader, sounds through shared audio channels.
//! A Fade flip freezes the outgoing frame in a `Snapshot` layer and fades it
//! out over the incoming screen.
use crate::lsb::{Kind, Param, Project};
use crate::props::p;
use crate::value::Value;
use crate::vm::{self, Input, Item, Machine, Object, Platform, Sound, Yield};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, HostServices, InputFrame, MediaPhase, MediaRequest, SIMPLE_TEXT_LAYOUT, buttons},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_tasks::{Task, TaskPool};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const ENGINE_ID: &str = "livemaker";
const LAYER_BASE: u32 = 1000;
const SNAPSHOT_LAYER: u32 = 900;
/// Group holding the incoming scene during a mask wipe (crossfade target).
const NEW_ROOT: u32 = 901;
/// Pieces of a moving wipe (`wipe::pieces`), up to 89.
const WIPE_BASE: u32 = 910;
const RULE_UPLOAD: u32 = 1;
const FIRE_UPLOAD_BASE: u32 = 16;
const CINEMA_RULE_BASE: u32 = 8;
type CinemaRuleKey = (u8, [i32; 2], bool, [u32; 2], String);
/// A per-frame wipe mask: (wipe, params, reverse, size, source, elapsed ms, time ms).
type FrameMaskKey = (u8, [i32; 2], bool, [u32; 2], String, u64, u64);
const FRAME_MASK_UPLOAD: u32 = 2;
/// Wipe scene images (`WipeImages`): 3 outgoing, 4 incoming.
const WIPE_IMAGE_UPLOAD: u32 = 3;
/// Layer ids of wipe pieces past the first 89 (Crack cells).
const WIPE_EXTRA_BASE: u32 = 0x4000_0000;

/// Scene images of a capture wipe (`wipe::needs_capture`) for one Flip:
/// the outgoing frame (Crack), or both scenes box-blurred (BlurWhite/
/// BlurBlack), rendered once by the shared presenter when the wipe starts.
#[derive(Default)]
struct WipeImages {
    serial: Option<u32>,
    jobs: Vec<(u8, crysirror_core::image_processing::ImageJob)>,
    old: Option<String>,
    old_blur: Option<String>,
    new_blur: Option<String>,
}
impl WipeImages {
    fn release(&mut self, h: &mut dyn HostServices, client: ClientId) {
        for path in [self.old.take(), self.old_blur.take(), self.new_blur.take()].into_iter().flatten() {
            let _ = h.release_image_resource(client, &path);
        }
        self.jobs.clear();
        self.serial = None;
    }
    fn ready(&self, wipe: u8) -> bool {
        if wipe == 29 { self.old.is_some() } else { self.old_blur.is_some() && self.new_blur.is_some() }
    }
    fn path(&self, src: crate::wipe::Src) -> Option<&String> {
        match src {
            crate::wipe::Src::OldImage => self.old.as_ref(),
            crate::wipe::Src::OldBlur => self.old_blur.as_ref(),
            crate::wipe::Src::NewBlur => self.new_blur.as_ref(),
            _ => None,
        }
    }
    /// Start the captures of a new wipe (`serial`) and take finished ones.
    /// `frozen` and `incoming` are the two screens' layer lists.
    #[allow(clippy::too_many_arguments)]
    fn step(&mut self, h: &mut dyn HostServices, client: ClientId, serial: u32, wipe: u8, size: [u32; 2], frozen: &[Json], incoming: &[Json]) -> Result<()> {
        if self.serial != Some(serial) {
            self.release(h, client);
            self.serial = Some(serial);
            let base = json!({"op":"put","layer":{"id":0,"order":[i32::MIN,i32::MIN],"rect":[0,0,size[0],size[1]],"paint":{"kind":"solid","color":[0,0,0,255]}}});
            let old: Vec<Json> = std::iter::once(base.clone()).chain(frozen.iter().map(|l| json!({"op":"put","layer":l}))).collect();
            self.jobs.push((0, h.begin_detached_layers_image(client, size, [i32::MAX; 2], &serde_json::to_vec(&old)?)?));
            if wipe != 29 {
                let new: Vec<Json> = std::iter::once(base).chain(incoming.iter().map(|l| json!({"op":"put","layer":l}))).collect();
                self.jobs.push((1, h.begin_detached_layers_image(client, size, [i32::MAX; 2], &serde_json::to_vec(&new)?)?));
            }
        }
        let mut i = 0;
        while i < self.jobs.len() {
            let image = match self.jobs[i].1.poll()? {
                crysirror_core::image_processing::ImageProcessState::Pending => {
                    i += 1;
                    continue;
                }
                crysirror_core::image_processing::ImageProcessState::Failed(message) => bail!("LiveMaker wipe scene capture: {message}"),
                crysirror_core::image_processing::ImageProcessState::Ready(image) => image,
            };
            let (which, _) = self.jobs.remove(i);
            if wipe == 29 {
                self.old = Some(h.publish_image_resource(client, WIPE_IMAGE_UPLOAD, image)?.path.relative().to_owned());
                continue;
            }
            let [w, hh] = image.size();
            let surface = crysirror_image::ImageSurface { width: w, height: hh, rgba: image.rgba().to_vec() };
            let blur = crysirror_image::box_blur_clipped::BoxBlurClipped { radius: crate::wipe::blur_radius(size), repeat_far_edge: true };
            let blurred = blur.apply(&surface, &|| Ok(()))?;
            let path = h.upload_rgba(client, WIPE_IMAGE_UPLOAD + u32::from(which), w, hh, &blurred.rgba)?.relative().to_owned();
            if which == 0 { self.old_blur = Some(path) } else { self.new_blur = Some(path) }
        }
        Ok(())
    }
}
/// Per-track particle/fire state of the drawn cinema and its owner serial.
type Fx<'a> = Option<(&'a BTreeMap<usize, vm::TrackFx>, u32)>;
const SOUND_CHANNEL_BASE: u32 = 1;
const MAX_SOUND_CHANNELS: u32 = 64;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Project file (`live.lpb`) as a mounted asset path.
    pub project: String,
    /// Lower-case logical resource path (`/` separators) → mounted asset path.
    pub assets: BTreeMap<String, String>,
    pub canvas: [u32; 2],
    pub font: String,
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.project.is_empty() && !self.project.contains('\0'), "LiveMaker project path");
        ensure!(self.assets.len() <= 500_000, "LiveMaker asset catalog budget");
        ensure!((1..=8192).contains(&self.canvas[0]) && (1..=8192).contains(&self.canvas[1]), "LiveMaker canvas");
        ensure!(!self.font.is_empty(), "LiveMaker font alias");
        Ok(())
    }
}

struct Boot {
    project: Project,
    pages: BTreeMap<String, Arc<crate::lsb::Script>>,
}

pub struct LiveMakerVm {
    client: ClientId,
    config: Config,
    pool: Option<TaskPool>,
    boot: Option<Task<Boot>>,
    project: Option<Project>,
    machine: Option<Machine>,
    /// Layer id → last submitted `put` record.
    layers: BTreeMap<u32, Json>,
    /// Frozen outgoing frame of the current flip (serial, layers).
    snapshot: Option<(u32, Vec<Json>)>,
    /// Flip serial whose rule crossfade is running, and its rule asset.
    crossfade: Option<u32>,
    rule: Option<(u32, String)>,
    /// Object layers of the last drawn scene before any wipe composition:
    /// the outgoing frame of the next flip.
    scene: BTreeMap<u32, Json>,
    /// FireNew uploads: object serial → (buffer generation, image path).
    fires: BTreeMap<(u32, usize), (u64, String)>,
    /// Host text metrics for message layout, with a per-glyph cache.
    measure: Option<Arc<dyn crysirror_core::service::TextMeasurement>>,
    window_menu: crate::window_menu::WindowMenu,
    /// Rules of Wipe tracks in whole-screen cinemas:
    /// (wipe, params, reverse, size, mask) → (asset, vague).
    cinema_rules: std::cell::RefCell<BTreeMap<CinemaRuleKey, (String, u32)>>,
    /// Masks of the per-frame mask wipes drawn this frame (`wipe::frame_mask`).
    frame_masks: BTreeMap<FrameMaskKey, String>,
    /// Gray source planes (`wipe::source_gray`) by (source, size, reverse).
    wipe_gray: BTreeMap<(String, [u32; 2], bool), Arc<Vec<u8>>>,
    wipe_images: WipeImages,
    /// Scene images of capture wipes in whole-screen cinemas: object
    /// serial → images (their `serial` is the Wipe track's start frame).
    cinema_images: BTreeMap<u32, WipeImages>,
    /// RTL generator state when the current Flip's wipe started (serial,
    /// seed), and the one cinemas use.
    wipe_seed: (u32, u32),
    session_seed: u32,
    /// Last window mode applied or observed (for @FullScr writes).
    fullscreen: Option<bool>,
    glyph_widths: std::cell::RefCell<BTreeMap<(char, i32), i32>>,
    /// Wipes drawn so far (diagnostics): name → flips.
    wipes_seen: BTreeMap<&'static str, u32>,
    last_wipe: u32,
    channels: BTreeMap<String, u32>,
    /// Movie objects → (media id, picture path).
    movies: BTreeMap<String, (u32, String)>,
    next_media: u32,
    audio_pending: BTreeMap<u64, u32>,
    /// Source of the request behind each pending ticket (diagnostics).
    audio_sources: BTreeMap<u64, String>,
    /// Sounds whose preparation completed: (object, source).
    pub started: Vec<(String, String)>,
    /// Largest mixer source peak observed per sound object (diagnostics).
    pub peaks: BTreeMap<String, f32>,
    sizes: BTreeMap<String, Option<[i32; 2]>>,
    editors: crate::editors::Editors,
    actions:crate::host_action::Actions,
    capture: crate::capture::Capture,
    extraction: crate::extract::Extraction,
    wallpaper:crate::wallpaper::Wallpaper,
    last_down: u64,
    movie_status: Vec<String>,
    error: Option<String>,
}

fn read(storage: &dyn crysirror_core::service::ClientStorage, path: &str, limit: u64) -> Result<Vec<u8>> {
    let reader = storage.open_read(&VfsPath::new(Mount::Asset, path)?).map_err(|e| anyhow::anyhow!("open {path}: {e}"))?;
    crysirror_resource::read_all(reader.as_ref(), limit)
}

/// Delphi `TColor` ($00BBGGRR) to RGBA.
pub(crate) fn color(v: i32, alpha: u8) -> [u8; 4] {
    let v = v as u32;
    [v as u8, (v >> 8) as u8, (v >> 16) as u8, alpha]
}

/// Script resource name → mounted asset. Names match without case; a name
/// without extension also matches a catalogued file of that stem (inferred).

/// `Randomize` (0x12A28): milliseconds since midnight (UTC, as GetSystemTime).
fn randomize_seed() -> u32 {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    (ms % 86_400_000) as u32
}

fn next_layer_id(layers: &BTreeMap<u32, Json>) -> u32 {
    layers.last_key_value().map_or(LAYER_BASE, |(last, _)| last + 1)
}

/// A piece's per-frame mask channel and blend on its layer.
fn piece_mask(layer: &mut Json, piece: &crate::wipe::Piece, mask: Option<&String>) {
    if let (Some(channel), Some(asset)) = (piece.mask, mask) {
        layer["filter"] = json!({"mask":{"asset":asset,"channel":channel.name(),"scale":1.0,"offset":0.0}});
    }
    if let Some(blend) = piece.blend {
        layer["blend"] = json!(blend);
    }
}

fn lookup(assets: &BTreeMap<String, String>, name: &str) -> Option<String> {
    let key = name.replace('\\', "/").trim_start_matches("./").to_ascii_lowercase();
    if let Some(found) = assets.get(&key) {
        return Some(found.clone());
    }
    if key.rsplit('/').next().is_some_and(|f| !f.contains('.')) {
        for ext in ["gal", "galx", "png", "jpg", "bmp", "ogg", "wav", "mp3", "wma", "mid"] {
            if let Some(found) = assets.get(&format!("{key}.{ext}")) {
                return Some(found.clone());
            }
        }
    }
    None
}

/// Host services seen by the machine during one step.
struct Bridge<'a> {
    actions:&'a mut crate::host_action::Actions,
    h: &'a mut dyn HostServices,
    client: ClientId,
    assets: &'a mut BTreeMap<String, String>,
    capture: &'a mut crate::capture::Capture,
    extraction: &'a mut crate::extract::Extraction,
    wallpaper: &'a mut crate::wallpaper::Wallpaper,
    pool: &'a TaskPool,
    sizes: &'a mut BTreeMap<String, Option<[i32; 2]>>,
    channels: &'a BTreeMap<String, u32>,
    pending: &'a BTreeMap<u64, u32>,
    movies: &'a BTreeMap<String, (u32, String)>,
    font: &'a str,
}
impl Platform for Bridge<'_> {
    fn host_action(&mut self,action:crate::host_action::Action)->Result<Option<crate::host_action::Reply>>{
        self.actions.poll(self.h,self.client,self.font,action)
    }
    fn set_wallpaper(&mut self, source:&str, page:u8, canvas:[u32;2], placement:crysirror_core::service::WallpaperPlacement)->Result<Option<bool>>{
        let Some(display)=self.h.display_info() else{return Ok(Some(false))};
        if matches!(self.wallpaper,crate::wallpaper::Wallpaper::Idle) {
            if source.is_empty(){
                let Some(image)=self.capture.poll_image(page,canvas)? else{return Ok(None)};
                return self.wallpaper.submit(self.h,self.client,image,display.screen,placement)
            }
            let Some(size)=self.image_size(source) else{return Ok(Some(false))};
            let Some(path)=lookup(self.assets,source) else{return Ok(Some(false))};
            self.wallpaper.begin_asset(self.h,self.client,path,size.map(|v|v as u32))?;
        }
        self.wallpaper.poll(self.h,self.client,display.screen,placement)
    }
    fn extract(&mut self, paths: &[String], confirm: bool, dir: Option<&str>) -> Result<Option<bool>> {
        self.extraction.poll(self.h,self.client,self.font,self.actions,self.pool,self.assets,paths,confirm,dir)
    }
    fn capture_screen(&mut self, screen: u8, size: [u32; 2]) -> Result<Option<Arc<[u8]>>> {
        self.capture.poll(screen, size, self.pool)
    }
    fn install_guest_image(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        let image = self.h.upload_encoded_image(self.client, 1, name, bytes)?;
        let path = image.path.relative().to_owned();
        self.sizes.insert(path.clone(), Some(image.size.map(|v| v as i32)));
        self.assets.insert(name.to_ascii_lowercase(), path);
        Ok(())
    }
    fn read_selected(&mut self,name:&str)->Result<Option<Vec<u8>>>{
        let Some(path)=self.actions.selected_path(name)else{return Ok(None)};
        match self.h.read(self.client,&path){Ok(b)=>Ok(Some(b)),Err(Error::NotFound)=>Ok(None),Err(e)=>Err(e.into())}
    }
    fn image_size(&mut self, source: &str) -> Option<[i32; 2]> {
        let asset = lookup(self.assets, source)?;
        if let Some(s) = self.sizes.get(&asset) {
            return *s;
        }
        let size = match self.h.image_size(self.client, &asset) {
            Ok([w, h]) => Some([w as i32, h as i32]),
            Err(error) => {
                log::warn!("LiveMaker image '{source}' cannot be decoded: {error}");
                None
            }
        };
        self.sizes.insert(asset, size);
        size
    }
    fn sound_frame(&mut self, object: &str) -> Result<u64> {
        let Some(channel) = self.channels.get(object) else { return Ok(0) };
        if self.pending.values().any(|c| c == channel) { return Ok(0); }
        Ok(self.h.audio_info(self.client, *channel)?.map_or(0, |v| v.position_frames))
    }
    fn sound_playing(&mut self, object: &str) -> bool {
        let Some(channel) = self.channels.get(object) else { return false };
        if self.pending.values().any(|c| c == channel) {
            return true;
        }
        self.h.audio_playing(self.client, *channel).unwrap_or(false)
    }
    fn read_text(&mut self, path: &str) -> Result<Option<String>> {
        let Some(asset) = lookup(self.assets, path) else { return Ok(None) };
        let bytes = self.h.read(self.client, &VfsPath::new(Mount::Asset, &asset)?).map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(Some(encoding_rs::SHIFT_JIS.decode(&bytes).0.into_owned()))
    }
    fn read_bytes(&mut self, path: &str) -> Result<Option<Vec<u8>>> {
        let Some(asset) = lookup(self.assets, path) else { return Ok(None) };
        Ok(Some(self.h.read(self.client, &VfsPath::new(Mount::Asset, &asset)?).map_err(|e| anyhow::anyhow!("{e}"))?))
    }
    fn movie(&mut self, object: &str) -> Option<(bool, Option<[i32; 2]>)> {
        let (id, _) = self.movies.get(object)?;
        let info = self.h.media_info(self.client, *id).ok()?;
        let playing = !matches!(info.phase, MediaPhase::Ended | MediaPhase::Stopped | MediaPhase::Failed);
        Some((playing, info.size.map(|[w, h]| [w as i32, h as i32])))
    }
    fn text_width(&mut self, size: i32, text: &str) -> i32 {
        let measured = self.h.text_measurement(self.client).and_then(|m| m.measure_simple(self.font, size as f32, text));
        match measured {
            Ok(extent) => extent.advance.ceil() as i32,
            Err(error) => {
                log::warn!("LiveMaker text measure failed: {error}");
                size * text.chars().count() as i32
            }
        }
    }
    fn remove_save(&mut self,name:&str)->Result<()> {
        let path=VfsPath::new(Mount::Save,&format!("livemaker/{name}"))?;
        match self.h.remove(self.client,&path){Ok(())|Err(Error::NotFound)=>Ok(()),Err(e)=>Err(e.into())}
    }
    fn write_save(&mut self, name: &str, data: &[u8]) -> Result<()> {
        let path = VfsPath::new(Mount::Save, &format!("livemaker/{name}"))?;
        self.h.write_atomic(self.client, &path, data).map_err(|e| anyhow::anyhow!("write {name}: {e}"))
    }
    fn list_slots(&mut self) -> Result<Vec<i32>> {
        let storage = self.h.storage(self.client)?;
        let files = match storage.list(Mount::Save, "livemaker") {
            Ok(names) => names,
            Err(crysirror_core::Error::NotFound) => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut slots: Vec<i32> = files.iter()
            .filter_map(|f| f.strip_prefix("slot")?.strip_suffix(".sav"))
            .filter(|s| s.len() == 5 && s.bytes().all(|c| c.is_ascii_digit()))
            .filter_map(|s| s.parse().ok()).collect();
        slots.sort_unstable();
        Ok(slots)
    }
    fn read_save(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        let path = VfsPath::new(Mount::Save, &format!("livemaker/{name}"))?;
        match self.h.read(self.client, &path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(crysirror_core::Error::NotFound) => Ok(None),
            Err(e) => Err(anyhow::anyhow!("read {name}: {e}")),
        }
    }
    fn exists(&mut self, path: &str) -> bool {
        lookup(self.assets, path).is_some()
    }
}

/// Windows virtual-key codes of the shared buttons.
const KEYS: &[(u64, usize)] = &[
    (buttons::ENTER, 13),
    (buttons::SPACE, 32),
    (buttons::ESCAPE, 27),
    (buttons::CTRL, 17),
    (buttons::SHIFT, 16),
    (buttons::ALT, 18),
    (buttons::TAB, 9),
    (buttons::BACKSPACE, 8),
    (buttons::LEFT, 37),
    (buttons::UP, 38),
    (buttons::RIGHT, 39),
    (buttons::DOWN, 40),
    (buttons::PAGE_UP, 33),
    (buttons::PAGE_DOWN, 34),
    (buttons::HOME, 36),
    (buttons::END, 35),
    (buttons::INSERT, 45),
    (buttons::DELETE, 46),
    (buttons::WHEEL_DOWN, 256),
    (buttons::WHEEL_UP, 257),
];

fn input_of(frame: &InputFrame, last_down: u64) -> Input {
    let mut input = Input::default();
    input.left_click = frame.buttons_pressed & buttons::MOUSE_LEFT != 0;
    input.right_click = frame.buttons_pressed & buttons::MOUSE_RIGHT != 0;
    input.left_down = frame.buttons_down & buttons::MOUSE_LEFT != 0;
    input.right_down = frame.buttons_down & buttons::MOUSE_RIGHT != 0;
    input.left_released = !input.left_down && (last_down & buttons::MOUSE_LEFT != 0 || input.left_click);
    input.right_released = !input.right_down && (last_down & buttons::MOUSE_RIGHT != 0 || input.right_click);
    input.pointer = [frame.pointer_x, frame.pointer_y];
    for (bit, vk) in KEYS {
        input.keys_down[*vk] = frame.buttons_down & bit != 0;
        input.keys_clicked[*vk] = frame.buttons_pressed & bit != 0 || (frame.buttons_down & bit != 0 && last_down & bit == 0);
    }
    input
}

impl LiveMakerVm {
    pub fn new(client: ClientId, mut config: Config) -> Result<Self> {
        config.validate()?;
        config.assets = config.assets.into_iter().map(|(k, v)| (k.replace('\\', "/").to_ascii_lowercase(), v)).collect();
        Ok(Self {
            client,
            config,
            pool: None,
            boot: None,
            project: None,
            machine: None,
            layers: BTreeMap::new(),
            snapshot: None,
            crossfade: None,
            rule: None,
            scene: BTreeMap::new(),
            fires: BTreeMap::new(),
            measure: None,
            window_menu: Default::default(),
            cinema_rules: Default::default(),
            frame_masks: BTreeMap::new(),
            wipe_gray: BTreeMap::new(),
            wipe_images: WipeImages::default(),
            cinema_images: BTreeMap::new(),
            wipe_seed: (0, 0),
            session_seed: randomize_seed(),
            fullscreen: None,
            glyph_widths: Default::default(),
            wipes_seen: BTreeMap::new(),
            last_wipe: 0,
            channels: BTreeMap::new(),
            movies: BTreeMap::new(),
            next_media: 1,
            audio_pending: BTreeMap::new(),
            audio_sources: BTreeMap::new(),
            started: Vec::new(),
            peaks: BTreeMap::new(),
            sizes: BTreeMap::new(),
            editors: Default::default(),
            actions:Default::default(),
            capture: Default::default(),
            extraction: Default::default(),
            wallpaper:Default::default(),
            last_down: 0,
            movie_status: Vec::new(),
            error: None,
        })
    }
    pub fn machine(&self) -> Option<&Machine> {
        self.machine.as_ref()
    }

    fn begin_boot(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let storage = h.storage(self.client)?;
        if self.pool.is_none() {
            self.pool = Some(TaskPool::new("livemaker-boot", 1, 2)?);
        }
        let project = self.config.project.clone();
        let pages: Vec<(String, String)> = self.config.assets.iter().filter(|(k, _)| k.ends_with(".lsb")).map(|(k, v)| (k.clone(), v.clone())).collect();
        ensure!(!pages.is_empty(), "LiveMaker project has no .lsb pages");
        self.boot = Some(self.pool.as_ref().unwrap().spawn(move |cancel| {
            let project = Project::parse(&read(storage.as_ref(), &project, 16 << 20)?).context("LiveMaker project")?;
            let mut files = Vec::with_capacity(pages.len());
            for (logical, mounted) in pages {
                cancel.check()?;
                files.push((logical, read(storage.as_ref(), &mounted, 64 << 20)?));
            }
            Ok(Boot { project, pages: vm::load_pages(files)? })
        })?);
        Ok(())
    }

    fn scene_object(&self,m:&Machine,o:&Object,rank:i32,out:&mut BTreeMap<u32,Json>)->Result<()>{
        if o.kind!=Kind::TileNew{self.object_layers(m,o,rank,out);return Ok(());}
        let Some(opacity)=m.shown(o)else{return Ok(())};
        let Some(sheet)=o.image_size else{return Ok(())};
        let Some(asset)=lookup(&self.config.assets,&o.str(p::SOURCE))else{return Ok(())};
        let (x,y)=m.origin(o);let (w,h)=(o.width(),o.height());
        let cells=crate::tile::cells([w,h],sheet,[o.int(p::DISTANCEX,0),o.int(p::DISTANCEY,0)],
            [o.int(p::SCROLLX,0),o.int(p::SCROLLY,0)],[o.flag(p::FLIPH,false),o.flag(p::FLIPV,false)])?;
        let id=next_layer_id(out);
        let paint=json!({"kind":"image","asset":asset});
        let sampling=json!({"address_u":"repeat","address_v":"repeat"});
        if cells.len()==1 && cells[0].0==[0,0,w,h] {
            out.insert(id,json!({"op":"put","layer":{"id":id,"order":[rank,0],"rect":[x,y,w,h],"opacity":opacity,"uv":cells[0].1,"sampling":sampling,"paint":paint}}));
        }else if !cells.is_empty(){
            let mut layers=vec![json!({"id":1,"rect":[0,0,w,h],"paint":{"kind":"group"}})];
            for (rect,uv) in cells{
                layers.push(json!({"id":layers.len()+1,"parent":1,"rect":rect,"uv":uv,"sampling":sampling,"paint":paint}));
            }
            out.insert(id,json!({"op":"put","layer":{"id":id,"order":[rank,0],"rect":[x,y,w,h],"opacity":opacity,
                "paint":{"kind":"snapshot","size":[w,h],"layers":layers}}}));
        }
        Ok(())
    }

    /// Layers of one object at its drawing rank.
    fn object_layers(&self, m: &Machine, o: &Object, rank: i32, out: &mut BTreeMap<u32, Json>) {
        // Afterimage copies beneath the picture, oldest first.
        if !o.ghosts.is_empty() {
            let span = o.int(p::BLURSPAN, 0).max(1) as i64;
            for (props, age, alpha) in &o.ghosts {
                let mut ghost = o.clone();
                ghost.ghosts.clear();
                ghost.props = props.clone();
                let a = i64::from(*alpha) - *age * i64::from(*alpha) / span;
                ghost.props.insert(p::ALPHA, Value::Int(a.max(0) as i32));
                self.object_layers(m, &ghost, rank, out);
            }
        }
        let Some(opacity) = m.shown(o) else { return };
        let (x, y) = m.origin(o);
        let id = next_layer_id(out);
        let (w, h) = (o.width(), o.height());
        let put = |out: &mut BTreeMap<u32, Json>, id: u32, minor: i32, rect: [i32; 4], paint: Json| {
            if rect[2] > 0 && rect[3] > 0 && rect[2] <= 16384 && rect[3] <= 16384 && rect.iter().all(|v| v.unsigned_abs() <= 1_000_000) {
                out.insert(id, json!({"op":"put","layer":{"id":id,"order":[rank,minor],"rect":rect,"opacity":opacity,"paint":paint}}));
            }
        };
        let image = |source: &str| lookup(&self.config.assets, source);
        match o.kind {
            Kind::ImgNew | Kind::Button if o.cinema.is_none() => {
                let source = if o.kind == Kind::Button { m.button_image(o) } else { o.str(p::SOURCE) };
                if source.is_empty() {
                    return;
                }
                let Some(asset) = image(&source) else {
                    log::warn!("LiveMaker image '{source}' is not in the project; '{}' stays empty", o.name);
                    return;
                };
                // 0x12B01C..: the picture point (OFFSETX, OFFSETY), mirrored
                // by FLIPH/FLIPV, sits at LEFT+PLUSX, TOP+PLUSY; zoom and
                // rotation pivot there. CLIP* crops the picture.
                let Some([iw, ih]) = o.image_size else {
                    put(out, id, 0, [x, y, w, h], json!({"kind":"image","asset":asset}));
                    return;
                };
                let (fh, fv) = (o.flag(p::FLIPH, false), o.flag(p::FLIPV, false));
                let (mut ox, mut oy) = (o.int(p::OFFSETX, 0), o.int(p::OFFSETY, 0));
                if fh { ox = iw - 1 - ox; }
                if fv { oy = ih - 1 - oy; }
                let (ax, ay) = (x.saturating_add(o.int(p::PLUSX, 0)), y.saturating_add(o.int(p::PLUSY, 0)));
                put(out, id, 0, [ax.saturating_sub(ox), ay.saturating_sub(oy), iw, ih], json!({"kind":"image","asset":asset}));
                if let Some(layer) = out.get_mut(&id) {
                    let [zx, zy] = o.zoom();
                    let angle = o.angle();
                    if zx != 1.0 || zy != 1.0 || angle != 0.0 || ox != 0 || oy != 0 {
                        layer["layer"]["transform"] = json!({"pivot_x":ox,"pivot_y":oy,"scale_x":zx,"scale_y":zy,"rotate":angle});
                    }
                    if fh || fv {
                        let (u0, u1) = if fh { (1.0, 0.0) } else { (0.0, 1.0) };
                        let (v0, v1) = if fv { (1.0, 0.0) } else { (0.0, 1.0) };
                        layer["layer"]["uv"] = json!([u0, v0, u1, v1]);
                    }
                    let (cw, ch) = (o.int(p::CLIPWIDTH, 0), o.int(p::CLIPHEIGHT, 0));
                    if cw > 0 && ch > 0 {
                        layer["layer"]["source_crop"] = json!([o.int(p::CLIPLEFT, 0), o.int(p::CLIPTOP, 0), cw, ch]);
                    }
                    // BRIGHTNESS 0..=255, default 255 (0x12CB58/0x12CA14):
                    // below 255 the picture darkens toward black.
                    let b = o.int(p::BRIGHTNESS, 255).clamp(0, 255);
                    if b < 255 {
                        let k = b as f32 / 255.0;
                        layer["layer"]["filter"] = json!({"multiply":[k, k, k]});
                    }
                }
            }
            Kind::MapImgNew => {
                if let Some(asset)=image(&o.str(p::SOURCE)){put(out,id,0,[x,y,w,h],json!({"kind":"image","asset":asset}));}
                let Some(area)=o.hover.and_then(|i|o.map_areas.get(i))else{return};
                let Some(asset)=image(&o.str(p::HOVERSOURCE))else{return};
                if w<=0||h<=0{return;}
                let mut layers=vec![json!({"id":1,"rect":[0,0,w,h],"paint":{"kind":"group"}})];
                for &[l,t,r,b] in &area.rects{
                    let (l,t,r,b)=(l.clamp(0,w),t.clamp(0,h),r.clamp(0,w),b.clamp(0,h));
                    if r>l && b>t {
                        layers.push(json!({"id":layers.len()+1,"parent":1,"rect":[l,t,r-l,b-t],
                            "uv":[f64::from(l)/f64::from(w),f64::from(t)/f64::from(h),f64::from(r)/f64::from(w),f64::from(b)/f64::from(h)],
                            "paint":{"kind":"image","asset":asset}}));
                    }
                }
                if layers.len()>1{put(out,id+1,1,[x,y,w,h],json!({"kind":"snapshot","size":[w,h],"layers":layers}));}
            }
            Kind::BoxNew => {
                let c = o.int(p::COLOR, 0);
                if c != -1 {
                    put(out, id, 0, [x, y, w, h], json!({"kind":"solid","color":color(c, 255)}));
                }
                let bw = o.int(p::BORDERWIDTH, 0);
                if bw > 0 {
                    let bc = json!({"kind":"solid","color":color(o.int(p::BORDERCOLOR, 0), 255)});
                    put(out, id + 2, 1, [x, y, w, bw], bc.clone());
                    put(out, id + 3, 1, [x, y + h - bw, w, bw], bc.clone());
                    put(out, id + 4, 1, [x, y, bw, h], bc.clone());
                    put(out, id + 5, 1, [x + w - bw, y, bw, h], bc);
                }
            }
            Kind::SliderNew | Kind::ScrollbarNew => {
                if w<=0 || h<=0{return;}
                let mut layers=vec![json!({"id":1,"rect":[0,0,w,h],"paint":{"kind":"group"}})];
                for (prop,rect,uv) in m.range_paints(o) {
                    if let Some(asset)=image(&o.str(prop)){
                        layers.push(json!({"id":layers.len()+1,"parent":1,"rect":rect,"uv":uv,"paint":{"kind":"image","asset":asset}}));
                    }
                }
                if layers.len()>1{put(out,id,0,[x,y,w,h],json!({"kind":"snapshot","size":[w,h],"layers":layers}));}
            }
            Kind::GaugeNew => {
                let Some(gauge) = &o.gauge else { return };
                let Some(sheet) = o.image_size else { return };
                let Some(asset) = image(&o.str(p::SOURCE)) else {return};
                let strips = gauge.strips(sheet,[w,h],o.flag(p::ORIENTATION,false),o.flag(p::REVERSE,false),[o.int(p::MIN,0),o.int(p::MAX,0)]);
                if !strips.is_empty() {
                    let mut layers = vec![json!({"id":1,"rect":[0,0,w,h],"paint":{"kind":"group"}})];
                    for (i,(rect,uv)) in strips.into_iter().enumerate() {
                        layers.push(json!({"id":i+2,"parent":1,"rect":rect,"uv":uv,"paint":{"kind":"image","asset":asset}}));
                    }
                    put(out,id,0,[x,y,w,h],json!({"kind":"snapshot","size":[w,h],"layers":layers}));
                }
            }
            Kind::CgCaption => {
                let Some(sheet) = o.image_size else { return };
                let Some(asset) = image(&o.str(p::SOURCE)) else { return };
                let mut layers = vec![json!({"id":1,"rect":[0,0,w,h],"paint":{"kind":"group"}})];
                for (i,([dx,dy],crop)) in crate::cgcaption::cells(o,sheet).into_iter().enumerate() {
                    layers.push(json!({"id":i+2,"parent":1,"rect":[dx.saturating_sub(crop[0]),dy.saturating_sub(crop[1]),sheet[0],sheet[1]],
                        "source_crop":crop,"paint":{"kind":"image","asset":asset}}));
                }
                if layers.len() > 1 {
                    put(out,id,0,[x,y,w,h],json!({"kind":"snapshot","size":[w,h],"layers":layers}));
                }
            }
            Kind::Caption => {
                if w <= 0 || h <= 0 { return; }
                let size = o.int(p::FONTHEIGHT, 16).clamp(4, 512);
                let mx = o.int(p::MARGINX, 0);
                let my = o.int(p::MARGINY, 0);
                let pitch = size.saturating_add(o.int(p::LINESPACE, 0));
                let mut lines = vec![json!({"id":1,"rect":[0,0,w,h],"paint":{"kind":"group"}})];
                for (i, (line, &width)) in o.caption_text().split('\n').zip(&o.caption_widths).enumerate() {
                    if line.is_empty() { continue; }
                    let dx = match o.int(p::HALIGN, 0) {
                        1 => (w - width) / 2,
                        2 => w - mx - width,
                        _ => mx,
                    };
                    let paint = self.line_paint(line, size, color(o.int(p::FONTCOLOR, 0xFFFFFF), 255), o.int(p::FONTSTYLE, 0));
                    lines.push(json!({"id":i+2,"parent":1,"rect":[dx,my.saturating_add((i as i32).saturating_mul(pitch)),width.max(1) + size / 4,size + 4],
                        "paint":paint}));
                }
                put(out,id,0,[x,y,w,h],json!({"kind":"snapshot","size":[w,h],"layers":lines}));
            }
            Kind::MesNew => {
                if o.kind == Kind::MesNew {
                    let source = o.str(p::SOURCE);
                    if let Some(asset) = (!source.is_empty()).then(|| image(&source)).flatten() {
                        put(out, id, 0, [x, y, w.max(1), h.max(1)], json!({"kind":"image","asset":asset}));
                    }
                }
                if let Some(view) = o.mes.as_ref().and_then(|m|m.history_view.as_ref()) {
                    if w > 0 && view.height > 0 {
                        let mut layers=vec![json!({"id":1,"rect":[0,0,w,view.height],"paint":{"kind":"group"}})];
                        for (i,(y,text)) in view.lines.iter().enumerate() {
                            if !text.is_empty() {
                                layers.push(json!({"id":i+2,"parent":1,"rect":[view.x,y,w.saturating_sub(view.x).max(1),view.font+4],
                                    "paint":{"kind":"text","text":text,"font":self.config.font,"size":view.font,
                                    "color":color(o.int(p::FONTCOLOR,0xFFFFFF),255),"layout":SIMPLE_TEXT_LAYOUT}}));
                            }
                        }
                        put(out,id+1,1,[x,y,w,view.height],json!({"kind":"snapshot","size":[w,view.height],"layers":layers}));
                    }
                    return;
                }
                let text: String = match &o.mes {
                    Some(mes) => mes
                        .visible()
                        .into_iter()
                        .filter_map(|i| match i {
                            Item::Char(c) => Some(*c),
                            Item::Break => Some('\n'),
                            _ => None,
                        })
                        .collect(),
                    None => o.str(p::TEXT),
                };
                if let (Some(mes), Some(measure)) = (o.mes.as_ref(), self.measure.as_ref()) {
                    let items = mes.visible();
                    if items.iter().any(|i| !matches!(i, Item::Style(_) | Item::Event(_))) {
                        let size = o.int(p::FONTHEIGHT, 16).clamp(4, 512);
                        let pitch = size + o.int(p::LINESPACE, 0);
                        let (mx, my) = (o.int(p::MARGINX, 0), o.int(p::MARGINY, 0));
                        let width = if w > 0 { w - 2 * mx } else { 0 };
                        let height = if h > 0 { h - 2 * my } else { size * 2 };
                        let mut widths = self.glyph_widths.borrow_mut();
                        let font = self.config.font.clone();
                        let mut m = |_: &str, c: char, sz: i32| -> i32 {
                            *widths.entry((c, sz)).or_insert_with(|| {
                                measure.measure_simple(&font, sz as f32, &c.to_string()).map_or(sz, |e| e.advance.round() as i32)
                            })
                        };
                        let mut isize = |src: &str| image(src).and_then(|a| self.sizes.get(&a).copied().flatten());
                        let runs = crate::mes_layout::layout(&items, width, size, pitch, &mut m, &mut isize);
                        let base = o.int(p::FONTCOLOR, 0xFFFFFF);
                        let (gw, gh) = (width.max(1), height.max(1));
                        // Ruby may sit above the first line: one ruby height of headroom.
                        let top = (size / 2).max(1);
                        let mut layers = vec![json!({"id":1,"rect":[0,0,gw,gh + top],"paint":{"kind":"group"}})];
                        for run in runs.into_iter().take(2048) {
                            match run {
                                crate::mes_layout::Run::Text { x: rx, y: ry, text, color: c, size: sz, .. } => {
                                    let tw = text.chars().count() as i32 * sz * 2;
                                    layers.push(json!({"id":layers.len()+1,"parent":1,"rect":[rx,ry + top,tw.max(1),sz + 4],
                                        "paint":{"kind":"text","text":text,"font":self.config.font,"size":sz,
                                        "color":color(c.unwrap_or(base),255),"layout":SIMPLE_TEXT_LAYOUT}}));
                                }
                                crate::mes_layout::Run::Image { x: rx, y: ry, source, size: [iw, ih] } => {
                                    if let Some(asset) = image(&source) {
                                        layers.push(json!({"id":layers.len()+1,"parent":1,"rect":[rx,ry + top,iw,ih],"paint":{"kind":"image","asset":asset}}));
                                    }
                                }
                            }
                        }
                        put(out, id + 1, 1, [x + mx, y + my - top, gw, gh + top], json!({"kind":"snapshot","size":[gw,gh + top],"layers":layers}));
                    }
                } else if !text.trim().is_empty() {
                    let size = o.int(p::FONTHEIGHT, 16).clamp(4, 512);
                    let (mx, my) = (o.int(p::MARGINX, 0), o.int(p::MARGINY, 0));
                    let width = if w > 0 { w - 2 * mx } else { size * 4 * text.chars().count() as i32 };
                    let height = if h > 0 { h - 2 * my } else { size * 2 };
                    put(out, id + 1, 1, [x + mx, y + my, width.max(1), height.max(1)], json!({"kind":"text","text":text,"font":self.config.font,"size":size,
                        "color":color(o.int(p::FONTCOLOR, 0xFFFFFF), 255),"layout":SIMPLE_TEXT_LAYOUT}));
                }
            }
            // TLiveWave (0x131E8C/0x132184): rows of what is drawn beneath
            // shift by AMP·sin(2π·phase/256 + row·2π/WAVELEN) (defaults 10,
            // 200); the bounds widen by AMP on both sides (0x132128).
            // TLiveParticle: each particle is the SOURCE picture centred on
            // its position (spawn sets OFFSET to half the size, 0x1329F0);
            // motion 4 scales it and orders by its z.
            Kind::ParticleNew => {
                let Some(e) = &o.emitter else { return };
                let Some([pw, ph]) = o.image_size else { return };
                if let Some((motion, _)) = &o.cinema {
                    // Each particle plays the LiveMotion from its spawn.
                    let mut order: Vec<&crate::particle::Particle> = e.particles.iter().collect();
                    order.sort_by_key(|q| q.z);
                    for q in order.into_iter().take(512) {
                        let frame = (q.age_ms as f64 * 60.0 / 1000.0).min(f64::from((motion.length() - 1).max(0)));
                        let props = BTreeMap::from([(p::LEFT, Value::Int(q.x - pw / 2)), (p::TOP, Value::Int(q.y - ph / 2))]);
                        let mut part = Object::transient(Kind::Cinema, crate::vm::Parent::Object(o.serial), props);
                        part.cinema = Some((motion.clone(), frame));
                        part.image_size = Some([pw, ph]);
                        self.object_layers(m, &part, rank, out);
                    }
                    return;
                }
                let Some(asset) = image(&o.str(p::SOURCE)) else { return };
                let mut order: Vec<&crate::particle::Particle> = e.particles.iter().collect();
                order.sort_by_key(|q| q.z);
                for (i, q) in order.into_iter().enumerate().take(4096) {
                    let pid = id + i as u32;
                    put(out, pid, i as i32, [x + q.x - pw / 2, y + q.y - ph / 2, pw, ph], json!({"kind":"image","asset":asset}));
                    if q.scale != 1.0 {
                        if let Some(layer) = out.get_mut(&pid) {
                            layer["layer"]["transform"] = json!({"pivot_x":pw / 2,"pivot_y":ph / 2,"scale_x":q.scale,"scale_y":q.scale});
                        }
                    }
                }
            }
            Kind::FireNew => {
                if let Some((_, path)) = self.fires.get(&(o.serial, usize::MAX)) {
                    put(out, id, 0, [x, y, w, h], json!({"kind":"image","asset":path}));
                }
            }
            Kind::WaveNew => {
                let amp = o.int(p::AMP, 10);
                let len = o.int(p::WAVELEN, 200).max(1);
                let rw = w.saturating_add(2 * amp.abs());
                if rw <= 0 || h <= 0 {
                    return;
                }
                put(out, id, 0, [x - amp.abs(), y, rw, h], json!({"kind":"backdrop"}));
                if let Some(layer) = out.get_mut(&id) {
                    // The backdrop is the whole canvas; select this rect.
                    let [cw, ch] = self.config.canvas.map(|v| v as f32);
                    let x0 = (x - amp.abs()) as f32;
                    layer["layer"]["uv"] = json!([x0 / cw, y as f32 / ch, (x0 + rw as f32) / cw, (y + h) as f32 / ch]);
                    layer["layer"]["filter"] = json!({"distortion":{"kind":"wave","vertical":false,"amplitude":amp as f32 / rw as f32,
                        "cycles":h as f32 / len as f32,"phase":o.wave.0 as f32 / 256.0}});
                }
            }
            Kind::Movie => {
                if let Some((_, path)) = self.movies.get(&o.name) {
                    let (mw, mh) = if w > 0 && h > 0 { (w, h) } else { (self.config.canvas[0] as i32, self.config.canvas[1] as i32) };
                    put(out, id, 0, [x, y, mw, mh], json!({"kind":"image","asset":path}));
                }
            }
            // Cinemas and images showing a LiveMotion (`*.lmt`).
            Kind::Cinema | Kind::ImgNew | Kind::Button => {
                let Some((cinema, pos)) = &o.cinema else { return };
                self.cinema_layers(cinema, pos.max(0.0), [x, y], opacity, rank, id, out, Some((&o.track_fx, o.serial)));
            }
            Kind::Menu => {
                let Some(menu) = &o.menu else { return };
                let size = o.int(p::FONTHEIGHT, 16).clamp(4, 512);
                let pitch = size.saturating_add(o.int(p::LINESPACE, 0));
                let bg = o.int(p::COLOR, -1);
                if bg != -1 {
                    put(out, id, 0, [x, y, w, h], json!({"kind":"solid","color":color(bg, 255)}));
                }
                for (i, b) in menu.buttons.iter().enumerate() {
                    if o.hidden.contains(&b.name) {
                        continue;
                    }
                    let hovered = o.hover == Some(i);
                    let enabled = o.items.get(&b.name).is_none_or(|s| s.0);
                    if hovered && enabled {
                        let hc = o.int(p::HOVERCOLOR, -1);
                        if hc != -1 {
                            put(out, id + 1 + 2 * i as u32, 1, [x, y + b.top, w, pitch], json!({"kind":"solid","color":color(hc, 96)}));
                        }
                    }
                    let fc = if hovered && enabled { o.int(p::FONTHOVERCOLOR, 0xFFFFFF) } else { o.int(p::FONTCOLOR, 0xFFFFFF) };
                    let alpha = if enabled { 255 } else { 128 };
                    put(out, id + 2 + 2 * i as u32, 2, [x + b.left, y + b.top, w.max(1), pitch.max(1)], self.line_paint(&b.name, size, color(fc, alpha), o.int(p::FONTSTYLE, 0)));
                }
            }
            Kind::PrevMenuNew => {
                let Some(menu) = &o.menu else { return };
                for (i, b) in menu.buttons.iter().enumerate() {
                    if o.hidden.contains(&b.name) {
                        continue;
                    }
                    let enabled = o.items.get(&b.name).is_none_or(|s| s.0);
                    let hovered = o.hover == Some(i);
                    let selected=o.items.get(&b.name).is_some_and(|s|s.1);
                    let source = b.image(enabled, selected, hovered);
                    let Some(asset) = image(&source) else {
                        log::warn!("LiveMaker menu image '{source}' is not in the project");
                        continue;
                    };
                    let Some([bw, bh]) = self.sizes.get(&asset).copied().flatten() else { continue };
                    let bid = id + 2 + 2 * i as u32;
                    put(out, bid, 2 + i as i32, [x + b.left, y + b.top, bw, bh], json!({"kind":"image","asset":asset}));
                }
            }
            _ => {}
        }
    }

    /// One text line as a paint. With FONTSTYLE bits (Delphi `TFontStyles`:
    /// 1 bold, 2 italic, 4 underline, 8 strike-out) and host metrics it is a
    /// positioned glyph run with that style; otherwise plain text.
    fn line_paint(&self, text: &str, size: i32, fill: [u8; 4], style: i32) -> Json {
        let plain = json!({"kind":"text","text":text,"font":self.config.font,"size":size,"color":fill,"layout":SIMPLE_TEXT_LAYOUT});
        let Some(m) = self.measure.as_ref().filter(|_| style & 15 != 0) else { return plain };
        let Ok(extent) = m.measure_simple(&self.config.font, size as f32, text) else { return plain };
        let glyph_style = json!({"bold":style & 1 != 0,"italic":style & 2 != 0,"underline":style & 4 != 0,"strikeout":style & 8 != 0});
        let mut pen = 0.0f32;
        let mut glyphs = Vec::new();
        for c in text.chars() {
            glyphs.push(json!({"character":c.to_string(),"baseline":[pen, extent.ascent],"style":glyph_style}));
            pen += m.measure_simple(&self.config.font, size as f32, &c.to_string()).map_or(size as f32, |e| e.advance);
        }
        json!({"kind":"glyph_run","font":self.config.font,"size":size as f32,"color":fill,"glyphs":glyphs})
    }

    /// One screen of a whole-screen cinema at `now` (`Cinema::on_screen`)
    /// over its background, as a snapshot's layer list.
    fn cinema_screen(&self, cinema: &crate::lcm::Cinema, now: f64, fx: Fx, screen: bool) -> Vec<Json> {
        let [cw, ch] = cinema.size;
        let mut local = BTreeMap::new();
        if cinema.color >= 0 && cw > 0 && ch > 0 {
            local.insert(1, json!({"op":"put","layer":{"id":1,"order":[0,0],"rect":[0,0,cw,ch],"opacity":255,"paint":{"kind":"solid","color":color(cinema.color,255)}}}));
        }
        self.cinema_tracks(cinema, now, [0, 0], 255, 0, 2, &mut local, &|t| cinema.on_screen(t, screen), fx);
        let mut layers = vec![json!({"id":1_000_000,"rect":[0,0,cw.max(1),ch.max(1)],"paint":{"kind":"group"}})];
        for put in local.values() {
            let mut layer = put["layer"].clone();
            layer["parent"] = json!(1_000_000);
            layers.push(layer);
        }
        layers
    }

    /// Tracks of a timeline at `now` frames. A whole-screen cinema
    /// (`Cinema::whole_screen`) is drawn from the canvas origin over its
    /// background colour; outside a Wipe track only front-screen tracks show,
    /// during one the back-screen tracks come in through that wipe.
    #[allow(clippy::too_many_arguments)]
    fn cinema_layers(&self, cinema: &crate::lcm::Cinema, now: f64, origin: [i32; 2], opacity: u8, rank: i32, id: u32, out: &mut BTreeMap<u32, Json>, fx: Fx) {
        if !cinema.whole_screen() {
            self.cinema_tracks(cinema, now, origin, opacity, rank, id, out, &|_| true, fx);
            return;
        }
        let frame = now.floor() as i32;
        let [cw, ch] = cinema.size;
        let background = |out: &mut BTreeMap<u32, Json>, id: u32| {
            if cinema.color >= 0 && cw > 0 && ch > 0 {
                out.insert(id, json!({"op":"put","layer":{"id":id,"order":[rank,0],"rect":[0,0,cw,ch],"opacity":opacity,"paint":{"kind":"solid","color":color(cinema.color,255)}}}));
            }
        };
        let Some(w) = cinema.wipe_at(frame) else {
            background(out, id);
            // The shown screen toggles with each finished Wipe track.
            let screen = cinema.screen_at(frame);
            self.cinema_tracks(cinema, now, [0, 0], opacity, rank, id + 1, out, &|t| cinema.on_screen(t, screen), fx);
            return;
        };
        let crate::lcm::TrackKind::Wipe(wt) = &w.kind else { return };
        // Both screens as frozen pictures of this frame.
        let snapshot = |back: bool| json!({"kind":"snapshot","size":[cw.max(1),ch.max(1)],"layers":self.cinema_screen(cinema, now, fx, back)});
        // A running wipe goes from the shown screen to the other one.
        let screen = cinema.screen_at(frame);
        let old = snapshot(screen);
        let new = snapshot(!screen);
        let (elapsed, time) = ((frame - w.start).max(0) as u64 * 1000 / 60, (w.duration.max(1) as u64) * 1000 / 60);
        let wipe = wt.wipe.min(38);
        let size = [cw.max(1) as u32, ch.max(1) as u32];
        let put = |out: &mut BTreeMap<u32, Json>, lid: u32, minor: i32, rect: [f32; 4], paint: Json, extra: Option<(&str, Json)>| {
            let mut layer = json!({"id":lid,"order":[rank,minor],"rect":rect,"opacity":opacity,"paint":paint});
            if let Some((k, v)) = extra {
                layer[k] = v;
            }
            out.insert(lid, json!({"op":"put","layer":layer}));
        };
        if crate::wipe::is_mask(wipe) {
            // Rule threshold through a red-channel mask on the incoming
            // screen: alpha = clamp((phase − rule)/vague).
            let Some((asset, vague)) = self.cinema_rules.borrow().get(&(wipe, wt.params, wt.reverse, size, wt.mask.clone())).cloned() else { return };
            let t = elapsed as f32 / time.max(1) as f32;
            let phase = t * (255.0 + vague as f32);
            let (scale, offset) = (-255.0 / vague as f32, phase * 255.0 / vague as f32);
            put(out, id, 0, [0.0, 0.0, cw as f32, ch as f32], old, None);
            put(out, id + 1, 1, [0.0, 0.0, cw as f32, ch as f32], new,
                Some(("filter", json!({"mask":{"asset":asset,"channel":"red","scale":scale,"offset":offset}}))));
            return;
        }
        let images = fx.and_then(|(_, serial)| self.cinema_images.get(&serial)).filter(|i| i.serial == Some(w.start as u32) && i.ready(wipe));
        let pieces = if crate::wipe::needs_capture(wipe) {
            match images {
                Some(_) => {
                    let Ok(pieces) = crate::wipe::pieces(wipe, size, elapsed, time, wt.params[0], wt.params[1], wt.reverse, self.session_seed) else { return };
                    pieces
                }
                // Until the scene images arrive, or for a cinema nested in
                // a particle (no object to own captures): the outgoing screen.
                None => vec![crate::wipe::Piece::full(crate::wipe::Src::Old, size)],
            }
        } else {
            let Ok(pieces) = crate::wipe::pieces(wipe, size, elapsed, time, wt.params[0], wt.params[1], wt.reverse, self.session_seed) else { return };
            pieces
        };
        let mask = self.frame_masks.get(&(wipe, wt.params, wt.reverse, size, wt.mask.clone(), elapsed, time));
        if crate::wipe::is_frame_mask(wipe) && mask.is_none() {
            return;
        }
        // Pieces take consecutive ids; the next object allocates after them.
        for (i, piece) in pieces.iter().enumerate() {
            let paint = match piece.src {
                crate::wipe::Src::Old => old.clone(),
                crate::wipe::Src::New => new.clone(),
                crate::wipe::Src::Color([r, g, b]) => json!({"kind":"solid","color":[r,g,b,255]}),
                src => {
                    let Some(path) = images.and_then(|i| i.path(src)) else { continue };
                    json!({"kind":"image","asset":path,"tint":[255,255,255,255]})
                }
            };
            let lid = id + i as u32;
            let mut layer = json!({"id":lid,"order":[rank,i as i32],"rect":piece.rect,"opacity":(u32::from(opacity) * u32::from(piece.opacity) / 255),"paint":paint});
            if let Some(uv) = piece.uv { layer["uv"] = json!(uv); }
            if let Some(f) = &piece.filter { layer["filter"] = f.clone(); }
            if let Some(tr) = &piece.transform { layer["transform"] = tr.clone(); }
            piece_mask(&mut layer, piece, mask);
            // The native wipe draws into the cinema's own bitmap.
            layer["clip"] = json!([0, 0, cw, ch]);
            if piece.rect[2] > 0.0 && piece.rect[3] > 0.0 {
                out.insert(lid, json!({"op":"put","layer":layer}));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cinema_tracks(&self, cinema: &crate::lcm::Cinema, now: f64, origin: [i32; 2], opacity: u8, rank: i32, id: u32, out: &mut BTreeMap<u32, Json>, keep: &dyn Fn(&crate::lcm::Track) -> bool, fx: Fx) {
        let [x, y] = origin;
        let put = |out: &mut BTreeMap<u32, Json>, id: u32, minor: i32, rect: [i32; 4], paint: Json| {
            if rect[2] > 0 && rect[3] > 0 && rect[2] <= 16384 && rect[3] <= 16384 && rect.iter().all(|v| v.unsigned_abs() <= 1_000_000) {
                out.insert(id, json!({"op":"put","layer":{"id":id,"order":[rank,minor],"rect":rect,"opacity":opacity,"paint":paint}}));
            }
        };
        let image = |source: &str| lookup(&self.config.assets, source);
        let mut tracks: Vec<(usize, &crate::lcm::Track)> = cinema.tracks.iter().enumerate().collect();
        tracks.sort_by_key(|(i, t)| (t.order, *i));
        for (draw_rank, (track_index, t)) in tracks.into_iter().enumerate() {
            if !keep(t) {
                continue;
            }
            let (s0, len) = (f64::from(t.start), f64::from(t.duration.max(1)));
            if now < s0 || now >= s0 + len {
                continue;
            }
            let frame = (now - s0).floor() as i32;
            let span = t.duration.saturating_add(i32::from(t.has_successor));
            let bid = id + 8 * draw_rank as u32;
            let minor = 2 + draw_rank as i32;
            match &t.kind {
                crate::lcm::TrackKind::Image(_) | crate::lcm::TrackKind::Label(_) | crate::lcm::TrackKind::Tile(_) => {
                    let img = t.kind.image().unwrap();
                    let (size, paint) = match &t.kind {
                        crate::lcm::TrackKind::Image(img) => {
                            if img.source.is_empty() {
                                continue;
                            }
                            let Some(asset) = image(&img.source) else {
                                log::warn!("LiveCinema image '{}' is not in the project", img.source);
                                continue;
                            };
                            let Some(size) = self.sizes.get(&asset).copied().flatten() else { continue };
                            (size, json!({"kind":"image","asset":asset}))
                        }
                        crate::lcm::TrackKind::Label(l) => {
                            let lines: Vec<&str> = l.text.split("\r\n").collect();
                            let height = l.height.clamp(1, 1024);
                            // Widest line in host metrics (0x1534EC measures GDI
                            // glyph widths); a full-width estimate without metrics.
                            let width = lines
                                .iter()
                                .map(|s| match &self.measure {
                                    Some(m) => m.measure_simple(&self.config.font, height as f32, s).map_or(0, |e| e.advance.ceil() as i32),
                                    None => s.chars().map(|c| if c.is_ascii() { height / 2 } else { height }).sum::<i32>(),
                                })
                                .max()
                                .unwrap_or(0);
                            let total = height * lines.len() as i32 + l.space * (lines.len() as i32 - 1);
                            if l.text.is_empty() || width <= 0 {
                                continue;
                            }
                            let size = [width, total.max(height)];
                            let mut layers = vec![json!({"id":1,"rect":[0,0,size[0],size[1]],"paint":{"kind":"group"}})];
                            // FONTSTYLE (+236) and HALIGN (+252): 0 left, 1 centre,
                            // 2 right within the widest line.
                            for (k, line) in lines.iter().enumerate().filter(|(_, line)| !line.is_empty()) {
                                let ly = (height + l.space) * k as i32;
                                let lw = self.measure.as_ref().and_then(|m| m.measure_simple(&self.config.font, height as f32, line).ok()).map_or(width, |e| e.advance.ceil() as i32);
                                let shift = match l.b252 { 1 => (width - lw) / 2, 2 => width - lw, _ => 0 };
                                let paint = self.line_paint(line, height, color(l.color, 255), i32::from(l.b236));
                                layers.push(json!({"id":layers.len()+1,"parent":1,"rect":[shift,ly,lw.max(1) + height / 4,height + height / 4],"paint":paint}));
                            }
                            (size, json!({"kind":"snapshot","size":size,"layers":layers}))
                        }
                        crate::lcm::TrackKind::Tile(tt) => {
                            let Some(asset) = image(&tt.image.source) else { continue };
                            let Some(sheet) = self.sizes.get(&asset).copied().flatten() else { continue };
                            let tp = cinema.tile_parent(t);
                            let size0 = tp.map_or(tt.size[0], |p| p.size[1]);
                            let scroll0 = tp.map_or(tt.scroll[0], |p| p.scroll[1]);
                            let tw = crate::lcm::int_at(size0[0], tt.size[1][0], frame, span);
                            let th = crate::lcm::int_at(size0[1], tt.size[1][1], frame, span);
                            let sx = crate::lcm::position_at(scroll0[0], tt.scroll[1][0], frame, span, tt.scroll_ease[0]);
                            let sy = crate::lcm::position_at(scroll0[1], tt.scroll[1][1], frame, span, tt.scroll_ease[1]);
                            if tw <= 0 || th <= 0 {
                                continue;
                            }
                            let Ok(cells) = crate::tile::cells([tw, th], sheet, tt.distance, [sx, sy], [false, false]) else { continue };
                            let sampling = json!({"address_u":"repeat","address_v":"repeat"});
                            let mut layers = vec![json!({"id":1,"rect":[0,0,tw,th],"paint":{"kind":"group"}})];
                            for (rect, uv) in cells.into_iter().take(4096) {
                                layers.push(json!({"id":layers.len()+1,"parent":1,"rect":rect,"uv":uv,"sampling":sampling,"paint":{"kind":"image","asset":asset}}));
                            }
                            ([tw, th], json!({"kind":"snapshot","size":[tw,th],"layers":layers}))
                        }
                        _ => unreachable!(),
                    };
                    let parent = cinema.image_parent(t);
                    let first = parent.map_or(img.start_pos, |p| p.end_pos);
                    let zx0 = parent.map_or(img.zoom[0], |p| p.zoom[1]);
                    let zy0 = parent.map_or(img.zoom_y[0], |p| p.zoom_y[1]);
                    let a0 = parent.map_or(img.angle[0], |p| p.angle[1]);
                    let first_alpha = parent.map_or(img.alpha_pair[0], |p| p.alpha_pair[1]);
                    let first_clip = parent.map_or_else(|| img.clip.as_first(), |p| p.clip.clone());
                    let first_blur = parent.map_or([img.blur[0], img.blur[2]], |p| [p.blur[1], p.blur[3]]);
                    // The track position places the image's origin
                    // point; zoom and rotation pivot on it (0x14F80C).
                    let [ox, oy] = img.origin;
                    let draw = |frame: i32, id: u32, fade: f64, out: &mut BTreeMap<u32, Json>| {
                        let px = crate::lcm::position_at(first[0], img.end_pos[0], frame, span, img.position_ease[0]);
                        let py = crate::lcm::position_at(first[1], img.end_pos[1], frame, span, img.position_ease[1]);
                        let zx = crate::lcm::zoom_at(zx0, img.zoom[1], frame, span, img.zoom_ease[0]);
                        let zy = crate::lcm::zoom_at(zy0, img.zoom_y[1], frame, span, img.zoom_ease[1]);
                        let angle = crate::lcm::zoom_at(a0, img.angle[1], frame, span, img.angle_ease);
                        let alpha = f64::from(crate::lcm::clip_alpha(first_alpha, img.alpha_pair[1], frame, span)) * fade;
                        let crop = img.clip.at(&first_clip, frame, span);
                        let rect = [x.saturating_add(px).saturating_sub(ox), y.saturating_add(py).saturating_sub(oy), size[0], size[1]];
                        put(out, id, minor, rect, paint.clone());
                        if let Some(layer) = out.get_mut(&id) {
                            layer["layer"]["opacity"] = json!((f64::from(opacity) * alpha / 255.0).round() as u32);
                            if zx != 1.0 || zy != 1.0 || angle != 0.0 || ox != 0 || oy != 0 {
                                layer["layer"]["transform"] = json!({"pivot_x":ox,"pivot_y":oy,"scale_x":zx,"scale_y":zy,"rotate":angle.to_radians()});
                            }
                            if let Some(c) = crop {
                                layer["layer"]["source_crop"] = json!(c);
                            }
                        }
                    };
                    // Afterimages (BLURSPAN/BLURDELAY in ms, keyed like the
                    // other fields): the timeline evaluated k·delay earlier,
                    // at half alpha fading over the span (TLiveBlurImage).
                    let blur_span = crate::lcm::int_at(first_blur[0], img.blur[1], frame, span);
                    let blur_delay = crate::lcm::int_at(first_blur[1], img.blur[3], frame, span);
                    if blur_span > 0 && blur_delay > 0 {
                        let step = (blur_delay * 60 / 1000).max(1);
                        let copies = (blur_span / blur_delay).clamp(0, 6);
                        for k in (1..=copies).rev() {
                            let f = frame - k * step;
                            if f >= 0 {
                                let fade = 0.5 * (1.0 - f64::from(k * blur_delay) / f64::from(blur_span));
                                draw(f, bid + k as u32, fade.max(0.0), out);
                            }
                        }
                    }
                    draw(frame, bid, 1.0, out);
                }
                crate::lcm::TrackKind::Box(b) => {
                    let parent = cinema.box_parent(t);
                    let pick = |own: [i32; 2], from: Option<i32>| [from.unwrap_or(own[0]), own[1]];
                    let start = parent.map_or(b.pos[0], |p| p.pos[1]);
                    let bx = crate::lcm::position_at(start[0], b.pos[1][0], frame, span, b.ease[0]);
                    let by = crate::lcm::position_at(start[1], b.pos[1][1], frame, span, b.ease[1]);
                    let size0 = parent.map_or(b.size[0], |p| p.size[1]);
                    let bw = crate::lcm::int_at(size0[0], b.size[1][0], frame, span);
                    let bh = crate::lcm::int_at(size0[1], b.size[1][1], frame, span);
                    let alpha = { let a = pick(b.alpha, parent.map(|p| p.alpha[1])); crate::lcm::clip_alpha(a[0], a[1], frame, span) };
                    let channel = |pair: [i32; 2]| -> i32 {
                        (0..3).map(|k| crate::lcm::int_at((pair[0] >> (8 * k)) & 0xFF, (pair[1] >> (8 * k)) & 0xFF, frame, span).clamp(0, 255) << (8 * k)).sum()
                    };
                    let fill = channel(pick(b.color, parent.map(|p| p.color[1])));
                    let border = { let w = pick(b.border_width, parent.map(|p| p.border_width[1])); crate::lcm::int_at(w[0], w[1], frame, span) };
                    let border_color = channel(pick(b.border_color, parent.map(|p| p.border_color[1])));
                    let first_clip = parent.map_or_else(|| b.clip.as_first(), |p| p.clip.clone());
                    let crop = b.clip.at(&first_clip, frame, span);
                    let rect = [x.saturating_add(bx), y.saturating_add(by), bw, bh];
                    let mut put_box = |k: u32, r: [i32; 4], c: i32| {
                        put(out, bid + k, minor, r, json!({"kind":"solid","color":color(c, 255)}));
                        if let Some(layer) = out.get_mut(&(bid + k)) {
                            layer["layer"]["opacity"] = json!(u32::from(opacity) * u32::from(alpha) / 255);
                            if let Some(c) = crop {
                                layer["layer"]["clip"] = json!([rect[0] + c[0], rect[1] + c[1], c[2], c[3]]);
                            }
                        }
                    };
                    put_box(0, rect, fill);
                    if border > 0 {
                        let [rx, ry, rw, rh] = rect;
                        put_box(1, [rx, ry, rw, border], border_color);
                        put_box(2, [rx, ry + rh - border, rw, border], border_color);
                        put_box(3, [rx, ry, border, rh], border_color);
                        put_box(4, [rx + rw - border, ry, border, rh], border_color);
                    }
                }
                // Box-like emitter/fire rectangle at this frame.
                crate::lcm::TrackKind::Particle(_) | crate::lcm::TrackKind::Fire(_) => {
                    let Some((states, serial)) = fx else { continue };
                    let (pos, ease, alpha_pair, clip) = match &t.kind {
                        crate::lcm::TrackKind::Particle(p) => (p.pos, p.ease, p.alpha, &p.clip),
                        crate::lcm::TrackKind::Fire(f) => (f.pos, f.ease, [0, 0], &f.clip),
                        _ => unreachable!(),
                    };
                    let px = crate::lcm::position_at(pos[0][0], pos[1][0], frame, span, ease[0]);
                    let py = crate::lcm::position_at(pos[0][1], pos[1][1], frame, span, ease[1]);
                    let alpha = crate::lcm::clip_alpha(alpha_pair[0], alpha_pair[1], frame, span);
                    let crop = clip.at(&clip.as_first(), frame, span);
                    let (bx, by) = (x.saturating_add(px), y.saturating_add(py));
                    let op = (u32::from(opacity) * u32::from(alpha) / 255) as u8;
                    let mut layers = Vec::new();
                    match (&t.kind, states.get(&track_index)) {
                        (crate::lcm::TrackKind::Fire(ft), Some(vm::TrackFx::Fire(fire))) => {
                            let Some((_, path)) = self.fires.get(&(serial, track_index)) else { continue };
                            let zx = crate::lcm::zoom_at(ft.zoom[0][0], ft.zoom[0][1], frame, span, ft.zoom_ease[0]);
                            let zy = crate::lcm::zoom_at(ft.zoom[1][0], ft.zoom[1][1], frame, span, ft.zoom_ease[1]);
                            let w = ((fire.size[0] as f64) * zx).round().max(1.0) as i32;
                            let h = ((fire.size[1] as f64) * zy).round().max(1.0) as i32;
                            layers.push(([bx, by, w, h], json!({"kind":"image","asset":path}), 1.0));
                        }
                        (crate::lcm::TrackKind::Particle(pt), Some(vm::TrackFx::Particles(e, template))) => {
                            for q in e.particles.iter().take(1024) {
                                match template {
                                    Some(c) => {
                                        let [pw, ph] = c.size;
                                        let f = (q.age_ms as f64 * 60.0 / 1000.0).min(f64::from((c.length() - 1).max(0)));
                                        let mut sub = BTreeMap::new();
                                        self.cinema_layers(c, f, [bx + q.x - pw / 2, by + q.y - ph / 2], op, rank, 1, &mut sub, None);
                                        for put in sub.into_values() {
                                            let rect = put["layer"]["rect"].clone();
                                            let r = [0, 1, 2, 3].map(|k| rect[k].as_f64().unwrap_or(0.0) as i32);
                                            layers.push((r, put["layer"]["paint"].clone(), q.scale));
                                        }
                                    }
                                    None => {
                                        let Some(asset) = image(&pt.source) else { continue };
                                        let Some([pw, ph]) = self.sizes.get(&asset).copied().flatten() else { continue };
                                        layers.push(([bx + q.x - pw / 2, by + q.y - ph / 2, pw, ph], json!({"kind":"image","asset":asset}), q.scale));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                    for (k, (rect, paint, scale)) in layers.into_iter().enumerate().take(1024) {
                        let lid = bid + 2048 * (k as u32 + 1);
                        put(out, lid, minor, rect, paint);
                        if let Some(layer) = out.get_mut(&lid) {
                            layer["layer"]["opacity"] = json!(op);
                            if scale != 1.0 {
                                layer["layer"]["transform"] = json!({"pivot_x":rect[2] / 2,"pivot_y":rect[3] / 2,"scale_x":scale,"scale_y":scale});
                            }
                            if let Some(c) = crop {
                                layer["layer"]["clip"] = json!([bx + c[0], by + c[1], c[2], c[3]]);
                            }
                        }
                    }
                }
                // Wipe tracks act through `cinema_layers` (whole-screen cinemas).
                crate::lcm::TrackKind::Sound(_) | crate::lcm::TrackKind::Wipe(_) => {}
            }
        }
    
    }

    /// Publish changed fire buffers (FireNew objects and Fire tracks) as
    /// images, one upload id per buffer.
    fn upload_fires(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let Some(m) = self.machine.as_ref() else { return Ok(()) };
        let mut live = std::collections::BTreeSet::new();
        let mut buffers: Vec<((u32, usize), &crate::fire::Fire)> = Vec::new();
        for o in m.objects.values() {
            if let Some(f) = o.fire.as_ref() {
                buffers.push(((o.serial, usize::MAX), f));
            }
            for (i, fx) in &o.track_fx {
                if let vm::TrackFx::Fire(f) = fx {
                    buffers.push(((o.serial, *i), f));
                }
            }
        }
        for (key, f) in buffers.into_iter().filter(|(_, f)| f.size[0] > 0 && f.size[1] > 0).take(32) {
            live.insert(key);
            if self.fires.get(&key).is_some_and(|(g, _)| *g == f.generation) {
                continue;
            }
            let slot = FIRE_UPLOAD_BASE + (key.0.wrapping_mul(31).wrapping_add(key.1 as u32) % 4096);
            let path = h.upload_rgba(self.client, slot, f.size[0] as u32, f.size[1] as u32, &f.rgba())?.relative().to_owned();
            if let Some((_, old)) = self.fires.insert(key, (f.generation, path)) {
                let _ = h.release_image_resource(self.client, &old);
            }
        }
        let gone: Vec<(u32, usize)> = self.fires.keys().filter(|k| !live.contains(k)).copied().collect();
        for k in gone {
            if let Some((_, old)) = self.fires.remove(&k) {
                let _ = h.release_image_resource(self.client, &old);
            }
        }
        Ok(())
    }

    /// Upload the rule of every Wipe track now running in a whole-screen
    /// cinema, and this frame's mask of every per-frame mask wipe (cinema
    /// tracks and the Flip); layer building has no host access.
    fn prepare_wipe_masks(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let Some(m) = self.machine.as_ref() else { return Ok(()) };
        let mut wanted = Vec::new();
        let mut frames: Vec<FrameMaskKey> = Vec::new();
        let mut captures = Vec::new();
        for o in m.objects.values() {
            let Some((cinema, pos)) = &o.cinema else { continue };
            if !cinema.whole_screen() {
                continue;
            }
            let frame = pos.max(0.0).floor() as i32;
            let Some(w) = cinema.wipe_at(frame) else { continue };
            let crate::lcm::TrackKind::Wipe(wt) = &w.kind else { continue };
            let wipe = wt.wipe.min(38);
            let size = [cinema.size[0].max(1) as u32, cinema.size[1].max(1) as u32];
            if crate::wipe::is_mask(wipe) {
                wanted.push((wipe, wt.params, wt.reverse, size, wt.mask.clone()));
            } else if crate::wipe::is_frame_mask(wipe) {
                let (elapsed, time) = ((frame - w.start).max(0) as u64 * 1000 / 60, (w.duration.max(1) as u64) * 1000 / 60);
                frames.push((wipe, wt.params, wt.reverse, size, wt.mask.clone(), elapsed, time));
            } else if crate::wipe::needs_capture(wipe) {
                // The screens are captured once, on the first frame drawn
                // with this Wipe track.
                let started = self.cinema_images.get(&o.serial).is_some_and(|i| i.serial == Some(w.start as u32));
                let fx = Some((&o.track_fx, o.serial));
                let screen = cinema.screen_at(frame);
                let screens = (!started).then(|| (self.cinema_screen(cinema, pos.max(0.0), fx, screen), self.cinema_screen(cinema, pos.max(0.0), fx, !screen)));
                captures.push((o.serial, w.start as u32, wipe, size, screens));
            }
        }
        let live: Vec<u32> = captures.iter().map(|c| c.0).collect();
        for serial in self.cinema_images.keys().filter(|s| !live.contains(s)).copied().collect::<Vec<_>>() {
            if let Some(mut images) = self.cinema_images.remove(&serial) {
                images.release(h, self.client);
            }
        }
        for (serial, start, wipe, size, screens) in captures {
            let images = self.cinema_images.entry(serial).or_default();
            let (old, new) = screens.unwrap_or_default();
            images.step(h, self.client, start, wipe, size, &old, &new)?;
        }
        let Some(m) = self.machine.as_ref() else { return Ok(()) };
        if let Some(f) = m.flip.as_ref().filter(|f| f.time > 0) {
            let wipe = f.wipe.clamp(0, 38) as u8;
            if crate::wipe::is_frame_mask(wipe) {
                let [cw, ch] = self.config.canvas;
                frames.push((wipe, f.params, f.reverse, [cw, ch], f.source.clone(), f.elapsed.min(f.time), f.time));
            }
        }
        for key in wanted {
            if self.cinema_rules.borrow().contains_key(&key) {
                continue;
            }
            let (wipe, params, reverse, size, _) = key.clone();
            let rule = crate::wipe::rule(wipe, size, params[0], params[1], reverse, randomize_seed())?;
            let rgba: Vec<u8> = rule.levels.iter().flat_map(|v| [*v, *v, *v, 255]).collect();
            let id = CINEMA_RULE_BASE + self.cinema_rules.borrow().len() as u32 % 8;
            let entry = (h.upload_rgba(self.client, id, size[0], size[1], &rgba)?.relative().to_owned(), rule.vague);
            let mut rules = self.cinema_rules.borrow_mut();
            if rules.len() >= 8 {
                rules.clear();
            }
            rules.insert(key, entry);
        }
        let stale: Vec<FrameMaskKey> = self.frame_masks.keys().filter(|k| !frames.contains(k)).cloned().collect();
        for key in stale {
            if let Some(path) = self.frame_masks.remove(&key) {
                let _ = h.release_image_resource(self.client, &path);
            }
        }
        for key in frames {
            if self.frame_masks.contains_key(&key) {
                continue;
            }
            let (wipe, params, reverse, size, source, elapsed, time) = key.clone();
            let gray = if crate::wipe::reads_source(wipe) { Some(self.gray_plane(h, &source, size, reverse)?) } else { None };
            let rgba = crate::wipe::frame_mask(wipe, size, elapsed, time, params[0], params[1], reverse, gray.as_deref().map(|g| g.as_slice()))?;
            let path = h.upload_rgba(self.client, FRAME_MASK_UPLOAD, size[0], size[1], &rgba)?.relative().to_owned();
            self.frame_masks.insert(key, path);
        }
        if self.frame_masks.is_empty() {
            self.wipe_gray.clear();
        }
        Ok(())
    }

    /// The gray plane of a Shadow-family wipe: the Flip/track source decoded
    /// on the CPU and tiled (`wipe::source_gray`). Without a source, or when
    /// the named source is not in the project, the native plane stays 255
    /// (0x168CBC loads it only when it exists); the latter is logged.
    fn gray_plane(&mut self, h: &mut dyn HostServices, source: &str, size: [u32; 2], reverse: bool) -> Result<Arc<Vec<u8>>> {
        let key = (source.to_owned(), size, reverse);
        if let Some(g) = self.wipe_gray.get(&key) {
            return Ok(g.clone());
        }
        let asset = if source.is_empty() { None } else { lookup(&self.config.assets, source) };
        if asset.is_none() && !source.is_empty() {
            log::warn!("LiveMaker wipe source '{source}' is not in the project; drawing without it");
        }
        let plane = match asset {
            Some(asset) => {
                let bytes = h.read(self.client, &VfsPath::new(Mount::Asset, &asset)?).map_err(|e| anyhow::anyhow!("wipe source {asset}: {e}"))?;
                let image = crysirror_formats_arc::livemaker::decode_image_file(&asset, &bytes)?;
                let gray: Vec<u8> = image.rgba.chunks_exact(4).map(|p| ((u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2]) + 1) / 3) as u8).collect();
                crate::wipe::source_gray(size, Some((image.width, image.height, &gray)), reverse)?
            }
            None => crate::wipe::source_gray(size, None, reverse)?,
        };
        if self.wipe_gray.len() >= 4 {
            self.wipe_gray.clear();
        }
        let plane = Arc::new(plane);
        self.wipe_gray.insert(key, plane.clone());
        Ok(plane)
    }

    fn render(&mut self, h: &mut dyn HostServices) -> Result<()> {
        self.upload_fires(h)?;
        self.prepare_wipe_masks(h)?;
        let Some(m) = self.machine.as_ref() else { return Ok(()) };
        let mut wanted = BTreeMap::new();
        for (rank, o) in m.draw_order(m.primary).into_iter().enumerate() {
            self.scene_object(m, o, rank as i32 + 1, &mut wanted)?;
        }
        // Flip: the frozen outgoing frame and the incoming screen combine
        // through the wipe (crate::wipe).
        let mut fade_ops = Vec::new();
        let running = m.flip.as_ref().filter(|f| f.time > 0);
        let previous_scene = std::mem::replace(&mut self.scene, wanted.clone());
        if self.crossfade.is_some() && running.map(|f| f.serial) != self.crossfade {
            fade_ops.push(json!({"op":"end_crossfade","id":SNAPSHOT_LAYER}));
            self.crossfade = None;
        }
        if let Some(f) = running {
            let incoming = f.from ^ 1;
            wanted.clear();
            for (rank, o) in m.draw_order(incoming).into_iter().enumerate() {
                self.scene_object(m, o, rank as i32 + 1, &mut wanted)?;
            }
            self.scene = wanted.clone();
            if self.snapshot.as_ref().is_none_or(|(s, _)| *s != f.serial) {
                // A snapshot has one local root; the outgoing frame's
                // layers hang under a full-canvas group at the origin.
                let [cw, ch] = self.config.canvas;
                let mut frozen = vec![json!({"id":1,"rect":[0,0,cw,ch],"paint":{"kind":"group"}})];
                for put in previous_scene.values() {
                    let mut layer = put["layer"].clone();
                    layer["parent"] = json!(1);
                    frozen.push(layer);
                }
                self.snapshot = Some((f.serial, frozen));
            }
            let [cw, ch] = self.config.canvas;
            let old = json!({"kind":"snapshot","size":[cw,ch],"layers":self.snapshot.as_ref().unwrap().1});
            let wipe = f.wipe.clamp(0, 38) as u8;
            if self.last_wipe != f.serial {
                self.last_wipe = f.serial;
                *self.wipes_seen.entry(vm::WIPES[wipe as usize]).or_default() += 1;
            }
            if wipe == 1 && f.params == [0, 0] {
                let t = f.elapsed as f32 / f.time.max(1) as f32;
                let alpha = (255.0 * (1.0 - t)).round().clamp(0.0, 255.0) as u8;
                wanted.insert(SNAPSHOT_LAYER, json!({"op":"put","layer":{"id":SNAPSHOT_LAYER,"order":[i32::MAX / 2, 0],"rect":[0,0,cw,ch],
                    "opacity":alpha,"paint":old}}));
            } else if crate::wipe::is_mask(wipe) {
                for put in wanted.values_mut() {
                    put["layer"]["parent"] = json!(NEW_ROOT);
                }
                // The shared crossfade replaces its destination (`id`, the
                // outgoing frame) with its hidden `source` (the incoming
                // screen) where the rule level is below the phase.
                wanted.insert(NEW_ROOT, json!({"op":"put","layer":{"id":NEW_ROOT,"order":[0,0],"rect":[0,0,cw,ch],"visible":false,"paint":{"kind":"group"}}}));
                wanted.insert(SNAPSHOT_LAYER, json!({"op":"put","layer":{"id":SNAPSHOT_LAYER,"order":[i32::MAX / 2, 0],"rect":[0,0,cw,ch],"paint":old}}));
                if self.crossfade != Some(f.serial) {
                    let rule = crate::wipe::rule(wipe, [cw, ch], f.params[0], f.params[1], f.reverse, randomize_seed())?;
                    let rgba: Vec<u8> = rule.levels.iter().flat_map(|v| [*v, *v, *v, 255]).collect();
                    if let Some((_, old_rule)) = self.rule.take() {
                        let _ = h.release_image_resource(self.client, &old_rule);
                    }
                    let path = h.upload_rgba(self.client, RULE_UPLOAD, cw, ch, &rgba)?.relative().to_owned();
                    self.rule = Some((f.serial, path.clone()));
                    let begin = json!({"op":"begin_crossfade","id":SNAPSHOT_LAYER,"source":NEW_ROOT,"duration_ms":f.time,"external":true,
                        "rule":{"asset":path,"vague":rule.vague}});
                    fade_ops.push(begin);
                    self.crossfade = Some(f.serial);
                }
                fade_ops.push(json!({"op":"set_crossfade_elapsed","id":SNAPSHOT_LAYER,"elapsed_ms":f.elapsed.min(f.time)}));
            } else {
                if self.wipe_seed.0 != f.serial {
                    self.wipe_seed = (f.serial, randomize_seed());
                }
                let pieces = if crate::wipe::needs_capture(wipe) {
                    let incoming: Vec<Json> = wanted.values().map(|put| put["layer"].clone()).collect();
                    self.wipe_images.step(h, self.client, f.serial, wipe, [cw, ch], &self.snapshot.as_ref().unwrap().1, &incoming)?;
                    if self.wipe_images.ready(wipe) {
                        crate::wipe::pieces(wipe, [cw, ch], f.elapsed, f.time, f.params[0], f.params[1], f.reverse, self.wipe_seed.1)?
                    } else {
                        // The scene images arrive a few frames after the start.
                        vec![crate::wipe::Piece::full(crate::wipe::Src::Old, [cw, ch])]
                    }
                } else {
                    crate::wipe::pieces(wipe, [cw, ch], f.elapsed, f.time, f.params[0], f.params[1], f.reverse, self.wipe_seed.1)?
                };
                let mask = self.frame_masks.get(&(wipe, f.params, f.reverse, [cw, ch], f.source.clone(), f.elapsed.min(f.time), f.time)).cloned();
                if crate::wipe::is_frame_mask(wipe) && mask.is_none() {
                    bail!("Flip wipe {wipe}: this frame's mask was not prepared");
                }
                let new = pieces.iter().any(|p| p.src == crate::wipe::Src::New).then(|| {
                    let mut layers = vec![json!({"id":1,"rect":[0,0,cw,ch],"paint":{"kind":"group"}})];
                    for put in wanted.values() {
                        let mut layer = put["layer"].clone();
                        layer["parent"] = json!(1);
                        layers.push(layer);
                    }
                    json!({"kind":"snapshot","size":[cw,ch],"layers":layers})
                });
                wanted.clear();
                for (i, piece) in pieces.iter().enumerate() {
                    let paint = match piece.src {
                        crate::wipe::Src::Old => old.clone(),
                        crate::wipe::Src::New => new.clone().unwrap(),
                        crate::wipe::Src::Color([r, g, b]) => json!({"kind":"solid","color":[r,g,b,255]}),
                        src => {
                            let Some(path) = self.wipe_images.path(src) else { bail!("Flip wipe {wipe}: scene image {src:?} is not ready") };
                            json!({"kind":"image","asset":path,"tint":[255,255,255,255]})
                        }
                    };
                    let id = if i < 89 { WIPE_BASE + i as u32 } else { WIPE_EXTRA_BASE + i as u32 };
                    let mut layer = json!({"id":id,"order":[i32::MAX / 2, i],"rect":piece.rect,"opacity":piece.opacity,"paint":paint});
                    if let Some(uv) = piece.uv {
                        layer["uv"] = json!(uv);
                    }
                    if let Some(filter) = &piece.filter {
                        layer["filter"] = filter.clone();
                    }
                    if let Some(transform) = &piece.transform {
                        layer["transform"] = transform.clone();
                    }
                    piece_mask(&mut layer, piece, mask.as_ref());
                    if piece.rect[2] > 0.0 && piece.rect[3] > 0.0 {
                        wanted.insert(id, json!({"op":"put","layer":layer}));
                    }
                }
            }
        } else {
            self.snapshot = None;
            if self.wipe_images.serial.is_some() {
                self.wipe_images.release(h, self.client);
            }
            if let Some((_, rule)) = self.rule.take() {
                let _ = h.release_image_resource(self.client, &rule);
            }
        }
        let mut ops = Vec::new();
        // Descending ids: object layers (≥ LAYER_BASE) leave before the
        // wipe group that may parent them, whose removal takes its subtree.
        for id in self.layers.keys().rev() {
            if !wanted.contains_key(id) {
                ops.push(json!({"op":"remove","id":id}));
            }
        }
        for (id, put) in &wanted {
            if self.layers.get(id) != Some(put) {
                ops.push(put.clone());
            }
        }
        self.layers = wanted;
        // Crossfade ends go before removals, begins after the puts.
        let (ends, rest): (Vec<Json>, Vec<Json>) = fade_ops.into_iter().partition(|op| op["op"] == "end_crossfade");
        ops.splice(0..0, ends);
        ops.extend(rest);
        if !ops.is_empty() {
            h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({ "layers": ops }))?)?;
        }
        Ok(())
    }

    fn channel(&mut self, object: &str) -> Result<u32> {
        if let Some(c) = self.channels.get(object) {
            return Ok(*c);
        }
        let used: Vec<u32> = self.channels.values().copied().collect();
        let c = (SOUND_CHANNEL_BASE..SOUND_CHANNEL_BASE + MAX_SOUND_CHANNELS).find(|c| !used.contains(c)).context("LiveMaker sound channel budget")?;
        self.channels.insert(object.into(), c);
        Ok(c)
    }

    fn audio(&mut self, h: &mut dyn HostServices, sounds: Vec<Sound>) -> Result<()> {
        for sound in sounds {
            match sound {
                Sound::Play { object, source, looping, volume, start_frame } => {
                    let channel = self.channel(&object)?;
                    let Some(asset) = lookup(&self.config.assets, &source) else {
                        log::warn!("LiveMaker sound '{source}' is not in the project; skipped");
                        continue;
                    };
                    let request = AudioRequest::PlayAsset {
                        channel,
                        source: AudioAsset { path: VfsPath::new(Mount::Asset, &asset)?, frame_limit: None },
                        intro: None,
                        // Chart evidence: VOLUME 1000 is full scale.
                        parameters: AudioParameters { start_frame: Some(start_frame), looping, gain: (volume.clamp(0, 1000) as f32) / 1000.0, ..Default::default() },
                    };
                    match h.begin_audio(self.client, request) {
                        Ok(ticket) => {
                            self.audio_pending.insert(ticket, channel);
                            self.audio_sources.insert(ticket, format!("{object}\t{source}"));
                        }
                        Err(error) => log::warn!("LiveMaker sound '{source}' unavailable: {error}"),
                    }
                }
                Sound::Movie { object, source, looping, volume } => {
                    let Some(asset) = lookup(&self.config.assets, &source) else {
                        log::warn!("LiveMaker movie '{source}' is not in the project; skipped");
                        continue;
                    };
                    if let Some((id, _)) = self.movies.remove(&object) {
                        let _ = h.media_request(self.client, MediaRequest::Remove { id });
                    }
                    let id = self.next_media;
                    self.next_media += 1;
                    let gain = (volume.clamp(0, 1000) as f32) / 1000.0;
                    match h.media_request(self.client, MediaRequest::Play { id, asset, looping, audio: true, gain }) {
                        Ok(path) => {
                            log::info!("LiveMaker movie started: {object}\t{source}");
                            self.movies.insert(object, (id, path.relative().to_owned()));
                        }
                        Err(error) => log::warn!("LiveMaker movie '{source}' unavailable: {error}"),
                    }
                }
                Sound::Stop { object, fade_ms } if self.movies.contains_key(&object) => {
                    let _ = fade_ms;
                    if let Some((id, _)) = self.movies.remove(&object) {
                        h.media_request(self.client, MediaRequest::Remove { id })?;
                    }
                }
                Sound::Stop { object, fade_ms } => {
                    if let Some(channel) = self.channels.get(&object).copied() {
                        let request = if fade_ms > 0 {
                            AudioRequest::FadeGain { channel, gain: 0.0, fade_ms: fade_ms as f32, stop_after: true }
                        } else {
                            AudioRequest::Stop { channel, fade_ms: 0.0 }
                        };
                        if let Err(error) = h.submit_audio(self.client, request) {
                            log::warn!("LiveMaker sound stop '{object}': {error}");
                        }
                    }
                }
                Sound::Volume { object, volume } => {
                    if let Some(channel) = self.channels.get(&object).copied() {
                        let _ = h.submit_audio(self.client, AudioRequest::SetGain { channel, gain: (volume.clamp(0, 1000) as f32) / 1000.0, fade_ms: 0.0 });
                    }
                }
            }
        }
        let mut keep = BTreeMap::new();
        for (ticket, channel) in std::mem::take(&mut self.audio_pending) {
            let prepared = h.audio_preparation(self.client, ticket)?;
            match prepared.phase {
                AudioPreparePhase::Pending => {
                    keep.insert(ticket, channel);
                }
                AudioPreparePhase::Ready => {
                    h.release_audio(self.client, ticket)?;
                    if let Some(src) = self.audio_sources.remove(&ticket) {
                        log::info!("LiveMaker audio started on channel {channel}: {src}");
                        let (object, source) = src.split_once('\t').unwrap_or((&src, ""));
                        if self.started.len() < 4096 {
                            self.started.push((object.to_owned(), source.to_owned()));
                        }
                    }
                }
                AudioPreparePhase::Failed => {
                    h.release_audio(self.client, ticket)?;
                    self.audio_sources.remove(&ticket);
                    log::warn!("LiveMaker audio failed: {}", prepared.error.unwrap_or_default());
                }
            }
        }
        self.audio_pending = keep;
        self.movie_status = self
            .movies
            .iter()
            .map(|(name, (id, _))| match h.media_info(self.client, *id) {
                Ok(i) => format!("{name}: {:?} {}ms frames={} size={:?}", i.phase, i.position_ms, i.published_frames, i.size),
                Err(e) => format!("{name}: {e}"),
            })
            .collect();
        for (object, channel) in &self.channels {
            if let Ok(Some(info)) = h.audio_info(self.client, *channel) {
                let key = object.split('\u{1}').next().unwrap_or(object).to_owned();
                let slot = self.peaks.entry(key).or_insert(0.0);
                *slot = slot.max(info.source_peak);
            }
        }
        // Channels of freed sound objects return to the pool.
        if let Some(m) = &self.machine {
            // Cinema sound tracks are named `<cinema>\x01track<i>`.
            self.channels.retain(|name, _| m.objects.contains_key(name.split('\u{1}').next().unwrap_or(name)));
            let gone: Vec<String> = self.movies.keys().filter(|n| !m.objects.contains_key(*n)).cloned().collect();
            for name in gone {
                if let Some((id, _)) = self.movies.remove(&name) {
                    h.media_request(self.client, MediaRequest::Remove { id })?;
                }
            }
        }
        Ok(())
    }

    fn step_inner(&mut self, h: &mut dyn HostServices, frame: InputFrame, budget: u32) -> Result<VmYield> {
        if self.machine.is_none() {
            if self.boot.is_none() {
                self.begin_boot(h)?;
            }
            let Some(boot) = self.boot.as_mut().unwrap().try_take()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            self.boot = None;
            let entry = boot.project.init_lsb.clone();
            ensure!(!entry.is_empty(), "LiveMaker project names no first chart");
            let screen = if boot.project.screen[0] > 0 && boot.project.screen[1] > 0 {
                boot.project.screen
            } else {
                [self.config.canvas[0] as i32, self.config.canvas[1] as i32]
            };
            let mut machine = Machine::new(boot.pages, &entry, screen)?;
            machine.exit_page = boot.project.exit_lsb.clone();
            if let Some(display) = h.display_info() {
                machine.display_modes = crysirror_win32::user32::extra::display_modes(display.screen);
            }
            // The original save.dat; the JSON files of earlier CrySirror
            // builds are read only when it does not exist.
            let native = match h.read(self.client, &VfsPath::new(Mount::Save, &format!("livemaker/{}", crate::native_save::FILE))?) {
                Ok(bytes) => Some(bytes),
                Err(Error::NotFound) => None,
                Err(e) => bail!("LiveMaker save.dat: {e}"),
            };
            if let Some(file) = &native {
                let entries = crate::native_save::read_file(file)?;
                if let Some(raw) = crate::native_save::entry(&entries, crate::native_save::STATUS_ENTRY) {
                    machine.load_native_status(&crate::native_save::read_status(raw).context("save.dat status")?)?;
                }
            } else {
                match h.read(self.client, &VfsPath::new(Mount::Save, "livemaker/status.json")?) {
                    Ok(bytes) => machine.load_status(&bytes)?,
                    Err(Error::NotFound) => {}
                    Err(e) => bail!("LiveMaker status file: {e}"),
                }
                match h.read(self.client,&VfsPath::new(Mount::Save,"livemaker/read-pages.json")?) {
                    Ok(bytes) => machine.load_read_pages(&bytes)?,
                    Err(Error::NotFound) => {}
                    Err(e) => bail!("LiveMaker read flags: {e}"),
                }
            }
            for (name, value) in &boot.project.system_settings {
                let v = match value {
                    Param::Int(i) => Value::Int(*i),
                    Param::Float(f) => Value::Float(*f),
                    Param::Flag(b) => Value::Flag(*b != 0),
                    Param::Str(s) | Param::Var(s) => Value::Str(s.clone()),
                };
                machine.declare_status(name, v)?;
            }
            self.machine = Some(machine);
            self.project = Some(boot.project);
            self.measure = h.text_measurement(self.client).ok();
        }
        let now = h.now_ms();
        let mut input = input_of(&frame, self.last_down);
        self.last_down = frame.buttons_down;
        // Window menu bar (終了 / 画面切替) and the window mode.
        let title = self.project.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        let command = self.window_menu.tick(h, self.client, self.config.canvas, &self.config.font, &title, input.pointer)?;
        if self.window_menu.modal() || self.window_menu.covers(input.pointer) {
            input = Input { pointer: input.pointer, ..Input::default() };
        }
        if let Some(fs) = h.window_fullscreen(self.client)? {
            self.fullscreen = Some(fs);
            self.machine.as_mut().unwrap().set_system_value("@fullscr", Value::Flag(fs));
        }
        match command {
            Some(crate::window_menu::Command::Close) => self.machine.as_mut().unwrap().close(),
            Some(crate::window_menu::Command::ToggleFullScreen) => {
                let next = !self.fullscreen.unwrap_or(false);
                h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"ui":[{"op":"set_fullscreen","enabled":next}]}))?)?;
                self.fullscreen = Some(next);
                self.machine.as_mut().unwrap().set_system_value("@fullscr", Value::Flag(next));
            }
            None => {}
        }
        let machine = self.machine.as_mut().unwrap();
        self.editors.read(h,self.client,machine,&input)?;
        let mut bridge = Bridge {
            actions:&mut self.actions,
            h,
            client: self.client,
            assets: &mut self.config.assets,
            capture: &mut self.capture,
            extraction: &mut self.extraction,
            wallpaper: &mut self.wallpaper,
            pool: self.pool.as_ref().expect("boot creates worker"),
            sizes: &mut self.sizes,
            channels: &self.channels,
            pending: &self.audio_pending,
            movies: &self.movies,
            font: &self.config.font,
        };
        let outcome = machine.step(now, input, budget, &mut bridge);
        // A chart write of @FullScr requests that window mode.
        let wanted = machine.system_value("@fullscr").map(Value::truthy);
        if let Some(want) = wanted.filter(|w| Some(*w) != self.fullscreen) {
            h.submit_engine(self.client, 1, &serde_json::to_vec(&json!({"ui":[{"op":"set_fullscreen","enabled":want}]}))?)?;
            self.fullscreen = Some(want);
        }
        self.editors.publish(h,self.client,machine,&self.config.font)?;
        let sounds = std::mem::take(&mut machine.sounds);
        self.audio(h, sounds)?;
        self.render(h)?;
        let outcome = outcome?;
        if let crate::capture::Capture::Requested {screen, ..} = self.capture {
            let m = self.machine.as_ref().unwrap();
            let mut back = BTreeMap::new();
            let layers = if screen == m.primary {
                &self.layers
            } else {
                for (i, object) in m.draw_order(screen).into_iter().enumerate() {
                    self.scene_object(m, object, i as i32 + 1, &mut back)?;
                }
                &back
            };
            self.capture.submit(h, self.client, self.config.canvas, layers.values().cloned())?;
        }
        Ok(match outcome {
            Yield::Budget => VmYield::BudgetExhausted,
            Yield::Frame => VmYield::WaitUntil(now + 16),
            Yield::Halted => VmYield::Halted,
        })
    }
}

impl VmAdapter for LiveMakerVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }
    fn preparation_pending(&self) -> bool {
        self.machine.is_none() && self.error.is_none()
    }
    fn instruction_budget(&self) -> u32 {
        // LiveNovel charts spin in polling loops (`While Not(flag)`); a
        // frame runs enough commands for event handlers to complete.
        20_000
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn step(&mut self, h: &mut dyn HostServices, input: InputFrame, budget: u32) -> crysirror_core::Result<VmYield> {
        self.step_inner(h, input, budget).map_err(|e| {
            let message = format!("{e:#}");
            self.error = Some(message.clone());
            Error::Io(message)
        })
    }
    /// A window close runs the exit chart first (engine destructor); the
    /// LPB exit confirmation text is not shown (no host dialog service).
    fn request_close(&mut self) -> bool {
        match self.machine.as_mut() {
            Some(m) if !m.halted() => {
                m.close();
                true
            }
            _ => false,
        }
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("LiveMaker framework snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("LiveMaker framework snapshot"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        let m = self.machine.as_ref();
        let texts: Vec<String> = m
            .map(|m| {
                m.objects
                    .values()
                    .filter_map(|o| o.mes.as_ref().map(|mes| (o, mes)))
                    .map(|(o, mes)| {
                        let t: String = mes.visible().into_iter().filter_map(|i| if let Item::Char(c) = i { Some(*c) } else { None }).collect();
                        format!("{}[{}/{}{}]: {t}", o.name, mes.page, mes.pages.len(), if mes.playing { " playing" } else { "" })
                    })
                    .collect()
            })
            .unwrap_or_default();
        serde_json::to_vec(&json!({
            "adapter": ENGINE_ID,
            "mode": "adopt",
            "project": self.project.as_ref().map(|p| p.name.clone()),
            "lsb_version": self.project.as_ref().map(|p| p.version),
            "stack": m.map(Machine::stack),
            "executed": m.map(|m| m.executed),
            "objects": m.map(|m| m.objects.len()),
            "object_list": m.map(|m| m.objects.values().take(80).map(|o| format!("{} {:?}{}", o.name, o.kind, if m.shown(o).is_some() { "" } else { " (hidden)" })).collect::<Vec<_>>()),
            "last_page": m.and_then(|m| m.last_position()),
            "primary": m.map(|m| m.primary),
            "flip": m.and_then(|m| m.flip.as_ref().map(|f| format!("{} {}/{}", vm::WIPES[f.wipe as usize], f.elapsed, f.time))),
            "boxes": texts,
            "history": m.map(|m| m.history_count("")),
            "channels": self.channels.len(),
            "audio_started": self.started.len(),
            "audio_peaks": self.peaks,
            "movies": self.movie_status,
            "wipes": self.wipes_seen,
            "audio_last": self.started.last().map(|(o, s)| format!("{o}: {s}")),
            "error": self.error,
        }))
        .unwrap_or_default()
    }
}

pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))
}
struct Factory;
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &crysirror_runtime::model::ClientSpec) -> Result<Box<dyn VmAdapter>> {
        if !spec.program.is_empty() {
            bail!("LiveMaker executes native LSB charts, not data actions");
        }
        Ok(Box::new(LiveMakerVm::new(client, serde_json::from_value(spec.config.clone())?)?))
    }
}

#[cfg(test)]
mod paint_schema_tests {
    use serde_json::json;

    #[test]
    fn styled_glyph_run_matches_the_shared_paint() {
        // Same shape as `LiveMakerVm::line_paint`.
        let style = json!({"bold":true,"italic":true,"underline":false,"strikeout":true});
        let paint = json!({"kind":"glyph_run","font":"f","size":24.0,"color":[255,255,255,255],
            "glyphs":[{"character":"字","baseline":[0.0,20.0],"style":style}]});
        let p: crysirror_scene::layer::Paint = serde_json::from_value(paint).unwrap();
        let crysirror_scene::layer::Paint::GlyphRun { glyphs, .. } = p else { panic!("glyph run") };
        let s = glyphs[0].style.unwrap();
        assert!(s.bold && s.italic && s.strikeout && !s.underline);
    }
}
