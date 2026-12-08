// SPDX-License-Identifier: MPL-2.0
//! Battle screens. RPG Maker 2000 runs turns: party command, one command per
//! actor, then all actions by agility. RPG Maker 2003 (unless the database
//! asks for the 2000 system) fills active-time gauges and acts as soon as a
//! battler's gauge is full.
use crate::app::{Act as SceneAct, Scene, Sys};
use crate::assets::{Assets, Image};
use crate::battle::{Act, B, Outcome, RESULT_ABORT, RESULT_DEFEAT, RESULT_ESCAPE, RESULT_VICTORY};
use crate::game::{Game, SystemBgm, SystemSe, elem};
use crate::gfx::{Src, Style, Window};
use crate::input::Key;
use crate::render::{Z_WINDOW, draw_animation, draw_pictures, draw_timers, z};
use crate::ui::{COLOR_CRITICAL, COLOR_DEFAULT, COLOR_DISABLED, COLOR_KNOCKOUT, COLOR_SYSTEM, Command, Ctx, Entry, Help, Selectable, draw_number};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

const ATB_FULL: i32 = 300_000;
const LINE_FRAMES: i32 = 32;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Start,
    PartyCommand,
    ActorCommand,
    SkillSelect,
    ItemSelect,
    TargetEnemy,
    TargetAlly,
    Execute,
    TurnEnd,
    Victory,
    Defeat,
    Escape,
    Finish,
}

#[derive(Clone, Copy, PartialEq)]
enum Pending {
    Attack,
    Skill(i32),
    Item(i32),
}

struct Popup {
    b: B,
    text: String,
    color: i32,
    frame: i32,
}

pub struct BattleScene {
    atb: bool,
    mode: Mode,
    party_cmd: Command,
    actor_cmd: Command,
    actor_cmd_ids: Vec<i32>,
    status: Selectable,
    help: Help,
    list: Selectable,
    list_ids: Vec<i32>,
    message: Window,
    lines: VecDeque<String>,
    shown: Vec<String>,
    line_timer: i32,
    actor_index: usize,
    chosen: Vec<(i32, Act)>,
    queue: VecDeque<(B, Act)>,
    ready: VecDeque<i32>,
    pending: Option<Pending>,
    target_index: i32,
    current: Option<(B, Outcome)>,
    anim: Option<(i32, Vec<B>, i32)>,
    popups: Vec<Popup>,
    wait: i32,
    end_timer: i32,
    monsters: HashMap<(String, i32), Rc<Image>>,
    status_dirty: bool,
    frame: i32,
    first_turn: bool,
    auto_battle: bool,
    redraw_message: bool,
    message_box: crate::message::MessageBox,
}

impl BattleScene {
    pub fn new(g: &mut Game, _assets: &Assets) -> Self {
        // Every 2003 battle layout (traditional, alternative, gauge) is active time.
        let atb = g.is2k3 && !g.db.system.easyrpg_use_rpg2k_battle_system;
        let items = vec![
            Entry::new(g.term(|t| &t.battle_fight, "Fight"), true),
            Entry::new(g.term(|t| &t.battle_auto, "Auto"), true),
            Entry::new(g.term(|t| &t.battle_escape, "Escape"), g.battle().args.escape_mode != 0 || !g.battle().args.from_event),
        ];
        let mut party_cmd = Command::new(items, 76, Some(4));
        party_cmd.sel.win.y = 160;
        party_cmd.sel.win.h = 80;
        party_cmd.sel.win.z = z(Z_WINDOW, 1);
        let mut actor_cmd = Command::new(Vec::new(), 76, Some(4));
        actor_cmd.sel.win.x = 244;
        actor_cmd.sel.win.y = 160;
        actor_cmd.sel.win.h = 80;
        actor_cmd.sel.win.z = z(Z_WINDOW, 1);
        actor_cmd.sel.win.visible = false;
        let mut status = Selectable::new(76, 160, 244 - 76 + 76, 80, 1);
        status.win.x = 0;
        status.win.w = 320;
        status.win.z = z(Z_WINDOW, 0);
        status.set_count(4);
        status.win.active = false;
        status.index = -1;
        let mut help = Help::new(0, 0, 320, 32);
        help.win.z = z(Z_WINDOW, 2);
        help.win.visible = false;
        let mut list = Selectable::new(0, 160, 320, 80, 2);
        list.win.z = z(Z_WINDOW, 2);
        list.win.visible = false;
        let mut message = Window::new(0, 160, 320, 80);
        message.z = z(Z_WINDOW, 3);
        message.visible = false;
        message.resize_contents(304, 64);
        let mut s = Self {
            atb,
            mode: Mode::Start,
            party_cmd,
            actor_cmd,
            actor_cmd_ids: Vec::new(),
            status,
            help,
            list,
            list_ids: Vec::new(),
            message,
            lines: VecDeque::new(),
            shown: Vec::new(),
            line_timer: 0,
            actor_index: 0,
            chosen: Vec::new(),
            queue: VecDeque::new(),
            ready: VecDeque::new(),
            pending: None,
            target_index: 0,
            current: None,
            anim: None,
            popups: Vec::new(),
            wait: 0,
            end_timer: 0,
            monsters: HashMap::new(),
            status_dirty: true,
            frame: 0,
            first_turn: true,
            auto_battle: false,
            redraw_message: true,
            message_box: crate::message::MessageBox::default(),
        };
        // Opening messages.
        if g.battle().args.first_strike {
            s.lines.push_back(g.term(|t| &t.special_combat, "Preemptive attack!"));
        }
        for i in 0..g.battle().enemies.len() {
            if !g.battle().enemies[i].hidden {
                let name = g.b_name(B::Enemy(i));
                s.lines.push_back(format!("{name}{}", g.term(|t| &t.encounter, " appeared!")));
            }
        }
        if s.atb {
            // Agility seeds the gauges; a preemptive strike fills the party's.
            let first = g.battle().args.first_strike;
            for a in g.party() {
                let agi = g.b_param(B::Actor(a), 3);
                let v = if first { ATB_FULL } else { agi * 1000 % (ATB_FULL / 2) };
                g.battle_mut().actor_atb.insert(a, v);
            }
            for i in 0..g.battle().enemies.len() {
                let agi = g.b_param(B::Enemy(i), 3);
                g.battle_mut().enemies[i].atb = if first { 0 } else { agi * 1000 % (ATB_FULL / 2) };
            }
        }
        s
    }

