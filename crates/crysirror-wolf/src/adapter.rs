// SPDX-License-Identifier: MPL-2.0
//! Session adapter: loads the project from `Data/`, starts at the system
//! database's first position, runs one frame per tick at 60 Hz and presents
//! draws and sound through the host services.
use crate::data::{common_event::CommonEvents, database::Database, game_dat::GameDat, map::Map, tileset::Tilesets};
use crate::game::{Game, Project, Sound, KEY_CANCEL, KEY_DOWN, KEY_LEFT, KEY_OK, KEY_RIGHT, KEY_SUB, KEY_UP};
use crate::gfx::Assets;
use crate::render::Renderer;
use crate::step::{Outcome, frame};
use crate::vars::Vars;
use anyhow::{Context, Result};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, HostServices, InputFrame, PcmBus, buttons as b},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::layer_presenter::{Frame as PFrame, Presenter};
use serde::Deserialize;
use std::{collections::HashMap, rc::Rc, sync::Arc};

#[derive(Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Font family override (otherwise Game.dat's font).
    #[serde(default)]
    pub font: Option<String>,
}

const SYSTEM_DEFAULTS: [(usize, i32); 23] = [
    (1, -1), (2, -1), (3, -1), (4, -1), (9, 120), (10, 1), (11, 1_000_000), (14, 1), (15, 16), (16, 5),
    (17, -1), (18, -1), (19, -1), (25, -1), (37, 2), (42, 1), (61, -1), (65, 255), (66, -1), (163, 1),
    (0, 0), (7, 0), (24, 0),
];

// Audio channels: BGM, BGS channels 0–7, SE channels 1–16 (140 int 6),
// and a pool for SE without a channel.
const BGM: u32 = 0;
const BGS: u32 = 1;
const BGS_CHANNELS: u32 = 8;
const SE_NUMBERED: u32 = BGS + BGS_CHANNELS;
const SE_NUMBERED_COUNT: u32 = 16;
const FIRST_SE: u32 = SE_NUMBERED + SE_NUMBERED_COUNT;
const SE_CHANNELS: u32 = 16;

struct Running {
    assets: Rc<Assets>,
    game: Game,
    renderer: Renderer,
    presenter: Presenter,
    maps: HashMap<i32, Rc<Map>>,
    tickets: Vec<u64>,
    next_se: u32,
    next_time: u64,
    /// A transfer waiting for its screen capture (130 transition modes).
    pending_transfer: Option<(i32, i32, i32, u8)>,
    /// The host text-input session of a 122 keyboard entry.
    text_session: Option<crysirror_core::service::TextInputSessionHandle>,
}

pub struct Adapter {
    client: ClientId,
    config: Config,
    run: Option<Running>,
    ended: bool,
    frames: u64,
    location: serde_json::Value,
}

fn load_project(assets: &Assets) -> Result<(Rc<Project>, Vars)> {
    let read = |p: &str| assets.data(&format!("BasicData/{p}")).with_context(|| format!("BasicData/{p}"));
    let game = GameDat::parse(&read("Game.dat")?).context("Game.dat")?;
    let commons = CommonEvents::parse(&read("CommonEvent.dat")?).context("CommonEvent.dat")?;
    let tilesets = Tilesets::parse(&read("TileSetData.dat")?).context("TileSetData.dat")?;
    let db = |n: &str| -> Result<Database> { Database::parse(&read(&format!("{n}.project"))?, &read(&format!("{n}.dat"))?).with_context(|| n.to_owned()) };
    let (user, changeable, sysdb) = (db("DataBase")?, db("CDataBase")?, db("SysDatabase")?);
    let n = commons.events.len();
    let vars = Vars::new(user, changeable, sysdb, n);
    Ok((Rc::new(Project::new(game, commons, tilesets)), vars))
}

