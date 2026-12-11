// SPDX-License-Identifier: MPL-2.0
//! The commands the interpreter hands to the game: messages, choices, key
//! input, characters, pictures, sound, screen effects, transfers and saves.
//! Argument layouts follow `Game.exe` 3.739's handlers (dispatcher
//! `0xA0DCF0`), the manual's command pages and the sample projects.
use crate::data::command::{Command, code};
use crate::game::{Choice, Game, Message, Picture, PictureTween, RouteState, Sound, WorldView, KEY_CANCEL, KEY_DOWN, KEY_LEFT, KEY_OK, KEY_RIGHT, KEY_SUB, KEY_UP};
use crate::interp::{Flow, Frame, Host};
use crate::vars::{EventRef, Scope, Vars, World};
use std::rc::Rc;

/// The game seen by the interpreter while its variables are borrowed out.
pub struct Run<'a> {
    pub game: &'a mut Game,
    /// The map event whose frame runs (for "this event" references).
    pub this_event: Option<usize>,
}

impl Run<'_> {
    fn view(&mut self) -> WorldView<'_> {
        let mut v = WorldView::new(self.game);
        v.this_event = self.this_event;
        v
    }
}

impl World for Run<'_> {
    fn event_info(&self, e: EventRef, field: u32) -> i32 {
        let c = match e {
            EventRef::Map(id) => self.game.events.iter().find(|c| c.id == id),
            EventRef::Party(0) => Some(&self.game.player),
            EventRef::Party(n) => self.game.party.get(n - 1),
            EventRef::This => self.this_event.and_then(|id| self.game.events.iter().find(|c| c.id == id)),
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
        self.view().set_event_info(e, field, v);
    }
    fn event_graphic(&self, e: EventRef) -> String {
        match e {
            EventRef::Map(id) => self.game.events.iter().find(|c| c.id == id).map(|c| c.graphic.clone()).unwrap_or_default(),
            EventRef::Party(0) => self.game.player.graphic.clone(),
            EventRef::Party(n) => self.game.party.get(n - 1).map(|c| c.graphic.clone()).unwrap_or_default(),
            EventRef::This => self.this_event.and_then(|id| self.game.events.iter().find(|c| c.id == id)).map(|c| c.graphic.clone()).unwrap_or_default(),
        }
    }
    fn random(&mut self, n: i32) -> i32 {
        let r = self.game.next_random() as i32;
        if n <= 0 { 0 } else { r % (n + 1) }
    }
    fn system_value(&self, index: usize) -> Option<i32> {
        crate::sysvars::read(self.game, index)
    }
    fn set_system_value(&mut self, index: usize, v: i32) -> bool {
        crate::sysvars::write(self.game, index, v)
    }
}

fn scope_of(frame: &Frame) -> Scope {
    frame.scope
}

