// SPDX-License-Identifier: MPL-2.0
//! Scene stack and the core scenes: title, map, save/load files and game
//! over. Menus are in `menus.rs`, battles in `battle_scene.rs`.
use crate::assets::Assets;
use crate::game::{AsyncOp, Game, Message, MusicCmd, SystemBgm, SystemSe};
use crate::gfx::{Frame, Src, Window};
use crate::input::Key;
use crate::interp::{Interp, Resume};
use crate::lcf;
use crate::map::Ch;
use crate::message::MessageBox;
use crate::render::{MapView, Z_WINDOW, draw_pictures, draw_timers, z};
use crate::ui::{Command, Ctx, Entry, Help};
use anyhow::{Context, Result};

pub const TRANSITION_FRAMES: i32 = 32;

/// Services scenes may use while updating.
pub struct Sys<'a> {
    pub assets: &'a Assets,
}

pub enum Act {
    None,
    Push(Box<dyn Scene>),
    Pop,
    /// Pops scenes until the map.
    ToMap,
    Replace(Box<dyn Scene>),
    ToTitle,
    Exit,
}

pub trait Scene {
    fn name(&self) -> &'static str;
    fn update(&mut self, g: &mut Game, sys: &mut Sys<'_>) -> Act;
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game);
    /// Called when the scene above returns.
    fn resumed(&mut self, _g: &mut Game) {}
    fn is_map(&self) -> bool {
        false
    }
    fn as_map(&mut self) -> Option<&mut MapScene> {
        None
    }
}

/// Screen transition state; the adapter maps it onto the frozen-screen presenter.
#[derive(Clone, Debug, Default)]
pub struct Transition {
    pub kind: i32,
    pub erase: bool,
    pub frame: i32,
    pub total: i32,
    pub started: bool,
}
impl Transition {
    pub fn new(kind: i32, erase: bool) -> Self {
        let total = if kind == 19 || kind == 20 { 0 } else { TRANSITION_FRAMES };
        Self { kind, erase, frame: 0, total, started: false }
    }
    pub fn done(&self) -> bool {
        self.frame >= self.total
    }
    pub fn progress(&self) -> f32 {
        if self.total == 0 { 1. } else { (self.frame as f32 / self.total as f32).min(1.) }
    }
}

// ---- title ---------------------------------------------------------------------

pub struct Title {
    cmd: Command,
    started_music: bool,
    can_continue: bool,
}
impl Title {
    pub fn new(g: &Game, assets: &Assets) -> Self {
        let can_continue = (1..=15).any(|i| assets.read_save(i).is_some());
        let items = vec![
            Entry::new(g.term(|t| &t.new_game, "New Game"), true),
            Entry::new(g.term(|t| &t.load_game, "Continue"), can_continue),
            Entry::new(g.term(|t| &t.exit_game, "Shutdown"), true),
        ];
        let w = items.iter().map(|e| crate::gfx::text_width(&e.text)).max().unwrap_or(48) + 32;
        let mut cmd = Command::new(items, w, None);
        cmd.sel.win.x = 160 - w / 2;
        cmd.sel.win.y = 240 * 53 / 100 + 8 + 0;
        cmd.sel.win.y = 148;
        cmd.sel.win.z = z(Z_WINDOW, 0);
        if can_continue {
            cmd.sel.index = 1;
        }
        Self { cmd, started_music: false, can_continue }
    }
}
impl Scene for Title {
    fn name(&self) -> &'static str {
        "title"
    }
    fn update(&mut self, g: &mut Game, sys: &mut Sys<'_>) -> Act {
        if !self.started_music {
            self.started_music = true;
            let m = g.db.system.title_music.clone();
            g.play_bgm(m);
        }
        if self.cmd.sel.update(&g.input) {
            g.system_se(SystemSe::Cursor);
        }
        if g.input.triggered(Key::Decision) {
            match self.cmd.index() {
                0 => {
                    g.system_se(SystemSe::Decision);
                    g.music.push(MusicCmd::Fade(1000));
                    return match new_game(g, sys) {
                        Ok(map) => Act::Replace(Box::new(map)),
                        Err(e) => {
                            log::error!("RPG Maker 2000/2003 new game: {e:#}");
                            Act::Exit
                        }
                    };
                }
                1 => {
                    if !self.can_continue {
                        g.system_se(SystemSe::Buzzer);
                    } else {
                        g.system_se(SystemSe::Decision);
                        return Act::Push(Box::new(FileScene::new(g, sys.assets, false)));
                    }
                }
                _ => {
                    g.system_se(SystemSe::Decision);
                    g.music.push(MusicCmd::Fade(1000));
                    return Act::Exit;
                }
            }
        }
        Act::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        let name = g.text(&g.db.system.title_name);
        if let Some(img) = ctx.assets.try_image("Title", &name) {
            ctx.frame.image(&img, [0, 0, img.width() as i32, img.height() as i32], 0, 0, z(1, 0), 255);
        }
        self.cmd.draw(ctx);
    }
    fn resumed(&mut self, _g: &mut Game) {}
}