    fn show_lines(&mut self, lines: impl IntoIterator<Item = String>) {
        self.lines.extend(lines.into_iter().filter(|l| !l.trim().is_empty()));
    }
    fn messages_pending(&self) -> bool {
        !self.lines.is_empty() || self.line_timer > 0
    }
    /// Advances the battle message box; returns true while it is busy.
    fn update_messages(&mut self, g: &Game) -> bool {
        if self.line_timer > 0 {
            self.line_timer -= 1;
            if g.input.triggered(Key::Decision) && !self.atb {
                self.line_timer = self.line_timer.min(4);
            }
            return true;
        }
        if let Some(l) = self.lines.pop_front() {
            if self.shown.len() >= 4 {
                self.shown.clear();
            }
            self.shown.push(l);
            self.message.visible = true;
            self.line_timer = LINE_FRAMES;
            self.redraw_message = true;
            return true;
        }
        false
    }

    fn actor_commands(&mut self, g: &Game, actor: i32) {
        let mut items = Vec::new();
        let mut ids = Vec::new();
        let cmds = g.actor(actor).map(|a| a.battle_commands.clone()).unwrap_or_default();
        let db_cmds = &g.db.battlecommands.commands;
        if g.is2k3 && cmds.iter().any(|&c| c > 0) && !db_cmds.is_empty() {
            for &c in &cmds {
                if c <= 0 {
                    continue;
                }
                if let Some(bc) = elem(db_cmds, c) {
                    items.push(Entry::new(g.text(&bc.name), true));
                    ids.push(c);
                }
            }
        } else {
            items.push(Entry::new(g.term(|t| &t.command_attack, "Attack"), true));
            ids.push(-1);
            items.push(Entry::new(g.term(|t| &t.command_skill, "Skill"), true));
            ids.push(-2);
            items.push(Entry::new(g.term(|t| &t.command_defend, "Defend"), true));
            ids.push(-4);
            items.push(Entry::new(g.term(|t| &t.command_item, "Item"), true));
            ids.push(-5);
        }
        let mut cmd = Command::new(items, 76, Some(4));
        cmd.sel.win.x = 244;
        cmd.sel.win.y = 160;
        cmd.sel.win.h = 80;
        cmd.sel.win.z = z(Z_WINDOW, 1);
        self.actor_cmd = cmd;
        self.actor_cmd_ids = ids;
    }
    /// Command type for an actor command id (negative ids are the 2000 set).
    fn command_type(g: &Game, id: i32) -> i32 {
        match id {
            -1 => 0,
            -2 => 1,
            -4 => 3,
            -5 => 4,
            id => elem(&g.db.battlecommands.commands, id).map_or(0, |c| c.type_),
        }
    }

    fn living_enemies(g: &Game) -> Vec<usize> {
        (0..g.battle().enemies.len()).filter(|&i| g.b_exists(B::Enemy(i))).collect()
    }
    fn selectable_actors(&self, g: &Game) -> Vec<i32> {
        g.party().into_iter().filter(|&a| g.b_can_act(B::Actor(a)) && !g.actor(a).is_some_and(|s| s.auto_battle) && g.b_restriction(B::Actor(a)) == 0).collect()
    }
    fn auto_action(g: &mut Game, _actor: i32) -> Act {
        let enemies = Self::living_enemies(g);
        if enemies.is_empty() {
            return Act::Nothing;
        }
        let k = g.rng.range(0, enemies.len() as i32 - 1) as usize;
        Act::Attack(B::Enemy(enemies[k]))
    }
    fn restricted_action(g: &Game, b: B) -> Option<Act> {
        match g.b_restriction(b) {
            1 => Some(Act::Nothing),
            2 => Some(Act::Random(false)),
            3 => Some(Act::Random(true)),
            _ => None,
        }
    }

    fn begin_turn_2k(&mut self, g: &mut Game) {
        self.chosen.clear();
        self.actor_index = 0;
        for a in g.party() {
            g.battle_mut().actor_defending.retain(|&x| x != a);
        }
        for e in &mut g.battle_mut().enemies {
            e.defending = false;
        }
        self.mode = Mode::PartyCommand;
        self.party_cmd.sel.win.visible = true;
        self.party_cmd.sel.win.active = true;
    }
    fn next_actor_2k(&mut self, g: &mut Game) {
        let actors = self.selectable_actors(g);
        while self.actor_index < actors.len() && self.chosen.iter().any(|(a, _)| *a == actors[self.actor_index]) {
            self.actor_index += 1;
        }
        if self.actor_index >= actors.len() {
            self.start_execution_2k(g);
            return;
        }
        let a = actors[self.actor_index];
        g.battle_mut().current_actor = a;
        self.actor_commands(g, a);
        self.mode = Mode::ActorCommand;
        self.status.index = g.party().iter().position(|&x| x == a).map_or(-1, |p| p as i32);
        self.status_dirty = true;
    }
    fn start_execution_2k(&mut self, g: &mut Game) {
        let mut acts: Vec<(B, Act, i32)> = Vec::new();
        for a in g.party() {
            let b = B::Actor(a);
            if !g.b_exists(b) {
                continue;
            }
            let act = if let Some(r) = Self::restricted_action(g, b) {
                r
            } else if let Some((_, act)) = self.chosen.iter().find(|(x, _)| *x == a) {
                act.clone()
            } else {
                Self::auto_action(g, a)
            };
            let agi = g.b_param(b, 3);
            let r = g.rng.range(0, (agi / 4).max(1));
            acts.push((b, act, agi + r));
        }
        if !(self.first_turn && g.battle().args.first_strike) {
            for i in 0..g.battle().enemies.len() {
                let b = B::Enemy(i);
                if !g.b_exists(b) {
                    continue;
                }
                let act = g.choose_enemy_action(i);
                let agi = g.b_param(b, 3);
                let r = g.rng.range(0, (agi / 4).max(1));
                acts.push((b, act, agi + r));
            }
        }
        self.first_turn = false;
        acts.sort_by_key(|(_, _, p)| -p);
        self.queue = acts.into_iter().map(|(b, a, _)| (b, a)).collect();
        self.mode = Mode::Execute;
        self.party_cmd.sel.win.visible = false;
        self.actor_cmd.sel.win.visible = false;
        self.status.index = -1;
        g.battle_mut().turn += 1;
        g.reset_troop_pages();
    }