impl Host for Run<'_> {
    fn command(&mut self, vars: &mut Vars, frame: &mut Frame, cmd: &Command, first: bool) -> Flow {
        let scope = scope_of(frame);
        self.this_event = scope.map_event;
        let get = |vars: &Vars, run: &mut Self, v: i32| vars.get(run, v, scope);
        match cmd.code {
            code::MESSAGE => {
                if first {
                    // System strings 26/27 wrap every message (manual
                    // `06systemvalue`); 25 keeps the last one.
                    let raw = format!("{}{}{}", vars.system_strings.get(26).map_or("", |s| s.as_str()), cmd.string(0), vars.system_strings.get(27).map_or("", |s| s.as_str()));
                    let text = crate::text::expand_plain(vars, self, &raw, scope);
                    // "@n" on the first line sets the face (Sys0).
                    let text = match text.strip_prefix('@') {
                        Some(rest) => {
                            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                            if !digits.is_empty() {
                                vars.set_sys(0, crate::vars::parse_int(&digits));
                            }
                            rest[digits.len()..].trim_start_matches(['\r', '\n']).to_owned()
                        }
                        None => text,
                    };
                    self.game.last_message = text.clone();
                    let layout = Rc::new(crate::textlayout::layout(&text, self.game.text_style(vars)));
                    let timer = vars.sys(10).max(0) as u32;
                    self.game.message = Some(Message { text, layout, timer, ..Default::default() });
                    // A message directly followed by a choice stays shown.
                    return Flow::Again;
                }
                match &self.game.message {
                    Some(m) if m.done || self.game.stop_message => {
                        self.game.message = None;
                        self.game.stop_message = false;
                        Flow::Next
                    }
                    Some(_) => Flow::Again,
                    None => Flow::Next,
                }
            }
            // 104/105 (`Game.exe` 3.739 `0xA10060`/`0xA10070`) only raise a
            // flag; the waiting message or choice (usually in another
            // event) ends when it sees it.
            code::STOP_MESSAGE => {
                self.game.stop_message = true;
                Flow::Next
            }
            code::STOP_CHOICE => {
                self.game.stop_choice = true;
                Flow::Next
            }
            code::DEBUG_MESSAGE => {
                let text = crate::text::expand_plain(vars, self, cmd.string(0), scope);
                log::info!("WOLF debug: {text}");
                self.game.debug_text.push(text);
                Flow::Next
            }
            code::CLEAR_DEBUG_TEXT => {
                self.game.debug_text.clear();
                Flow::Next
            }
            code::INPUT_KEY => self.input_key(vars, cmd, scope, first),
            code::SET_VARIABLE_EX => {
                self.set_variable_plus(vars, cmd, scope);
                Flow::Next
            }
            code::AUTO_INPUT => {
                self.auto_input(vars, cmd, scope);
                Flow::Next
            }
            code::BAN_INPUT => {
                self.ban_input(cmd);
                Flow::Next
            }
            // 130 [target, x, y, map, flags, direction] (`Game.exe` 3.739
            // `0xA1E190`): a raw −1 moves the player (map −1 = current), −2
            // this event, other targets are operands (−2 again the player).
            // Flags bit 0 gives half-tile coordinates, bits 4–7 the player's
            // transition (0 none, 1 transition, 2 blackout and transition);
            // direction 1–9 except 5 turns the character.
            code::TELEPORT => {
                let raw = cmd.arg(0);
                let target = match raw {
                    -1 => -2,
                    -2 => scope.map_event.map_or(-1, |e| e as i32),
                    t => get(vars, self, t),
                };
                let x = get(vars, self, cmd.arg(1));
                let y = get(vars, self, cmd.arg(2));
                let flags = if cmd.args.len() > 4 { cmd.arg(4) } else { 0 };
                let precise = flags & 1 != 0;
                let (hx, hy) = if precise { (x, y) } else { (2 * x, 2 * y) };
                if target == -2 {
                    let map = if cmd.arg(3) == -1 { self.game.map_id } else { get(vars, self, cmd.arg(3)) };
                    self.game.transfer = Some((map, hx, hy, ((flags >> 4) & 0xf) as u8));
                    return Flow::Yield;
                }
                if target <= -1000 {
                    return Flow::Next;
                }
                let dir = if cmd.args.len() > 5 { get(vars, self, cmd.arg(5)) } else { 0 };
                if let Some(c) = self.game.character_by_target(target, scope.map_event) {
                    c.x = hx;
                    c.y = hy;
                    if (1..=9).contains(&dir) && dir != 5 {
                        c.dir = dir as u8;
                    }
                }
                Flow::Next
            }
            code::SOUND => {
                self.sound(vars, cmd, scope);
                Flow::Next
            }
            code::PICTURE => {
                self.picture(vars, cmd, scope);
                Flow::Next
            }
            // 151 (`Game.exe` 3.739 `0xA20D30`): R/G/B percent (100 neutral,
            // 0–200) packed in int 0 bytes 0–2, or in operands ints 2–4 when
            // present; int 1 the frames; bit 24 a flash fading back over
            // the frames. The colour adds 255 × (p − 100) / 100 per channel.
            code::CHANGE_COLOR => {
                let o = cmd.arg(0);
                let frames = get(vars, self, cmd.arg(1)).max(0) as u32;
                let percent = if cmd.args.len() >= 5 {
                    [get(vars, self, cmd.arg(2)), get(vars, self, cmd.arg(3)), get(vars, self, cmd.arg(4))]
                } else {
                    [o & 0xff, (o >> 8) & 0xff, (o >> 16) & 0xff]
                };
                let offset = percent.map(|p| (255 * (p - 100) / 100).clamp(-255, 255));
                if o & 0x100_0000 != 0 {
                    self.game.fx.flash = Some((offset, frames + 1, frames + 1));
                } else {
                    self.game.fx.tone_target = Some((offset, frames + 1));
                }
                Flow::Next
            }
            // 160 (`Game.exe` 3.739 `0xA21080`): int 0 the type, int 1 bits
            // 0–15 the frames (or variable int 2 when there are 4+ ints),
            // bit 16 waiting in 162.
            code::SET_TRANSITION => {
                let frames = if cmd.args.len() >= 4 { get(vars, self, cmd.arg(2)) } else { cmd.arg(1) & 0xffff };
                self.game.fx.transition_setting = (get(vars, self, cmd.arg(0)), frames.max(0) as u32, cmd.arg(1) & 0x1_0000 != 0);
                Flow::Next
            }
            // 161 (`0xA210F0`): capture the screen; ignored while a
            // transition runs.
            code::PREPARE_TRANSITION => {
                if self.game.fx.transition.is_none() && !self.game.fx.frozen_shown {
                    self.game.fx.freeze_pending = true;
                    self.game.fx.frozen_shown = true;
                }
                Flow::Next
            }
            // 162 (`0xA21130`): prepares first when 161 did not run.
            code::EXECUTE_TRANSITION => {
                if first {
                    if !self.game.fx.frozen_shown {
                        self.game.fx.freeze_pending = true;
                        self.game.fx.frozen_shown = true;
                    }
                    let (ty, frames, _) = self.game.fx.transition_setting;
                    let rule = usize::try_from(ty).ok().map(|t| vars.sysdb.string(11, t, 0)).filter(|f| !f.is_empty());
                    self.game.fx.transition = Some(crate::game::Transition { rule, frames, elapsed: 0 });
                }
                if self.game.fx.transition_setting.2 && self.game.fx.transition.is_some() { Flow::Again } else { Flow::Next }
            }
            code::ERASE_EVENT => {
                let id = get(vars, self, cmd.arg(0));
                let id = if id < 0 { scope.map_event.map_or(-1, |e| e as i32) } else { id };
                if let Some(c) = self.game.events.iter_mut().find(|c| c.id as i32 == id) {
                    c.erased = true;
                    c.graphic.clear();
                    c.page = None;
                }
                Flow::Next
            }
            code::RETURN_TO_TITLE => {
                self.game.title_requested = true;
                Flow::Stop
            }
            code::END_GAME => {
                self.game.end_requested = true;
                Flow::Stop
            }
            // 177/178: freeze or resume everything but pictures.
            code::STOP_NON_PIC | code::RESUME_NON_PIC => {
                self.game.fx.non_picture_frozen = cmd.code == code::STOP_NON_PIC;
                Flow::Next
            }
            // 201 (`Game.exe` 3.739 `0xA219A0`): target as 290 (−1 this
            // event, −2 the player, −3… party); route flag bit 2 waits for
            // the move to finish.
            code::MOVE => {
                let Some((_, route)) = &cmd.movement else { return Flow::Next };
                let target = get(vars, self, cmd.arg(0));
                if first {
                    let state = RouteState { steps: route.commands.clone(), flags: route.flags, forced: true, ..Default::default() };
                    if let Some(c) = self.game.character_by_target(target, scope.map_event) {
                        c.custom = Some(state);
                    }
                }
                let busy = route.flags & 4 != 0 && self.game.character_by_target(target, scope.map_event).is_some_and(|c| c.custom.is_some() || c.moving);
                if busy { Flow::Again } else { Flow::Next }
            }
            code::WAIT_FOR_MOVE => {
                let busy = self.game.events.iter().chain(std::iter::once(&self.game.player)).any(|c| c.custom.is_some());
                if busy { Flow::Again } else { Flow::Next }
            }
            code::MOVE_DURING_EVENT_ON | code::MOVE_DURING_EVENT_OFF => {
                self.game.move_during_event = cmd.code == code::MOVE_DURING_EVENT_ON;
                Flow::Next
            }
            // 220 [mode (0 save, 1 load), slot]: a load of a missing slot
            // goes on with the next command.
            code::SAVE_LOAD => {
                let name = crate::save::file_name(vars, self, cmd.arg(1), scope);
                let load = cmd.arg(0) & 1 != 0;
                if load && self.game.saves.as_ref().and_then(|s| s.read(&name)).is_none() {
                    return Flow::Next;
                }
                self.game.save_request = Some((name, !load));
                Flow::Yield
            }
            // 221 [target, slot, source, 1 = string]: one value of a save.
            code::LOAD_GAME => {
                let name = crate::save::file_name(vars, self, cmd.arg(1), scope);
                let save = self.game.saves.as_ref().and_then(|s| s.read(&name));
                // Flag 1: operand 2 is a variable holding the address in
                // the save (the Base System reads party data this way).
                let source = if cmd.arg(3) & 1 != 0 { vars.get(self, cmd.arg(2), scope) } else { cmd.arg(2) };
                let value = crate::save::saved_value(vars, save.as_ref(), source);
                match value {
                    serde_json::Value::String(s) => vars.set_string(cmd.arg(0), scope, s),
                    v => {
                        let n = v.as_i64().unwrap_or(0) as i32;
                        vars.set(self, cmd.arg(0), scope, n);
                    }
                }
                Flow::Next
            }
            // 222 [source, slot, target in the save, flags]: writes one value.
            code::SAVE_GAME => {
                let name = crate::save::file_name(vars, self, cmd.arg(1), scope);
                let Some(store) = self.game.saves.clone() else { return Flow::Next };
                let mut save = store.read(&name).unwrap_or_else(crate::save::empty);
                let target = cmd.arg(2);
                let value = if vars.is_string(cmd.arg(0), scope) { serde_json::json!(vars.get_string(self, cmd.arg(0), scope)) } else { serde_json::json!(vars.get(self, cmd.arg(0), scope)) };
                let put = |arr: &mut serde_json::Value, i: usize, v: serde_json::Value, empty: serde_json::Value| {
                    if !arr.is_array() {
                        *arr = serde_json::json!([]);
                    }
                    let a = arr.as_array_mut().unwrap();
                    if a.len() <= i {
                        a.resize(i + 1, empty);
                    }
                    a[i] = v;
                };
                match target {
                    2_000_000..=2_999_999 => {
                        let r = (target - 2_000_000) as usize;
                        let g = &mut save["normal"];
                        if !g.is_array() {
                            *g = serde_json::json!([]);
                        }
                        let groups = g.as_array_mut().unwrap();
                        if groups.len() <= r / 100_000 {
                            groups.resize(r / 100_000 + 1, serde_json::json!([]));
                        }
                        put(&mut groups[r / 100_000], r % 100_000, value, serde_json::json!(0));
                    }
                    3_000_000..=3_999_999 => put(&mut save["strings"], (target - 3_000_000) as usize, value, serde_json::json!("")),
                    9_000_000..=9_099_999 => put(&mut save["system"], (target - 9_000_000) as usize, value, serde_json::json!(0)),
                    t => log::warn!("WOLF: save write to {t}"),
                }
                if let Err(e) = store.write(&name, &save) {
                    log::error!("WOLF: save {name}: {e:#}");
                }
                Flow::Next
            }
            // 240 (`Game.exe` 3.739 `0xA25FD0`): chip int 0 (a variable or a
            // chip number; −1000000 restores the tileset's flags) takes the
            // raw flags in int 1.
            code::CHIP => {
                if cmd.arg(0) == -1_000_000 {
                    self.game.chip_flags = None;
                } else {
                    let chip = get(vars, self, cmd.arg(0));
                    let mut table = self.game.chip_flag_table().to_vec();
                    if let Some(i) = self.game.chip_index(chip)
                        && i < table.len()
                    {
                        table[i] = cmd.arg(1) as u32;
                        self.game.chip_flags = Some(table);
                    }
                }
                self.game.map_version += 1;
                Flow::Next
            }
            // 241 (`0xA26060`): the map uses tileset int 0 until it changes.
            code::CHIP_SET => {
                let id = get(vars, self, cmd.arg(0));
                if id >= 0 && (id as usize) < self.game.project.tilesets.sets.len() {
                    self.game.tileset_override = Some(id as usize);
                    self.game.chip_flags = None;
                    self.game.map_version += 1;
                }
                Flow::Next
            }
            // 242 (`0xA26270`): [layer 1–3, x, y, width, height, chip];
            // base chips (≥ 32) store chip − 32, autotiles fill and are
            // re-patterned with a one-tile border.
            code::CHIP_OVERWRITE => {
                let v: Vec<i32> = (0..6).map(|i| get(vars, self, cmd.arg(i))).collect();
                let (layer, x, y) = (v[0] - 1, v[1], v[2]);
                let chip = v[5];
                let Some(map) = self.game.map.clone() else { return Flow::Next };
                let (w, h) = (map.width as i32, map.height as i32);
                if layer < 0 || layer >= map.layer_count as i32 || chip < 0 || x < 0 || y < 0 || x >= w || y >= h {
                    return Flow::Next;
                }
                let (cw, ch) = (v[3].min(w - x).max(0), v[4].min(h - y).max(0));
                let value = if chip >= 32 { (chip - 32) as u32 } else { chip as u32 * 100_000 + 4444 };
                if let Some(m) = self.game.map.as_mut() {
                    let m = Rc::make_mut(m);
                    for tx in x..x + cw {
                        for ty in y..y + ch {
                            m.set_tile(layer as u32, tx as u32, ty as u32, value);
                        }
                    }
                }
                self.game.repattern_autotiles(layer as u32, x - 1, y - 1, x + cw + 1, y + ch + 1);
                Flow::Next
            }
            code::PARTY => {
                self.party(vars, cmd, scope);
                Flow::Next
            }
            // 280 (`Game.exe` 3.739 `0xA32D30`): int 0 bits 0–3 strength,
            // 4–7 speed, 8–11 0 vertical / 1 horizontal shake, 2 stop; int 1
            // the frames (0 = until stopped).
            code::MAP_EFFECT => {
                let o = cmd.arg(0);
                match (o >> 8) & 0xf {
                    0 | 1 => {
                        let frames = get(vars, self, cmd.arg(1)).max(0) as u32;
                        self.game.fx.shake = Some(crate::game::Shake { strength: o & 0xf, speed: (o >> 4) & 0xf, vertical: (o >> 8) & 0xf == 0, frames, endless: frames == 0, phase: 0. });
                    }
                    _ => self.game.fx.shake = None,
                }
                Flow::Next
            }
            // 281 (`0xA32DB0`): int 0 bits 0–3 the operation (0 move the view
            // by ints 1/2 — tiles, or pixels with bit 9 — 1 back to the
            // player, 2 lock both axes, 3 unlock, 4 lock X, 5 lock Y), 4–7
            // the speed, bit 8 wait until the view arrives.
            code::SCROLL_SCREEN => {
                let o = cmd.arg(0);
                let speed = match (o >> 4) & 0xf {
                    0 => 0.,
                    s => 0.5 * f32::powi(2., s - 1),
                };
                let tile = self.game.project.tile as f32;
                let unit = if o & 0x200 != 0 { 1. } else { tile };
                match o & 0xf {
                    0 if first => {
                        let (dx, dy) = (get(vars, self, cmd.arg(1)) as f32 * unit, get(vars, self, cmd.arg(2)) as f32 * unit);
                        let base = self.game.scroll_target.map_or(self.game.scroll, |t| t.0);
                        self.game.scroll_target = Some(([base[0] + dx, base[1] + dy], speed));
                    }
                    1 if first => self.game.scroll_target = Some(([0., 0.], speed)),
                    2 => self.game.scroll_lock = 3,
                    3 => self.game.scroll_lock = 0,
                    4 => self.game.scroll_lock |= 1,
                    5 => self.game.scroll_lock |= 2,
                    _ => {}
                }
                if o & 0xf <= 1 && o & 0x100 != 0 && self.game.scroll_target.is_some() { Flow::Again } else { Flow::Next }
            }
            code::EFFECT => {
                self.effect(vars, cmd, scope);
                Flow::Next
            }
            code::SET_STRING => self.set_string(vars, cmd, scope, first),
            code::DATABASE_CSV => self.database_csv(vars, cmd, scope),
            code::DATABASE_DATA => self.database_data(vars, cmd, scope),
            code::XY_CELL => self.xy_cell(vars, cmd, scope),
            code::XY_CSV => self.xy_csv(vars, cmd, scope),
            code::XY_DATA => self.xy_data(vars, cmd, scope),
            // 141: AquesTalk speech, removed in 2.00 (`Game.exe` reports
            // "合成音声機能は使用できなくなりました" and does nothing).
            code::SPEECH => {
                log::warn!("WOLF: speech synthesis was removed in WOLF 2.00; command ignored as in Game.exe");
                Flow::Next
            }
            code::DOWNLOAD => {
                log::error!("WOLF: download (260) is not implemented: no network capability ({:?})", cmd.strings);
                Flow::Next
            }
            code::PRO_FEATURE => {
                log::warn!("WOLF: Pro command {:?} not implemented", cmd.args);
                Flow::Next
            }
            c => {
                log::warn!("WOLF: unknown command {c} {:?} {:?}", cmd.args, cmd.strings);
                Flow::Next
            }
        }
    }

    /// 102: int 0 bits 0–3 the option count, 4–5 the cancel mode (0 its own
    /// branch, 1 the last option, 3 not cancellable); option k enters case
    /// k + 2 (`401 [k + 2]`), cancel case 0 (`421 [0]`).
    fn choice(&mut self, vars: &mut Vars, frame: &Frame, cmd: &Command, first: bool) -> Option<i32> {
        let scope = frame.scope;
        if first || self.game.choice.is_none() {
            let n = (cmd.arg(0) & 0xf) as usize;
            let mut options = Vec::new();
            let mut cases = Vec::new();
            for k in 0..n {
                let text = crate::text::expand_plain(vars, self, cmd.string(k), scope);
                if !text.is_empty() {
                    options.push(text);
                    cases.push(k as i32 + 2);
                }
            }
            if options.is_empty() {
                return Some(0);
            }
            let cancel = match (cmd.arg(0) >> 4) & 3 {
                0 => 0,
                1 => *cases.last().unwrap(),
                _ => -1,
            };
            let start = vars.sys(7).clamp(0, options.len() as i32 - 1) as usize;
            let extra = ((cmd.arg(0) >> 8) & 0xf) as u8;
            self.game.stop_choice = false;
            self.game.last_choices = options.clone();
            self.game.choice = Some(Choice { options, cases, cancel, extra, cursor: start, result: None });
            return None;
        }
        let result = self.game.choice.as_ref().and_then(|c| c.result);
        if let Some(r) = result {
            // Sys20 keeps the outcome for this frame (manual: cancel −2,
            // left/right key 98/99, otherwise the cursor).
            let cursor = self.game.choice.as_ref().map_or(0, |c| c.cursor as i32);
            self.game.choice_last = match r {
                100 => 98,
                101 => 99,
                r if r == self.game.choice.as_ref().map_or(i32::MIN, |c| c.cancel) && r < 2 => -2,
                _ => cursor,
            };
            self.game.choice_ended_frame = self.game.frame;
            self.game.choice = None;
            self.game.message = None;
            vars.set_sys(7, 0);
            return Some(r);
        }
        None
    }

    fn common_event(&self, id: usize) -> Option<(Rc<[crate::data::command::Command]>, Option<usize>)> {
        let c = self.game.project.commons.get(id)?;
        Some((c.list.clone(), c.return_index))
    }
    fn common_event_by_name(&self, name: &str) -> Option<usize> {
        // The highest numbered event of that name.
        self.game.project.commons.iter().rposition(|c| c.name == name)
    }
    fn map_event_page(&self, event: usize, page: usize) -> Option<(Rc<[crate::data::command::Command]>, usize)> {
        self.game.page_commands(event, page)
    }
    fn reserve(&mut self, target: i32) {
        self.game.reserved.push(target);
    }
}