pub fn new_game(g: &mut Game, sys: &mut Sys<'_>) -> Result<MapScene> {
    g.setup_new_game();
    g.refresh_player_graphic();
    let id = g.s.party_location.base.map_id;
    let map = load_map(sys.assets, id)?;
    g.setup_map(id, map, false);
    g.parallel_events = vec![None; g.s.map_info.events.len()];
    g.foreground = Interp::new(true);
    g.parallel_common.clear();
    let mut scene = MapScene::new();
    scene.play_map_bgm(g);
    scene.transition = Some(Transition::new(g.transition_type(1), false));
    Ok(scene)
}

pub fn load_map(assets: &Assets, id: i32) -> Result<lcf::Map> {
    let name = format!("Map{id:04}.lmu");
    let data = assets.read_file(&name).with_context(|| format!("map {id}"))?;
    lcf::Map::load(&data)
}

// ---- map -----------------------------------------------------------------------

#[derive(Default)]
enum Pending {
    #[default]
    None,
    Teleport { map: i32, x: i32, y: i32, dir: i32, phase: i32 },
    Inn { kind: i32, price: i32, phase: i32, timer: i32 },
}

pub struct MapScene {
    pub view: MapView,
    pub message: MessageBox,
    pub transition: Option<Transition>,
    pending: Pending,
    /// Resume the interpreter that started the scene above with this result.
    resume: Option<Resume>,
    pub erased: bool,
}
impl MapScene {
    pub fn new() -> Self {
        Self { view: MapView::default(), message: MessageBox::default(), transition: None, pending: Pending::None, resume: None, erased: false }
    }
    pub fn play_map_bgm(&mut self, g: &mut Game) {
        let Some(mid) = g.map.as_ref().map(|m| m.id) else { return };
        let mut id = mid;
        for _ in 0..32 {
            let Some(info) = crate::game::elem(&g.tree.maps, id) else { return };
            match info.music_type {
                0 => {
                    if info.parent_map == 0 {
                        return;
                    }
                    id = info.parent_map;
                }
                1 => return,
                _ => {
                    let m = info.music.clone();
                    if m.name.0 != g.s.system.current_music.name.0 || g.s.system.current_music.name.is_empty() {
                        g.play_bgm(m);
                    }
                    return;
                }
            }
        }
    }