    fn execute_next(&mut self, g: &mut Game) {
        let Some((b, act)) = self.queue.pop_front() else {
            self.mode = Mode::TurnEnd;
            return;
        };
        if !g.b_exists(b) {
            return;
        }
        if let B::Actor(a) = b {
            g.battle_mut().current_actor = a;
        }
        let act = match Self::restricted_action(g, b) {
            Some(r) => r,
            None => act,
        };
        if act == Act::Nothing {
            return;
        }
        if let Act::Attack(B::Enemy(i)) | Act::DualAttack(B::Enemy(i)) = &act {
            g.battle_mut().target_enemy = Some(*i);
        }
        let o = g.execute_action(b, act);
        for s in &o.sounds {
            g.system_se(*s);
        }
        for (t, v, crit) in &o.damages {
            let (text, color) = if *v == -1 {
                (g.term(|t| &t.miss, "Miss"), COLOR_DEFAULT)
            } else if *v < -1 {
                ((-*v - 1).to_string(), 9)
            } else {
                (v.to_string(), if *crit { COLOR_CRITICAL } else { COLOR_DEFAULT })
            };
            self.popups.push(Popup { b: *t, text, color, frame: 0 });
        }
        for t in &o.flash_targets {
            if let B::Enemy(i) = t {
                g.battle_mut().enemies[*i].blink = 20;
            }
        }
        for t in &o.killed {
            if let B::Enemy(i) = t {
                g.battle_mut().enemies[*i].death_fade = 1;
            }
        }
        if let Some((id, targets)) = &o.animation
            && *id > 0
        {
            if let Some(a) = g.animation(*id).cloned() {
                for t in a.timings.iter().filter(|t| t.frame == 1) {
                    g.play_se(&t.se);
                }
            }
            self.anim = Some((*id, targets.clone(), 0));
        }
        if let B::Actor(a) = b {
            *g.battle_mut().actor_turns.entry(a).or_insert(0) += 1;
        } else if let B::Enemy(i) = b {
            g.battle_mut().enemy_turns[i] += 1;
        }
        self.show_lines(o.lines.clone());
        self.current = Some((b, o));
        self.status_dirty = true;
    }

    fn check_end(&mut self, g: &mut Game) -> bool {
        if let Some(r) = g.battle().result {
            self.finish(g, r);
            return true;
        }
        if g.all_enemies_gone() {
            self.mode = Mode::Victory;
            let lines = g.victory_rewards();
            self.shown.clear();
            self.show_lines(lines);
            let m = g.system_bgm(SystemBgm::Victory);
            g.play_bgm(m);
            return true;
        }
        if !g.party().iter().any(|&a| g.b_exists(B::Actor(a))) {
            self.mode = Mode::Defeat;
            self.shown.clear();
            self.show_lines([g.term(|t| &t.defeat, "You were defeated.")]);
            return true;
        }
        false
    }
    fn finish(&mut self, g: &mut Game, result: i32) {
        self.mode = Mode::Finish;
        g.battle_mut().result = Some(result);
        g.last_battle_result = Some(result);
        match result {
            RESULT_ESCAPE => g.s.inventory.escapes += 1,
            RESULT_DEFEAT => g.s.inventory.defeats += 1,
            _ => {}
        }
    }

    fn update_atb(&mut self, g: &mut Game) {
        let wait_mode = g.s.system.atb_mode == 1;
        if wait_mode && matches!(self.mode, Mode::SkillSelect | Mode::ItemSelect | Mode::TargetEnemy | Mode::TargetAlly) {
            return;
        }
        let all: Vec<B> = g.party_battlers().into_iter().chain(g.enemy_battlers()).collect();
        let avg = {
            let v: Vec<i32> = all.iter().filter(|&&b| g.b_exists(b)).map(|&b| g.b_param(b, 3)).collect();
            (v.iter().sum::<i32>() / v.len().max(1) as i32).max(1)
        };
        for b in all {
            if !g.b_can_act(b) {
                continue;
            }
            let agi = g.b_param(b, 3);
            let inc = ATB_FULL / 120 * agi / avg;
            match b {
                B::Actor(a) => {
                    let v = g.battle_mut().actor_atb.entry(a).or_insert(0);
                    if *v < ATB_FULL {
                        *v = (*v + inc).min(ATB_FULL);
                        if *v >= ATB_FULL && !self.ready.contains(&a) && !self.queue.iter().any(|(x, _)| *x == b) {
                            self.ready.push_back(a);
                        }
                    }
                }
                B::Enemy(i) => {
                    let e = &mut g.battle_mut().enemies[i];
                    if e.atb < ATB_FULL {
                        e.atb = (e.atb + inc).min(ATB_FULL);
                        if e.atb >= ATB_FULL {
                            let act = g.choose_enemy_action(i);
                            self.queue.push_back((b, act));
                        }
                    }
                }
            }
        }
        // Actors who cannot choose act automatically.
        let ready: Vec<i32> = self.ready.iter().copied().collect();
        for a in ready {
            let b = B::Actor(a);
            if let Some(r) = Self::restricted_action(g, b) {
                self.ready.retain(|&x| x != a);
                self.queue.push_back((b, r));
            } else if self.auto_battle || g.actor(a).is_some_and(|s| s.auto_battle) {
                self.ready.retain(|&x| x != a);
                let act = Self::auto_action(g, a);
                self.queue.push_back((b, act));
            }
        }
    }
    fn reset_gauge(g: &mut Game, b: B) {
        match b {
            B::Actor(a) => {
                g.battle_mut().actor_atb.insert(a, 0);
                g.battle_mut().actor_defending.retain(|&x| x != a);
            }
            B::Enemy(i) => {
                g.battle_mut().enemies[i].atb = 0;
                g.battle_mut().enemies[i].defending = false;
            }
        }
    }

