// SPDX-License-Identifier: MPL-2.0
//! Play state: the loaded project, the current map with its event
//! characters, the player and party, pictures, screen effects, message and
//! choice windows, and the interpreters (the foreground event, parallel map
//! events and parallel common events).
//!
//! Positions are kept in half tiles (WOLF's "precise" coordinates); a
//! character moving one tile advances two half tiles over its move frames.
use crate::data::command::Command;
use crate::data::common_event::CommonEvents;
use crate::data::game_dat::GameDat;
use crate::data::map::{Map, Page};
use crate::data::tileset::Tilesets;
use crate::interp::{Frame, Interp, Origin};
use crate::vars::{EventRef, Scope, Vars, World};
use std::rc::Rc;

/// Page trigger kinds (page byte 0).
pub const TRIGGER_ACTION: u8 = 0;
pub const TRIGGER_AUTO: u8 = 1;
pub const TRIGGER_PARALLEL: u8 = 2;
pub const TRIGGER_PLAYER_TOUCH: u8 = 3;
pub const TRIGGER_EVENT_TOUCH: u8 = 4;

/// Page option flags.
pub const PAGE_IDLE_ANIM: u8 = 0x01;
pub const PAGE_MOVE_ANIM: u8 = 0x02;
pub const PAGE_FIXED_DIR: u8 = 0x04;
pub const PAGE_THROUGH: u8 = 0x08;
pub const PAGE_ABOVE: u8 = 0x10;
pub const PAGE_COLLISION: u8 = 0x20;
pub const PAGE_HALF_UP: u8 = 0x40;

/// Tile flags (`Game.exe` 3.739 `0x9FFDB0`, `0x9FFA80`).
pub const TILE_BLOCK: u32 = 0x0f;
pub const TILE_QUARTERS: u32 = 0x20;
pub const TILE_BELOW_DECIDES: u32 = 0x200;
pub const TILE_PASS_LOWER: u32 = 0x10;
pub const TILE_COUNTER: u32 = 0x80;

/// A common event as the runtime uses it.
pub struct CommonDef {
    pub name: String,
    pub list: Rc<[Command]>,
    pub trigger: u8,
    pub variable: i32,
    pub value: i32,
    pub return_index: Option<usize>,
}

/// The loaded project.
pub struct Project {
    pub game: GameDat,
    pub commons: Vec<CommonDef>,
    pub tilesets: Tilesets,
    pub screen: [u32; 2],
    pub tile: u32,
}

impl Project {
    /// System variables the engine computes from the project (`Game.exe`
    /// 3.739 `0x9E9230`): 84 screen size code, 114 data version, 115
    /// editor version, 116/117 screen size, 118 tile size, 119 scale.
    pub fn system_value(&self, index: usize) -> Option<i32> {
        let word = |i: usize| self.game.words.get(i).map(|&w| i32::from(w));
        Some(match index {
            84 => match self.screen {
                [320, 240] => 0,
                [640, 480] => 1,
                [800, 600] => 2,
                _ => -1,
            },
            114 => word(15).unwrap_or(0),
            115 => word(18).unwrap_or(0),
            116 => self.screen[0] as i32,
            117 => self.screen[1] as i32,
            118 => self.tile as i32,
            119 => 1,
            _ => return None,
        })
    }

    pub fn new(game: GameDat, commons: CommonEvents, tilesets: Tilesets) -> Self {
        let tile = u32::from(game.settings.first().copied().unwrap_or(16)).clamp(8, 64);
        // Width and height in the u16 settings table (3.x); 2.x is 320×240
        // (640×480 with 32-pixel tiles).
        let screen = match (game.words.get(16), game.words.get(17)) {
            (Some(&w), Some(&h)) if w >= 160 && h >= 120 => [u32::from(w), u32::from(h)],
            _ if tile >= 32 => [640, 480],
            _ => [320, 240],
        };
        let commons = commons
            .events
            .into_iter()
            .map(|e| CommonDef {
                name: e.name,
                list: e.commands.into(),
                trigger: e.trigger,
                variable: e.variable,
                value: e.value,
                return_index: e.tail.as_ref().and_then(|t| usize::try_from(t.1 as i32).ok()),
            })
            .collect();
        Self { game, commons, tilesets, screen, tile }
    }
}

/// A route being run by a character.
#[derive(Clone, Debug, Default)]
pub struct RouteState {
    pub steps: Vec<crate::data::command::RouteCommand>,
    pub flags: u8,
    pub at: usize,
    pub wait: u32,
    /// Set by a 201 command: the interpreter may wait on it (202).
    pub forced: bool,
}