    fn update_map(&mut self, g: &mut Game) {
        g.frame = g.frame.wrapping_add(1);
        g.s.system.frame_count = g.s.system.frame_count.wrapping_add(1);
        g.reset_processed();
        if g.need_refresh {
            g.refresh_pages(false);
        }
        // Parallel common events.
        let ces = g.db.commonevents.clone();
        if g.parallel_common.len() < ces.len() {
            g.parallel_common.resize_with(ces.len(), || Interp::new(false));
        }
        for (k, ce) in ces.iter().enumerate() {
            if ce.trigger != 4 || ce.event_commands.is_empty() {
                continue;
            }
            let active = !ce.switch_flag || g.switch(ce.switch_id);
            let mut it = std::mem::take(&mut g.parallel_common[k]);
            it.main = false;
            if active {
                if !it.running() {
                    it.push(ce.event_commands.clone(), 0, false);
                }
                it.update(g, true);
            }
            g.parallel_common[k] = it;
            if g.async_op.is_some() {
                return;
            }
        }
        // Map events: parallel interpreters, then movement.
        let n = g.s.map_info.events.len();
        if g.parallel_events.len() != n {
            g.parallel_events.resize(n, None);
        }
        for i in 0..n {
            if !g.s.map_info.events[i].base.active {
                continue;
            }
            if g.trigger(i) == Some(crate::map::TRIGGER_PARALLEL) {
                let list = g.event_page(i).map(|p| p.event_commands.clone()).unwrap_or_default();
                if !list.is_empty() {
                    let mut it = g.parallel_events[i].take().unwrap_or_else(|| Interp::new(false));
                    if !it.running() {
                        let id = g.s.map_info.events[i].id;
                        it.push(list, id, false);
                    }
                    it.update(g, true);
                    if i < g.parallel_events.len() {
                        g.parallel_events[i] = Some(it);
                    }
                    if g.async_op.is_some() {
                        return;
                    }
                }
            } else if let Some(slot) = g.parallel_events.get_mut(i) {
                *slot = None;
            }
            if i < g.s.map_info.events.len() && g.s.map_info.events[i].base.active && g.event_page(i).is_some() {
                g.update_character(Ch::Event(i));
            }
        }
        let cancel = g.input.triggered(Key::Cancel);
        g.update_player(cancel);
        for v in 0..3 {
            if g.vehicle(v).base.map_id == g.map().id && !(g.s.party_location.aboard && g.s.party_location.vehicle == v as i32 + 1) {
                g.update_character(Ch::Vehicle(v));
            }
        }
        self.message.update(g);
        g.update_timers(false);
        g.update_screen();
        g.update_pictures(false);
        if g.map_animation.is_some() && g.map_animation_done() {
            g.map_animation = None;
        }
        // Foreground events.
        let mut it = std::mem::replace(&mut g.foreground, Interp::new(true));
        it.update(g, true);
        let mut guard = 0;
        while !it.running() && g.async_op.is_none() && guard < 100 {
            guard += 1;
            it.clear();
            if g.request_menu || g.request_encounter.is_some() {
                break;
            }
            let mut started = false;
            for ce in g.db.commonevents.clone().iter() {
                if ce.trigger == 3 && (!ce.switch_flag || g.switch(ce.switch_id)) && !ce.event_commands.is_empty() {
                    it.push(ce.event_commands.clone(), 0, false);
                    started = true;
                    break;
                }
            }
            if !started {
                for i in 0..g.s.map_info.events.len() {
                    if g.s.map_info.events[i].waiting_execution {
                        g.s.map_info.events[i].waiting_execution = false;
                        if !g.s.map_info.events[i].base.active {
                            continue;
                        }
                        let list = g.event_page(i).map(|p| p.event_commands.clone()).unwrap_or_default();
                        let id = g.s.map_info.events[i].id;
                        let by_key = g.s.map_info.events[i].triggered_by_decision_key;
                        it.push(list, id, by_key);
                        started = true;
                        break;
                    }
                }
            }
            if !started {
                break;
            }
            it.update(g, false);
        }
        g.fg_running = it.running();
        g.foreground = it;
        g.update_parallax();
        g.s.panorama.pan_x = g.map().parallax_ox;
        g.s.panorama.pan_y = g.map().parallax_oy;
    }