    fn open_list(&mut self, g: &Game, actor: i32, skills: bool) {
        self.list_ids = if skills { g.actor(actor).map(|a| a.skills.iter().map(|&s| i32::from(s)).collect()).unwrap_or_default() } else { g.items().into_iter().map(|(i, _)| i).collect() };
        self.list.set_count(self.list_ids.len() as i32);
        self.list.index = 0;
        self.list.win.visible = true;
        self.list.win.active = true;
        self.list.dirty = true;
        self.help.win.visible = true;
        self.mode = if skills { Mode::SkillSelect } else { Mode::ItemSelect };
    }
    fn commit(&mut self, g: &mut Game, act: Act) {
        let a = g.battle().current_actor;
        if self.atb {
            self.ready.retain(|&x| x != a);
            if let Act::Defend = act {
                g.battle_mut().actor_defending.push(a);
            }
            self.queue.push_back((B::Actor(a), act));
            self.mode = Mode::Execute;
            self.actor_cmd.sel.win.visible = false;
        } else {
            self.chosen.push((a, act));
            self.actor_index += 1;
            self.next_actor_2k(g);
        }
        self.list.win.visible = false;
        self.help.win.visible = false;
        self.pending = None;
    }
    fn targets_for(g: &Game, actor: i32, scope: i32, index: i32, ally: bool) -> Vec<B> {
        match scope {
            1 => g.enemy_battlers().into_iter().filter(|&b| g.b_exists(b)).collect(),
            2 => vec![B::Actor(actor)],
            4 => g.party_battlers(),
            _ => {
                if ally {
                    g.party().get(index as usize).map(|&a| vec![B::Actor(a)]).unwrap_or_default()
                } else {
                    vec![B::Enemy(index.max(0) as usize)]
                }
            }
        }
    }
    fn choose_target(&mut self, g: &mut Game, ally: bool) {
        self.mode = if ally { Mode::TargetAlly } else { Mode::TargetEnemy };
        self.target_index = if ally { 0 } else { Self::living_enemies(g).first().copied().unwrap_or(0) as i32 };
        self.list.win.visible = false;
    }

