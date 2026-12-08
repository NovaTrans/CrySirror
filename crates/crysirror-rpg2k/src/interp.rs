// SPDX-License-Identifier: MPL-2.0
//! Event command interpreter. The execution state is the original
//! `SaveEventExecState` (call stack, per-indent branch selections, waits and
//! key input), so suspended events resume from saves.
use crate::game::{AsyncOp, BattleArgs, Game, Message, MusicCmd, elem};
use crate::lcf::{self, EventCommand, SaveEventExecFrame, SaveEventExecState};
use crate::map::{Ch, dx, dy};

pub const SENTINEL: u8 = 255;
const LOOP_LIMIT: u32 = 10_000;

/// Command codes (liblcf names).
pub mod code {
    pub const END: i32 = 10;
    pub const CALL_COMMON_EVENT: i32 = 1005;
    pub const FORCE_FLEE: i32 = 1006;
    pub const ENABLE_COMBO: i32 = 1007;
    pub const CHANGE_CLASS: i32 = 1008;
    pub const CHANGE_BATTLE_COMMANDS: i32 = 1009;
    pub const OPEN_LOAD_MENU: i32 = 5001;
    pub const EXIT_GAME: i32 = 5002;
    pub const TOGGLE_ATB_MODE: i32 = 5003;
    pub const TOGGLE_FULLSCREEN: i32 = 5004;
    pub const OPEN_VIDEO_OPTIONS: i32 = 5005;
    pub const SHOW_MESSAGE: i32 = 10110;
    pub const MESSAGE_OPTIONS: i32 = 10120;
    pub const CHANGE_FACE_GRAPHIC: i32 = 10130;
    pub const SHOW_CHOICE: i32 = 10140;
    pub const INPUT_NUMBER: i32 = 10150;
    pub const CONTROL_SWITCHES: i32 = 10210;
    pub const CONTROL_VARS: i32 = 10220;
    pub const TIMER_OPERATION: i32 = 10230;
    pub const CHANGE_GOLD: i32 = 10310;
    pub const CHANGE_ITEMS: i32 = 10320;
    pub const CHANGE_PARTY_MEMBERS: i32 = 10330;
    pub const CHANGE_EXP: i32 = 10410;
    pub const CHANGE_LEVEL: i32 = 10420;
    pub const CHANGE_PARAMETERS: i32 = 10430;
    pub const CHANGE_SKILLS: i32 = 10440;
    pub const CHANGE_EQUIPMENT: i32 = 10450;
    pub const CHANGE_HP: i32 = 10460;
    pub const CHANGE_SP: i32 = 10470;
    pub const CHANGE_CONDITION: i32 = 10480;
    pub const FULL_HEAL: i32 = 10490;
    pub const SIMULATED_ATTACK: i32 = 10500;
    pub const CHANGE_HERO_NAME: i32 = 10610;
    pub const CHANGE_HERO_TITLE: i32 = 10620;
    pub const CHANGE_SPRITE_ASSOCIATION: i32 = 10630;
    pub const CHANGE_ACTOR_FACE: i32 = 10640;
    pub const CHANGE_VEHICLE_GRAPHIC: i32 = 10650;
    pub const CHANGE_SYSTEM_BGM: i32 = 10660;
    pub const CHANGE_SYSTEM_SFX: i32 = 10670;
    pub const CHANGE_SYSTEM_GRAPHICS: i32 = 10680;
    pub const CHANGE_SCREEN_TRANSITIONS: i32 = 10690;
    pub const ENEMY_ENCOUNTER: i32 = 10710;
    pub const OPEN_SHOP: i32 = 10720;
    pub const SHOW_INN: i32 = 10730;
    pub const ENTER_HERO_NAME: i32 = 10740;
    pub const TELEPORT: i32 = 10810;
    pub const MEMORIZE_LOCATION: i32 = 10820;
    pub const RECALL_TO_LOCATION: i32 = 10830;
    pub const ENTER_EXIT_VEHICLE: i32 = 10840;
    pub const SET_VEHICLE_LOCATION: i32 = 10850;
    pub const CHANGE_EVENT_LOCATION: i32 = 10860;
    pub const TRADE_EVENT_LOCATIONS: i32 = 10870;
    pub const STORE_TERRAIN_ID: i32 = 10910;
    pub const STORE_EVENT_ID: i32 = 10920;
    pub const ERASE_SCREEN: i32 = 11010;
    pub const SHOW_SCREEN: i32 = 11020;
    pub const TINT_SCREEN: i32 = 11030;
    pub const FLASH_SCREEN: i32 = 11040;
    pub const SHAKE_SCREEN: i32 = 11050;
    pub const PAN_SCREEN: i32 = 11060;
    pub const WEATHER_EFFECTS: i32 = 11070;
    pub const SHOW_PICTURE: i32 = 11110;
    pub const MOVE_PICTURE: i32 = 11120;
    pub const ERASE_PICTURE: i32 = 11130;
    pub const SHOW_BATTLE_ANIMATION: i32 = 11210;
    pub const PLAYER_VISIBILITY: i32 = 11310;
    pub const FLASH_SPRITE: i32 = 11320;
    pub const MOVE_EVENT: i32 = 11330;
    pub const PROCEED_WITH_MOVEMENT: i32 = 11340;
    pub const HALT_ALL_MOVEMENT: i32 = 11350;
    pub const WAIT: i32 = 11410;
    pub const PLAY_BGM: i32 = 11510;
    pub const FADE_OUT_BGM: i32 = 11520;
    pub const MEMORIZE_BGM: i32 = 11530;
    pub const PLAY_MEMORIZED_BGM: i32 = 11540;
    pub const PLAY_SOUND: i32 = 11550;
    pub const PLAY_MOVIE: i32 = 11560;
    pub const KEY_INPUT_PROC: i32 = 11610;
    pub const CHANGE_MAP_TILESET: i32 = 11710;
    pub const CHANGE_PBG: i32 = 11720;
    pub const CHANGE_ENCOUNTER_STEPS: i32 = 11740;
    pub const TILE_SUBSTITUTION: i32 = 11750;
    pub const TELEPORT_TARGETS: i32 = 11810;
    pub const CHANGE_TELEPORT_ACCESS: i32 = 11820;
    pub const ESCAPE_TARGET: i32 = 11830;
    pub const CHANGE_ESCAPE_ACCESS: i32 = 11840;
    pub const OPEN_SAVE_MENU: i32 = 11910;
    pub const CHANGE_SAVE_ACCESS: i32 = 11930;
    pub const OPEN_MAIN_MENU: i32 = 11950;
    pub const CHANGE_MAIN_MENU_ACCESS: i32 = 11960;
    pub const CONDITIONAL_BRANCH: i32 = 12010;
    pub const LABEL: i32 = 12110;
    pub const JUMP_TO_LABEL: i32 = 12120;
    pub const LOOP: i32 = 12210;
    pub const BREAK_LOOP: i32 = 12220;
    pub const END_EVENT_PROCESSING: i32 = 12310;
    pub const ERASE_EVENT: i32 = 12320;
    pub const CALL_EVENT: i32 = 12330;
    pub const COMMENT: i32 = 12410;
    pub const GAME_OVER: i32 = 12420;
    pub const RETURN_TO_TITLE: i32 = 12510;
    pub const CHANGE_MONSTER_HP: i32 = 13110;
    pub const CHANGE_MONSTER_MP: i32 = 13120;
    pub const CHANGE_MONSTER_CONDITION: i32 = 13130;
    pub const SHOW_HIDDEN_MONSTER: i32 = 13150;
    pub const CHANGE_BATTLE_BG: i32 = 13210;
    pub const SHOW_BATTLE_ANIMATION_B: i32 = 13260;
    pub const CONDITIONAL_BRANCH_B: i32 = 13310;
    pub const TERMINATE_BATTLE: i32 = 13410;
    pub const SHOW_MESSAGE_2: i32 = 20110;
    pub const SHOW_CHOICE_OPTION: i32 = 20140;
    pub const SHOW_CHOICE_END: i32 = 20141;
    pub const VICTORY_HANDLER: i32 = 20710;
    pub const ESCAPE_HANDLER: i32 = 20711;
    pub const DEFEAT_HANDLER: i32 = 20712;
    pub const END_BATTLE: i32 = 20713;
    pub const TRANSACTION: i32 = 20720;
    pub const NO_TRANSACTION: i32 = 20721;
    pub const END_SHOP: i32 = 20722;
    pub const STAY: i32 = 20730;
    pub const NO_STAY: i32 = 20731;
    pub const END_INN: i32 = 20732;
    pub const ELSE_BRANCH: i32 = 22010;
    pub const END_BRANCH: i32 = 22011;
    pub const END_LOOP: i32 = 22210;
    pub const COMMENT_2: i32 = 22410;
    pub const ELSE_BRANCH_B: i32 = 23310;
    pub const END_BRANCH_B: i32 = 23311;
}
use code as c;