/// A map event or the player/party.
#[derive(Clone, Debug, Default)]
pub struct Character {
    pub id: usize,
    pub x: i32,
    pub y: i32,
    /// Offset in half tiles while moving (decays to the position).
    pub off: [f32; 2],
    pub dir: u8,
    pub graphic: String,
    pub frame: u8,
    pub opacity: u8,
    pub render_mode: u8,
    pub shadow: u8,
    pub height: i32,
    pub flags: u8,
    pub anim_speed: u8,
    pub move_speed: u8,
    pub frequency: u8,
    pub move_type: u8,
    pub page: Option<usize>,
    pub trigger: u8,
    pub collision: [u8; 2],
    pub erased: bool,
    pub moving: bool,
    pub anim_count: u32,
    pub stop_count: u32,
    pub route: Option<RouteState>,
    pub custom: Option<RouteState>,
    /// Tile graphic (when the page shows a map chip).
    pub tile: Option<u32>,
    /// Event name (map data, or set by a hidden code).
    pub name: String,
    /// 290 character effects.
    pub fx: crate::host_effect::CharFx,
    /// Moves half a tile per step (290 code 18; Game.dat setting 8).
    pub half_step: bool,
    /// Jumping (route code 21) while the move lasts.
    pub jump: u8,
    /// Created by `<<MAKE_EVENT…>>` (no map data behind it).
    pub made: bool,
}

impl Character {
    pub fn tile_pos(&self) -> (i32, i32) {
        (self.x.div_euclid(2), self.y.div_euclid(2))
    }
    pub fn through(&self) -> bool {
        self.flags & PAGE_THROUGH != 0
    }
    pub fn speed_frames(&self) -> u32 {
        // Move speeds 0–5: frames per tile (slowest to fastest).
        [64, 32, 16, 8, 4, 2][self.move_speed.min(5) as usize]
    }
}

#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub kind: u8,
    pub file: String,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub anchor: u8,
    pub zoom: [f32; 2],
    pub angle: f32,
    pub opacity: f32,
    pub blend: u8,
    pub pattern: i32,
    pub divide: [i32; 2],
    pub color: [i32; 3],
    /// Tween: frames left and the targets.
    pub tween: Option<PictureTween>,
    pub scroll_linked: bool,
    pub free_quad: Option<[[f32; 2]; 4]>,
    /// 290 effects, drawn on top of the 150 state.
    pub fx: crate::picfx::PictureFx,
    /// 290 Z order within the picture's band (0 when shown).
    pub z_order: i32,
    /// Fading out before removal (150 erase with frames).
    pub erasing: bool,
    /// Units of a text picture shown so far (Sys11 speed; `None` all).
    pub text_shown: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct PictureTween {
    pub frames: u32,
    pub x: f32,
    pub y: f32,
    pub zoom: [f32; 2],
    pub angle: f32,
    pub opacity: f32,
    pub color: [i32; 3],
}