impl Running {
    fn map(&mut self, id: i32) -> Result<Rc<Map>> {
        if let Some(m) = self.maps.get(&id) {
            return Ok(m.clone());
        }
        let file = self.game.vars.sysdb.string(0, id.max(0) as usize, 0);
        anyhow::ensure!(!file.is_empty(), "map {id} has no file in the system database");
        let map = Rc::new(Map::parse(&self.assets.data(&file)?).with_context(|| file.clone())?);
        self.maps.insert(id, map.clone());
        Ok(map)
    }
    fn transfer(&mut self, id: i32, x: i32, y: i32) -> Result<()> {
        if id != self.game.map_id {
            let map = self.map(id)?;
            self.game.enter_map(id, map);
            self.map_settings(id);
        }
        self.game.player.x = x;
        self.game.player.y = y;
        self.game.player.off = [0.; 2];
        self.game.player.moving = false;
        for m in &mut self.game.party {
            m.x = x;
            m.y = y;
        }
        log::info!("WOLF: map {id} at ({}, {})", x / 2, y / 2);
        Ok(())
    }
    /// Map settings (system database type 0): BGM (field 1, file field
    /// 5), BGS (2, 6) and panorama (4, 7). −1 keeps the current one, −2
    /// stops it, −3 uses the file field ("file, volume, frequency, loop"
    /// lines), others are list numbers (inference from the sample maps:
    /// the title map uses −3 and −2, the others −1).
    fn map_settings(&mut self, id: i32) {
        let db = &self.game.vars.sysdb;
        let row = id.max(0) as usize;
        for (kind, field, file_field) in [(0u8, 1, 5), (1u8, 2, 6)] {
            let n = db.int(0, row, field);
            let sound = match n {
                -1 => continue,
                -2 => Sound::Stop { kind, fade_frames: 0, channel: 0 },
                -3 => {
                    let spec = db.string(0, row, file_field);
                    let mut lines = spec.lines();
                    let file = lines.next().unwrap_or("").trim().to_owned();
                    let num = |s: Option<&str>, d: i32| s.map_or(d, crysirror_wolf_parse);
                    let (volume, frequency, loop_ms) = (num(lines.next(), 100), num(lines.next(), 100), num(lines.next(), 0));
                    Sound::Play { kind, file, volume, frequency, loop_ms, start_ms: 0, fade_frames: 0, pan: 0, channel: 0 }
                }
                n => {
                    let t = kind as usize + 1;
                    let n = n as usize;
                    Sound::Play { kind, file: db.string(t, n, 0), volume: db.int(t, n, 1), frequency: db.int(t, n, 2), loop_ms: db.int(t, n, 3), start_ms: 0, fade_frames: 0, pan: 0, channel: 0 }
                }
            };
            self.game.sounds.push(sound);
        }
        match db.int(0, row, 4) {
            -1 => {}
            -2 => {
                self.game.vars.set_sys(66, -1);
            }
            -3 => {
                let spec = db.string(0, row, 7);
                if self.game.vars.system_strings.len() <= 30 {
                    self.game.vars.system_strings.resize(31, String::new());
                }
                self.game.vars.system_strings[30] = spec;
            }
            n => self.game.vars.set_sys(66, n),
        }
    }

    /// The loop start frame of a BGM/BGS: `loop_ms` at the file's rate,
    /// or the `LOOPSTART` tag in the first kilobyte when it is 0 (manual
    /// `04ev_sound`).
    fn loop_frames(&mut self, file: &str, loop_ms: i32) -> u64 {
        let Some(bytes) = self.assets.read_file(&format!("Data/{file}")) else { return 0 };
        if loop_ms <= 0 {
            let head = &bytes[..bytes.len().min(1024)];
            let tag = b"LOOPSTART=";
            return head.windows(tag.len()).position(|w| w == tag).map_or(0, |i| {
                head[i + tag.len()..].iter().take_while(|b| b.is_ascii_digit()).fold(0u64, |a, b| a * 10 + u64::from(b - b'0'))
            });
        }
        let ext = file.rsplit('.').next().map(str::to_ascii_lowercase);
        let rate = crysirror_audio::decoder::open_memory(bytes.into(), ext.as_deref()).map_or(44_100, |s| s.sample_rate());
        loop_ms as u64 * u64::from(rate) / 1000
    }