impl Run<'_> {
    /// 123 (`Game.exe` 3.739 `0xA19FE0`, basic keys `0xA0C730`): int 0 the
    /// variable, int 1 the flags. Bits 8–11 select the device (0 basic, 1
    /// keyboard key code in int 2, 2 pad); basic keys: bits 0–3 the
    /// directions (1 four-way, 2 eight-way, 3 up, 4 down, 5 left, 6 right),
    /// 0x10/0x20/0x40 OK/cancel/sub (values 10/11/12, checked first), bit 7
    /// waits for a key, bits 16–19 the state (0/1 held, 2 newly pressed,
    /// 3 released).
    fn input_key(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope, first: bool) -> Flow {
        let mode = cmd.arg(1);
        let wait = mode & 0x80 != 0;
        let ban = self.game.ban_command;
        let raw = self.game.raw_keys;
        let keys = crate::game::Keys { down: raw.down & !ban, pressed: raw.pressed & !ban, released: raw.released & !ban };
        let state = (mode >> 16) & 0xf;
        // A waiting command takes new presses after its first frame.
        let set = match state {
            2 => keys.pressed,
            3 => keys.released,
            _ if wait => if first { 0 } else { keys.pressed },
            _ => keys.down | keys.pressed,
        };
        let value = match (mode >> 8) & 0xf {
            0 => {
                let button = [(0x10, KEY_OK, 10), (0x20, KEY_CANCEL, 11), (0x40, KEY_SUB, 12)]
                    .into_iter()
                    .find(|&(bit, key, _)| mode & bit != 0 && set & key != 0)
                    .map_or(0, |(_, _, v)| v);
                let (d, l, r, u) = (set & KEY_DOWN != 0, set & KEY_LEFT != 0, set & KEY_RIGHT != 0, set & KEY_UP != 0);
                let four = if d { 2 } else if l { 4 } else if r { 6 } else if u { 8 } else { 0 };
                let eight = match (d, l, r, u) {
                    (true, true, _, _) => 1,
                    (true, _, true, _) => 3,
                    (_, true, _, true) => 7,
                    (_, _, true, true) => 9,
                    _ => four,
                };
                let dir = match mode & 0xf {
                    1 | 7 => four,
                    2 | 8 => eight,
                    3 if u => 8,
                    4 if d => 2,
                    5 if l => 4,
                    6 if r => 6,
                    _ => 0,
                };
                if button != 0 { button } else { dir }
            }
            1 => {
                // Keyboard codes (100 and up): a specific key (bit 12, code
                // in int 2) or the first pressed key; only the keys behind
                // the basic ones are known from the host.
                const CODES: [i32; 7] = [128, 101, 142, 308, 303, 305, 300];
                if mode & 0x1000 != 0 {
                    let code = vars.get(self, cmd.arg(2), scope);
                    let key = keyboard_key(code);
                    if key != 0 && set & key != 0 { code } else { 0 }
                } else {
                    CODES.into_iter().find(|&c| set & keyboard_key(c) != 0).unwrap_or(0)
                }
            }
            device => {
                log::debug!("WOLF: key device {device}");
                0
            }
        };
        if wait && value == 0 {
            return Flow::Again;
        }
        vars.set(self, cmd.arg(0), scope, value);
        Flow::Next
    }

    /// A picture's size at 100% (`Game.exe` field 2/3: an image cell, a
    /// window's size, or a text picture's extent from its first character).
    fn picture_size(&self, vars: &Vars, p: &Picture) -> (i32, i32) {
        match p.kind {
            2 => {
                crate::render::text_extent(&p.text, self.game.text_style(vars))
            }
            3 | 4 => (p.divide[0], p.divide[1]),
            _ => {
                let (w, h) = self.game.image_size.as_ref().and_then(|f| f(&p.file)).unwrap_or((0, 0));
                (w / p.divide[0].max(1), h / p.divide[1].max(1))
            }
        }
    }

    /// 125 (`Game.exe` 3.739 `0xA1DDC0`): bits 28–31 the device. 0 basic
    /// keys pressed on the next frame (int 0 bits: 1 OK, 2 cancel, 4 sub,
    /// 0x10 down, 0x20 left, 0x40 right, 0x80 up); 1 a keyboard key code
    /// (int 1; mapped to the basic keys it stands for); 2 the mouse
    /// (clicks, cursor, wheel: no pointer injection, logged).
    fn auto_input(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) {
        let o = cmd.arg(0);
        match (o >> 28) & 0xf {
            0 => self.game.auto_keys |= basic_keys(o),
            1 => {
                let code = vars.get(self, cmd.arg(1), scope);
                self.game.auto_keys |= keyboard_key(code);
            }
            d => log::debug!("WOLF: automatic input device {d} not injected"),
        }
    }

    /// 126 (`0xA1DFB0`): device 0 basic keys (int 0 bits as 125) with bits
    /// 8–9 0 allowed, 0x100 banned for the engine's own use, 0x200 banned
    /// for 123 too; device 1 keyboard codes (bit 8 bans; mapped to the basic
    /// keys they stand for).
    fn ban_input(&mut self, cmd: &Command) {
        let o = cmd.arg(0);
        match (o >> 28) & 0xf {
            0 => {
                let keys = basic_keys(o);
                let (game, command) = match o & 0x300 {
                    0 => (false, false),
                    0x100 => (true, false),
                    _ => (true, true),
                };
                let set = |mask: &mut u64, on: bool| if on { *mask |= keys } else { *mask &= !keys };
                set(&mut self.game.ban_game, game);
                set(&mut self.game.ban_command, command);
            }
            1 => {
                let keys = if cmd.args.len() > 1 && cmd.arg(1) != -1 { keyboard_key(cmd.arg(1)) } else { u64::MAX };
                if o & 0x100 != 0 {
                    self.game.ban_game |= keys;
                } else {
                    self.game.ban_game &= !keys;
                }
            }
            d => log::debug!("WOLF: input ban device {d}"),
        }
    }

    /// 124 (`Game.exe` 3.739 `0xA1A090`; field lists in manual
    /// `04ev_valuenext`). Int 1: bits 12–15 the source (1 character: target
    /// int 2 with −1 this event, −2 the player, −3… party members, field
    /// int 3; 2 map position; 3 other values, item int 2; 4 picture: number
    /// int 2, field int 3), bits 8–11 the assignment, bit 4 an indirect
    /// target variable.
    fn set_variable_plus(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) {
        let options = cmd.arg(1);
        let kind = (options >> 12) & 0xf;
        let assign = (options >> 8) & 0xf;
        let value = match kind {
            1 => {
                let target = vars.get(self, cmd.arg(2), scope);
                let field = cmd.arg(3);
                let tile = self.game.project.tile as i32;
                let cam = self.game.camera;
                let c = match target {
                    -1 => scope.map_event.and_then(|e| self.game.events.iter().find(|c| c.id == e)),
                    -2 => Some(&self.game.player),
                    t if t <= -3 => self.game.party.get((-t - 3) as usize),
                    t => self.game.events.iter().find(|c| c.id as i32 == t),
                };
                match (c, field) {
                    (None, _) => -1,
                    (Some(c), 0) => c.x.div_euclid(2),
                    (Some(c), 1) => c.y.div_euclid(2),
                    (Some(c), 2) => c.x,
                    (Some(c), 3) => c.y,
                    (Some(c), 4) => c.height,
                    (Some(c), 5) => i32::from(c.dir),
                    (Some(c), 6) => ((c.x as f32 + c.off[0]) * tile as f32 / 2. - cam[0]) as i32 + tile / 2,
                    (Some(c), 7) => ((c.y as f32 + c.off[1]) * tile as f32 / 2. - cam[1]) as i32 + tile,
                    (Some(c), 8) => i32::from(c.shadow),
                    (Some(c), 9) => {
                        let (tx, ty) = (c.x.div_euclid(2), c.y.div_euclid(2));
                        let g = &*self.game;
                        g.map.as_ref().filter(|m| tx >= 0 && ty >= 0 && (tx as u32) < m.width && (ty as u32) < m.height).map_or(0, |m| {
                            (0..m.layer_count).rev().find_map(|l| {
                                let v = m.tile(l, tx as u32, ty as u32);
                                let chip = if v >= 100_000 { (v / 100_000) as i32 } else if v == 0 && l > 0 { return None } else { v as i32 + 32 };
                                let tag = g.chip_index(chip).and_then(|i| g.tileset().and_then(|s| s.tags.get(i)).copied()).unwrap_or(0);
                                (tag != 0).then_some(i32::from(tag))
                            }).unwrap_or(0)
                        })
                    }
                    (Some(c), 10) => c.id as i32,
                    (Some(c), 11) => {
                        let (sx, sy) = (((c.x as f32 + c.off[0]) * tile as f32 / 2. - cam[0]) as i32, ((c.y as f32 + c.off[1]) * tile as f32 / 2. - cam[1]) as i32);
                        let [w, h] = self.game.project.screen;
                        i32::from(sx > -tile && sy > -tile && sx < w as i32 + tile && sy < h as i32 + tile)
                    }
                    (Some(c), 12) => if c.erased { -1 } else { c.page.map_or(0, |p| p as i32 + 1) },
                    (Some(c), 13) => if c.erased { -1 } else { match c.trigger { 255 => -1, t => i32::from(t) } },
                    (Some(c), 14) => i32::from(c.collision[0]),
                    (Some(c), 15) => i32::from(c.collision[1]),
                    (Some(c), 16) => i32::from(c.frame),
                    (Some(c), 17) => i32::from(c.moving),
                    (Some(c), 20) => if c.erased { -1 } else { c.fx.pattern },
                    (Some(c), 21) => i32::from(c.opacity),
                    (Some(c), 22) => c.fx.pixel[0] as i32,
                    (Some(c), 23) => c.fx.pixel[1] as i32,
                    (Some(c), 24) => i32::from(c.move_speed),
                    (Some(c), 25) => i32::from(c.frequency),
                    (Some(c), 26) => i32::from(c.anim_speed),
                    (Some(c), 27) => i32::from(c.through()),
                    // Movable directions [1 up, 2 left, 4 right, 8 down, 16
                    // up-left, 32 up-right, 64 down-left, 128 down-right].
                    (Some(c), 28) => {
                        let who = if target == -2 { None } else { self.game.events.iter().position(|e| e.id == c.id) };
                        let step = c.step();
                        [8u8, 4, 6, 2, 7, 9, 1, 3].iter().enumerate().filter(|(_, d)| self.game.can_move(who, c.x, c.y, **d, step)).fold(0, |a, (k, _)| a | (1 << k))
                    }
                    (Some(_), f) => {
                        log::debug!("WOLF: character field {f}");
                        0
                    }
                }
            }
            2 => {
                let x = vars.get(self, cmd.arg(2), scope);
                let y = vars.get(self, cmd.arg(3), scope);
                let field = cmd.arg(4);
                let precise = options & 0x20 != 0;
                let (hx, hy) = if precise { (x, y) } else { (2 * x, 2 * y) };
                // Fields in the manual's order (`04ev_valuenext` 5): event id,
                // screen X/Y, passable (tiles; tiles and events), tile
                // directions, top chip number, layer 1–3 chips, top tag,
                // layer 1–3 tags, layer 1–3 attributes [★1 ▲2 ↓4 □8 ■16].
                let g = &*self.game;
                let (tx, ty) = (hx.div_euclid(2), hy.div_euclid(2));
                let map = g.map.clone();
                let chip_of = |layer: u32| -> i32 {
                    let Some(m) = &map else { return 0 };
                    if tx < 0 || ty < 0 || tx as u32 >= m.width || ty as u32 >= m.height {
                        return 0;
                    }
                    let v = m.tile(layer, tx as u32, ty as u32);
                    // Chip numbers: 0 transparent, 1–31 autotiles, 32+ base.
                    if v >= 100_000 { (v / 100_000) as i32 } else if v == 0 && layer > 0 { 0 } else { v as i32 + 32 }
                };
                let tag_of = |chip: i32| -> i32 {
                    let Some(i) = g.chip_index(chip) else { return 0 };
                    g.tileset().and_then(|s| s.tags.get(i)).map_or(0, |t| i32::from(*t))
                };
                let attr_of = |chip: i32| -> i32 {
                    let f = g.chip_index(chip).and_then(|i| g.chip_flag_table().get(i).copied()).unwrap_or(0);
                    i32::from(f & 0x10 != 0) | i32::from(f & 0x200 != 0) << 1 | i32::from(f & 0x40 != 0) << 2 | i32::from(f & 0x80 != 0) << 3 | i32::from(f & 0xf == 0xf) << 4
                };
                let layers = map.as_ref().map_or(3, |m| m.layer_count);
                let top = (0..layers).rev().map(chip_of).find(|&c| c != 0).unwrap_or(0);
                match field {
                    0 => g.events.iter().find(|c| !c.erased && c.page.is_some() && c.x.div_euclid(2) == tx && c.y.div_euclid(2) == ty).map_or(-1, |c| c.id as i32),
                    1 => tx * g.project.tile as i32 + g.project.tile as i32 / 2 - g.camera[0] as i32,
                    2 => ty * g.project.tile as i32 + g.project.tile as i32 / 2 - g.camera[1] as i32,
                    3 => i32::from((0..2).all(|i| (0..2).all(|j| g.tile_passable(2 * tx + i, 2 * ty + j)))),
                    4 => i32::from(g.can_move(None, hx - 2, hy, 6, 2) || g.can_move(None, hx, hy - 2, 2, 2)),
                    5 => (0..4).filter(|&k| g.can_move(None, hx, hy, [8, 4, 6, 2][k], 0)).fold(0, |a, k| a | (1 << k)),
                    6 => top,
                    7..=9 => chip_of((field - 7) as u32),
                    10 => (0..layers).rev().map(|l| tag_of(chip_of(l))).find(|&t| t != 0).unwrap_or(0),
                    11..=13 => tag_of(chip_of((field - 11) as u32)),
                    14..=16 => attr_of(chip_of((field - 14) as u32)),
                    f => {
                        log::warn!("WOLF: position field {f}");
                        0
                    }
                }
            }
            // Other values (`0xA1A090` source 3): 0 map, 1/2 BGM/BGS list
            // numbers, 3–6 playback positions/lengths (not reported by the
            // host: 0), 7–9 mouse buttons, 10 wheel, 11/12 mouse movement,
            // 13 event under the mouse, 14 this map event, 15/16 map size,
            // 17 this common event, 18 the calling common event, 22/23
            // memory (MB), 25 tileset, 26 event count.
            3 => match cmd.arg(2) {
                0 => self.game.map_id,
                1 => self.game.bgm_number,
                2 => self.game.bgs_number,
                3..=12 => 0,
                13 | 18 => -1,
                22 => 64,
                23 => 1024,
                14 => scope.map_event.map_or(-1, |e| e as i32),
                15 => self.game.map.as_ref().map_or(0, |m| m.width as i32),
                16 => self.game.map.as_ref().map_or(0, |m| m.height as i32),
                17 => scope.common_event.map_or(-1, |c| c as i32),
                25 => self.game.map.as_ref().map_or(0, |m| m.tileset as i32),
                26 => self.game.events.len() as i32,
                v => {
                    log::debug!("WOLF: variable+ other value {v}");
                    0
                }
            },
            4 => {
                let n = vars.get(self, cmd.arg(2), scope);
                let field = cmd.arg(3);
                match self.game.pictures.get(&n) {
                    Some(p) => {
                        let (w, h) = self.picture_size(vars, p);
                        match field {
                            0 => p.x as i32,
                            1 => p.y as i32,
                            2 => w,
                            3 => h,
                            4 => p.pattern,
                            5 => p.opacity as i32,
                            6 => (p.angle * 100.) as i32,
                            7 => (p.zoom[0] * 100.) as i32,
                            9 => 1,
                            11 => (p.zoom[1] * 100.) as i32,
                            // 10: a text picture fully shown (−1 not text).
                            10 => if p.kind == 2 { i32::from(p.text_shown.is_none()) } else { -1 },
                            13..=20 => if p.free_quad.is_some() { 0 } else { -1 },
                            23 => p.z_order,
                            24 => [0, 11, 2, 20, 22][usize::from(p.anchor).min(4)],
                            27..=29 => p.color[(field - 27) as usize],
                            32 => p.tween.as_ref().map_or(0, |t| t.frames as i32),
                            34 | 35 => {
                                let d = self.game.picture_delays.iter().filter(|d| (d.lo..=d.hi).contains(&n)).map(|d| d.frames as i32);
                                let v = if field == 34 { d.min() } else { d.max() };
                                v.unwrap_or(-1)
                            }
                            36 => self.game.pictures.range(..n).next_back().map_or(n, |(k, _)| *k),
                            37 => self.game.pictures.range(n + 1..).next().map_or(n, |(k, _)| *k),
                            25 => p.divide[0],
                            26 => p.divide[1],
                            30 => i32::from(p.blend),
                            31 => i32::from(p.scroll_linked),
                            33 => p.tween.as_ref().map_or(0, |t| t.frames as i32),
                            f => {
                                log::debug!("WOLF: picture field {f}");
                                0
                            }
                        }
                    }
                    None => if field == 9 { 0 } else { -1 },
                }
            }
            k => {
                log::warn!("WOLF: variable+ source {k}");
                return;
            }
        };
        let cur = vars.get(self, cmd.arg(0), scope);
        let new = crate::interp::apply(assign, cur, value);
        vars.set(self, cmd.arg(0), scope, new);
    }

    /// 140: int 0 bits 0–3 the kind (0 BGM, 1 BGS, 2 SE), bits 4–7 the
    /// operation (0 play by file, 1 by sound list, 2 stop); ints 1… the
    /// number/variable, volume, tempo, fade/start; string 0 the file.
    /// 140 (`Game.exe` 3.739 `0xA1E570`). Int 0: bits 0–3 the operation
    /// (0 play, 1 preload, 2 release one sound, 3 release every unused
    /// sound; memory management is the host's, so 1–3 change nothing
    /// audible), bits 4–7 the kind (0 BGM, 1 BGS, 2 SE), bits 24–27 the
    /// source (0 the list number in bits 8–23, 1 the number in variable
    /// int 2, 2 the file in string 0). Ints: 1 fade frames, 3 start ms
    /// (BGM/BGS) or delay frames (SE), 4 volume %, 5 frequency %, 6 loop
    /// start ms (BGM/BGS files) or SE channel, 7 pan (−255…255), 8 BGS
    /// channel. List number −1 stops (sound lists: system database types
    /// 1–3). A file string of several lines carries "file, volume,
    /// frequency, loop start" (manual `04ev_sound`).
    fn sound(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) {
        let o = cmd.arg(0);
        let op = o & 0xf;
        let kind = ((o >> 4) & 0xf).min(2) as u8;
        if op != 0 {
            log::debug!("WOLF: sound memory operation {op} (host-managed)");
            return;
        }
        let get = |vars: &Vars, run: &mut Self, i: usize, d: i32| if i < cmd.args.len() { vars.get(run, cmd.arg(i), scope) } else { d };
        let fade_frames = get(vars, self, 1, 0).max(0);
        let third = get(vars, self, 3, 0).max(0);
        let pan = get(vars, self, 7, 0).clamp(-255, 255);
        let se_channel = if kind == 2 { get(vars, self, 6, 0) } else { 0 };
        let channel = match kind {
            1 => get(vars, self, 8, 0),
            2 => se_channel,
            _ => 0,
        };
        let (file, volume, frequency, loop_ms) = match (o >> 24) & 0xf {
            2 => {
                let spec = crate::text::expand_plain(vars, self, cmd.string(0), scope);
                let mut lines = spec.lines();
                let file = lines.next().unwrap_or("").trim().to_owned();
                let num = |s: Option<&str>, d: i32| s.map_or(d, crate::vars::parse_int);
                let (v, f, l) = (get(vars, self, 4, 100), get(vars, self, 5, 100), if kind < 2 { get(vars, self, 6, 0) } else { 0 });
                (file, num(lines.next(), v), num(lines.next(), f), num(lines.next(), l))
            }
            src => {
                let n = if src == 1 { get(vars, self, 2, -1) } else { (o >> 8) & 0xffff };
                let n = if src == 0 && n == 0xffff { -1 } else { n };
                if n < 0 {
                    if kind == 2 {
                        self.game.delayed_sounds.clear();
                    }
                    self.game.sounds.push(Sound::Stop { kind, fade_frames, channel: if kind == 0 { 0 } else { channel } });
                    return;
                }
                let t = kind as usize + 1;
                let db = &vars.sysdb;
                let n = n as usize;
                (db.string(t, n, 0), db.int(t, n, 1), db.int(t, n, 2), if kind < 2 { db.int(t, n, 3) } else { 0 })
            }
        };
        let number = if (o >> 24) & 0xf == 2 { -1 } else if (o >> 24) & 0xf == 1 { get(vars, self, 2, -1) } else { (o >> 8) & 0xffff };
        match kind {
            0 => (self.game.bgm_file, self.game.bgm_number) = (file.clone(), number),
            1 => (self.game.bgs_file, self.game.bgs_number) = (file.clone(), number),
            _ => {}
        }
        let sound = Sound::Play { kind, file, volume, frequency, loop_ms, start_ms: if kind < 2 { third } else { 0 }, fade_frames, pan, channel };
        if kind == 2 && third > 0 {
            self.game.delayed_sounds.push(crate::game::DelayedSound { frames: third as u32, sound });
        } else {
            self.game.sounds.push(sound);
        }
    }

    /// 150: show/move/erase (int 0 bits 0–3), type (bits 4–7: file, file by
    /// string variable, text, window, window by string variable), blend
    /// (8–11), anchor (12–15), relative (16), zoom mode (20–23), range
    /// (24), scroll link (25), free transform (26); ints 1… number, frames,
    /// divisions, pattern, opacity, x, y, zoom, angle, file variable.
    /// 150 (`Game.exe` 3.739 `0xA1EA30`). Int 0: bits 0–3 the operation
    /// (0 show, 1 move, 2 erase, 3 delay reset), 4–7 the type (0 file,
    /// 1 file in string variable int 11, 2 text, 3 window, 4 window from a
    /// string variable), 8–11 blend (15 = keep), 12–15 anchor, bit 16
    /// relative move, bits 20–23 zoom mode (0 both, 1 y, 2 x, 3 x and y in
    /// int 18, 4 keep), bit 24 a range ending at int 14 (erase int 5),
    /// bit 25 scroll link. Ints 2 frames, 3/4 divisions (window size),
    /// 5 pattern, 6 opacity, 7/8 position, 9 zoom, 10 angle, 12 colour
    /// (0xRRGGBB percent, bit 25 = ints 15–17, bit 24 = keep), 13 delay.
    /// Moves (`0x98D290`) take pattern, opacity, position, zoom, angle,
    /// blend, colour and delay only; −1000000 keeps a value. Relative is
    /// bits 16–19 equal to 1.
    fn picture(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) {
        const KEEP: i32 = -1_000_000;
        let o = cmd.arg(0);
        let op = o & 0xf;
        let ty = ((o >> 4) & 0xf) as u8;
        let blend = ((o >> 8) & 0xf) as u8;
        let anchor = ((o >> 12) & 0xf) as u8;
        let relative = o & 0xf_0000 == 0x1_0000;
        let raw = |i: usize| if i < cmd.args.len() { cmd.arg(i) } else { KEEP };
        let get = |vars: &Vars, run: &mut Self, i: usize, default: i32| {
            if i < cmd.args.len() && cmd.arg(i) != KEEP { vars.get(run, cmd.arg(i), scope) } else { default }
        };
        let number = get(vars, self, 1, 0);
        let range_arg = match op {
            2 => 5,
            3 => 2,
            _ => 14,
        };
        let range = if o & 0x100_0000 != 0 && cmd.args.len() > range_arg { get(vars, self, range_arg, number) } else { number };
        let (lo, hi) = (number.min(range), number.max(range).min(number.min(range) + 100_000));
        match op {
            // Erase: int 2 frames fade the pictures out first, int 3 delays
            // the erase (`0xA1EA30`).
            2 => {
                let frames = get(vars, self, 2, 0).max(0) as u32;
                let delay = if cmd.args.len() > 3 { get(vars, self, 3, 0).max(0) as u32 } else { 0 };
                if delay > 0 {
                    self.game.picture_delays.push(crate::game::DelayedPicture { frames: delay, lo, hi, op: crate::game::PictureOp::Erase { frames } });
                } else {
                    erase_pictures(&mut self.game.pictures, lo, hi, frames);
                }
                return;
            }
            // Delay reset: drops waiting operations on the range.
            3 => {
                self.game.picture_delays.retain(|d| d.hi < lo || d.lo > hi);
                return;
            }
            _ => {}
        }
        let delay = if cmd.args.len() > 13 { get(vars, self, 13, 0).max(0) as u32 } else { 0 };
        let zoom_value = get(vars, self, 9, 100) as f32 / 100.;
        let zoom_mode = (o >> 20) & 0xf;
        // Modes 1/2 set one axis; mode 3 takes x from int 9 and y from
        // int 18 (the sample narrows wide labels with x).
        let zoom_y = get(vars, self, 18, 100) as f32 / 100.;
        let zoom = |cur: [f32; 2]| match zoom_mode {
            0 => [zoom_value; 2],
            1 => [cur[0], zoom_value],
            2 => [zoom_value, cur[1]],
            3 => [zoom_value, zoom_y],
            _ => cur,
        };
        let color_word = raw(12);
        let color = if color_word == KEEP || color_word & 0x100_0000 != 0 && color_word & 0x200_0000 == 0 {
            None
        } else if color_word & 0x200_0000 != 0 {
            let c = |vars: &Vars, run: &mut Self, i| get(vars, run, i, 100).clamp(0, 200);
            Some([c(vars, self, 15), c(vars, self, 16), c(vars, self, 17)])
        } else {
            let v = vars.get(self, color_word, scope);
            Some([(v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff])
        };
        let frames = get(vars, self, 2, 0).max(0) as u32;
        if op == 0 {
            let (file, text) = match ty {
                1 | 4 => (vars.get_string(self, cmd.arg(11), scope), String::new()),
                2 => (String::new(), crate::text::expand_plain(vars, self, cmd.string(0), scope)),
                _ => (crate::text::expand_plain(vars, self, cmd.string(0), scope), String::new()),
            };
            let opacity = get(vars, self, 6, 255) as f32;
            let (x, y) = (get(vars, self, 7, 0) as f32, get(vars, self, 8, 0) as f32);
            let angle = get(vars, self, 10, 0) as f32 / 100.;
            let zoom = zoom([1.; 2]);
            let color = color.unwrap_or([100; 3]);
            let mut p = Picture {
                kind: ty,
                file,
                text,
                x,
                y,
                anchor,
                zoom,
                angle: if ty >= 3 { 0. } else { angle },
                opacity: if frames > 0 { 0. } else { opacity },
                blend: if blend == 0xf { 0 } else { blend },
                pattern: get(vars, self, 5, 0),
                divide: [get(vars, self, 3, 1).max(1), get(vars, self, 4, 1).max(1)],
                color,
                scroll_linked: o & 0x200_0000 != 0,
                fx: crate::picfx::PictureFx::new(),
                ..Default::default()
            };
            if frames > 0 {
                p.tween = Some(PictureTween { frames, x, y, zoom, angle: p.angle, opacity, color });
            }
            if ty == 2 && vars.sys(11) > 0 {
                p.text_shown = Some(0.);
            }
            // A show with relative coordinates or kept fields (−1000000;
            // zoom mode 4 keeps both axes) onto a shown picture changes its
            // content and keeps the rest, effects included (the Base
            // System replaces help texts this way).
            let keep_opacity = raw(6) == KEEP;
            let keep_zoom = zoom_mode == 4 || raw(9) == KEEP;
            let keep_angle = raw(10) == KEEP;
            let merges = relative || keep_opacity || keep_zoom || keep_angle;
            let merged = |old: &Picture| {
                let mut q = p.clone();
                if relative {
                    (q.x, q.y) = (old.x + x, old.y + y);
                }
                if keep_opacity {
                    q.opacity = old.opacity;
                }
                if keep_zoom {
                    q.zoom = old.zoom;
                }
                if keep_angle {
                    q.angle = old.angle;
                }
                if color_word == KEEP {
                    q.color = old.color;
                }
                if blend == 0xf {
                    q.blend = old.blend;
                }
                q.tween = None;
                (q.fx, q.z_order, q.scroll_linked) = (old.fx.clone(), old.z_order, old.scroll_linked || q.scroll_linked);
                q
            };
            if delay > 0 {
                self.game.picture_delays.push(crate::game::DelayedPicture { frames: delay, lo, hi, op: crate::game::PictureOp::Show(Box::new(p)) });
            } else {
                for n in lo..=hi {
                    let q = match self.game.pictures.get(&n) {
                        Some(old) if merges => merged(old),
                        _ => p.clone(),
                    };
                    self.game.pictures.insert(n, q);
                }
            }
        } else {
            let keep = |i: usize| raw(i) == KEEP;
            let m = crate::game::PictureMove {
                frames,
                x: (!keep(7)).then(|| get(vars, self, 7, 0) as f32),
                y: (!keep(8)).then(|| get(vars, self, 8, 0) as f32),
                relative,
                zoom_mode: if keep(9) { 4 } else { zoom_mode },
                zoom: (!keep(9)).then_some(zoom_value),
                zoom_y,
                angle: (!keep(10)).then(|| get(vars, self, 10, 0) as f32 / 100.),
                opacity: (!keep(6)).then(|| get(vars, self, 6, 0) as f32),
                color,
                pattern: (!keep(5)).then(|| get(vars, self, 5, 0)),
                blend: (blend != 0xf).then_some(blend),
            };
            if delay > 0 {
                self.game.picture_delays.push(crate::game::DelayedPicture { frames: delay, lo, hi, op: crate::game::PictureOp::Move(Box::new(m)) });
            } else {
                for (_, p) in self.game.pictures.range_mut(lo..=hi) {
                    apply_move(p, &m);
                }
            }
        }
    }

    /// 270 (`Game.exe` 3.739 `0xA31BE0`). Int 0 bits 0–3: 0 clear the
    /// member, 1 insert a graphic (later members move down), 2 replace the
    /// graphic, 3 remove members with the graphic, 4 group operations
    /// (bits 4–7: 0 close gaps, 1 clear all; others are display options);
    /// bit 8 takes the graphic from string variable int 2 instead of
    /// string 0. Int 1 is the member, 1 = the leading player, up to 6.
    fn party(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) {
        const MEMBERS: usize = 6;
        let o = cmd.arg(0);
        let op = o & 0xf;
        let index = if op <= 2 && cmd.args.len() > 1 { vars.get(self, cmd.arg(1), scope) - 1 } else { 0 };
        if op <= 2 && !(0..MEMBERS as i32).contains(&index) {
            log::warn!("WOLF: party member {} out of range", index + 1);
            return;
        }
        let index = index as usize;
        let graphic = if o & 0x100 != 0 && cmd.args.len() > 2 {
            vars.get_string(self, cmd.arg(2), scope)
        } else if let Some(s) = cmd.strings.first() {
            crate::text::expand_plain(vars, self, s, scope)
        } else {
            String::new()
        }
        // Yen signs become path separators, as in `Game.exe`.
        .replace(['\u{ffe5}', '\u{a5}'], "/");
        let mut members: Vec<String> = std::iter::once(self.game.player.graphic.clone())
            .chain(self.game.party.iter().map(|c| c.graphic.clone()))
            .chain(std::iter::repeat(String::new()))
            .take(MEMBERS)
            .collect();
        match op {
            0 => members[index].clear(),
            1 => {
                members.insert(index, graphic);
                members.truncate(MEMBERS);
            }
            2 => members[index] = graphic,
            3 => members.iter_mut().filter(|m| **m == graphic).for_each(String::clear),
            4 => match (o >> 4) & 0xf {
                0 => {
                    members.retain(|m| !m.is_empty());
                    members.resize(MEMBERS, String::new());
                }
                1 => members.iter_mut().for_each(String::clear),
                sub => log::debug!("WOLF: party display option {sub:#x}"),
            },
            _ => log::warn!("WOLF: party operation {op}"),
        }
        log::debug!("WOLF: party {op} {:?}", members);
        self.game.player.graphic = members[0].clone();
        let used = members.iter().rposition(|m| !m.is_empty()).unwrap_or(0);
        let lead = self.game.player.clone();
        for (k, m) in members.into_iter().enumerate().skip(1).take(used) {
            if let Some(c) = self.game.party.get_mut(k - 1) {
                c.graphic = m;
            } else {
                self.game.party.push(crate::game::Character { graphic: m, ..lead.clone() });
            }
        }
        self.game.party.truncate(used);
    }

}