/// A message being shown.
#[derive(Clone, Debug, Default)]
pub struct Message {
    pub text: String,
    /// The laid-out text (display codes resolved).
    pub layout: Rc<crate::textlayout::Layout>,
    /// Units shown so far, with the fraction of the next.
    pub shown: usize,
    pub progress: f32,
    /// Waiting for the OK key (`\!` or the end).
    pub wait_key: bool,
    pub done: bool,
    /// Frames to wait (Sys10 at the start, `\.` pauses).
    pub timer: u32,
    pub instant: bool,
    /// `\sp` overrides the characters per second (Sys9).
    pub speed: Option<i32>,
    /// `\^`: close without a key.
    pub auto_close: bool,
    /// Events already handled.
    pub next_event: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Choice {
    pub options: Vec<String>,
    /// Case numbers per option and for cancel (0 = cannot cancel).
    pub cases: Vec<i32>,
    pub cancel: i32,
    /// Int 0 bits 8–11: 1 a left-key case (100), 2 a right-key case (101),
    /// 4 a forced-stop case (102) (`Game.exe` 3.739 cursor 98/99/100).
    pub extra: u8,
    pub cursor: usize,
    pub result: Option<i32>,
}

/// Screen color and effects.
#[derive(Clone, Debug, Default)]
pub struct ScreenFx {
    /// Screen colour as additive R/G/B offsets −255…255 (151: map and
    /// negative-numbered pictures only).
    pub tone: [i32; 3],
    /// Target and frames left.
    pub tone_target: Option<([i32; 3], u32)>,
    /// A 151 flash: offsets, frames left, total frames.
    pub flash: Option<([i32; 3], u32, u32)>,
    /// 280 shake: strength, speed, vertical, frames left (0 = until
    /// stopped), phase.
    pub shake: Option<Shake>,
    pub fade: f32,
    pub fade_target: Option<(f32, u32)>,
    /// 160: transition type (system database type 11 datum; no file =
    /// crossfade), frames, and whether 162 waits for it.
    pub transition_setting: (i32, u32, bool),
    /// 161 asked for a screen capture this frame (the adapter's presenter
    /// freezes it).
    pub freeze_pending: bool,
    /// The captured screen covers the live one until 162 runs.
    pub frozen_shown: bool,
    /// A running 162 transition.
    pub transition: Option<Transition>,
    /// 177/178: everything but pictures stays as captured.
    pub non_picture_frozen: bool,
    /// A transfer fades to black first (130 transition mode 2): frames left.
    pub blackout: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Shake {
    pub strength: i32,
    pub speed: i32,
    pub vertical: bool,
    pub frames: u32,
    pub endless: bool,
    pub phase: f32,
}

impl Shake {
    /// The screen offset in pixels.
    pub fn offset(&self) -> [i32; 2] {
        let d = (self.phase.sin() * self.strength as f32 * 2.) as i32;
        if self.vertical { [0, d] } else { [d, 0] }
    }
}

/// A picture operation waiting for its delay (290 int 7, 150 int 13).
#[derive(Clone, Debug)]
pub struct DelayedPicture {
    pub frames: u32,
    pub lo: i32,
    pub hi: i32,
    pub op: PictureOp,
}

#[derive(Clone, Debug)]
pub enum PictureOp {
    Effect { code: i32, p: [i32; 3], frames: u32 },
    Show(Box<Picture>),
    Move(Box<PictureMove>),
    /// An erase fading over the frames.
    Erase { frames: u32 },
}

/// A 150 move with the values it keeps as `None`.
#[derive(Clone, Debug, Default)]
pub struct PictureMove {
    pub frames: u32,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub relative: bool,
    pub zoom_mode: i32,
    pub zoom: Option<f32>,
    pub zoom_y: f32,
    pub angle: Option<f32>,
    pub opacity: Option<f32>,
    pub color: Option<[i32; 3]>,
    pub pattern: Option<i32>,
    pub blend: Option<u8>,
}

/// 290 map zoom: centre (screen pixels) and percent tween.
#[derive(Clone, Copy, Debug)]
pub struct MapZoom {
    pub center: [f32; 2],
    pub from: f32,
    pub to: f32,
    pub left: u32,
    pub total: u32,
}

impl Default for MapZoom {
    fn default() -> Self {
        Self { center: [0.; 2], from: 100., to: 100., left: 0, total: 0 }
    }
}

impl MapZoom {
    pub fn value(&self) -> f32 {
        if self.total == 0 || self.left == 0 { self.to } else { self.from + (self.to - self.from) * (1. - self.left as f32 / self.total as f32) }
    }
}

/// A 162 transition from the captured screen to the live one.
#[derive(Clone, Debug)]
pub struct Transition {
    /// Rule image (grayscale) or `None` for a crossfade.
    pub rule: Option<String>,
    pub frames: u32,
    pub elapsed: u32,
}

impl Transition {
    pub fn progress(&self) -> f32 {
        if self.frames == 0 { 1. } else { (self.elapsed as f32 / self.frames as f32).min(1.) }
    }
}

/// Sound requests for the adapter to play.
#[derive(Clone, Debug)]
pub enum Sound {
    /// Kind 0 BGM, 1 BGS, 2 SE.
    Play { kind: u8, file: String, volume: i32, frequency: i32, loop_ms: i32, start_ms: i32, fade_frames: i32, pan: i32, channel: i32 },
    /// Channel −1 stops every BGS/SE channel.
    Stop { kind: u8, fade_frames: i32, channel: i32 },
}

/// An SE whose start is delayed (140 delay frames).
#[derive(Clone, Debug)]
pub struct DelayedSound {
    pub frames: u32,
    pub sound: Sound,
}

/// Input of the frame (WOLF keys).
#[derive(Clone, Copy, Debug, Default)]
pub struct Keys {
    pub down: u64,
    pub pressed: u64,
    pub released: u64,
}
pub const KEY_DOWN: u64 = 1 << 0;
pub const KEY_LEFT: u64 = 1 << 1;
pub const KEY_RIGHT: u64 = 1 << 2;
pub const KEY_UP: u64 = 1 << 3;
pub const KEY_OK: u64 = 1 << 4;
pub const KEY_CANCEL: u64 = 1 << 5;
pub const KEY_SUB: u64 = 1 << 6;

/// The adapter's save records, keyed by the save's file name (see `save`).
pub trait SaveStore {
    fn read(&self, name: &str) -> Option<serde_json::Value>;
    fn write(&self, name: &str, value: &serde_json::Value) -> anyhow::Result<()>;
}

/// Image size lookup (pixels) for picture size queries.
pub type ImageSize = Rc<dyn Fn(&str) -> Option<(i32, i32)>>;

pub struct Game {
    pub saves: Option<Rc<dyn SaveStore>>,
    pub image_size: Option<ImageSize>,
    /// Game-relative files (122, 251, 256, hidden codes).
    pub assets: Option<Rc<crate::gfx::Assets>>,
    /// A 122 keyboard entry waiting for the host.
    pub keyboard: Option<crate::host_string::KeyboardEntry>,
    /// Keys before 126 bans (what 123 reads, minus `ban_command`).
    pub raw_keys: Keys,
    /// 126: keys banned for the engine's own use (movement, messages,
    /// choices) and for 123 as well.
    pub ban_game: u64,
    pub ban_command: u64,
    /// 125: keys pressed automatically on the next frame.
    pub auto_keys: u64,
    pub picture_delays: Vec<DelayedPicture>,
    /// System variable state (`crate::sysvars`).
    pub choice_last: i32,
    pub choice_ended_frame: u64,
    pub frame_offset: i64,
    pub play_offset: i64,
    pub keyboard_result: i32,
    pub mouse: [i32; 2],
    pub commands_this_frame: u32,
    pub reset_history: i32,
    pub last_message: String,
    pub last_choices: Vec<String>,
    pub bgm_file: String,
    pub bgs_file: String,
    /// List numbers of the playing BGM/BGS (−1 a file or nothing).
    pub bgm_number: i32,
    pub bgs_number: i32,
    /// Last synchronised system strings 10–15, 30, 31.
    pub synced_strings: [String; 8],
    pub fog: crate::sysvars::Backdrop,
    pub panorama: crate::sysvars::Backdrop,
    pub map_zoom: MapZoom,
    /// 241: the tileset in use instead of the map's (until the next map).
    pub tileset_override: Option<usize>,
    /// 240: the current tileset's chip flags as changed (until 241 or the
    /// next map).
    pub chip_flags: Option<Vec<u32>>,
    /// Bumped when tiles, the tileset or chip flags change (map redraw).
    pub map_version: u64,
    /// 104/105 requests to end the shown message / choice.
    pub stop_message: bool,
    pub stop_choice: bool,
    pub project: Rc<Project>,
    pub vars: Vars,
    pub map_id: i32,
    pub map: Option<Rc<Map>>,
    pub events: Vec<Character>,
    pub player: Character,
    pub party: Vec<Character>,
    pub camera: [f32; 2],
    pub camera_fixed: bool,
    /// 281: offset from the player-centred view (pixels), its target and
    /// speed (pixels per frame, 0 = at once), and the axes locked against
    /// following the player (1 X, 2 Y).
    pub scroll: [f32; 2],
    pub scroll_target: Option<([f32; 2], f32)>,
    pub scroll_lock: u8,
    pub pictures: std::collections::BTreeMap<i32, Picture>,
    pub message: Option<Message>,
    pub choice: Option<Choice>,
    pub fx: ScreenFx,
    pub sounds: Vec<Sound>,
    pub delayed_sounds: Vec<DelayedSound>,
    pub main: Interp,
    pub parallel: Vec<(usize, Interp)>,
    pub common_parallel: Vec<(usize, Interp)>,
    pub reserved: Vec<i32>,
    pub keys: Keys,
    pub rng: u64,
    pub frame: u64,
    pub move_during_event: bool,
    pub transfer: Option<(i32, i32, i32, u8)>,
    pub title_requested: bool,
    pub end_requested: bool,
    /// A 220 save (true) or load of a save file.
    pub save_request: Option<(String, bool)>,
    pub debug_text: Vec<String>,
}

impl Game {
    /// The layout style from the current settings (Sys8 font size, Sys23
    /// ruby size, Game.dat line and character spacing).
    pub fn text_style(&self, vars: &Vars) -> crate::textlayout::Style {
        let s = &self.project.game.settings;
        crate::textlayout::Style {
            size: vars.sys(8).clamp(4, 256) as u32,
            ruby_size: vars.sys(23).clamp(4, 256) as u32,
            // Game.dat settings 11 (line spacing) and 10 (character
            // spacing), as Sys158/157 read them.
            line_spacing: i32::from(s.get(11).copied().unwrap_or(3)) as i8 as i32,
            char_spacing: i32::from(s.get(10).copied().unwrap_or(0)) as i8 as i32,
        }
    }