    fn sounds(&mut self, client: ClientId, h: &mut dyn HostServices) -> Result<()> {
        let mut keep = Vec::new();
        for t in std::mem::take(&mut self.tickets) {
            let st = h.audio_preparation(client, t)?;
            match st.phase {
                AudioPreparePhase::Pending => keep.push(t),
                AudioPreparePhase::Failed => {
                    h.release_audio(client, t)?;
                    log::warn!("WOLF audio channel {}: {}", st.channel, st.error.unwrap_or_default());
                }
                _ => h.release_audio(client, t)?,
            }
        }
        self.tickets = keep;
        for s in std::mem::take(&mut self.game.sounds) {
            let frames_ms = |f: i32| f.max(0) as f32 * 1000. / 60.;
            match s {
                Sound::Stop { kind, fade_frames, channel } => {
                    let channels: Vec<u32> = match (kind, channel) {
                        (0, _) => vec![BGM],
                        (1, c) if c < 0 => (BGS..BGS + BGS_CHANNELS).collect(),
                        (1, c) => vec![BGS + (c as u32).min(BGS_CHANNELS - 1)],
                        (_, c) if c < 0 => (SE_NUMBERED..FIRST_SE + SE_CHANNELS).collect(),
                        (_, 0) => (FIRST_SE..FIRST_SE + SE_CHANNELS).collect(),
                        (_, c) => vec![SE_NUMBERED + (c as u32 - 1).min(SE_NUMBERED_COUNT - 1)],
                    };
                    for ch in channels {
                        h.submit_audio(client, AudioRequest::Stop { channel: ch, fade_ms: frames_ms(fade_frames) })?;
                    }
                }
                Sound::Play { kind, file, volume, frequency, loop_ms, start_ms, fade_frames, pan, channel } => {
                    if file.is_empty() {
                        continue;
                    }
                    let Some(path) = self.assets.audio(&file) else {
                        log::warn!("WOLF: sound {file} not found");
                        continue;
                    };
                    let ch = match kind {
                        0 => BGM,
                        1 => BGS + (channel.max(0) as u32).min(BGS_CHANNELS - 1),
                        _ if channel > 0 => SE_NUMBERED + (channel as u32 - 1).min(SE_NUMBERED_COUNT - 1),
                        _ => {
                            let ch = FIRST_SE + self.next_se;
                            self.next_se = (self.next_se + 1) % SE_CHANNELS;
                            ch
                        }
                    };
                    let looping = kind < 2;
                    let loop_start = if looping { self.loop_frames(&file, loop_ms) } else { 0 };
                    let params = AudioParameters {
                        gain: (volume.clamp(0, 400) as f32 / 100.).powi(2),
                        rate: frequency.clamp(10, 400) as f32 / 100.,
                        pan: (pan as f32 / 255. + 1.) / 2.,
                        looping,
                        loop_start,
                        start_ms: start_ms.max(0) as u64,
                        fade_ms: frames_ms(fade_frames),
                        // A BGM/BGS already playing the same file only takes
                        // the new volume and frequency (manual `04ev_sound`).
                        restart: !looping,
                        bus: if looping { PcmBus::Music } else { PcmBus::Sfx },
                        ..Default::default()
                    };
                    // A sound the host cannot play (e.g. MIDI without a
                    // SoundFont) is reported, not fatal.
                    match h.begin_audio(client, AudioRequest::PlayAsset { channel: ch, source: AudioAsset { path, frame_limit: None }, intro: None, parameters: params }) {
                        Ok(t) => self.tickets.push(t),
                        Err(e) => log::warn!("WOLF: sound {file}: {e}"),
                    }
                }
            }
        }
        Ok(())
    }
}

/// Feeds a 122 keyboard entry from the host's text input: committed text
/// is appended (within the byte limit), Backspace deletes, Enter commits
/// and Escape cancels when allowed. While an entry is open the game sees no
/// key presses.
fn keyboard_entry(r: &mut Running, h: &mut dyn HostServices, client: ClientId, input: &InputFrame) -> Result<()> {
    use crysirror_core::service::TextInputSessionSpec;
    let Some(entry) = r.game.keyboard.as_mut() else {
        if let Some(s) = r.text_session.take() {
            h.release_text_input_session(client, s)?;
        }
        return Ok(());
    };
    if entry.result.is_some() {
        return Ok(());
    }
    if r.text_session.is_none() {
        let [w, hgt] = r.game.project.screen;
        let spec = TextInputSessionSpec { capture: true, ime_allowed: true, cursor_area: Some([16, hgt as i32 / 2, w as i32 - 32, 24]), ..Default::default() };
        match h.open_text_input_session(client, spec) {
            Ok(s) => r.text_session = Some(s),
            Err(e) => log::warn!("WOLF: no text input for keyboard entry: {e}"),
        }
    }
    if let Some(s) = r.text_session
        && let Ok(t) = h.take_text_input_committed(client, s)
    {
        for c in t.chars().filter(|c| !c.is_control()) {
            if entry.text.len() + c.len_utf8() <= entry.max_bytes {
                entry.text.push(c);
            }
        }
    }
    let pressed = input.buttons_pressed;
    if pressed & b::BACKSPACE != 0 {
        entry.text.pop();
    }
    if pressed & b::ENTER != 0 {
        entry.result = Some(Some(entry.text.clone()));
    } else if pressed & b::ESCAPE != 0 && entry.cancellable {
        entry.result = Some(None);
    }
    r.game.keys = crate::game::Keys::default();
    Ok(())
}