/// Applies a 150 move: kept values continue from a running tween's
/// targets; relative moves add to them.
pub fn apply_move(p: &mut Picture, m: &crate::game::PictureMove) {
    let mut cur = p.clone();
    if let Some(tw) = &cur.tween {
        (cur.x, cur.y, cur.zoom, cur.angle, cur.opacity, cur.color) = (tw.x, tw.y, tw.zoom, tw.angle, tw.opacity, tw.color);
    }
    let x = match (m.x, m.relative) {
        (Some(v), true) => cur.x + v,
        (Some(v), false) => v,
        (None, _) => cur.x,
    };
    let y = match (m.y, m.relative) {
        (Some(v), true) => cur.y + v,
        (Some(v), false) => v,
        (None, _) => cur.y,
    };
    let zoom = match (m.zoom, m.zoom_mode) {
        (Some(z), 0) => [z; 2],
        (Some(z), 1) => [cur.zoom[0], z],
        (Some(z), 2) => [z, cur.zoom[1]],
        (Some(z), 3) => [z, m.zoom_y],
        _ => cur.zoom,
    };
    let angle = m.angle.unwrap_or(cur.angle);
    let opacity = m.opacity.unwrap_or(cur.opacity);
    let color = m.color.unwrap_or(cur.color);
    if let Some(b) = m.blend {
        p.blend = b;
    }
    if let Some(pt) = m.pattern {
        p.pattern = pt;
    }
    if m.frames == 0 {
        (p.x, p.y, p.zoom, p.angle, p.opacity, p.color) = (x, y, zoom, angle, opacity, color);
        p.tween = None;
    } else {
        p.tween = Some(PictureTween { frames: m.frames, x, y, zoom, angle, opacity, color });
    }
}