    fn handle_async(&mut self, g: &mut Game, sys: &mut Sys<'_>, op: AsyncOp) -> Act {
        match op {
            AsyncOp::Teleport { map, x, y, dir } => {
                self.pending = Pending::Teleport { map, x, y, dir, phase: 0 };
                if !self.erased {
                    self.transition = Some(Transition::new(g.transition_type(0), true));
                }
                Act::None
            }
            AsyncOp::EraseScreen(kind) => {
                let kind = if kind < 0 { g.transition_type(0) } else { kind };
                self.transition = Some(Transition::new(kind, true));
                self.erased = true;
                Act::None
            }
            AsyncOp::ShowScreen(kind) => {
                let kind = if kind < 0 { g.transition_type(1) } else { kind };
                self.transition = Some(Transition::new(kind, false));
                self.erased = false;
                Act::None
            }
            AsyncOp::Battle(args) => {
                self.resume = Some(Resume::Battle(0));
                self.start_battle(g, sys, args)
            }
            AsyncOp::Shop { kind, template, items } => {
                self.resume = Some(Resume::Shop);
                Act::Push(Box::new(crate::menus::Shop::new(g, kind, template, items)))
            }
            AsyncOp::Inn { kind, price } => {
                self.pending = Pending::Inn { kind, price, phase: 0, timer: 0 };
                Act::None
            }
            AsyncOp::NameInput { actor, charset, use_default } => Act::Push(Box::new(crate::menus::NameInput::new(g, actor, charset, use_default))),
            AsyncOp::SaveMenu => Act::Push(Box::new(FileScene::new(g, sys.assets, true))),
            AsyncOp::LoadMenu => Act::Push(Box::new(FileScene::new(g, sys.assets, false))),
            AsyncOp::MainMenu => Act::Push(Box::new(crate::menus::Menu::new(g))),
            AsyncOp::GameOver => Act::Replace(Box::new(GameOver::new())),
            AsyncOp::ToTitle => Act::ToTitle,
            AsyncOp::ExitGame => Act::Exit,
            AsyncOp::ToggleFullscreen => {
                g.fullscreen_toggles += 1;
                Act::None
            }
            AsyncOp::Movie { name, .. } => {
                log::warn!("RPG Maker 2000/2003: movie {name} is not played (AVI/MPEG playback is not wired for this engine)");
                Act::None
            }
        }
    }
    fn start_battle(&mut self, g: &mut Game, sys: &mut Sys<'_>, args: crate::game::BattleArgs) -> Act {
        if !g.start_battle(args) {
            return Act::None;
        }
        g.s.system.before_battle_music = g.s.system.current_music.clone();
        g.system_se(SystemSe::BeginBattle);
        let m = g.system_bgm(SystemBgm::Battle);
        g.play_bgm(m);
        Act::Push(Box::new(crate::battle_scene::BattleScene::new(g, sys.assets)))
    }
    fn do_teleport(&mut self, g: &mut Game, sys: &mut Sys<'_>, map: i32, x: i32, y: i32, dir: i32) -> Result<()> {
        let same = g.map.as_ref().is_some_and(|m| m.id == map);
        if !same {
            let m = load_map(sys.assets, map)?;
            // Saved parallel interpreters belong to the old map.
            g.parallel_events.clear();
            let pl = &mut g.s.party_location.base;
            pl.map_id = map;
            pl.position_x = x;
            pl.position_y = y;
            pl.remaining_step = 0;
            g.setup_map(map, m, false);
            g.erase_pictures_on(true);
            g.parallel_events = vec![None; g.s.map_info.events.len()];
            self.play_map_bgm(g);
        } else {
            let pl = &mut g.s.party_location.base;
            pl.position_x = x;
            pl.position_y = y;
            pl.remaining_step = 0;
        }
        if dir >= 0 {
            let pl = &mut g.s.party_location.base;
            pl.direction = dir;
            pl.facing = dir;
        }
        let pl = &mut g.s.party_location.base;
        pl.jumping = false;
        let v = g.s.party_location.vehicle;
        if v > 0 {
            let p = g.s.party_location.base.clone();
            let veh = &mut g.vehicle_mut(v as usize - 1).base;
            veh.map_id = p.map_id;
            veh.position_x = p.position_x;
            veh.position_y = p.position_y;
        }
        g.center_on_player();
        Ok(())
    }
    fn update_inn(&mut self, g: &mut Game) -> bool {
        let Pending::Inn { kind, price, phase, timer } = &mut self.pending else { return false };
        match *phase {
            0 => {
                if g.message_active || g.pending_message.is_some() {
                    return true;
                }
                let k = *kind;
                let p = *price;
                let t = |f: fn(&lcf::Terms) -> &lcf::Bytes| g.term(f, "");
                let (g1, g2, g3, ok, cancel) = if k == 0 {
                    (t(|t| &t.inn_a_greeting_1), t(|t| &t.inn_a_greeting_2), t(|t| &t.inn_a_greeting_3), t(|t| &t.inn_a_accept), t(|t| &t.inn_a_cancel))
                } else {
                    (t(|t| &t.inn_b_greeting_1), t(|t| &t.inn_b_greeting_2), t(|t| &t.inn_b_greeting_3), t(|t| &t.inn_b_accept), t(|t| &t.inn_b_cancel))
                };
                let gold = g.term(|t| &t.gold, "G");
                let line1 = format!("{g1}{p}{gold}{g2}");
                let can = g.gold() >= p;
                let m = Message { lines: vec![line1, g3], choices: vec![ok, cancel], choice_start: 2, choice_cancel: 2, choice_disabled: vec![!can, false], ..Default::default() };
                g.pending_message = Some(m);
                g.choice_result = None;
                *phase = 1;
            }
            1 => {
                if let Some(r) = g.choice_result.take() {
                    if r == 0 {
                        g.add_gold(-*price);
                        *phase = 2;
                        *timer = 0;
                        self.transition = Some(Transition::new(0, true));
                        let m = g.system_bgm(SystemBgm::Inn);
                        g.play_bgm(m);
                    } else {
                        g.foreground.resume_choice_result(false);
                        self.pending = Pending::None;
                    }
                } else if !g.message_active && g.pending_message.is_none() && self.message.busy() {
                    return true;
                }
            }
            2 => {
                *timer += 1;
                if *timer >= 120 {
                    for a in g.party() {
                        g.full_heal(a);
                    }
                    let m = g.s.system.current_music.clone();
                    let _ = m;
                    let before = g.s.system.before_battle_music.clone();
                    let _ = before;
                    self.play_map_bgm(g);
                    self.transition = Some(Transition::new(0, false));
                    g.foreground.resume_choice_result(true);
                    self.pending = Pending::None;
                }
            }
            _ => {}
        }
        true
    }
}
impl Default for MapScene {
    fn default() -> Self {
        Self::new()
    }
}
impl Scene for MapScene {
    fn name(&self) -> &'static str {
        "map"
    }
    fn is_map(&self) -> bool {
        true
    }
    fn as_map(&mut self) -> Option<&mut MapScene> {
        Some(self)
    }
    fn update(&mut self, g: &mut Game, sys: &mut Sys<'_>) -> Act {
        if let Some(t) = &mut self.transition {
            t.frame += 1;
            if !t.done() {
                return Act::None;
            }
            let erase = t.erase;
            self.transition = None;
            if !erase {
                self.erased = false;
            } else {
                self.erased = true;
            }
        }
        if let Pending::Teleport { map, x, y, dir, phase } = self.pending {
            if phase == 0 {
                if let Err(e) = self.do_teleport(g, sys, map, x, y, dir) {
                    log::error!("RPG Maker 2000/2003 teleport: {e:#}");
                }
                self.pending = Pending::Teleport { map, x, y, dir, phase: 1 };
                if !g.screen_erased {
                    self.transition = Some(Transition::new(g.transition_type(1), false));
                }
                return Act::None;
            }
            self.pending = Pending::None;
        }
        if matches!(self.pending, Pending::Inn { .. }) {
            self.message.update(g);
            g.update_screen();
            self.update_inn(g);
            return Act::None;
        }
        g.input_dir = g.input.dir4();
        g.input_decision = g.input.triggered(Key::Decision);
        self.update_map(g);
        if let Some(op) = g.async_op.take() {
            let act = self.handle_async(g, sys, op);
            if !matches!(act, Act::None) {
                return act;
            }
            return Act::None;
        }
        if let Some(troop) = g.request_encounter.take() {
            let (x, y) = g.player_pos();
            let terrain = g.terrain_id(x, y);
            let args = crate::game::BattleArgs { troop, terrain, escape_mode: 1, ..Default::default() };
            self.resume = None;
            return self.start_battle(g, sys, args);
        }
        if std::mem::take(&mut g.request_menu) {
            g.system_se(SystemSe::Decision);
            return Act::Push(Box::new(crate::menus::Menu::new(g)));
        }
        Act::None
    }
    fn resumed(&mut self, g: &mut Game) {
        if let Some(r) = self.resume.take() {
            match r {
                Resume::Battle(_) => {
                    let result = g.last_battle_result.unwrap_or(0);
                    g.foreground.resume(Resume::Battle(result));
                }
                Resume::Shop => {
                    let ok = g.last_shop_transaction;
                    g.foreground.resume_choice_result(ok);
                }
                _ => {}
            }
        }
        if g.battle.is_none() && g.has_map() {
            // Back from battle or menus: restore map music when a battle ended.
            if std::mem::take(&mut g.restore_map_music) {
                let m = g.s.system.before_battle_music.clone();
                g.play_bgm(m);
            }
        }
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        self.view.draw(ctx.frame, g, ctx.assets);
        draw_pictures(ctx.frame, g, ctx.assets, false);
        draw_timers(ctx.frame, g, ctx.system.as_ref(), false);
        self.message.draw(ctx, g);
    }
}