fn crysirror_wolf_parse(s: &str) -> i32 {
    crate::vars::parse_int(s)
}

fn keys_of(input: &InputFrame) -> (u64, u64) {
    let map = |m: u64| -> u64 {
        let mut k = 0;
        for (host, key) in [
            (b::DOWN, KEY_DOWN),
            (b::LEFT, KEY_LEFT),
            (b::RIGHT, KEY_RIGHT),
            (b::UP, KEY_UP),
            (b::ENTER | b::SPACE | b::KEY_Z, KEY_OK),
            (b::ESCAPE | b::KEY_C | b::MOUSE_RIGHT, KEY_CANCEL),
            (b::SHIFT, KEY_SUB),
        ] {
            if m & host != 0 {
                k |= key;
            }
        }
        k
    };
    (map(input.buttons_down), map(input.buttons_pressed))
}

impl Adapter {
    fn start(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let storage = h.storage(self.client)?;
        let assets = Rc::new(Assets::new(self.client, storage));
        let (project, mut vars) = load_project(&assets)?;
        // Initial system variables (`Game.exe` 3.739 `0x95F0E0`, mapped to
        // variable numbers through the reader `0x9E9230`); the font size
        // (Sys8) follows the tile size, choice padding (Sys26/27) 8.
        for (i, v) in SYSTEM_DEFAULTS {
            vars.set_sys(i, v);
        }
        vars.set_sys(8, (project.tile as i32).max(12));
        vars.set_sys(26, 8);
        vars.set_sys(27, 8);
        let font = self.config.font.clone().unwrap_or_else(|| project.game.font.clone());
        log::info!("WOLF project {:?}: {}×{}, {} px tiles, {} common events, font {font}", project.game.title, project.screen[0], project.screen[1], project.tile, project.commons.len());
        h.request_canvas_size(self.client, project.screen)?;
        let fonts = h.font_library(self.client).ok();
        let font = fonts.as_ref().and_then(|f| {
            [font.as_str(), "MS Gothic", "ＭＳ ゴシック", "Hiragino Sans", "Noto Sans CJK JP"].into_iter().find_map(|n| f.resolve_alias(n).ok().flatten())
        }).unwrap_or_else(|| "default".into());
        log::info!("WOLF font resolved to {font}");
        let mut renderer = Renderer::new(self.client, font);
        renderer.meta = match h.image_metadata(self.client) {
            Ok(m) => Some(m),
            Err(e) => {
                log::warn!("WOLF: no image metadata service: {e}");
                None
            }
        };
        if fonts.is_none() {
            log::warn!("WOLF: no font library");
        }
        renderer.fonts = fonts;
        let seed = h.now_ms() ^ 0x9e37_79b9_7f4a_7c15;
        let mut game = Game::new(project, vars, seed);
        game.saves = Some(Rc::new(Store { storage: assets.storage.clone() }));
        game.assets = Some(assets.clone());
        let sizes = assets.clone();
        game.image_size = Some(Rc::new(move |path: &str| sizes.image(path).map(|i| (i.width() as i32, i.height() as i32))));
        let mut r = Running { assets, game, renderer, presenter: Presenter::default(), maps: HashMap::new(), tickets: Vec::new(), next_se: 0, next_time: 0, text_session: None, pending_transfer: None };
        // Start position: system database type 7, datum 0.
        let (map, x, y) = (r.game.vars.sysdb.int(7, 0, 0), r.game.vars.sysdb.int(7, 0, 1), r.game.vars.sysdb.int(7, 0, 2));
        r.transfer(map, 2 * x, 2 * y)?;
        self.run = Some(r);
        Ok(())
    }