    fn update_command_input(&mut self, g: &mut Game) {
        match self.mode {
            Mode::PartyCommand => {
                if self.party_cmd.sel.update(&g.input) {
                    g.system_se(SystemSe::Cursor);
                }
                if g.input.triggered(Key::Decision) {
                    match self.party_cmd.index() {
                        0 => {
                            g.system_se(SystemSe::Decision);
                            self.auto_battle = false;
                            self.party_cmd.sel.win.visible = false;
                            if self.atb {
                                self.mode = Mode::Execute;
                            } else {
                                self.next_actor_2k(g);
                            }
                        }
                        1 => {
                            g.system_se(SystemSe::Decision);
                            self.party_cmd.sel.win.visible = false;
                            if self.atb {
                                self.auto_battle = true;
                                self.mode = Mode::Execute;
                            } else {
                                self.chosen.clear();
                                for a in self.selectable_actors(g) {
                                    let act = Self::auto_action(g, a);
                                    self.chosen.push((a, act));
                                }
                                self.start_execution_2k(g);
                            }
                        }
                        _ => {
                            if !self.party_cmd.enabled() {
                                g.system_se(SystemSe::Buzzer);
                                return;
                            }
                            g.system_se(SystemSe::Escape);
                            let chance = if g.battle().args.first_strike && self.first_turn { 100 } else { g.escape_chance() };
                            g.battle_mut().escape_attempts += 1;
                            if g.rng.range(0, 99) < chance {
                                self.shown.clear();
                                self.show_lines([g.term(|t| &t.escape_success, "Escaped!")]);
                                self.mode = Mode::Escape;
                            } else {
                                self.shown.clear();
                                self.show_lines([g.term(|t| &t.escape_failure, "Couldn't escape!")]);
                                self.party_cmd.sel.win.visible = false;
                                if self.atb {
                                    self.mode = Mode::Execute;
                                } else {
                                    self.chosen.clear();
                                    self.start_execution_2k(g);
                                    // Actors lose their turn after a failed escape.
                                    self.queue.retain(|(b, _)| matches!(b, B::Enemy(_)));
                                }
                            }
                        }
                    }
                }
            }
            Mode::ActorCommand => {
                if self.actor_cmd.sel.update(&g.input) {
                    g.system_se(SystemSe::Cursor);
                }
                if g.input.triggered(Key::Cancel) {
                    g.system_se(SystemSe::Cancel);
                    if self.atb {
                        // Passes the turn to the next ready actor.
                        let a = g.battle().current_actor;
                        self.ready.retain(|&x| x != a);
                        self.ready.push_back(a);
                        self.mode = Mode::Execute;
                        self.actor_cmd.sel.win.visible = false;
                    } else if self.actor_index == 0 {
                        self.chosen.clear();
                        self.mode = Mode::PartyCommand;
                        self.party_cmd.sel.win.visible = true;
                        self.actor_cmd.sel.win.visible = false;
                    } else {
                        self.actor_index -= 1;
                        let actors = self.selectable_actors(g);
                        if let Some(&prev) = actors.get(self.actor_index) {
                            self.chosen.retain(|(a, _)| *a != prev);
                        }
                        self.next_actor_2k(g);
                    }
                    return;
                }
                if g.input.triggered(Key::Decision) {
                    let id = self.actor_cmd_ids.get(self.actor_cmd.index() as usize).copied().unwrap_or(-1);
                    let actor = g.battle().current_actor;
                    g.system_se(SystemSe::Decision);
                    if g.is2k3 {
                        g.battle_mut().last_command.insert(actor, id.max(0));
                    }
                    match Self::command_type(g, id) {
                        0 => {
                            self.pending = Some(Pending::Attack);
                            self.choose_target(g, false);
                        }
                        1 | 2 => self.open_list(g, actor, true),
                        3 => self.commit(g, Act::Defend),
                        4 => self.open_list(g, actor, false),
                        5 => {
                            let chance = g.escape_chance();
                            if g.rng.range(0, 99) < chance {
                                self.shown.clear();
                                self.show_lines([g.term(|t| &t.escape_success, "Escaped!")]);
                                self.mode = Mode::Escape;
                            } else {
                                self.show_lines([g.term(|t| &t.escape_failure, "Couldn't escape!")]);
                                self.commit(g, Act::Nothing);
                            }
                        }
                        6 => {
                            // Special command: a commonly used row change.
                            self.commit(g, Act::RowChange);
                        }
                        _ => self.commit(g, Act::Nothing),
                    }
                }
            }
            Mode::SkillSelect | Mode::ItemSelect => {
                if self.list.update(&g.input) {
                    g.system_se(SystemSe::Cursor);
                }
                if g.input.triggered(Key::Cancel) {
                    g.system_se(SystemSe::Cancel);
                    self.list.win.visible = false;
                    self.help.win.visible = false;
                    self.mode = Mode::ActorCommand;
                    return;
                }
                if g.input.triggered(Key::Decision) {
                    let actor = g.battle().current_actor;
                    let Some(&id) = self.list_ids.get(self.list.index as usize) else { return };
                    if self.mode == Mode::SkillSelect {
                        if !g.skill_usable(B::Actor(actor), id, true) {
                            g.system_se(SystemSe::Buzzer);
                            return;
                        }
                        g.system_se(SystemSe::Decision);
                        let scope = elem(&g.db.skills, id).map_or(0, |s| s.scope);
                        self.pending = Some(Pending::Skill(id));
                        match scope {
                            0 => self.choose_target(g, false),
                            3 => self.choose_target(g, true),
                            s => {
                                let t = Self::targets_for(g, actor, s, 0, false);
                                self.commit(g, Act::Skill(id, t));
                            }
                        }
                    } else {
                        let Some(it) = elem(&g.db.items, id).cloned() else { return };
                        let usable = it.occasion_battle || it.type_ == 6 || it.type_ == 9 || (1..=5).contains(&it.type_) && it.use_skill;
                        if !usable {
                            g.system_se(SystemSe::Buzzer);
                            return;
                        }
                        g.system_se(SystemSe::Decision);
                        self.pending = Some(Pending::Item(id));
                        let scope = if it.type_ == 9 || it.use_skill { elem(&g.db.skills, it.skill_id).map_or(3, |s| s.scope) } else if it.entire_party { 4 } else { 3 };
                        match scope {
                            0 => self.choose_target(g, false),
                            3 => self.choose_target(g, true),
                            s => {
                                let t = Self::targets_for(g, actor, s, 0, false);
                                self.commit(g, Act::Item(id, t));
                            }
                        }
                    }
                }
            }
            Mode::TargetEnemy | Mode::TargetAlly => {
                let ally = self.mode == Mode::TargetAlly;
                let n = if ally { g.party().len() as i32 } else { g.battle().enemies.len() as i32 };
                let step = |i: i32, d: i32| -> i32 { (i + d).rem_euclid(n.max(1)) };
                let mut moved = false;
                if g.input.repeated(Key::Right) || g.input.repeated(Key::Down) {
                    let mut i = step(self.target_index, 1);
                    for _ in 0..n {
                        if ally || g.b_exists(B::Enemy(i as usize)) {
                            break;
                        }
                        i = step(i, 1);
                    }
                    self.target_index = i;
                    moved = true;
                }
                if g.input.repeated(Key::Left) || g.input.repeated(Key::Up) {
                    let mut i = step(self.target_index, -1);
                    for _ in 0..n {
                        if ally || g.b_exists(B::Enemy(i as usize)) {
                            break;
                        }
                        i = step(i, -1);
                    }
                    self.target_index = i;
                    moved = true;
                }
                if moved {
                    g.system_se(SystemSe::Cursor);
                }
                if g.input.triggered(Key::Cancel) {
                    g.system_se(SystemSe::Cancel);
                    self.mode = match self.pending {
                        Some(Pending::Skill(_)) => Mode::SkillSelect,
                        Some(Pending::Item(_)) => Mode::ItemSelect,
                        _ => Mode::ActorCommand,
                    };
                    self.list.win.visible = matches!(self.mode, Mode::SkillSelect | Mode::ItemSelect);
                    return;
                }
                if g.input.triggered(Key::Decision) {
                    g.system_se(SystemSe::Decision);
                    let actor = g.battle().current_actor;
                    let t = Self::targets_for(g, actor, 0, self.target_index, ally);
                    let act = match self.pending {
                        Some(Pending::Skill(id)) => Act::Skill(id, t),
                        Some(Pending::Item(id)) => Act::Item(id, t),
                        _ => {
                            let dual = g.equipment_items(actor).iter().filter(|i| i.type_ == 1).count() > 1;
                            let target = t.first().copied().unwrap_or(B::Enemy(0));
                            if dual { Act::DualAttack(target) } else { Act::Attack(target) }
                        }
                    };
                    self.commit(g, act);
                }
            }
            _ => {}
        }
    }
}