    pub fn new(project: Rc<Project>, vars: Vars, seed: u64) -> Self {
        let half_step = project.game.settings.get(8).copied() == Some(0);
        Self {
            saves: None,
            image_size: None,
            assets: None,
            keyboard: None,
            picture_delays: Vec::new(),
            choice_last: -1,
            choice_ended_frame: u64::MAX,
            frame_offset: 0,
            play_offset: 0,
            keyboard_result: 0,
            mouse: [0; 2],
            commands_this_frame: 0,
            reset_history: 0,
            last_message: String::new(),
            last_choices: Vec::new(),
            bgm_file: String::new(),
            bgs_file: String::new(),
            bgm_number: -1,
            bgs_number: -1,
            synced_strings: Default::default(),
            fog: crate::sysvars::Backdrop { number: -1, ..Default::default() },
            panorama: crate::sysvars::Backdrop { number: -1, ..Default::default() },
            map_zoom: MapZoom::default(),
            tileset_override: None,
            chip_flags: None,
            map_version: 0,
            raw_keys: Keys::default(),
            ban_game: 0,
            ban_command: 0,
            auto_keys: 0,
            stop_message: false,
            stop_choice: false,
            project,
            vars,
            map_id: -1,
            map: None,
            events: Vec::new(),
            player: Character { dir: 2, opacity: 255, move_speed: 3, frequency: 0, anim_speed: 3, frame: 1, half_step, ..Default::default() },
            party: Vec::new(),
            camera: [0.; 2],
            camera_fixed: false,
            scroll: [0.; 2],
            scroll_target: None,
            scroll_lock: 0,
            pictures: Default::default(),
            message: None,
            choice: None,
            fx: ScreenFx::default(),
            sounds: Vec::new(),
            delayed_sounds: Vec::new(),
            main: Interp::default(),
            parallel: Vec::new(),
            common_parallel: Vec::new(),
            reserved: Vec::new(),
            keys: Keys::default(),
            rng: seed | 1,
            frame: 0,
            move_during_event: true,
            transfer: None,
            title_requested: false,
            end_requested: false,
            save_request: None,
            debug_text: Vec::new(),
        }
    }