// ---- save / load ----------------------------------------------------------------

struct SlotInfo {
    title: Option<lcf::SaveTitle>,
}
pub struct FileScene {
    save: bool,
    help: Help,
    slots: Vec<SlotInfo>,
    windows: Vec<Window>,
    index: i32,
    top: i32,
    dirty: bool,
}
impl FileScene {
    pub fn new(g: &Game, assets: &Assets, save: bool) -> Self {
        let mut slots = Vec::new();
        for i in 1..=15 {
            let title = assets.read_save(i).and_then(|d| lcf::Save::load(&d).ok()).map(|s| s.title);
            slots.push(SlotInfo { title });
        }
        let mut help = Help::new(0, 0, 320, 32);
        help.win.z = z(Z_WINDOW, 0);
        help.set(&if save { g.term(|t| &t.save_game_message, "Save to which slot?") } else { g.term(|t| &t.load_game_message, "Load which file?") }, 0);
        let windows = (0..3)
            .map(|k| {
                let mut w = Window::new(0, 32 + k * 64, 320, 64);
                w.z = z(Z_WINDOW, 1);
                w
            })
            .collect();
        let index = (g.s.system.save_slot - 1).clamp(0, 14);
        Self { save, help, slots, windows, index, top: (index - 2).max(0), dirty: true }
    }
}
impl Scene for FileScene {
    fn name(&self) -> &'static str {
        if self.save { "save" } else { "load" }
    }
    fn update(&mut self, g: &mut Game, sys: &mut Sys<'_>) -> Act {
        for w in &mut self.windows {
            w.update();
        }
        let old = self.index;
        if g.input.repeated(Key::Down) && (self.index < 14 || g.input.triggered(Key::Down)) {
            self.index = (self.index + 1) % 15;
        }
        if g.input.repeated(Key::Up) && (self.index > 0 || g.input.triggered(Key::Up)) {
            self.index = (self.index + 14) % 15;
        }
        if old != self.index {
            g.system_se(SystemSe::Cursor);
            if self.index < self.top {
                self.top = self.index;
            }
            if self.index > self.top + 2 {
                self.top = self.index - 2;
            }
            self.dirty = true;
        }
        if g.input.triggered(Key::Cancel) {
            g.system_se(SystemSe::Cancel);
            return Act::Pop;
        }
        if g.input.triggered(Key::Decision) {
            let slot = self.index + 1;
            if self.save {
                g.system_se(SystemSe::Decision);
                match save_game(g, sys.assets, slot) {
                    Ok(()) => return Act::Pop,
                    Err(e) => {
                        log::error!("RPG Maker 2000/2003 save {slot}: {e:#}");
                        g.system_se(SystemSe::Buzzer);
                    }
                }
            } else if self.slots[self.index as usize].title.is_some() {
                g.system_se(SystemSe::Decision);
                match load_game(g, sys, slot) {
                    Ok(scene) => return Act::Replace(Box::new(scene)),
                    Err(e) => {
                        log::error!("RPG Maker 2000/2003 load {slot}: {e:#}");
                        g.system_se(SystemSe::Buzzer);
                    }
                }
            } else {
                g.system_se(SystemSe::Buzzer);
            }
        }
        Act::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        self.help.draw(ctx);
        for k in 0..3 {
            let slot = self.top + k as i32;
            let w = &mut self.windows[k];
            if self.dirty {
                w.resize_contents(304, 48);
                w.contents.clear();
                let info = &self.slots[slot as usize];
                let mut t = ctx.text();
                let file = format!("{}{:>2}", g.term(|t| &t.file, "File"), slot + 1);
                t.draw(&mut w.contents, 4, 2, &file, 1);
                if let Some(title) = &info.title {
                    t.draw(&mut w.contents, 8, 18, &g.text(&title.hero_name), 0);
                    let lv = format!("{}{:>2}", g.term(|t| &t.lvl_short, "L"), title.hero_level);
                    t.draw(&mut w.contents, 8, 34, &lv, 0);
                    let hp = format!("{}{:>4}", g.term(|t| &t.hp_short, "HP"), title.hero_hp);
                    t.draw(&mut w.contents, 54, 34, &hp, 0);
                    drop(t);
                    for (n, (face, id)) in [(&title.face1_name, title.face1_id), (&title.face2_name, title.face2_id), (&title.face3_name, title.face3_id), (&title.face4_name, title.face4_id)].into_iter().enumerate() {
                        if !face.is_empty() {
                            let img = ctx.assets.try_image("FaceSet", &g.text(face));
                            crate::ui::draw_face(&mut w.contents, img.as_deref(), id, 112 + n as i32 * 48, 0, false);
                        }
                    }
                }
            }
            w.cursor = if slot == self.index { [0, 0, 80, 16] } else { [0; 4] };
            w.active = slot == self.index;
            ctx.draw_window(w);
        }
        self.dirty = false;
    }
}