    fn tick(&mut self, h: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        if self.ended {
            return Ok(VmYield::Halted);
        }
        if self.run.is_none() {
            self.start(h)?;
        }
        let client = self.client;
        let r = self.run.as_mut().unwrap();
        if !r.presenter.finish_freeze(client, h)? {
            return Ok(VmYield::BudgetExhausted);
        }
        if let Some((map, x, y, mode)) = r.pending_transfer.take() {
            if let Err(e) = r.transfer(map, x, y) {
                log::error!("WOLF: transfer to map {map}: {e:#}");
            }
            let (ty, frames, _) = r.game.fx.transition_setting;
            let frames = if frames == 0 { 20 } else { frames };
            if mode >= 2 {
                r.game.fx.blackout = frames / 2;
            }
            let rule = usize::try_from(ty).ok().map(|t| r.game.vars.sysdb.string(11, t, 0)).filter(|f| !f.is_empty());
            r.game.fx.transition = Some(crate::game::Transition { rule, frames, elapsed: 0 });
        }
        let (down, pressed) = keys_of(&input);
        let auto = std::mem::take(&mut r.game.auto_keys);
        let (down, pressed) = (down | auto, pressed | auto);
        let released = r.game.raw_keys.down & !down;
        r.game.raw_keys = crate::game::Keys { down, pressed, released };
        let ban = r.game.ban_game;
        r.game.keys = crate::game::Keys { down: down & !ban, pressed: pressed & !ban, released: released & !ban };
        keyboard_entry(r, h, client, &input)?;
        match frame(&mut r.game) {
            Outcome::Continue => {}
            Outcome::Transfer { map, x, y, mode } => {
                // With a transition the old screen is captured first; the
                // move happens on the next frame and the transition runs
                // from the capture (manual `04ev_movepos`).
                if mode == 0 {
                    if let Err(e) = r.transfer(map, x, y) {
                        log::error!("WOLF: transfer to map {map}: {e:#}");
                    }
                } else {
                    r.game.fx.freeze_pending = true;
                    r.game.fx.frozen_shown = true;
                    r.pending_transfer = Some((map, x, y, mode));
                }
            }
            Outcome::Title => {
                self.run = None;
                return Ok(VmYield::BudgetExhausted);
            }
            Outcome::End => {
                self.ended = true;
                return Ok(VmYield::Halted);
            }
            Outcome::Save { name, save } => {
                if let Err(e) = save_or_load(r, &name, save) {
                    log::error!("WOLF: save {name}: {e:#}");
                }
            }
        }
        r.sounds(client, h)?;
        let draws = r.renderer.frame(&r.game, &r.assets).draws;
        let fx = &mut r.game.fx;
        let freeze = std::mem::take(&mut fx.freeze_pending);
        let (frozen_alpha, rule) = match &fx.transition {
            Some(t) => {
                let rule = t.rule.as_ref().and_then(|f| r.assets.image(f)).map(|img| crysirror_runtime::layer_presenter::RuleFrame { id: img.id, pixels: img.pixels.clone(), progress: t.progress(), vague: 64 });
                let alpha = if rule.is_some() { 255 } else { (255. * (1. - t.progress())) as u8 };
                (if freeze { 0 } else { alpha.max(1) }, rule)
            }
            // Frozen until the capture exists (the frame that asks for it
            // shows live content).
            None if fx.frozen_shown && !freeze => (255, None),
            None => (0, None),
        };
        let brightness = if fx.blackout > 0 { 0 } else { 255 };
        let pf = PFrame { rule, size: r.game.project.screen, freeze, frozen_alpha, brightness, rate: 60, draws };
        r.presenter.present(client, h, pf)?;
        self.frames += 1;
        if self.frames % 30 == 0 {
            let g = &r.game;
            let pictures: Vec<String> = g.pictures.iter().map(|(n, p)| format!("{n}:{}:{:?}@{},{}~{:?} o{}:{}", p.kind, p.divide, p.x, p.y, { let d = crate::picfx::compose(p); [d.x, d.y] }, p.opacity, if p.kind == 2 { p.text.chars().take(48).collect::<String>() } else { p.file.clone() })).collect();
            let loc = serde_json::json!({"map": g.map_id, "x": g.player.x / 2, "y": g.player.y / 2, "event": g.main.is_running(), "message": g.message.as_ref().map(|m| m.text.chars().take(40).collect::<String>()), "choice": g.choice.as_ref().map(|c| c.options.clone()), "pictures": pictures, "glyphs_pending": r.renderer.glyphs.pending(), "player": [g.player.graphic.clone(), g.player.x.to_string(), g.player.y.to_string(), format!("{:?}", g.camera)], "party": g.party.len(), "ban": [g.ban_game, g.ban_command], "sys": [g.vars.sys(1), g.vars.sys(2), g.vars.sys(3), g.vars.sys(4), g.vars.sys(8), g.vars.sys(26), g.vars.sys(27)]});
            if loc != self.location {
                log::info!("WOLF frame {} {}", self.frames, loc);
                self.location = loc;
            }
        }
        let now = h.now_ms();
        if r.next_time == 0 || now.saturating_sub(r.next_time) > 100 {
            r.next_time = now;
        }
        r.next_time += if self.frames % 3 == 0 { 16 } else { 17 };
        Ok(VmYield::WaitUntil(r.next_time))
    }
}