impl BattleScene {
    fn update_effects(&mut self, g: &mut Game) {
        self.frame += 1;
        for p in &mut self.popups {
            p.frame += 1;
        }
        self.popups.retain(|p| p.frame < 40);
        if let Some((id, _, f)) = &mut self.anim {
            *f += 1;
            let frame = *f / 2;
            let id = *id;
            if let Some(a) = g.animation(id).cloned() {
                if *f % 2 == 0 {
                    for t in a.timings.iter().filter(|t| t.frame == frame + 1) {
                        g.play_se(&t.se);
                        if t.flash_scope == 2 {
                            g.flash_screen(t.flash_red, t.flash_green, t.flash_blue, t.flash_power, 4, false);
                        }
                        if t.screen_shake == 2 {
                            g.shake(3, 5, 6, false);
                        }
                    }
                }
                if frame >= a.frames.len() as i32 {
                    self.anim = None;
                }
            } else {
                self.anim = None;
            }
        }
        if let Some(bt) = g.battle.as_mut() {
            for e in &mut bt.enemies {
                if e.blink > 0 {
                    e.blink -= 1;
                }
                if e.death_fade > 0 && e.death_fade < 40 {
                    e.death_fade += 1;
                }
            }
            if let Some((id, targets, f, global)) = &mut bt.animation {
                *f += 1;
                let len = g.db.animations.iter().find(|a| a.id == *id).map_or(0, |a| a.frames.len() as i32);
                let _ = (targets, global);
                if *f / 2 >= len {
                    bt.animation = None;
                }
            }
        }
        g.update_screen();
        g.update_pictures(true);
        g.update_timers(true);
    }
}

impl Scene for BattleScene {
    fn name(&self) -> &'static str {
        "battle"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> SceneAct {
        g.frame = g.frame.wrapping_add(1);
        self.update_effects(g);
        // Battle events run before anything else and pause the battle.
        if g.battle().interp.running() || (!self.messages_pending() && self.anim.is_none() && matches!(self.mode, Mode::Execute | Mode::TurnEnd | Mode::PartyCommand | Mode::Start) && g.start_troop_page()) {
            self.event_message_update(g);
            if g.battle().interp.running() {
                g.run_battle_interpreter();
                self.status_dirty = true;
                if g.battle().ended() {
                    let r = g.battle().result.unwrap_or(RESULT_ABORT);
                    self.finish(g, r);
                }
                return SceneAct::None;
            }
        }
        self.event_message_update(g);
        if self.message_box.busy() {
            return SceneAct::None;
        }
        if self.update_messages(g) || self.anim.is_some() || !self.popups.is_empty() && self.mode == Mode::Execute && self.popups.iter().any(|p| p.frame < 20) {
            return SceneAct::None;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return SceneAct::None;
        }
        match self.mode {
            Mode::Start => {
                self.shown.clear();
                self.message.visible = false;
                if self.atb {
                    self.mode = Mode::PartyCommand;
                    self.party_cmd.sel.win.visible = true;
                    if g.battle().args.first_strike {
                        self.party_cmd.sel.win.visible = false;
                        self.mode = Mode::Execute;
                    }
                } else if g.battle().args.first_strike {
                    self.party_cmd.sel.win.visible = false;
                    self.next_actor_2k(g);
                } else {
                    self.begin_turn_2k(g);
                }
            }
            Mode::PartyCommand | Mode::ActorCommand | Mode::SkillSelect | Mode::ItemSelect | Mode::TargetEnemy | Mode::TargetAlly => {
                self.message.visible = false;
                self.update_command_input(g);
                if self.atb {
                    self.update_atb(g);
                }
            }
            Mode::Execute => {
                self.message.visible = !self.shown.is_empty();
                if let Some((b, _)) = self.current.take() {
                    if self.atb {
                        Self::reset_gauge(g, b);
                    }
                    if self.check_end(g) {
                        return SceneAct::None;
                    }
                    self.shown.clear();
                    self.wait = 8;
                    return SceneAct::None;
                }
                if self.check_end(g) {
                    return SceneAct::None;
                }
                if self.atb {
                    if let Some(next) = self.queue.front().cloned() {
                        let _ = next;
                        self.execute_next(g);
                        return SceneAct::None;
                    }
                    self.message.visible = false;
                    self.update_atb(g);
                    if let Some(&a) = self.ready.front() {
                        g.battle_mut().current_actor = a;
                        self.actor_commands(g, a);
                        self.actor_cmd.sel.win.visible = true;
                        self.mode = Mode::ActorCommand;
                        self.status.index = g.party().iter().position(|&x| x == a).map_or(-1, |p| p as i32);
                    }
                    // A whole round of gauges counts as one turn for events.
                    if self.frame % 120 == 0 {
                        g.battle_mut().turn += 1;
                        g.reset_troop_pages();
                        for b in g.party_battlers().into_iter().chain(g.enemy_battlers()) {
                            let lines = g.battler_turn_end(b);
                            self.show_lines(lines);
                        }
                    }
                } else {
                    self.execute_next(g);
                }
            }
            Mode::TurnEnd => {
                self.message.visible = false;
                for b in g.party_battlers().into_iter().chain(g.enemy_battlers()) {
                    let lines = g.battler_turn_end(b);
                    self.show_lines(lines);
                }
                if self.check_end(g) {
                    return SceneAct::None;
                }
                self.begin_turn_2k(g);
            }
            Mode::Victory => {
                self.finish(g, RESULT_VICTORY);
            }
            Mode::Escape => {
                self.finish(g, RESULT_ESCAPE);
            }
            Mode::Defeat => {
                self.finish(g, RESULT_DEFEAT);
            }
            Mode::Finish => {
                self.end_timer += 1;
                if self.end_timer < 2 {
                    return SceneAct::None;
                }
                let result = g.battle().result.unwrap_or(RESULT_ABORT);
                let args = g.battle().args.clone();
                g.clear_battle_states();
                g.battle = None;
                g.erase_pictures_on(false);
                g.restore_map_music = true;
                if result == RESULT_DEFEAT && (!args.from_event || args.defeat_mode == 0) {
                    return SceneAct::Replace(Box::new(crate::app::GameOver::new()));
                }
                if result == RESULT_ESCAPE && args.from_event && args.escape_mode == 1 {
                    // "End event processing" on escape.
                    g.foreground.clear();
                }
                return SceneAct::Pop;
            }
        }
        SceneAct::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        let Some(bt) = g.battle.as_ref() else { return };
        // Background.
        if let Some(bg) = bt.background.as_ref().filter(|b| !b.is_empty())
            && let Some(img) = ctx.assets.try_image("Backdrop", bg)
        {
            let h = if g.is2k3 { 240 } else { 160 };
            ctx.frame.draw(Src::Image(&img), [0, 0, img.width() as i32, img.height() as i32], [0, 0, 320, h.max(img.height() as i32).min(240)], z(1, 0), 255, None);
        }
        // Enemies.
        for (i, e) in bt.enemies.iter().enumerate() {
            if e.hidden || e.escaped || e.death_fade >= 40 {
                continue;
            }
            let Some(d) = elem(&g.db.enemies, e.id) else { continue };
            let name = g.text(&d.battler_name);
            let key = (name.clone(), d.battler_hue);
            let img = match self.monsters.get(&key) {
                Some(i) => Some(i.clone()),
                None => ctx.assets.try_image("Monster", &name).map(|img| {
                    let img = if d.battler_hue != 0 {
                        let mut s = img.surface.clone();
                        crysirror_image::integer_color::rotate_hue_degrees(&mut s, d.battler_hue);
                        crate::assets::Image::new(ctx.assets.client, s).unwrap_or(img)
                    } else {
                        img
                    };
                    self.monsters.insert(key.clone(), img.clone());
                    img
                }),
            };
            let Some(img) = img else { continue };
            let (w, h) = (img.width() as i32, img.height() as i32);
            let mut op = if d.transparent { 160 } else { 255 };
            if e.death_fade > 0 {
                op = (op * (40 - e.death_fade) / 40).max(0);
            }
            if e.blink > 0 && (e.blink / 3) % 2 == 0 {
                op = 0;
            }
            let selected = self.mode == Mode::TargetEnemy && self.target_index == i as i32 && (self.frame / 8) % 2 == 0;
            let style = selected.then(|| Style { flash: Some([31, 31, 31, 12]), ..Style::plain() });
            ctx.frame.draw(Src::Image(&img), [0, 0, w, h], [e.x - w / 2, e.y - h / 2, w, h], z(10, e.y), op.clamp(0, 255) as u8, style.as_ref());
        }
        // 2003 side-view actors.
        if g.is2k3 {
            for (k, a) in g.party().into_iter().enumerate() {
                self.draw_actor(ctx, g, a, k);
            }
        }
        // Animation.
        if let Some((id, targets, f)) = &self.anim {
            for t in targets {
                let pos = self.battler_pos(g, *t);
                draw_animation(ctx.frame, g, ctx.assets, *id, f / 2, pos, false);
            }
            if targets.is_empty() {
                draw_animation(ctx.frame, g, ctx.assets, *id, f / 2, (160, 80), true);
            }
        }
        if let Some((id, targets, f, global)) = &bt.animation {
            if *global || targets.is_empty() {
                draw_animation(ctx.frame, g, ctx.assets, *id, f / 2, (160, 80), true);
            } else {
                for t in targets {
                    let pos = self.battler_pos(g, *t);
                    draw_animation(ctx.frame, g, ctx.assets, *id, f / 2, pos, false);
                }
            }
        }
        draw_pictures(ctx.frame, g, ctx.assets, true);
        // Damage numbers.
        for p in &self.popups {
            let (x, y) = self.battler_pos(g, p.b);
            let dy = if p.frame < 10 { -p.frame } else { -10 };
            let mut c = crate::gfx::Canvas::new(60, 16);
            let mut t = ctx.text();
            t.draw(&mut c, 0, 0, &p.text, p.color);
            let w = crate::gfx::text_width(&p.text);
            drop(t);
            ctx.frame.draw(Src::Canvas(&c), [0, 0, 60, 16], [x - w / 2, y - 24 + dy, 60, 16], z(Z_WINDOW - 5, 0), 255, None);
        }
        draw_timers(ctx.frame, g, ctx.system.as_ref(), true);
        // Windows.
        self.draw_status(ctx, g);
        if self.party_cmd.sel.win.visible {
            self.party_cmd.draw(ctx);
        }
        if self.actor_cmd.sel.win.visible && matches!(self.mode, Mode::ActorCommand) {
            self.actor_cmd.draw(ctx);
        }
        if self.list.win.visible {
            self.draw_list(ctx, g);
            self.help.draw(ctx);
        }
        if self.message.visible && !self.shown.is_empty() {
            if self.redraw_message {
                self.message.contents.clear();
                let mut t = ctx.text();
                for (k, l) in self.shown.iter().enumerate() {
                    t.draw(&mut self.message.contents, 0, 2 + k as i32 * 16, l, COLOR_DEFAULT);
                }
                self.redraw_message = !t.complete;
            }
            ctx.draw_window(&mut self.message);
        }
        self.message_box.draw(ctx, g);
    }
}