    pub fn next_random(&mut self) -> u32 {
        // xorshift64* (the original uses the C runtime's rand).
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as u32
    }

    /// Loads map `id` (`MapData` file from the system database map list).
    pub fn enter_map(&mut self, id: i32, map: Rc<Map>) {
        self.map_id = id;
        let half_step = self.project.game.settings.get(8).copied() == Some(0);
        let map = normalise_autotiles(map);
        self.events = map
            .events
            .iter()
            .map(|e| Character { id: e.id as usize, x: 2 * e.x as i32, y: 2 * e.y as i32, opacity: 255, name: e.name.clone(), half_step, ..Default::default() })
            .collect();
        let max_id = map.events.iter().map(|e| e.id as usize + 1).max().unwrap_or(0);
        self.vars.map_self = vec![[0; crate::vars::MAP_SELF]; max_id];
        self.map = Some(map);
        self.tileset_override = None;
        self.chip_flags = None;
        self.map_version += 1;
        self.parallel.clear();
        for i in 0..self.events.len() {
            self.refresh_page(i);
        }
    }

    /// A character by command target: −1 this event (`this`), −2 the
    /// player, −3… party members, 0 and up map events.
    pub fn character_by_target(&mut self, target: i32, this: Option<usize>) -> Option<&mut Character> {
        match target {
            -1 => this.and_then(|e| self.events.iter_mut().find(|c| c.id == e)),
            -2 => Some(&mut self.player),
            t if t <= -3 => self.party.get_mut((-t - 3) as usize),
            t => self.events.iter_mut().find(|c| c.id as i32 == t),
        }
    }

    pub fn event_index(&self, id: usize) -> Option<usize> {
        self.events.iter().position(|e| e.id == id)
    }

    /// The highest page whose conditions hold.
    pub fn select_page(&mut self, index: usize) -> Option<usize> {
        let map = self.map.clone()?;
        let ev = &map.events[index];
        let id = ev.id as usize;
        let scope = Scope { map_event: Some(id), common_event: None };
        let vars = std::mem::take(&mut self.vars);
        let found = (0..ev.pages.len()).rev().find(|&p| page_conditions(&ev.pages[p], &vars, &mut WorldView::new(self), scope, id));
        self.vars = vars;
        found
    }

    /// Applies the page the conditions select to event `index`.
    pub fn refresh_page(&mut self, index: usize) {
        if self.events[index].erased || self.events[index].made || self.map.as_ref().is_none_or(|m| index >= m.events.len()) {
            return;
        }
        let page = self.select_page(index);
        let ev = &mut self.events[index];
        if ev.page == page && page.is_some() {
            return;
        }
        ev.page = page;
        let Some(map) = self.map.clone() else { return };
        match page.and_then(|p| map.events[index].pages.get(p)) {
            Some(p) => {
                ev.graphic = p.graphic.clone();
                ev.tile = if p.graphic.is_empty() && p.icon != u32::MAX && p.icon != 0xffff_ffff { Some(p.icon) } else { None };
                ev.dir = p.direction.max(1);
                ev.frame = p.frame;
                ev.opacity = p.opacity;
                ev.render_mode = p.render_mode;
                ev.shadow = p.shadow;
                ev.flags = p.flags;
                ev.anim_speed = p.movement[0];
                ev.move_speed = p.movement[1];
                ev.frequency = p.movement[2];
                ev.move_type = p.movement[3];
                ev.trigger = p.conditions[0];
                ev.collision = p.collision;
                ev.route = (p.movement[3] == 3 && !p.route.commands.is_empty()).then(|| RouteState { steps: p.route.commands.clone(), flags: p.route.flags, ..Default::default() });
            }
            None => {
                ev.graphic.clear();
                ev.tile = None;
                ev.trigger = u8::MAX;
            }
        }
    }

    pub fn refresh_all_pages(&mut self) {
        for i in 0..self.events.len() {
            self.refresh_page(i);
        }
    }

    /// The page's commands of map event `id` (page 0 = the active page).
    pub fn page_commands(&self, id: usize, page: usize) -> Option<(Rc<[Command]>, usize)> {
        let map = self.map.as_ref()?;
        let index = self.event_index(id)?;
        let p = if page == 0 { self.events[index].page? } else { page - 1 };
        Some((map.events[index].pages.get(p)?.commands.clone().into(), p))
    }