pub fn save_game(g: &mut Game, assets: &Assets, slot: i32) -> Result<()> {
    g.s.system.save_slot = slot;
    g.s.system.save_count += 1;
    g.s.party_location.map_save_count = g.s.party_location.map_save_count.wrapping_add(0);
    // Title record for the load screen.
    let party = g.party();
    let mut title = lcf::SaveTitle { timestamp: now_days(), ..Default::default() };
    if let Some(&first) = party.first() {
        title.hero_name = g.bytes(&g.actor_name(first));
        title.hero_level = g.level(first);
        title.hero_hp = g.hp(first);
    }
    for (k, &a) in party.iter().enumerate().take(4) {
        let s = g.actor(a).cloned().unwrap_or_default();
        match k {
            0 => (title.face1_name, title.face1_id) = (s.face_name, s.face_id),
            1 => (title.face2_name, title.face2_id) = (s.face_name, s.face_id),
            2 => (title.face3_name, title.face3_id) = (s.face_name, s.face_id),
            _ => (title.face4_name, title.face4_id) = (s.face_name, s.face_id),
        }
    }
    g.s.title = title;
    g.s.system.scene = 0;
    // Interpreter states.
    g.s.foreground_event_execstate = g.foreground.state.clone();
    for (i, it) in g.parallel_events.iter().enumerate() {
        if let Some(e) = g.s.map_info.events.get_mut(i) {
            e.parallel_event_execstate = it.as_ref().map(|it| it.state.clone()).unwrap_or_default();
        }
    }
    let ces = g.db.commonevents.len();
    g.s.common_events = (0..ces)
        .map(|k| lcf::SaveCommonEvent { id: k as i32 + 1, parallel_event_execstate: g.parallel_common.get(k).map(|it| it.state.clone()).unwrap_or_default() })
        .collect();
    g.s.party_location.database_save_count = g.db.system.save_count;
    // RPG_RT stores resolved names; the "\x01" default marker is liblcf's.
    let mut save = g.s.clone();
    for a in &mut save.actors {
        if a.name.0 == [1] {
            a.name = g.db_actor(a.id).map(|d| d.name.clone()).unwrap_or_default();
        }
        if a.title.0 == [1] {
            a.title = g.db_actor(a.id).map(|d| d.title.clone()).unwrap_or_default();
        }
    }
    let bytes = save.save(g.is2k3);
    assets.write_save(slot, &bytes)?;
    g.has_savegame = true;
    Ok(())
}