pub fn compare(a: i32, b: i32, op: i32) -> bool {
    match op {
        0 => a == b,
        1 => a >= b,
        2 => a <= b,
        3 => a > b,
        4 => a < b,
        5 => a != b,
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Map,
    Parallel,
    Battle,
}

/// Result a waiting interpreter must apply when an async operation ends.
#[derive(Clone, Debug, Default)]
pub enum Resume {
    #[default]
    None,
    Choice(i32),
    Battle(i32),
    Shop,
    Inn,
}

#[derive(Clone, Default)]
pub struct Interp {
    pub state: SaveEventExecState,
    pub main: bool,
    pub kind: Kind,
    loop_count: u32,
    /// Indent awaiting the message box's choice.
    pending_choice: Option<i32>,
    /// Indent awaiting a battle/shop/inn result.
    pending_result: Option<(i32, i32)>,
    key_wait_frames: i32,
    wait_pan: bool,
}

impl Interp {
    pub fn new(main: bool) -> Self {
        Self { main, kind: if main { Kind::Map } else { Kind::Parallel }, ..Default::default() }
    }
    pub fn battle() -> Self {
        Self { main: true, kind: Kind::Battle, ..Default::default() }
    }
    pub fn running(&self) -> bool {
        !self.state.stack.is_empty()
    }
    pub fn clear(&mut self) {
        self.state = Default::default();
        self.pending_choice = None;
        self.pending_result = None;
    }
    pub fn push(&mut self, commands: Vec<EventCommand>, event_id: i32, by_key: bool) {
        if self.state.stack.len() >= 100 {
            log::warn!("RPG Maker 2000/2003: call stack limit exceeded by event {event_id}");
            return;
        }
        self.state.stack.push(SaveEventExecFrame { commands, current_command: 0, event_id, triggered_by_decision_key: by_key, subcommand_path: Vec::new(), ..Default::default() });
    }
    fn frame(&mut self) -> &mut SaveEventExecFrame {
        self.state.stack.last_mut().expect("frame")
    }
    fn this_event(&self) -> i32 {
        self.state.stack.first().map_or(0, |f| f.event_id).max(self.state.stack.last().map_or(0, |f| f.event_id))
    }
    fn set_sub(&mut self, indent: i32, idx: u8) {
        let path = &mut self.frame().subcommand_path;
        let i = indent.max(0) as usize;
        if path.len() <= i {
            path.resize(i + 1, SENTINEL);
        }
        path[i] = idx;
    }
    fn get_sub(&self, indent: i32) -> u8 {
        self.state.stack.last().and_then(|f| f.subcommand_path.get(indent.max(0) as usize)).copied().unwrap_or(SENTINEL)
    }
    fn skip_to(&mut self, codes: &[i32], indent: i32) {
        let f = self.frame();
        let n = f.commands.len() as i32;
        if f.current_command >= n {
            return;
        }
        f.current_command += 1;
        while f.current_command < n {
            let cm = &f.commands[f.current_command as usize];
            if cm.indent <= indent && codes.contains(&cm.code) {
                break;
            }
            f.current_command += 1;
        }
    }
    fn option(&mut self, com: &EventCommand, idx: u8, next: &[i32]) -> bool {
        if self.get_sub(com.indent) == idx {
            self.set_sub(com.indent, SENTINEL);
        } else {
            self.skip_to(next, com.indent);
        }
        true
    }
    /// Delivers the outcome of a battle, shop or inn started by this interpreter.
    pub fn resume(&mut self, r: Resume) {
        match r {
            Resume::Choice(v) => {
                if let Some(indent) = self.pending_choice.take()
                    && !self.state.stack.is_empty()
                {
                    self.set_sub(indent, v.clamp(0, 254) as u8);
                }
            }
            Resume::Battle(v) => {
                if let Some((indent, _)) = self.pending_result.take()
                    && !self.state.stack.is_empty()
                {
                    self.set_sub(indent, v.clamp(0, 254) as u8);
                }
            }
            Resume::Shop | Resume::Inn | Resume::None => {}
        }
    }
    /// Shop/inn completion: `ok` selects Transaction/Stay.
    pub fn resume_choice_result(&mut self, ok: bool) {
        if let Some((indent, _)) = self.pending_result.take()
            && !self.state.stack.is_empty()
        {
            self.set_sub(indent, if ok { 0 } else { 1 });
        }
    }

    /// Runs commands until a wait, a message or an async operation.
    pub fn update(&mut self, g: &mut Game, reset: bool) {
        if reset {
            self.loop_count = 0;
        }
        if !self.running() {
            return;
        }
        while self.loop_count < LOOP_LIMIT {
            self.loop_count += 1;
            if g.async_op.is_some() {
                break;
            }
            if self.main {
                if g.s.party_location.boarding || g.s.party_location.unboarding {
                    break;
                }
                if g.s.party_location.vehicle == 3 && (g.vehicle(2).remaining_ascent > 0 || g.vehicle(2).remaining_descent > 0) {
                    break;
                }
                if g.pending_message.is_some() || (g.message_active && self.pending_choice.is_some()) {
                    break;
                }
            } else if g.message_active && self.state.show_message {
                break;
            }
            if let Some(v) = g.choice_result.take().filter(|_| self.pending_choice.is_some()) {
                self.resume(Resume::Choice(v));
            }
            self.state.show_message = false;
            self.state.abort_on_escape = false;
            if self.state.wait_time > 0 {
                self.state.wait_time -= 1;
                break;
            }
            if self.state.wait_key_enter {
                if g.message_active || !g.input.triggered(crate::input::Key::Decision) {
                    break;
                }
                self.state.wait_key_enter = false;
            }
            if self.wait_pan {
                if g.has_map() && g.pan_pending() {
                    break;
                }
                self.wait_pan = false;
            }
            if self.state.wait_movement {
                if g.has_map() && g.any_move_pending() {
                    break;
                }
                self.state.wait_movement = false;
            }
            if self.state.keyinput_wait {
                if g.message_active {
                    break;
                }
                let key = self.check_key_input(g);
                let var = i32::from(self.state.keyinput_variable);
                g.set_var(var, key);
                if key == 0 {
                    self.key_wait_frames += 1;
                    break;
                }
                if self.state.keyinput_timed {
                    g.set_var(self.state.keyinput_time_variable, self.key_wait_frames * 10 / 60);
                }
                self.state.keyinput_wait = false;
            }
            if g.need_refresh && g.has_map() {
                g.refresh_pages(false);
            }
            let Some(f) = self.state.stack.last() else { break };
            if f.current_command >= f.commands.len() as i32 {
                if !self.finish_frame(g) {
                    break;
                }
                continue;
            }
            let depth = self.state.stack.len();
            let before = f.current_command;
            let com = f.commands[before as usize].clone();
            let mut com = com;
            if com.parameters.len() < 32 {
                // Missing trailing parameters read as zero.
                com.parameters.resize(min_params(com.code).max(com.parameters.len()), 0);
            }
            if !self.execute(g, &com) {
                break;
            }
            if self.kind == Kind::Battle && g.battle.as_ref().is_some_and(|b| b.ended()) {
                break;
            }
            if depth > self.state.stack.len() {
                continue;
            }
            if let Some(f) = self.state.stack.get_mut(depth - 1)
                && f.current_command == before
            {
                f.current_command += 1;
            }
        }
        if g.need_refresh && g.has_map() {
            g.refresh_pages(false);
        }
    }
    fn finish_frame(&mut self, g: &mut Game) -> bool {
        let base = self.state.stack.len() == 1;
        let event_id = self.state.stack.last().map_or(0, |f| f.event_id);
        if self.main && base && g.battle.is_none() {
            g.s.system.face_name = Default::default();
            g.s.system.face_id = 0;
        }
        if base && event_id > 0 && self.main && g.has_map()
            && let Some(i) = g.event_index(event_id)
        {
            let b = &mut g.s.map_info.events[i].base;
            b.pause = false;
            let d = b.direction;
            if !(b.lock_facing || b.animation_type == crate::lcf::enums::event_page_anim_type::SPIN) && d < 4 {
                b.facing = d;
            }
        }
        if !self.main && base {
            self.frame().current_command = 0;
        } else {
            self.state.stack.pop();
        }
        !base
    }
    fn check_key_input(&self, g: &Game) -> i32 {
        use crate::input::Key as K;
        let st = &self.state;
        let i = &g.input;
        let t = |k: K| i.triggered(k);
        let p = |k: K| i.pressed(k);
        let dir = |k: K| if st.keyinput_all_directions { p(k) } else { t(k) };
        let mut r = 0;
        if st.keyinput_2kdown_2k3operators != 0 || st.keyinput_2k3down != 0 || st.keyinput_all_directions {
            let down = if g.is2k3 { st.keyinput_2k3down != 0 } else { st.keyinput_2kdown_2k3operators != 0 };
            if (down || st.keyinput_all_directions) && dir(K::Down) {
                r = 1;
            }
        }
        let left = if g.is2k3 { st.keyinput_2k3left != 0 } else { st.keyinput_2kleft_2k3shift != 0 };
        if (left || st.keyinput_all_directions) && dir(K::Left) {
            r = 2;
        }
        let right = if g.is2k3 { st.keyinput_2k3right != 0 } else { st.keyinput_2kright != 0 };
        if (right || st.keyinput_all_directions) && dir(K::Right) {
            r = 3;
        }
        let up = if g.is2k3 { st.keyinput_2k3up != 0 } else { st.keyinput_2kup != 0 };
        if (up || st.keyinput_all_directions) && dir(K::Up) {
            r = 4;
        }
        if st.keyinput_decision != 0 && t(K::Decision) {
            r = 5;
        }
        if st.keyinput_cancel != 0 && t(K::Cancel) {
            r = 6;
        }
        let shift = if g.is2k3 { st.keyinput_2kleft_2k3shift != 0 } else { st.keyinput_2kshift_2k3numbers != 0 };
        if shift && t(K::Shift) {
            r = 7;
        }
        if g.is2k3 && st.keyinput_2kshift_2k3numbers != 0 {
            for (n, k) in [K::N0, K::N1, K::N2, K::N3, K::N4, K::N5, K::N6, K::N7, K::N8, K::N9].into_iter().enumerate() {
                if t(k) {
                    r = 10 + n as i32;
                }
            }
        }
        if g.is2k3 && st.keyinput_2kdown_2k3operators != 0 {
            for (n, k) in [K::Plus, K::Minus, K::Mul, K::Div, K::Period].into_iter().enumerate() {
                if t(k) {
                    r = 20 + n as i32;
                }
            }
        }
        r
    }

    fn actors(&self, g: &Game, mode: i32, v: i32) -> Vec<i32> {
        match mode {
            0 => g.party(),
            1 => vec![v],
            _ => vec![g.var(v)],
        }
        .into_iter()
        .filter(|&a| g.actor(a).is_some())
        .collect()
    }

    fn execute(&mut self, g: &mut Game, com: &EventCommand) -> bool {
        let p = &com.parameters;
        let txt = |g: &Game| g.text(&com.string);
        match com.code {
            c::SHOW_MESSAGE => return self.show_message(g, com),
            c::MESSAGE_OPTIONS => {
                let s = &mut g.s.system;
                s.message_transparent = i32::from(p[0] != 0);
                s.message_position = p[1];
                s.message_prevent_overlap = i32::from(p[2] != 0);
                s.message_continue_events = i32::from(p[3] != 0);
            }
            c::CHANGE_FACE_GRAPHIC => {
                g.s.system.face_name = com.string.clone();
                g.s.system.face_id = p[0];
                g.s.system.face_right = p[1] != 0;
                g.s.system.face_flip = p[2] != 0;
            }
            c::SHOW_CHOICE => {
                if g.pending_message.is_some() || (g.message_active && !self.main) {
                    return false;
                }
                let mut m = Message::default();
                self.setup_choices(g, com, &mut m);
                m.choice_cancel = p[0];
                g.pending_message = Some(m);
                self.state.show_message = true;
                self.frame().current_command += 1;
                return false;
            }
            c::SHOW_CHOICE_OPTION => return self.option(com, p[0].clamp(0, 254) as u8, &[c::SHOW_CHOICE_OPTION, c::SHOW_CHOICE_END]),
            c::SHOW_CHOICE_END | c::END_BRANCH | c::END_BRANCH_B | c::LABEL | c::COMMENT | c::COMMENT_2 | c::END_SHOP | c::END_INN | c::END_BATTLE | c::END => {}
            c::INPUT_NUMBER => {
                if g.pending_message.is_some() || (g.message_active && !self.main) {
                    return false;
                }
                let m = Message { number_digits: p[0].clamp(1, 7), number_var: p[1], number_start: Some(0), ..Default::default() };
                g.pending_message = Some(m);
                self.state.show_message = true;
                self.frame().current_command += 1;
                return false;
            }
            c::CONTROL_SWITCHES => {
                let (a, b) = match p[0] {
                    0 | 1 => (p[1], if p[0] == 1 { p[2] } else { p[1] }),
                    _ => {
                        let v = g.var(p[1]);
                        (v, v)
                    }
                };
                if a > 0 && b - a < 100_000 {
                    for id in a..=b {
                        let v = match p[3] {
                            0 => true,
                            1 => false,
                            _ => !g.switch(id),
                        };
                        g.set_switch(id, v);
                    }
                }
            }
            c::CONTROL_VARS => self.control_vars(g, com),
            c::TIMER_OPERATION => {
                let which = if g.is2k3 && p.len() > 5 { p[5] } else { 0 };
                let inv = &mut g.s.inventory;
                let (frames, active, visible, battle) = if which == 0 {
                    (&mut inv.timer1_frames, &mut inv.timer1_active, &mut inv.timer1_visible, &mut inv.timer1_battle)
                } else {
                    (&mut inv.timer2_frames, &mut inv.timer2_active, &mut inv.timer2_visible, &mut inv.timer2_battle)
                };
                match p[0] {
                    0 => {
                        let secs = if p[1] == 0 { p[2] } else { 0 };
                        *frames = secs * 60 + 1;
                        if p[1] != 0 {
                            *frames = -1;
                        }
                    }
                    1 => {
                        *active = true;
                        *visible = p[3] != 0;
                        *battle = p[4] != 0;
                    }
                    _ => *active = false,
                }
                if p[0] == 0 && p[1] != 0 {
                    let v = g.var(p[2]);
                    let inv = &mut g.s.inventory;
                    if which == 0 {
                        inv.timer1_frames = v * 60 + 1;
                    } else {
                        inv.timer2_frames = v * 60 + 1;
                    }
                }
            }
            c::CHANGE_GOLD => {
                let v = g.value_or_var(p[1], p[2]);
                g.add_gold(if p[0] == 0 { v } else { -v });
            }
            c::CHANGE_ITEMS => {
                let n = g.value_or_var(p[3], p[4]);
                let id = if p[1] == 0 { p[2] } else { g.var(p[2]) };
                g.add_item(id, if p[0] == 0 { n } else { -n });
            }
            c::CHANGE_PARTY_MEMBERS => {
                let id = g.value_or_var(p[1], p[2]);
                if p[0] == 0 {
                    g.add_actor(id);
                } else {
                    g.remove_actor(id);
                }
                if g.has_map() {
                    g.refresh_player_graphic();
                }
            }
            c::CHANGE_EXP => {
                let v = g.value_or_var(p[3], p[4]);
                let mut msgs = Vec::new();
                for a in self.actors(g, p[0], p[1]) {
                    let e = g.exp(a);
                    g.change_exp(a, if p[2] == 0 { e.saturating_add(v) } else { e - v }, if p[5] != 0 { Some(&mut msgs) } else { None });
                }
                return self.level_messages(g, msgs);
            }
            c::CHANGE_LEVEL => {
                let v = g.value_or_var(p[3], p[4]);
                let mut msgs = Vec::new();
                for a in self.actors(g, p[0], p[1]) {
                    let l = g.level(a);
                    g.change_level(a, if p[2] == 0 { l + v } else { l - v }, if p[5] != 0 { Some(&mut msgs) } else { None });
                }
                return self.level_messages(g, msgs);
            }
            c::CHANGE_PARAMETERS => {
                let v = g.value_or_var(p[4], p[5]);
                let v = if p[2] == 0 { v } else { -v };
                for a in self.actors(g, p[0], p[1]) {
                    let (bhp, bsp) = (g.base_max_hp(a), g.base_max_sp(a));
                    if let Some(s) = g.actor_mut(a) {
                        match p[3] {
                            0 => s.hp_mod = (s.hp_mod + v).clamp(-9999, 9999),
                            1 => s.sp_mod = (s.sp_mod + v).clamp(-9999, 9999),
                            2 => s.attack_mod = (s.attack_mod + v).clamp(-999, 999),
                            3 => s.defense_mod = (s.defense_mod + v).clamp(-999, 999),
                            4 => s.spirit_mod = (s.spirit_mod + v).clamp(-999, 999),
                            _ => s.agility_mod = (s.agility_mod + v).clamp(-999, 999),
                        }
                    }
                    let _ = (bhp, bsp);
                    let (h, s) = (g.hp(a), g.sp(a));
                    g.set_hp(a, h);
                    g.set_sp(a, s);
                }
            }
            c::CHANGE_SKILLS => {
                let skill = g.value_or_var(p[3], p[4]);
                for a in self.actors(g, p[0], p[1]) {
                    if p[2] == 0 {
                        g.learn_skill(a, skill);
                    } else {
                        g.unlearn_skill(a, skill);
                    }
                }
            }
            c::CHANGE_EQUIPMENT => {
                let actors = self.actors(g, p[0], p[1]);
                if p[2] == 0 {
                    let item = g.value_or_var(p[3], p[4]);
                    let Some(it) = elem(&g.db.items, item).cloned() else { return true };
                    if !(1..=5).contains(&it.type_) {
                        return true;
                    }
                    for a in actors {
                        if !g.can_equip(a, item) {
                            continue;
                        }
                        if g.item_count(item) == 0 {
                            g.add_item(item, 1);
                        }
                        let mut slot = it.type_ as usize;
                        if it.type_ == 1
                            && g.actor(a).is_some_and(|s| s.two_weapon)
                            && g.actor(a).is_some_and(|s| s.equipped.first().is_some_and(|&e| e != 0))
                        {
                            slot = 2;
                        }
                        g.change_equipment(a, slot, item);
                    }
                } else {
                    let slots: Vec<usize> = match p[3] {
                        0 => vec![1],
                        1 => vec![2],
                        2 => vec![3],
                        3 => vec![4],
                        4 => vec![5],
                        _ => vec![1, 2, 3, 4, 5],
                    };
                    for a in actors {
                        for &s in &slots {
                            g.change_equipment(a, s, 0);
                        }
                    }
                }
            }
            c::CHANGE_HP => {
                let v = g.value_or_var(p[3], p[4]);
                for a in self.actors(g, p[0], p[1]) {
                    g.change_hp(a, if p[2] == 0 { v } else { -v }, p[5] != 0);
                }
                if g.battle.is_none() && !g.party_alive() && !g.party().is_empty() {
                    g.async_op = Some(AsyncOp::GameOver);
                    return true;
                }
            }
            c::CHANGE_SP => {
                let v = g.value_or_var(p[3], p[4]);
                for a in self.actors(g, p[0], p[1]) {
                    let s = g.sp(a);
                    g.set_sp(a, if p[2] == 0 { s + v } else { s - v });
                }
            }
            c::CHANGE_CONDITION => {
                for a in self.actors(g, p[0], p[1]) {
                    if p[2] == 0 {
                        g.add_state(a, p[3]);
                    } else {
                        g.remove_state(a, p[3]);
                    }
                }
                if g.battle.is_none() && !g.party_alive() && !g.party().is_empty() {
                    g.async_op = Some(AsyncOp::GameOver);
                    return true;
                }
            }
            c::FULL_HEAL => {
                for a in self.actors(g, p[0], p[1]) {
                    g.full_heal(a);
                }
            }
            c::SIMULATED_ATTACK => {
                for a in self.actors(g, p[0], p[1]) {
                    let def = g.base_param(a, 1);
                    let spi = g.base_param(a, 2);
                    let mut result = p[2] - def * p[3] / 400 - spi * p[4] / 800;
                    if p[5] != 0 {
                        let var = result * p[5] / 10;
                        result += g.rng.range(-var.abs(), var.abs());
                    }
                    result = result.max(0);
                    g.change_hp(a, -result, true);
                    if p[6] != 0 {
                        g.set_var(p[7], result);
                    }
                }
                if g.battle.is_none() && !g.party_alive() && !g.party().is_empty() {
                    g.async_op = Some(AsyncOp::GameOver);
                    return true;
                }
            }
            c::CHANGE_HERO_NAME => {
                if let Some(a) = g.actor_mut(p[0]) {
                    a.name = com.string.clone();
                }
            }
            c::CHANGE_HERO_TITLE => {
                if let Some(a) = g.actor_mut(p[0]) {
                    a.title = com.string.clone();
                }
            }
            c::CHANGE_SPRITE_ASSOCIATION => {
                if let Some(a) = g.actor_mut(p[0]) {
                    a.sprite_name = com.string.clone();
                    a.sprite_id = p[1];
                    a.transparency = if p[2] != 0 { 3 } else { 0 };
                }
                if g.has_map() {
                    g.refresh_player_graphic();
                }
            }
            c::CHANGE_ACTOR_FACE => {
                if let Some(a) = g.actor_mut(p[0]) {
                    a.face_name = com.string.clone();
                    a.face_id = p[1];
                }
            }
            c::CHANGE_VEHICLE_GRAPHIC => {
                let v = g.vehicle_mut(p[0].clamp(0, 2) as usize);
                v.base.sprite_name = com.string.clone();
                v.base.sprite_id = p[1];
                v.orig_sprite_name = com.string.clone();
                v.orig_sprite_id = p[1];
            }
            c::CHANGE_SYSTEM_BGM => {
                let m = lcf::Music { name: com.string.clone(), fadein: p[1], volume: p[2], tempo: p[3], balance: p[4] };
                let s = &mut g.s.system;
                match p[0] {
                    0 => s.battle_music = m,
                    1 => s.battle_end_music = m,
                    2 => s.inn_music = m,
                    3 => s.boat_music = m,
                    4 => s.ship_music = m,
                    5 => s.airship_music = m,
                    6 => s.gameover_music = m,
                    _ => s.title_music = m,
                }
            }
            c::CHANGE_SYSTEM_SFX => {
                let snd = lcf::Sound { name: com.string.clone(), volume: p[1], tempo: p[2], balance: p[3] };
                let s = &mut g.s.system;
                match p[0] {
                    0 => s.cursor_se = snd,
                    1 => s.decision_se = snd,
                    2 => s.cancel_se = snd,
                    3 => s.buzzer_se = snd,
                    4 => s.battle_se = snd,
                    5 => s.escape_se = snd,
                    6 => s.enemy_attack_se = snd,
                    7 => s.enemy_damaged_se = snd,
                    8 => s.actor_damaged_se = snd,
                    9 => s.dodge_se = snd,
                    10 => s.enemy_death_se = snd,
                    _ => s.item_se = snd,
                }
            }
            c::CHANGE_SYSTEM_GRAPHICS => {
                g.s.system.graphics_name = com.string.clone();
                g.s.system.message_stretch = p[0];
                g.s.system.font_id = p[1];
            }
            c::CHANGE_SCREEN_TRANSITIONS => {
                let v = p[1] as i8;
                let s = &mut g.s.system;
                match p[0] {
                    0 => s.transition_out = v,
                    1 => s.transition_in = v,
                    2 => s.battle_start_fadeout = v,
                    3 => s.battle_start_fadein = v,
                    4 => s.battle_end_fadeout = v,
                    _ => s.battle_end_fadein = v,
                }
            }
            c::ENEMY_ENCOUNTER => {
                if g.battle.is_some() {
                    return true;
                }
                let troop = g.value_or_var(p[0], p[1]);
                let background = match p[2] {
                    1 => Some(txt(g)),
                    _ => None,
                };
                let terrain = if p[2] == 2 && p.len() > 8 { p[8] } else { 0 };
                let args = BattleArgs { troop, background, terrain, first_strike: p[5] != 0, escape_mode: p[3], defeat_mode: p[4], formation: p.get(7).copied().unwrap_or(0), condition: p.get(6).copied().unwrap_or(0), from_event: true };
                self.set_sub(com.indent, SENTINEL);
                self.pending_result = Some((com.indent, 0));
                g.async_op = Some(AsyncOp::Battle(args));
            }
            c::VICTORY_HANDLER => return self.option(com, 0, &[c::ESCAPE_HANDLER, c::DEFEAT_HANDLER, c::END_BATTLE]),
            c::ESCAPE_HANDLER => return self.option(com, 1, &[c::VICTORY_HANDLER, c::DEFEAT_HANDLER, c::END_BATTLE]),
            c::DEFEAT_HANDLER => return self.option(com, 2, &[c::VICTORY_HANDLER, c::ESCAPE_HANDLER, c::END_BATTLE]),
            c::OPEN_SHOP => {
                let items: Vec<i32> = p.get(4..).map(|s| s.to_vec()).unwrap_or_default();
                self.set_sub(com.indent, SENTINEL);
                self.pending_result = Some((com.indent, 0));
                g.async_op = Some(AsyncOp::Shop { kind: p[0], template: p[1], items });
            }
            c::TRANSACTION => return self.option(com, 0, &[c::NO_TRANSACTION, c::END_SHOP]),
            c::NO_TRANSACTION => return self.option(com, 1, &[c::TRANSACTION, c::END_SHOP]),
            c::SHOW_INN => {
                if g.pending_message.is_some() || g.message_active {
                    return false;
                }
                self.set_sub(com.indent, SENTINEL);
                self.pending_result = Some((com.indent, 0));
                g.async_op = Some(AsyncOp::Inn { kind: p[0], price: p[1] });
            }
            c::STAY => return self.option(com, 0, &[c::NO_STAY, c::END_INN]),
            c::NO_STAY => return self.option(com, 1, &[c::STAY, c::END_INN]),
            c::ENTER_HERO_NAME => g.async_op = Some(AsyncOp::NameInput { actor: p[0], charset: p[1], use_default: p[2] != 0 }),
            c::TELEPORT => {
                if g.battle.is_some() {
                    return true;
                }
                let dir = if g.is2k3 && p.len() > 3 { p[3] - 1 } else { -1 };
                g.async_op = Some(AsyncOp::Teleport { map: p[0], x: p[1], y: p[2], dir });
            }
            c::MEMORIZE_LOCATION => {
                let (x, y) = g.player_pos();
                let m = g.s.party_location.base.map_id;
                g.set_var(p[0], m);
                g.set_var(p[1], x);
                g.set_var(p[2], y);
            }
            c::RECALL_TO_LOCATION => {
                let (m, x, y) = (g.var(p[0]), g.var(p[1]), g.var(p[2]));
                if m > 0 {
                    g.async_op = Some(AsyncOp::Teleport { map: m, x, y, dir: -1 });
                }
            }
            c::ENTER_EXIT_VEHICLE => {
                if g.has_map() {
                    g.get_on_off_vehicle();
                }
            }
            c::SET_VEHICLE_LOCATION => {
                let m = g.value_or_var(p[1], p[2]);
                let x = g.value_or_var(p[1], p[3]);
                let y = g.value_or_var(p[1], p[4]);
                let vi = p[0];
                if vi == -1 || vi > 2 {
                    // The party itself (2k3 extension): teleport.
                    g.async_op = Some(AsyncOp::Teleport { map: m, x, y, dir: -1 });
                } else {
                    let v = g.vehicle_mut(vi as usize);
                    v.base.map_id = m;
                    v.base.position_x = x;
                    v.base.position_y = y;
                    v.base.remaining_step = 0;
                }
            }
            c::CHANGE_EVENT_LOCATION => {
                let x = g.value_or_var(p[1], p[2]);
                let y = g.value_or_var(p[1], p[3]);
                if let Some(ch) = g.has_map().then(|| g.character_by_id(p[0], self.this_event())).flatten() {
                    let b = g.ch_mut(ch);
                    b.position_x = x;
                    b.position_y = y;
                    b.remaining_step = 0;
                    if g.is2k3 && p.len() > 4 && p[4] > 0 {
                        let b = g.ch_mut(ch);
                        b.direction = p[4] - 1;
                        b.facing = p[4] - 1;
                    }
                    if ch == Ch::Player {
                        g.center_on_player();
                    }
                }
            }
            c::TRADE_EVENT_LOCATIONS => {
                let te = self.this_event();
                if let (Some(a), Some(b)) = (g.character_by_id(p[0], te), g.character_by_id(p[1], te)) {
                    let (ax, ay) = (g.ch(a).position_x, g.ch(a).position_y);
                    let (bx, by) = (g.ch(b).position_x, g.ch(b).position_y);
                    {
                        let ca = g.ch_mut(a);
                        ca.position_x = bx;
                        ca.position_y = by;
                        ca.remaining_step = 0;
                    }
                    let cb = g.ch_mut(b);
                    cb.position_x = ax;
                    cb.position_y = ay;
                    cb.remaining_step = 0;
                }
            }
            c::STORE_TERRAIN_ID => {
                let x = g.value_or_var(p[0], p[1]);
                let y = g.value_or_var(p[0], p[2]);
                let t = if g.has_map() && g.valid(x, y) { g.terrain_id(x, y) } else { 0 };
                g.set_var(p[3], t);
            }
            c::STORE_EVENT_ID => {
                let x = g.value_or_var(p[0], p[1]);
                let y = g.value_or_var(p[0], p[2]);
                let id = g.s.map_info.events.iter().find(|e| e.base.active && e.base.position_x == x && e.base.position_y == y).map_or(0, |e| e.id);
                g.set_var(p[3], id);
            }
            c::ERASE_SCREEN => {
                if g.battle.is_some() {
                    return true;
                }
                g.async_op = Some(AsyncOp::EraseScreen(p[0]));
            }
            c::SHOW_SCREEN => {
                if g.battle.is_some() {
                    return true;
                }
                g.async_op = Some(AsyncOp::ShowScreen(p[0]));
            }
            c::TINT_SCREEN => {
                g.tint(p[0], p[1], p[2], p[3], p[4]);
                if p[5] != 0 {
                    self.state.wait_time = p[4] * 6;
                }
            }
            c::FLASH_SCREEN => {
                let mode = if g.is2k3 && p.len() > 6 { p[6] } else { 0 };
                match mode {
                    0 => {
                        g.flash_screen(p[0], p[1], p[2], p[3], p[4] * 6, false);
                        if p[5] != 0 {
                            self.state.wait_time = p[4] * 6;
                        }
                    }
                    1 => g.flash_screen(p[0], p[1], p[2], p[3], p[4] * 6, true),
                    _ => g.flash_screen(0, 0, 0, 0, 0, false),
                }
            }
            c::SHAKE_SCREEN => {
                let mode = if g.is2k3 && p.len() > 4 { p[4] } else { 0 };
                match mode {
                    0 => {
                        g.shake(p[0], p[1], p[2] * 6, false);
                        if p[3] != 0 {
                            self.state.wait_time = p[2] * 6;
                        }
                    }
                    1 => g.shake(p[0], p[1], 0, true),
                    _ => g.shake(0, 0, 0, false),
                }
            }
            c::PAN_SCREEN => {
                let pl = &mut g.s.party_location;
                let mut wait = false;
                match p[0] {
                    0 => pl.pan_state = 0,
                    1 => pl.pan_state = 1,
                    2 => {
                        let d = p[1];
                        let dist = p[2] * crate::map::TILE;
                        pl.pan_finish_x += match d {
                            1 => -dist,
                            3 => dist,
                            _ => 0,
                        };
                        pl.pan_finish_y += match d {
                            0 => dist,
                            2 => -dist,
                            _ => 0,
                        };
                        pl.pan_speed = 2 << p[3].clamp(1, 6);
                        wait = p[4] != 0;
                    }
                    _ => {
                        pl.pan_finish_x = crate::lcf::kPanXDefault;
                        pl.pan_finish_y = crate::lcf::kPanYDefault;
                        pl.pan_speed = 2 << p[3].clamp(1, 6);
                        wait = p[4] != 0;
                    }
                }
                if wait {
                    self.wait_pan = true;
                }
            }
            c::WEATHER_EFFECTS => {
                g.s.screen.weather = p[0];
                g.s.screen.weather_strength = p[1];
            }
            c::SHOW_PICTURE => self.show_picture(g, com),
            c::MOVE_PICTURE => return self.move_picture(g, com),
            c::ERASE_PICTURE => {
                let (a, b) = if g.is2k3 && p.len() > 2 {
                    match p[1] {
                        1 => (p[0], p[2]),
                        2 => (g.var(p[0]), g.var(p[0])),
                        _ => (p[0], p[0]),
                    }
                } else {
                    (p[0], p[0])
                };
                for id in a.max(1)..=b.min(2000) {
                    if let Some(pic) = g.picture_mut(id) {
                        pic.name = Default::default();
                    }
                }
            }
            c::SHOW_BATTLE_ANIMATION => {
                if g.battle.is_some() {
                    return crate::battle::cmd_show_animation(g, self, com);
                }
                g.map_animation = Some(crate::screen::MapAnimation { id: p[0], target: p[1], global: p[3] != 0, frame: 0 });
                if let Some(a) = g.animation(p[0]).cloned() {
                    for t in a.timings.iter().filter(|t| t.frame == 1) {
                        g.play_se(&t.se);
                    }
                }
                if p[2] != 0 {
                    let frames = g.animation(p[0]).map_or(0, |a| a.frames.len() as i32 * 2);
                    self.state.wait_time = frames;
                }
            }
            c::PLAYER_VISIBILITY => g.s.party_location.base.sprite_hidden = p[0] == 0,
            c::FLASH_SPRITE => {
                if let Some(ch) = g.character_by_id(p[0], self.this_event()) {
                    let b = g.ch_mut(ch);
                    b.flash_red = p[1];
                    b.flash_green = p[2];
                    b.flash_blue = p[3];
                    b.flash_current_level = f64::from(p[4]);
                    b.flash_time_left = p[5] * 6;
                    if p[6] != 0 {
                        self.state.wait_time = p[5] * 6;
                    }
                }
            }
            c::MOVE_EVENT => {
                if !g.has_map() {
                    return true;
                }
                if let Some(ch) = g.character_by_id(p[0], self.this_event()) {
                    let mut route = lcf::MoveRoute { repeat: p[2] & 1 != 0, skippable: p[3] != 0, ..Default::default() };
                    let mut i = 4;
                    while i < p.len() {
                        let id = p[i];
                        i += 1;
                        let mut m = lcf::MoveCommand { command_id: id, ..Default::default() };
                        match id {
                            32 | 33 => {
                                m.parameter_a = *p.get(i).unwrap_or(&0);
                                i += 1;
                            }
                            34 => {
                                let n = *p.get(i).unwrap_or(&0) as usize;
                                i += 1;
                                m.parameter_string = lcf::Bytes(p.get(i..i + n).unwrap_or(&[]).iter().map(|&b| b as u8).collect());
                                i += n;
                                m.parameter_a = *p.get(i).unwrap_or(&0);
                                i += 1;
                            }
                            35 => {
                                let n = *p.get(i).unwrap_or(&0) as usize;
                                i += 1;
                                m.parameter_string = lcf::Bytes(p.get(i..i + n).unwrap_or(&[]).iter().map(|&b| b as u8).collect());
                                i += n;
                                m.parameter_a = *p.get(i).unwrap_or(&0);
                                m.parameter_b = *p.get(i + 1).unwrap_or(&0);
                                m.parameter_c = *p.get(i + 2).unwrap_or(&0);
                                i += 3;
                            }
                            _ => {}
                        }
                        route.move_commands.push(m);
                    }
                    g.force_move_route(ch, route, p[1]);
                }
            }
            c::PROCEED_WITH_MOVEMENT => {
                if g.has_map() && g.any_move_pending() {
                    self.state.wait_movement = true;
                    self.frame().current_command += 1;
                    return false;
                }
            }
            c::HALT_ALL_MOVEMENT => {
                if g.has_map() {
                    let mut all = vec![Ch::Player, Ch::Vehicle(0), Ch::Vehicle(1), Ch::Vehicle(2)];
                    all.extend((0..g.s.map_info.events.len()).map(Ch::Event));
                    for ch in all {
                        g.cancel_move_route(ch);
                    }
                }
            }
            c::WAIT => {
                if p.len() <= 1 || p[1] == 0 || !g.is2k3 {
                    self.state.wait_time = p[0] * 6;
                } else {
                    self.state.wait_key_enter = true;
                }
                self.frame().current_command += 1;
                return false;
            }
            c::PLAY_BGM => {
                let m = lcf::Music { name: com.string.clone(), fadein: p[0], volume: p[1], tempo: p[2], balance: p[3] };
                g.play_bgm(m);
            }
            c::FADE_OUT_BGM => {
                g.music.push(MusicCmd::Fade(p[0]));
                g.s.system.current_music = Default::default();
            }
            c::MEMORIZE_BGM => g.s.system.stored_music = g.s.system.current_music.clone(),
            c::PLAY_MEMORIZED_BGM => {
                let m = g.s.system.stored_music.clone();
                g.play_bgm(m);
            }
            c::PLAY_SOUND => {
                let s = lcf::Sound { name: com.string.clone(), volume: p[0], tempo: p[1], balance: p[2] };
                g.play_se(&s);
            }
            c::PLAY_MOVIE => {
                let name = txt(g);
                let x = g.value_or_var(p[0], p[1]);
                let y = g.value_or_var(p[0], p[2]);
                g.async_op = Some(AsyncOp::Movie { name, x, y, w: p[3], h: p[4] });
            }
            c::KEY_INPUT_PROC => self.key_input(g, com),
            c::CHANGE_MAP_TILESET => {
                if g.has_map() {
                    g.set_chipset(p[0]);
                }
            }
            c::CHANGE_PBG => {
                let mi = &mut g.s.map_info;
                mi.parallax_name = com.string.clone();
                mi.parallax_horz = p[0] != 0;
                mi.parallax_vert = p[1] != 0;
                mi.parallax_horz_auto = p[2] != 0;
                mi.parallax_horz_speed = p[3];
                mi.parallax_vert_auto = p[4] != 0;
                mi.parallax_vert_speed = p[5];
                if let Some(m) = g.map.as_mut() {
                    m.parallax_ox = 0;
                    m.parallax_oy = 0;
                }
            }
            c::CHANGE_ENCOUNTER_STEPS => g.s.map_info.encounter_steps = p[0],
            c::TILE_SUBSTITUTION => {
                let (old, new) = (p[1].clamp(0, 143) as usize, p[2].clamp(0, 143) as u8);
                let arr = if p[0] != 0 { &mut g.s.map_info.upper_tiles } else { &mut g.s.map_info.lower_tiles };
                if arr.len() < 144 {
                    *arr = (0..144).collect();
                }
                for v in arr.iter_mut() {
                    if usize::from(*v) == old {
                        *v = new;
                    }
                }
                if let Some(m) = g.map.as_mut() {
                    m.revision += 1;
                }
            }
            c::TELEPORT_TARGETS => {
                let map = p[1];
                g.s.targets.retain(|t| t.map_id != map);
                if p[0] == 0 {
                    g.s.targets.push(lcf::SaveTarget { id: map, map_id: map, map_x: p[2], map_y: p[3], switch_on: p[4] != 0, switch_id: p[5] });
                }
            }
            c::CHANGE_TELEPORT_ACCESS => g.s.system.teleport_allowed = p[0] != 0,
            c::ESCAPE_TARGET => {
                g.s.targets.retain(|t| t.id != 0);
                g.s.targets.insert(0, lcf::SaveTarget { id: 0, map_id: p[0], map_x: p[1], map_y: p[2], switch_on: p[3] != 0, switch_id: p[4] });
            }
            c::CHANGE_ESCAPE_ACCESS => g.s.system.escape_allowed = p[0] != 0,
            c::OPEN_SAVE_MENU => {
                if g.battle.is_none() {
                    g.async_op = Some(AsyncOp::SaveMenu);
                }
            }
            c::CHANGE_SAVE_ACCESS => g.s.system.save_allowed = p[0] != 0,
            c::OPEN_MAIN_MENU => {
                if g.battle.is_none() {
                    g.async_op = Some(AsyncOp::MainMenu);
                }
            }
            c::CHANGE_MAIN_MENU_ACCESS => g.s.system.menu_allowed = p[0] != 0,
            c::CONDITIONAL_BRANCH => return self.conditional(g, com),
            c::ELSE_BRANCH => return self.option(com, 1, &[c::END_BRANCH]),
            c::CONDITIONAL_BRANCH_B => return crate::battle::cmd_conditional(g, self, com),
            c::ELSE_BRANCH_B => return self.option(com, 1, &[c::END_BRANCH_B]),
            c::JUMP_TO_LABEL => {
                let f = self.frame();
                if let Some(i) = f.commands.iter().position(|cm| cm.code == c::LABEL && cm.parameters.first() == Some(&p[0])) {
                    f.current_command = i as i32;
                }
            }
            c::LOOP => {}
            c::BREAK_LOOP => {
                let f = self.frame();
                let n = f.commands.len() as i32;
                let mut i = f.current_command + 1;
                // Leave the innermost loop: its End Loop sits at a lower indent.
                while i < n {
                    let cm = &f.commands[i as usize];
                    if cm.code == c::END_LOOP && cm.indent < com.indent {
                        f.current_command = i + 1;
                        return true;
                    }
                    i += 1;
                }
                f.current_command = n;
            }
            c::END_LOOP => {
                let f = self.frame();
                let mut i = f.current_command - 1;
                while i >= 0 {
                    let cm = &f.commands[i as usize];
                    if cm.code == c::LOOP && cm.indent == com.indent {
                        f.current_command = i + 1;
                        return true;
                    }
                    i -= 1;
                }
            }
            c::END_EVENT_PROCESSING => {
                let f = self.frame();
                f.current_command = f.commands.len() as i32;
                self.state.stack.truncate(1);
                if let Some(f) = self.state.stack.first_mut() {
                    f.current_command = f.commands.len() as i32;
                }
                return true;
            }
            c::ERASE_EVENT => {
                let id = self.this_event();
                if id > 0
                    && let Some(i) = g.event_index(id)
                {
                    g.s.map_info.events[i].base.active = false;
                    g.need_refresh = true;
                    if !self.main {
                        // A parallel event stops at once.
                        let f = self.frame();
                        f.current_command = f.commands.len() as i32;
                    }
                }
            }
            c::CALL_EVENT => {
                let (list, id) = match p[0] {
                    0 => (elem(&g.db.commonevents, p[1]).map(|e| e.event_commands.clone()), self.this_event()),
                    1 | 2 => {
                        let (eid, page) = if p[0] == 1 { (p[1], p[2]) } else { (g.var(p[1]), g.var(p[2])) };
                        let eid = if eid == 10005 { self.this_event() } else { eid };
                        let list = g.map.as_ref().and_then(|m| m.map.events.iter().find(|e| e.id == eid)).and_then(|e| e.pages.get(page as usize - 1)).map(|pg| pg.event_commands.clone());
                        (list, eid)
                    }
                    _ => (None, 0),
                };
                if let Some(l) = list {
                    let by_key = self.state.stack.last().is_some_and(|f| f.triggered_by_decision_key);
                    self.frame().current_command += 1;
                    self.push(l, id, by_key);
                    return true;
                }
            }
            c::CALL_COMMON_EVENT => {
                if let Some(l) = elem(&g.db.commonevents, p[0]).map(|e| e.event_commands.clone()) {
                    let id = self.this_event();
                    self.frame().current_command += 1;
                    self.push(l, id, false);
                    return true;
                }
            }
            c::GAME_OVER => g.async_op = Some(AsyncOp::GameOver),
            c::RETURN_TO_TITLE => g.async_op = Some(AsyncOp::ToTitle),
            c::OPEN_LOAD_MENU => g.async_op = Some(AsyncOp::LoadMenu),
            c::EXIT_GAME => g.async_op = Some(AsyncOp::ExitGame),
            c::TOGGLE_ATB_MODE => g.s.system.atb_mode = 1 - g.s.system.atb_mode.clamp(0, 1),
            c::TOGGLE_FULLSCREEN => g.async_op = Some(AsyncOp::ToggleFullscreen),
            c::OPEN_VIDEO_OPTIONS => {}
            c::CHANGE_CLASS => {
                for a in self.actors(g, p[0], p[1]) {
                    crate::battle::change_class(g, a, p[2], p[3] != 0, p[4], p[5]);
                }
            }
            c::CHANGE_BATTLE_COMMANDS => {
                for a in self.actors(g, p[0], p[1]) {
                    if let Some(s) = g.actor_mut(a) {
                        if s.battle_commands.len() < 7 {
                            s.battle_commands.resize(7, -1);
                        }
                        s.changed_battle_commands = true;
                        if p[3] != 0 {
                            if let Some(slot) = s.battle_commands.iter_mut().find(|c| **c <= 0) {
                                *slot = p[2];
                            }
                        } else if p[2] == 0 {
                            s.battle_commands.iter_mut().for_each(|c| *c = -1);
                        } else {
                            s.battle_commands.retain(|&c| c != p[2]);
                            s.battle_commands.resize(7, -1);
                        }
                    }
                }
            }
            c::FORCE_FLEE | c::ENABLE_COMBO | c::CHANGE_MONSTER_HP | c::CHANGE_MONSTER_MP | c::CHANGE_MONSTER_CONDITION | c::SHOW_HIDDEN_MONSTER | c::CHANGE_BATTLE_BG | c::SHOW_BATTLE_ANIMATION_B | c::TERMINATE_BATTLE => {
                return crate::battle::cmd_battle(g, self, com);
            }
            other => {
                // Patch commands (Maniac/DynRPG/EasyRPG) are outside RPG_RT's own set.
                log::debug!("RPG Maker 2000/2003: event command {other} has no RPG_RT meaning; skipped");
            }
        }
        true
    }

    fn level_messages(&mut self, g: &mut Game, msgs: Vec<String>) -> bool {
        if msgs.is_empty() || g.battle.is_some() {
            return true;
        }
        let m = Message { lines: msgs, ..Default::default() };
        g.pending_message = Some(m);
        self.state.show_message = true;
        true
    }

    fn setup_choices(&mut self, g: &Game, com: &EventCommand, m: &mut Message) {
        let f = self.state.stack.last().unwrap();
        let start = f.current_command as usize + 1;
        let indent = f.commands.get(start).map_or(com.indent, |c| c.indent);
        for cm in &f.commands[start.min(f.commands.len())..] {
            if cm.indent != indent {
                continue;
            }
            if cm.code == c::SHOW_CHOICE_OPTION && cm.parameters.first().is_some_and(|&v| v < 4) {
                m.choices.push(g.text(&cm.string));
            }
            if cm.code == c::SHOW_CHOICE_END {
                break;
            }
        }
        m.choices.truncate(4);
        m.choice_start = m.lines.len();
        m.choice_indent = com.indent;
        self.pending_choice = Some(com.indent);
        self.set_sub(com.indent, SENTINEL);
    }

    fn show_message(&mut self, g: &mut Game, com: &EventCommand) -> bool {
        if g.pending_message.is_some() || (g.message_active && !self.main) || (g.message_active && self.main && g.message_closing_blocked()) {
            return false;
        }
        let mut m = Message { lines: vec![g.text(&com.string)], ..Default::default() };
        self.frame().current_command += 1;
        loop {
            let f = self.state.stack.last().unwrap();
            let Some(next) = f.commands.get(f.current_command as usize) else { break };
            if next.code == c::SHOW_MESSAGE_2 {
                let line = g.text(&next.string);
                m.lines.push(line);
                self.frame().current_command += 1;
            } else {
                break;
            }
        }
        let f = self.state.stack.last().unwrap();
        if let Some(next) = f.commands.get(f.current_command as usize).cloned() {
            if next.code == c::SHOW_CHOICE {
                let mut probe = Message::default();
                self.setup_choices_probe(g, &next, &mut probe);
                if probe.choices.len() <= 4usize.saturating_sub(m.lines.len()) {
                    m.choice_cancel = *next.parameters.first().unwrap_or(&0);
                    self.setup_choices(g, &next, &mut m);
                    self.frame().current_command += 1;
                }
            } else if next.code == c::INPUT_NUMBER && m.lines.len() < 4 {
                m.number_digits = next.parameters.first().copied().unwrap_or(1).clamp(1, 7);
                m.number_var = next.parameters.get(1).copied().unwrap_or(0);
                m.number_start = Some(m.lines.len());
                self.frame().current_command += 1;
            }
        }
        g.pending_message = Some(m);
        self.state.show_message = true;
        true
    }
    fn setup_choices_probe(&self, g: &Game, com: &EventCommand, m: &mut Message) {
        let f = self.state.stack.last().unwrap();
        let start = f.current_command as usize + 1;
        let indent = f.commands.get(start).map_or(com.indent, |c| c.indent);
        for cm in &f.commands[start.min(f.commands.len())..] {
            if cm.indent != indent {
                continue;
            }
            if cm.code == c::SHOW_CHOICE_OPTION && cm.parameters.first().is_some_and(|&v| v < 4) {
                m.choices.push(g.text(&cm.string));
            }
            if cm.code == c::SHOW_CHOICE_END {
                break;
            }
        }
    }

    fn control_vars(&mut self, g: &mut Game, com: &EventCommand) {
        let p = &com.parameters;
        let value = match p[4] {
            0 => p[5],
            1 => g.var(p[5]),
            2 => g.var(g.var(p[5])),
            3 => g.rng.range(p[5], p[6]),
            4 => {
                if p[6] == 0 {
                    g.item_count(p[5])
                } else {
                    g.equipped_count(p[5])
                }
            }
            5 => {
                let a = p[5];
                let eq = |i: usize| g.actor(a).and_then(|s| s.equipped.get(i)).map_or(0, |&v| i32::from(v));
                match p[6] {
                    0 => g.level(a),
                    1 => g.exp(a),
                    2 => g.hp(a),
                    3 => g.sp(a),
                    4 => g.max_hp(a),
                    5 => g.max_sp(a),
                    6 => g.base_param(a, 0),
                    7 => g.base_param(a, 1),
                    8 => g.base_param(a, 2),
                    9 => g.base_param(a, 3),
                    10 => eq(0),
                    11 => eq(1),
                    12 => eq(2),
                    13 => eq(3),
                    14 => eq(4),
                    _ => 0,
                }
            }
            6 => {
                if !g.has_map() {
                    0
                } else if let Some(ch) = g.character_by_id(p[5], self.this_event()) {
                    let b = g.ch(ch);
                    match p[6] {
                        0 => {
                            if !g.is2k3 && matches!(ch, Ch::Event(_)) {
                                0
                            } else {
                                b.map_id.max(g.map().id * i32::from(matches!(ch, Ch::Event(_))))
                            }
                        }
                        1 => b.position_x,
                        2 => b.position_y,
                        3 => match b.facing {
                            0 => 8,
                            1 => 6,
                            2 => 2,
                            _ => 4,
                        },
                        4 => g.screen_x(ch) + 8,
                        5 => g.screen_y(ch, true),
                        _ => 0,
                    }
                } else {
                    0
                }
            }
            7 => match p[5] {
                0 => g.gold(),
                1 => g.timer_seconds(0),
                2 => g.party().len() as i32,
                3 => g.s.system.save_count,
                4 => g.s.inventory.battles,
                5 => g.s.inventory.victories,
                6 => g.s.inventory.defeats,
                7 => g.s.inventory.escapes,
                8 => g.midi_ticks,
                9 => g.timer_seconds(1),
                _ => 0,
            },
            8 => crate::battle::enemy_value(g, p[5], p[6]),
            _ => 0,
        };
        let (a, b) = match p[0] {
            0 => (p[1], p[1]),
            1 => (p[1], p[2]),
            _ => {
                let v = g.var(p[1]);
                (v, v)
            }
        };
        if a <= 0 || b < a || b - a > 100_000 {
            return;
        }
        for id in a..=b {
            let cur = g.var(id);
            let v = match p[3] {
                0 => value,
                1 => cur.saturating_add(value),
                2 => cur.saturating_sub(value),
                3 => cur.saturating_mul(value),
                4 => {
                    if value != 0 {
                        cur / value
                    } else {
                        cur
                    }
                }
                _ => {
                    if value != 0 {
                        cur % value
                    } else {
                        0
                    }
                }
            };
            g.set_var(id, v);
        }
    }

    fn key_input(&mut self, g: &mut Game, com: &EventCommand) {
        let p = &com.parameters;
        let st = &mut self.state;
        st.keyinput_variable = p[0].clamp(0, 255) as u8;
        let wait = p[1] != 0;
        st.keyinput_decision = p[3];
        st.keyinput_cancel = p[4];
        st.keyinput_all_directions = false;
        if g.is2k3 {
            st.keyinput_2kshift_2k3numbers = *p.get(5).unwrap_or(&0);
            st.keyinput_2kdown_2k3operators = *p.get(6).unwrap_or(&0);
            st.keyinput_2kleft_2k3shift = *p.get(9).unwrap_or(&0);
            st.keyinput_timed = p.get(7).is_some_and(|&v| v != 0);
            st.keyinput_time_variable = *p.get(8).unwrap_or(&0);
            if p.len() > 10 {
                st.keyinput_2k3down = p[10];
                st.keyinput_2k3left = *p.get(11).unwrap_or(&0);
                st.keyinput_2k3right = *p.get(12).unwrap_or(&0);
                st.keyinput_2k3up = *p.get(13).unwrap_or(&0);
            } else {
                st.keyinput_all_directions = p[2] != 0;
            }
        } else {
            st.keyinput_all_directions = p[2] != 0;
            st.keyinput_2kshift_2k3numbers = *p.get(5).unwrap_or(&0);
            if p.len() > 6 {
                st.keyinput_2kdown_2k3operators = p[6];
                st.keyinput_2kleft_2k3shift = *p.get(7).unwrap_or(&0);
                st.keyinput_2kright = *p.get(8).unwrap_or(&0);
                st.keyinput_2kup = *p.get(9).unwrap_or(&0);
                st.keyinput_all_directions = false;
            }
        }
        if wait {
            st.keyinput_wait = true;
            self.key_wait_frames = 0;
        } else {
            let k = self.check_key_input(g);
            g.set_var(i32::from(self.state.keyinput_variable), k);
        }
    }

    /// Selects the true branch or skips to the else/end command.
    pub fn branch(&mut self, indent: i32, result: bool, skip: &[i32]) {
        if result {
            self.set_sub(indent, 0);
        } else {
            self.set_sub(indent, 1);
            self.skip_to(skip, indent);
        }
    }
    fn conditional(&mut self, g: &mut Game, com: &EventCommand) -> bool {
        let p = &com.parameters;
        let result = match p[0] {
            0 => g.switch(p[1]) == (p[2] == 0),
            1 => compare(g.var(p[1]), g.value_or_var(p[2], p[3]), p[4]),
            2 => {
                let s = g.timer_seconds(0);
                if p[2] == 0 { s >= p[1] } else { s <= p[1] }
            }
            3 => {
                if p[2] == 0 {
                    g.gold() >= p[1]
                } else {
                    g.gold() <= p[1]
                }
            }
            4 => {
                let n = g.item_count(p[1]) + g.equipped_count(p[1]);
                if p[2] == 0 { n > 0 } else { n == 0 }
            }
            5 => {
                let a = p[1];
                if g.actor(a).is_none() {
                    false
                } else {
                    match p[2] {
                        0 => g.in_party(a),
                        1 => g.actor_name(a) == g.text(&com.string),
                        2 => g.level(a) >= p[3],
                        3 => g.hp(a) >= p[3],
                        4 => g.has_skill(a, p[3]),
                        5 => g.actor(a).is_some_and(|s| s.equipped.iter().any(|&e| i32::from(e) == p[3])),
                        6 => g.has_state(a, p[3]),
                        _ => false,
                    }
                }
            }
            6 => g.has_map() && g.character_by_id(p[1], self.this_event()).is_some_and(|ch| g.ch(ch).facing == p[2]),
            7 => g.s.party_location.vehicle == p[1] + 1,
            8 => self.state.stack.last().is_some_and(|f| f.triggered_by_decision_key),
            9 => g.bgm_looped_once,
            10 => {
                let s = g.timer_seconds(1);
                if p[2] == 0 { s >= p[1] } else { s <= p[1] }
            }
            11 => match p[1] {
                0 => g.has_savegame,
                2 => g.s.system.atb_mode == 1,
                _ => false,
            },
            _ => false,
        };
        if result {
            self.set_sub(com.indent, 0);
        } else {
            self.set_sub(com.indent, 1);
            self.skip_to(&[c::ELSE_BRANCH, c::END_BRANCH], com.indent);
        }
        true
    }

    fn show_picture(&mut self, g: &mut Game, com: &EventCommand) {
        let p = &com.parameters;
        let id = p[0];
        let name = com.string.clone();
        let (x, y) = (g.value_or_var(p[1], p[2]), g.value_or_var(p[1], p[3]));
        let is2k3 = g.is2k3;
        let Some(pic) = g.picture_mut(id) else { return };
        let mut n = lcf::SavePicture { id, name, ..Default::default() };
        n.start_x = f64::from(x);
        n.start_y = f64::from(y);
        n.current_x = n.start_x;
        n.current_y = n.start_y;
        n.finish_x = n.start_x;
        n.finish_y = n.start_y;
        n.fixed_to_map = p[4] > 0;
        n.current_magnify = f64::from(p[5]);
        n.finish_magnify = p[5];
        n.current_top_trans = f64::from(p[6]);
        n.finish_top_trans = p[6];
        n.use_transparent_color = p[7] > 0;
        n.current_red = f64::from(p[8]);
        n.current_green = f64::from(p[9]);
        n.current_blue = f64::from(p[10]);
        n.current_sat = f64::from(p[11]);
        n.finish_red = p[8];
        n.finish_green = p[9];
        n.finish_blue = p[10];
        n.finish_sat = p[11];
        n.effect_mode = p[12];
        n.current_effect_power = f64::from(p[13]);
        n.finish_effect_power = p[13];
        let bottom = if p.len() > 14 && is2k3 { p[14] & 0xff } else { p[6] };
        n.current_bot_trans = f64::from(bottom);
        n.finish_bot_trans = bottom;
        if is2k3 && p.len() > 29 {
            if p[22] > 0 {
                n.spritesheet_cols = p[22];
                n.spritesheet_rows = p[23];
                if p[24] == 2 {
                    n.spritesheet_speed = p[25];
                    n.spritesheet_play_once = p[26] != 0;
                } else {
                    n.spritesheet_frame = p[25] - 1;
                }
            }
            n.map_layer = p[27];
            n.battle_layer = p[28];
            n.flags = p[29] as u32;
        }
        *pic = n;
    }
    fn move_picture(&mut self, g: &mut Game, com: &EventCommand) -> bool {
        let p = &com.parameters;
        let id = p[0];
        let (x, y) = (g.value_or_var(p[1], p[2]), g.value_or_var(p[1], p[3]));
        let is2k3 = g.is2k3;
        let Some(pic) = g.picture_mut(id) else { return true };
        pic.finish_x = f64::from(x);
        pic.finish_y = f64::from(y);
        pic.finish_magnify = p[5];
        pic.finish_top_trans = p[6];
        pic.finish_bot_trans = if p.len() > 16 && is2k3 { p[16] } else { p[6] };
        pic.finish_red = p[8];
        pic.finish_green = p[9];
        pic.finish_blue = p[10];
        pic.finish_sat = p[11];
        if pic.effect_mode != p[12] || p[12] == 0 {
            pic.current_rotation = 0.;
            pic.current_waver = 0;
        }
        pic.effect_mode = p[12];
        pic.finish_effect_power = p[13];
        pic.time_left = p[14] * 6;
        if p[14] == 0 {
            pic.current_x = pic.finish_x;
            pic.current_y = pic.finish_y;
        }
        if p[15] != 0 {
            self.state.wait_time = p[14] * 6;
            self.frame().current_command += 1;
            return false;
        }
        true
    }
}

/// Parameters a command reads even when the editor stored fewer.
fn min_params(code: i32) -> usize {
    match code {
        c::MESSAGE_OPTIONS => 4,
        c::CHANGE_FACE_GRAPHIC => 3,
        c::SHOW_CHOICE | c::SHOW_CHOICE_OPTION => 1,
        c::INPUT_NUMBER => 2,
        c::CONTROL_SWITCHES => 4,
        c::CONTROL_VARS => 7,
        c::TIMER_OPERATION => 5,
        c::CHANGE_GOLD => 3,
        c::CHANGE_ITEMS => 5,
        c::CHANGE_PARTY_MEMBERS => 3,
        c::CHANGE_EXP | c::CHANGE_LEVEL => 6,
        c::CHANGE_PARAMETERS => 6,
        c::CHANGE_SKILLS => 5,
        c::CHANGE_EQUIPMENT => 5,
        c::CHANGE_HP => 6,
        c::CHANGE_SP => 5,
        c::CHANGE_CONDITION => 4,
        c::FULL_HEAL => 2,
        c::SIMULATED_ATTACK => 8,
        c::CHANGE_HERO_NAME | c::CHANGE_HERO_TITLE => 1,
        c::CHANGE_SPRITE_ASSOCIATION => 3,
        c::CHANGE_ACTOR_FACE => 2,
        c::CHANGE_VEHICLE_GRAPHIC => 2,
        c::CHANGE_SYSTEM_BGM => 5,
        c::CHANGE_SYSTEM_SFX => 4,
        c::CHANGE_SYSTEM_GRAPHICS => 2,
        c::CHANGE_SCREEN_TRANSITIONS => 2,
        c::ENEMY_ENCOUNTER => 6,
        c::OPEN_SHOP => 4,
        c::SHOW_INN => 3,
        c::ENTER_HERO_NAME => 3,
        c::TELEPORT => 3,
        c::MEMORIZE_LOCATION | c::RECALL_TO_LOCATION => 3,
        c::SET_VEHICLE_LOCATION => 5,
        c::CHANGE_EVENT_LOCATION => 4,
        c::TRADE_EVENT_LOCATIONS => 2,
        c::STORE_TERRAIN_ID | c::STORE_EVENT_ID => 4,
        c::ERASE_SCREEN | c::SHOW_SCREEN => 1,
        c::TINT_SCREEN | c::FLASH_SCREEN => 6,
        c::SHAKE_SCREEN => 4,
        c::PAN_SCREEN => 5,
        c::WEATHER_EFFECTS => 2,
        c::SHOW_PICTURE => 14,
        c::MOVE_PICTURE => 16,
        c::ERASE_PICTURE => 1,
        c::SHOW_BATTLE_ANIMATION => 4,
        c::PLAYER_VISIBILITY => 1,
        c::FLASH_SPRITE => 7,
        c::MOVE_EVENT => 4,
        c::WAIT => 1,
        c::PLAY_BGM => 4,
        c::FADE_OUT_BGM => 1,
        c::PLAY_SOUND => 3,
        c::PLAY_MOVIE => 5,
        c::KEY_INPUT_PROC => 5,
        c::CHANGE_MAP_TILESET => 1,
        c::CHANGE_PBG => 6,
        c::CHANGE_ENCOUNTER_STEPS => 1,
        c::TILE_SUBSTITUTION => 3,
        c::TELEPORT_TARGETS => 6,
        c::ESCAPE_TARGET => 5,
        c::CHANGE_TELEPORT_ACCESS | c::CHANGE_ESCAPE_ACCESS | c::CHANGE_SAVE_ACCESS | c::CHANGE_MAIN_MENU_ACCESS => 1,
        c::CONDITIONAL_BRANCH => 5,
        c::CONDITIONAL_BRANCH_B => 5,
        c::JUMP_TO_LABEL => 1,
        c::CALL_EVENT => 3,
        c::CALL_COMMON_EVENT => 1,
        c::CHANGE_CLASS => 6,
        c::CHANGE_BATTLE_COMMANDS => 4,
        c::FORCE_FLEE => 3,
        c::ENABLE_COMBO => 3,
        c::CHANGE_MONSTER_HP => 5,
        c::CHANGE_MONSTER_MP => 4,
        c::CHANGE_MONSTER_CONDITION => 3,
        c::SHOW_HIDDEN_MONSTER => 1,
        c::SHOW_BATTLE_ANIMATION_B => 4,
        _ => 0,
    }
}

impl Game {
    pub fn refresh_player_graphic(&mut self) {
        let first = self.party().first().copied();
        let (name, id, transp) = match first.and_then(|a| self.actor(a)) {
            Some(a) => (a.sprite_name.clone(), a.sprite_id, a.transparency),
            None => (Default::default(), 0, 0),
        };
        let b = &mut self.s.party_location.base;
        b.sprite_name = name;
        b.sprite_id = id;
        b.transparency = transp;
    }
    pub fn message_closing_blocked(&self) -> bool {
        false
    }
}

/// Front of a character, for event commands that need it.
pub fn front_of(g: &Game, ch: Ch) -> (i32, i32) {
    let b = g.ch(ch);
    (g.round_x(b.position_x + dx(b.direction)), g.round_y(b.position_y + dy(b.direction)))
}