    /// Starts the event at `index` in the foreground interpreter.
    pub fn start_event(&mut self, index: usize) {
        let id = self.events[index].id;
        let Some(page) = self.events[index].page else { return };
        let Some((list, _)) = self.page_commands(id, page + 1) else { return };
        let scope = Scope { map_event: Some(id), common_event: None };
        self.main.start(Frame::new(list, Origin::Map { event: id, page }, scope));
    }

    pub fn start_common(&mut self, id: usize) {
        let Some(c) = self.project.commons.get(id) else { return };
        let scope = Scope { map_event: None, common_event: Some(id) };
        self.main.start(Frame::new(c.list.clone(), Origin::Common { id, result: None }, scope));
    }

    // Passability ----------------------------------------------------------

    fn tile_flags(&self, layer: u32, hx: i32, hy: i32) -> Option<u32> {
        let map = self.map.as_ref()?;
        let (tx, ty) = (hx.div_euclid(2), hy.div_euclid(2));
        if tx < 0 || ty < 0 || tx as u32 >= map.width || ty as u32 >= map.height {
            return None;
        }
        let v = map.tile(layer, tx as u32, ty as u32);
        let slots = self.autotile_slots();
        let i = if v >= 100_000 { (v / 100_000) as usize } else if v == 0 && layer > 0 { return Some(0) } else { slots + v as usize };
        self.chip_flag_table().get(i).copied().or(Some(0))
    }

    /// Autotile slots before the base tiles in a flag table (16 in 2.x
    /// tilesets, 32 in 3.x).
    pub fn autotile_slots(&self) -> usize {
        if self.project.tilesets.version >= 0xd2 { 32 } else { 16 }
    }

    /// The tileset in use (241 may replace the map's).
    pub fn tileset(&self) -> Option<&crate::data::tileset::Tileset> {
        let id = self.tileset_override.or_else(|| self.map.as_ref().map(|m| m.tileset as usize))?;
        self.project.tilesets.sets.get(id)
    }

    /// The chip flags in use (240 changes them).
    pub fn chip_flag_table(&self) -> &[u32] {
        match &self.chip_flags {
            Some(f) => f,
            None => self.tileset().map_or(&[], |s| s.flags.as_slice()),
        }
    }

    /// A chip number (1–31 autotiles, 32 and up base tiles) as a flag index.
    pub fn chip_index(&self, chip: i32) -> Option<usize> {
        let slots = self.autotile_slots() as i32;
        match chip {
            c if c >= 32 => Some((slots + c - 32) as usize),
            c if (0..slots).contains(&c) => Some(c as usize),
            _ => None,
        }
    }

    /// Recomputes the autotile quarters of the tiles in `x0..x1 × y0..y1`
    /// on `layer` from their neighbours (`Game.exe` 3.739 `0xA26270`
    /// after an overwrite). Quarter rows: 0 no connection, 1 vertical, 2
    /// horizontal, 3 both but not the diagonal (inner corner), 4 filled;
    /// digits TL TR BL BR. The map edge counts as connected.
    pub fn repattern_autotiles(&mut self, layer: u32, x0: i32, y0: i32, x1: i32, y1: i32) {
        let Some(map) = self.map.as_mut() else { return };
        let map = Rc::make_mut(map);
        let (w, h) = (map.width as i32, map.height as i32);
        let mut updates = Vec::new();
        for y in y0.max(0)..y1.min(h) {
            for x in x0.max(0)..x1.min(w) {
                if let Some(v) = autotile_value(map, layer, x, y) {
                    updates.push((x, y, v));
                }
            }
        }
        for (x, y, v) in updates {
            map.set_tile(layer, x as u32, y as u32, v);
        }
        self.map_version += 1;
    }

    /// Whether half-tile cell (hx, hy) is passable by the tiles.
    pub fn tile_passable(&self, hx: i32, hy: i32) -> bool {
        let Some(map) = self.map.as_ref() else { return false };
        if hx < 0 || hy < 0 || hx >= 2 * map.width as i32 || hy >= 2 * map.height as i32 {
            return false;
        }
        for layer in (0..map.layer_count).rev() {
            let (tx, ty) = (hx.div_euclid(2) as u32, hy.div_euclid(2) as u32);
            if layer > 0 && map.tile(layer, tx, ty) == 0 {
                continue;
            }
            let f = self.tile_flags(layer, hx, hy).unwrap_or(0);
            if f & TILE_BLOCK == TILE_BLOCK {
                return false;
            }
            if f & TILE_BELOW_DECIDES != 0 {
                continue;
            }
            if f & TILE_QUARTERS != 0 {
                let (ox, oy) = (hx & 1, hy & 1);
                let bit = match (ox, oy) {
                    (0, 0) => 8,
                    (1, 0) => 4,
                    (0, _) => 2,
                    _ => 1,
                };
                return f & bit == 0;
            }
            if f & TILE_PASS_LOWER == 0 {
                return true;
            }
        }
        true
    }