fn now_days() -> f64 {
    // Windows date: days since 1899-12-30.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.);
    25569. + secs / 86400.
}

pub fn load_game(g: &mut Game, sys: &mut Sys<'_>, slot: i32) -> Result<MapScene> {
    let data = sys.assets.read_save(slot).context("save slot is empty")?;
    let save = lcf::Save::load(&data)?;
    // Keep the live state until the replacement map is ready.
    let map_id = save.party_location.base.map_id;
    let map = load_map(sys.assets, map_id)?;
    g.s = save;
    if g.s.actors.len() < g.db.actors.len() {
        for a in g.db.actors.iter().skip(g.s.actors.len()) {
            g.s.actors.push(lcf::SaveActor { id: a.id, ..Default::default() });
        }
    }
    for (i, a) in g.s.actors.iter_mut().enumerate() {
        a.id = i as i32 + 1;
    }
    // Defaults left as -1 by RPG_RT are resolved from the database.
    let ids: Vec<i32> = g.s.actors.iter().map(|a| a.id).collect();
    for id in ids {
        let lvl = g.actor(id).map_or(1, |a| a.level);
        if lvl <= 0 {
            let init = g.db_actor(id).map_or(1, |d| d.initial_level);
            if let Some(a) = g.actor_mut(id) {
                a.level = init.max(1);
            }
        }
        let (hp, sp) = (g.actor(id).map_or(-1, |a| a.current_hp), g.actor(id).map_or(-1, |a| a.current_sp));
        if g.actor(id).is_some_and(|a| a.hp_mod < 0 && a.hp_mod == -1) {
            if let Some(a) = g.actor_mut(id) {
                a.hp_mod = 0;
                a.sp_mod = 0;
            }
        }
        if hp < 0 {
            let m = g.max_hp(id);
            if let Some(a) = g.actor_mut(id) {
                a.current_hp = m;
            }
        }
        if sp < 0 {
            let m = g.max_sp(id);
            if let Some(a) = g.actor_mut(id) {
                a.current_sp = m;
            }
        }
        if g.actor(id).is_some_and(|a| a.exp < 0) {
            let l = g.level(id);
            let e = g.exp_for_level(id, l);
            if let Some(a) = g.actor_mut(id) {
                a.exp = e;
            }
        }
        if g.actor(id).is_some_and(|a| a.equipped.len() < 5) {
            if let Some(a) = g.actor_mut(id) {
                a.equipped.resize(5, 0);
            }
        }
    }
    let n_vars = g.db.variables.len();
    if g.s.system.variables.len() < n_vars {
        g.s.system.variables.resize(n_vars, 0);
    }
    let n_sw = g.db.switches.len();
    if g.s.system.switches.len() < n_sw {
        g.s.system.switches.resize(n_sw, false);
    }
    g.setup_map(map_id, map, true);
    // Interpreters.
    let mut fg = Interp::new(true);
    fg.state = g.s.foreground_event_execstate.clone();
    g.foreground = fg;
    g.parallel_events = g
        .s
        .map_info
        .events
        .iter()
        .map(|e| {
            let st = &e.parallel_event_execstate;
            (!st.stack.is_empty() && !st.stack[0].commands.is_empty()).then(|| {
                let mut it = Interp::new(false);
                it.state = st.clone();
                it
            })
        })
        .collect();
    g.parallel_common = g
        .s
        .common_events
        .iter()
        .map(|c| {
            let mut it = Interp::new(false);
            it.state = c.parallel_event_execstate.clone();
            it
        })
        .collect();
    g.pending_message = None;
    g.message_active = false;
    g.battle = None;
    g.map_animation = None;
    let mut scene = MapScene::new();
    let m = g.s.system.current_music.clone();
    g.s.system.current_music = Default::default();
    g.play_bgm(m);
    scene.transition = Some(Transition::new(0, false));
    let _ = Frame::new;
    let _ = Src::Image;
    Ok(scene)
}

// ---- game over -----------------------------------------------------------------

pub struct GameOver {
    started: bool,
}
impl GameOver {
    pub fn new() -> Self {
        Self { started: false }
    }
}
impl Default for GameOver {
    fn default() -> Self {
        Self::new()
    }
}
impl Scene for GameOver {
    fn name(&self) -> &'static str {
        "gameover"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> Act {
        if !self.started {
            self.started = true;
            let m = g.system_bgm(SystemBgm::GameOver);
            g.play_bgm(m);
        }
        if g.input.triggered(Key::Decision) {
            g.music.push(MusicCmd::Fade(500));
            return Act::ToTitle;
        }
        Act::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        let name = g.text(&g.db.system.gameover_name);
        if let Some(img) = ctx.assets.try_image("GameOver", &name) {
            ctx.frame.image(&img, [0, 0, img.width() as i32, img.height() as i32], 0, 0, z(1, 0), 255);
        }
    }
}