/// Erases pictures `lo..=hi`, fading them out over `frames` first.
pub fn erase_pictures(pictures: &mut std::collections::BTreeMap<i32, Picture>, lo: i32, hi: i32, frames: u32) {
    if frames == 0 {
        let gone: Vec<i32> = pictures.range(lo..=hi).map(|(n, _)| *n).collect();
        for n in gone {
            pictures.remove(&n);
        }
        return;
    }
    for (_, p) in pictures.range_mut(lo..=hi) {
        let mut tw = p.tween.clone().unwrap_or(PictureTween { frames, x: p.x, y: p.y, zoom: p.zoom, angle: p.angle, opacity: 0., color: p.color });
        tw.frames = frames;
        tw.opacity = 0.;
        p.tween = Some(tw);
        p.erasing = true;
    }
}

/// 125/126 basic key bits as WOLF keys.
fn basic_keys(o: i32) -> u64 {
    [(1, KEY_OK), (2, KEY_CANCEL), (4, KEY_SUB), (0x10, KEY_DOWN), (0x20, KEY_LEFT), (0x40, KEY_RIGHT), (0x80, KEY_UP)]
        .into_iter()
        .filter(|&(bit, _)| o & bit != 0)
        .fold(0, |k, (_, key)| k | key)
}

/// A keyboard key code (DirectInput scan code + 100: Enter 128, PrtScr
/// 283, Home 299 in manual `04ev_keyinput`) as the basic keys it stands
/// for (Enter/Space/Z OK, Esc/X/Backspace/Delete cancel, Shift sub,
/// arrows).
fn keyboard_key(code: i32) -> u64 {
    match code - 100 {
        28 | 57 | 44 | 156 => KEY_OK,
        1 | 45 | 14 | 211 => KEY_CANCEL,
        42 | 54 => KEY_SUB,
        208 => KEY_DOWN,
        203 => KEY_LEFT,
        205 => KEY_RIGHT,
        200 => KEY_UP,
        _ => 0,
    }
}

/// Moves the choice cursor and decides (keys of this frame).
pub fn update_choice(c: &mut Choice, pressed: u64, stop: &mut bool) {
    if c.result.is_some() {
        return;
    }
    if std::mem::take(stop) {
        c.result = Some(if c.extra & 4 != 0 { 102 } else { c.cases[c.cursor] });
        return;
    }
    let n = c.options.len();
    if pressed & KEY_LEFT != 0 && c.extra & 1 != 0 {
        c.result = Some(100);
    } else if pressed & KEY_RIGHT != 0 && c.extra & 2 != 0 {
        c.result = Some(101);
    } else if pressed & KEY_DOWN != 0 {
        c.cursor = (c.cursor + 1) % n;
    } else if pressed & KEY_UP != 0 {
        c.cursor = (c.cursor + n - 1) % n;
    } else if pressed & KEY_OK != 0 {
        c.result = Some(c.cases[c.cursor]);
    } else if pressed & KEY_CANCEL != 0 && c.cancel >= 0 {
        c.result = Some(c.cancel);
    }
}