    /// Whether `who` (event index, or None for the player) may step from
    /// (x, y) in direction `dir` (2 down, 4 left, 6 right, 8 up) by `step`
    /// half tiles.
    pub fn can_move(&self, who: Option<usize>, x: i32, y: i32, dir: u8, step: i32) -> bool {
        let (dx, dy) = dir_delta(dir);
        let (nx, ny) = (x + dx * step, y + dy * step);
        let ch = match who {
            Some(i) => &self.events[i],
            None => &self.player,
        };
        if ch.through() {
            return true;
        }
        // A character covers 2×2 half tiles from its position.
        for (cx, cy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            if !self.tile_passable(nx + cx, ny + cy) {
                return false;
            }
        }
        // Direction restrictions of the tile left and the tile entered.
        if !self.direction_allows(x, y, dir) || !self.direction_allows(nx, ny, opposite(dir)) {
            return false;
        }
        // Other characters with collision.
        let blocks = |c: &Character| !c.erased && c.page.is_some() && c.flags & PAGE_COLLISION != 0 && !c.through() && (c.x - nx).abs() < 2 && (c.y - ny).abs() < 2;
        for (i, e) in self.events.iter().enumerate() {
            if Some(i) == who {
                continue;
            }
            if blocks(e) && !(e.flags & PAGE_ABOVE != 0) {
                return false;
            }
        }
        if who.is_some() && (self.player.x - nx).abs() < 2 && (self.player.y - ny).abs() < 2 && !self.player.through() {
            return false;
        }
        true
    }