struct Store {
    storage: Arc<dyn crysirror_core::service::ClientStorage>,
}
impl Store {
    fn path(name: &str) -> Result<VfsPath> {
        let key = crate::save::key(name).with_context(|| format!("save file name {name:?}"))?;
        Ok(VfsPath::new(Mount::Save, &format!("slots/{key}.json"))?)
    }
}
impl crate::game::SaveStore for Store {
    fn read(&self, name: &str) -> Option<serde_json::Value> {
        let path = Self::path(name).ok()?;
        if !self.storage.exists(&path) {
            return None;
        }
        let reader = self.storage.open_read(&path).ok()?;
        serde_json::from_slice(&crysirror_resource::io::read_all(reader.as_ref(), 64 << 20).ok()?).ok()
    }
    fn write(&self, name: &str, value: &serde_json::Value) -> Result<()> {
        self.storage.write_atomic(&Self::path(name)?, &serde_json::to_vec(value)?)?;
        Ok(())
    }
}

/// 220: saves or loads the play under the save's file name (see `save`).
/// A load restores into the live state only after the record validated.
fn save_or_load(r: &mut Running, name: &str, save: bool) -> Result<()> {
    let store = Store { storage: r.assets.storage.clone() };
    use crate::game::SaveStore;
    if save {
        store.write(name, &crate::save::snapshot(&r.game))?;
    } else {
        let v = store.read(name).with_context(|| format!("no readable save {name}"))?;
        crate::save::restore_vars(&mut r.game, &v)?;
        r.game.main.stack.clear();
        let (map, x, y) = (v["map"].as_i64().unwrap_or(0) as i32, v["x"].as_i64().unwrap_or(0) as i32, v["y"].as_i64().unwrap_or(0) as i32);
        r.game.map_id = -1;
        r.transfer(map, x, y)?;
        r.game.vars.map_self = crate::save::map_self(&v);
    }
    if let Some(n) = crate::save::slot_number(name) {
        r.game.vars.set_sys(25, n);
    }
    Ok(())
}

impl VmAdapter for Adapter {
    fn preparation_pending(&self) -> bool {
        false
    }
    fn engine_id(&self) -> &'static str {
        "wolf"
    }
    fn snapshot_schema(&self) -> u32 {
        0
    }
    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({"frames": self.frames, "location": self.location})).unwrap_or_default()
    }
    fn step(&mut self, h: &mut dyn HostServices, input: InputFrame, _budget: u32) -> crysirror_core::Result<VmYield> {
        self.tick(h, input).map_err(|e| Error::Io(format!("{e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("WOLF RPG Editor VM snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("WOLF RPG Editor VM snapshot"))
    }
}

struct Factory;
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &crysirror_runtime::model::ClientSpec) -> Result<Box<dyn VmAdapter>> {
        let config: Config = serde_json::from_value(spec.config.clone()).context("WOLF RPG Editor configuration")?;
        Ok(Box::new(Adapter { client, config, run: None, ended: false, frames: 0, location: serde_json::Value::Null }))
    }
}

pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register("wolf", Arc::new(Factory))
}