impl BattleScene {
    fn battler_pos(&self, g: &Game, b: B) -> (i32, i32) {
        match b {
            B::Enemy(i) => g.battle.as_ref().and_then(|bt| bt.enemies.get(i)).map_or((160, 80), |e| (e.x, e.y)),
            B::Actor(a) => {
                if g.is2k3 {
                    let k = g.party().iter().position(|&x| x == a).unwrap_or(0);
                    let d = g.db_actor(a);
                    let (x, y) = d.map_or((240, 80), |d| (d.battle_x, d.battle_y));
                    if g.db.battlecommands.placement == 0 || (x == 0 && y == 0) { (240 + k as i32 * 8, 80 + k as i32 * 24) } else { (x, y) }
                } else {
                    let k = g.party().iter().position(|&x| x == a).unwrap_or(0) as i32;
                    (40 + k * 80, 200)
                }
            }
        }
    }
    fn draw_actor(&self, ctx: &mut Ctx<'_>, g: &Game, a: i32, _k: usize) {
        let (x, y) = self.battler_pos(g, B::Actor(a));
        let dead = g.is_dead(a);
        let anim_id = g.actor(a).map(|s| s.battler_animation).filter(|&v| v > 0).or_else(|| g.db_actor(a).map(|d| d.battler_animation)).unwrap_or(0);
        let pose = if dead {
            5
        } else if g.battle().actor_defending.contains(&a) {
            8
        } else if g.b_states(B::Actor(a)).iter().any(|&s| s != 1) {
            7
        } else {
            1
        };
        let frame = [0, 1, 2, 1][((self.frame / 10) % 4) as usize];
        if let Some(anim) = elem(&g.db.battleranimations, anim_id)
            && let Some(p) = elem(&anim.poses, pose).or_else(|| anim.poses.first())
        {
            let name = g.text(&p.battler_name);
            if p.animation_type == 0
                && let Some(img) = ctx.assets.try_image("BattleCharSet", &name)
            {
                ctx.frame.draw(Src::Image(&img), [frame * 48, p.battler_index * 48, 48, 48], [x - 24, y - 24, 48, 48], z(20, y), 255, None);
                return;
            }
        }
        // Fallback: the map sprite facing left.
        if let Some(s) = g.actor(a)
            && let Some(img) = ctx.assets.try_image("CharSet", &g.text(&s.sprite_name))
        {
            let idx = s.sprite_id.clamp(0, 7);
            let src = [(idx % 4) * 72 + frame * 24, (idx / 4) * 128 + 3 * 32, 24, 32];
            let op = if dead { 96 } else { 255 };
            ctx.frame.draw(Src::Image(&img), src, [x - 12, y - 16, 24, 32], z(20, y), op, None);
        }
    }
    fn draw_status(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        let party = g.party();
        let (x, w) = if self.party_cmd.sel.win.visible { (76, 244) } else if self.actor_cmd.sel.win.visible { (0, 244) } else { (0, 320) };
        if self.status.win.x != x || self.status.win.w != w {
            self.status.win = Window::new(x, 160, w, 80);
            self.status.win.z = z(Z_WINDOW, 0);
            self.status.set_count(party.len() as i32);
            self.status_dirty = true;
        }
        self.status.win.resize_contents(w - 16, 64);
        self.status.count = party.len() as i32;
        let mut t = ctx.text();
        let c = &mut self.status.win.contents;
        c.clear();
        for (k, &a) in party.iter().enumerate() {
            let y = k as i32 * 16 + 2;
            let name_color = if g.is_dead(a) { COLOR_KNOCKOUT } else { COLOR_DEFAULT };
            t.draw(c, 4, y, &g.actor_name(a), name_color);
            let state = g.display_state(a).map(|s| (g.text(&s.name), s.color));
            if let Some((sn, sc)) = state {
                t.draw(c, 84, y, &sn, sc);
            }
            let hp = g.hp(a);
            let hp_color = if hp == 0 { COLOR_KNOCKOUT } else if hp <= g.max_hp(a) / 4 { COLOR_CRITICAL } else { COLOR_DEFAULT };
            let right = w - 16;
            draw_number(&mut t, c, right - 60, y, hp, hp_color);
            t.draw(c, right - 58, y, "/", COLOR_SYSTEM);
            draw_number(&mut t, c, right - 30, y, g.max_hp(a), COLOR_DEFAULT);
            draw_number(&mut t, c, right, y, g.sp(a), COLOR_DEFAULT);
            if self.atb {
                let v = g.battle().actor_atb.get(&a).copied().unwrap_or(0);
                let gw = 24 * v / ATB_FULL;
                let color = if v >= ATB_FULL { system_color(t.system, 14) } else { [128, 160, 255, 255] };
                c.fill([right - 120, y + 12, gw, 2], color);
            }
        }
        drop(t);
        let _ = COLOR_DISABLED;
        if matches!(self.mode, Mode::ActorCommand) || self.mode == Mode::TargetAlly {
            let i = if self.mode == Mode::TargetAlly { self.target_index } else { self.status.index };
            self.status.win.cursor = if i >= 0 { [0, i * 16, w - 16, 16] } else { [0; 4] };
            self.status.win.active = true;
        } else {
            self.status.win.cursor = [0; 4];
            self.status.win.active = false;
        }
        self.status.win.update();
        ctx.draw_window(&mut self.status.win);
    }
    fn draw_list(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        let actor = g.battle().current_actor;
        let skills = self.mode == Mode::SkillSelect || matches!(self.pending, Some(Pending::Skill(_))) && self.mode != Mode::ItemSelect;
        if let Some(&id) = self.list_ids.get(self.list.index as usize) {
            let d = if skills { elem(&g.db.skills, id).map(|s| g.text(&s.description)) } else { elem(&g.db.items, id).map(|i| g.text(&i.description)) };
            self.help.set(&d.unwrap_or_default(), 0);
        }
        if self.list.dirty {
            self.list.win.contents.clear();
            let mut t = ctx.text();
            for (k, &id) in self.list_ids.iter().enumerate() {
                let r = self.list.item_rect(k as i32);
                if skills {
                    let Some(sk) = elem(&g.db.skills, id) else { continue };
                    let ok = g.skill_usable(B::Actor(actor), id, true);
                    let color = if ok { COLOR_DEFAULT } else { COLOR_DISABLED };
                    t.draw(&mut self.list.win.contents, r[0] + 4, r[1] + 2, &g.text(&sk.name), color);
                    t.draw(&mut self.list.win.contents, r[0] + r[2] - 28, r[1] + 2, &format!("-{:>3}", g.skill_cost(B::Actor(actor), sk)), color);
                } else {
                    let Some(it) = elem(&g.db.items, id) else { continue };
                    let ok = it.occasion_battle || it.type_ == 6 || it.type_ == 9;
                    let color = if ok { COLOR_DEFAULT } else { COLOR_DISABLED };
                    t.draw(&mut self.list.win.contents, r[0] + 4, r[1] + 2, &g.text(&it.name), color);
                    t.draw(&mut self.list.win.contents, r[0] + r[2] - 28, r[1] + 2, &format!(":{:>2}", g.item_count(id)), color);
                }
            }
            self.list.dirty = !t.complete;
        }
        self.list.draw(ctx);
    }
    fn event_message_update(&mut self, g: &mut Game) {
        self.message_box.update(g);
    }
}

fn system_color(sys: Option<&Image>, index: i32) -> [u8; 4] {
    match sys {
        Some(s) => {
            let p = s.pixel((index % 10 * 16 + 8) as u32, (48 + index / 10 * 16 + 8) as u32);
            [p[0], p[1], p[2], 255]
        }
        None => [255, 255, 0, 255],
    }
}