    fn direction_allows(&self, hx: i32, hy: i32, dir: u8) -> bool {
        let Some(map) = self.map.as_ref() else { return true };
        let bit = match dir {
            2 => 1,
            4 => 2,
            6 => 4,
            8 => 8,
            _ => 0,
        };
        for layer in (0..map.layer_count).rev() {
            let (tx, ty) = (hx.div_euclid(2), hy.div_euclid(2));
            if tx < 0 || ty < 0 || tx as u32 >= map.width || ty as u32 >= map.height {
                return true;
            }
            if layer > 0 && map.tile(layer, tx as u32, ty as u32) == 0 {
                continue;
            }
            let f = self.tile_flags(layer, hx, hy).unwrap_or(0);
            if f & (TILE_BELOW_DECIDES | TILE_PASS_LOWER) != 0 {
                continue;
            }
            return f & TILE_QUARTERS != 0 || f & bit == 0;
        }
        true
    }
}

/// Autotiles stored with all-zero quarter digits (`x00000`) inside other
/// autotiles are patterned from their neighbours on load: in every sample
/// map of 2.00–3.739 these are the only stored values that differ from
/// [`autotile_value`], and an isolated tile computes to the same `x00000`.
pub fn normalise_autotiles(map: Rc<Map>) -> Rc<Map> {
    let mut updates = Vec::new();
    for layer in 0..map.layer_count {
        for y in 0..map.height as i32 {
            for x in 0..map.width as i32 {
                let v = map.tile(layer, x as u32, y as u32);
                if v >= 100_000 && v % 100_000 == 0
                    && let Some(n) = autotile_value(&map, layer, x, y)
                    && n != v
                {
                    updates.push((layer, x as u32, y as u32, n));
                }
            }
        }
    }
    if updates.is_empty() {
        return map;
    }
    let mut map = map;
    let m = Rc::make_mut(&mut map);
    for (l, x, y, v) in updates {
        m.set_tile(l, x, y, v);
    }
    map
}

/// The autotile value of tile (x, y) on `layer` from its neighbours (see
/// [`Game::repattern_autotiles`]); `None` for non-autotiles.
pub fn autotile_value(map: &Map, layer: u32, x: i32, y: i32) -> Option<u32> {
    let (w, h) = (map.width as i32, map.height as i32);
    let v = map.tile(layer, x as u32, y as u32);
    if v < 100_000 {
        return None;
    }
    let k = v / 100_000;
    let same = |dx: i32, dy: i32| {
        let (nx, ny) = (x + dx, y + dy);
        nx < 0 || ny < 0 || nx >= w || ny >= h || map.tile(layer, nx as u32, ny as u32) / 100_000 == k && map.tile(layer, nx as u32, ny as u32) >= 100_000
    };
    let quarter = |sx: i32, sy: i32| -> u32 {
        match (same(0, sy), same(sx, 0)) {
            (true, true) if same(sx, sy) => 4,
            (true, true) => 3,
            (true, false) => 1,
            (false, true) => 2,
            (false, false) => 0,
        }
    };
    Some(k * 100_000 + quarter(-1, -1) * 1000 + quarter(1, -1) * 100 + quarter(-1, 1) * 10 + quarter(1, 1))
}

pub fn dir_delta(dir: u8) -> (i32, i32) {
    match dir {
        1 => (-1, 1),
        2 => (0, 1),
        3 => (1, 1),
        4 => (-1, 0),
        6 => (1, 0),
        7 => (-1, -1),
        8 => (0, -1),
        9 => (1, -1),
        _ => (0, 0),
    }
}

pub fn opposite(dir: u8) -> u8 {
    10 - dir
}

/// Page conditions: up to four, each enabled by the low nibble of its
/// byte, the high nibble the comparison (as 111 without the bit-test
/// constant flag). In page conditions 1000000 + X names the event's own
/// self variable X (inference from the samples: the chest's second page).
pub fn page_conditions(page: &Page, vars: &Vars, w: &mut dyn World, scope: Scope, event: usize) -> bool {
    let c = &page.conditions;
    for i in 0..4 {
        let op = c[1 + i];
        if op & 0x0f == 0 {
            continue;
        }
        let at = 5 + 4 * i;
        let mut var = i32::from_le_bytes(c[at..at + 4].try_into().unwrap());
        let value = i32::from_le_bytes(c[at + 16..at + 20].try_into().unwrap());
        if (1_000_000..1_000_010).contains(&var) {
            var += 10 * event as i32;
        }
        let a = vars.get(w, var, scope);
        let b = vars.get(w, value, scope);
        let hit = match op >> 4 {
            0 => a > b,
            1 => a >= b,
            2 => a == b,
            3 => a <= b,
            4 => a < b,
            5 => a != b,
            6 => a & b == b,
            _ => false,
        };
        if !hit {
            return false;
        }
    }
    true
}

/// A [`World`] over the game's characters for operand reads.
pub struct WorldView<'a> {
    pub project: Rc<Project>,
    pub events: &'a mut Vec<Character>,
    pub player: &'a mut Character,
    pub party: &'a mut Vec<Character>,
    pub rng: &'a mut u64,
    pub this_event: Option<usize>,
    pub frame: u64,
    pub map_id: i32,
    pub message_shown: bool,
    pub event_running: bool,
}

impl<'a> WorldView<'a> {
    pub fn new(g: &'a mut Game) -> Self {
        let event_running = g.main.is_running();
        WorldView {
            project: g.project.clone(),
            events: &mut g.events,
            player: &mut g.player,
            party: &mut g.party,
            rng: &mut g.rng,
            this_event: None,
            frame: g.frame,
            map_id: g.map_id,
            message_shown: g.message.is_some(),
            event_running,
        }
    }
    fn character(&mut self, e: EventRef) -> Option<&mut Character> {
        match e {
            EventRef::Map(id) => self.events.iter_mut().find(|c| c.id == id),
            EventRef::Party(0) => Some(self.player),
            EventRef::Party(n) => self.party.get_mut(n - 1),
            EventRef::This => {
                let id = self.this_event?;
                self.events.iter_mut().find(|c| c.id == id)
            }
        }
    }
}

impl World for WorldView<'_> {
    fn event_info(&self, e: EventRef, field: u32) -> i32 {
        let c = match e {
            EventRef::Map(id) => self.events.iter().find(|c| c.id == id),
            EventRef::Party(0) => Some(&*self.player),
            EventRef::Party(n) => self.party.get(n - 1),
            EventRef::This => self.this_event.and_then(|id| self.events.iter().find(|c| c.id == id)),
        };
        let Some(c) = c else { return 0 };
        match field {
            0 => c.x.div_euclid(2),
            1 => c.y.div_euclid(2),
            2 => c.x,
            3 => c.y,
            4 => c.height,
            5 => i32::from(c.shadow),
            6 => i32::from(c.dir),
            _ => 0,
        }
    }
    fn set_event_info(&mut self, e: EventRef, field: u32, v: i32) {
        let Some(c) = self.character(e) else { return };
        match field {
            0 => c.x = 2 * v,
            1 => c.y = 2 * v,
            2 => c.x = v,
            3 => c.y = v,
            4 => c.height = v,
            5 => c.shadow = v.clamp(0, 255) as u8,
            6 => c.dir = v.clamp(1, 9) as u8,
            _ => {}
        }
    }
    fn event_graphic(&self, e: EventRef) -> String {
        match e {
            EventRef::Map(id) => self.events.iter().find(|c| c.id == id).map(|c| c.graphic.clone()).unwrap_or_default(),
            EventRef::Party(0) => self.player.graphic.clone(),
            EventRef::Party(n) => self.party.get(n - 1).map(|c| c.graphic.clone()).unwrap_or_default(),
            EventRef::This => self.this_event.and_then(|id| self.events.iter().find(|c| c.id == id)).map(|c| c.graphic.clone()).unwrap_or_default(),
        }
    }
    fn random(&mut self, n: i32) -> i32 {
        *self.rng ^= *self.rng >> 12;
        *self.rng ^= *self.rng << 25;
        *self.rng ^= *self.rng >> 27;
        let r = (self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as i32;
        if n <= 0 { 0 } else { r % (n + 1) }
    }
    fn system_value(&self, index: usize) -> Option<i32> {
        match index {
            12 => Some(i32::from(self.message_shown)),
            13 => Some(i32::from(self.event_running)),
            28 => Some((self.frame % 10_000_000) as i32),
            29 => Some((self.frame / 60) as i32),
            31 | 32 => Some(60),
            i => self.project.system_value(i),
        }
    }
}
