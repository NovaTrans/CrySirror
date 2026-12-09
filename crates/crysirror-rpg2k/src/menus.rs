// SPDX-License-Identifier: MPL-2.0
//! Main menu and its sub-screens, shop and name entry.
use crate::app::{Act, FileScene, Scene, Sys};
use crate::game::{Game, SystemSe, elem};
use crate::gfx::{Window, text_width};
use crate::input::Key;
use crate::render::{Z_WINDOW, z};
use crate::ui::{COLOR_CRITICAL, COLOR_DEFAULT, COLOR_DISABLED, COLOR_KNOCKOUT, COLOR_SYSTEM, Command, Ctx, Entry, Help, Selectable, draw_face, draw_number};

fn wz(sub: i32) -> i32 {
    z(Z_WINDOW, sub)
}

/// Party status rows (menu, skill/item targets).
pub struct PartyStatus {
    pub sel: Selectable,
    pub dirty: bool,
}
impl PartyStatus {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        let mut sel = Selectable::new(x, y, w, h, 1);
        sel.row_h = 58;
        sel.win.z = wz(1);
        sel.set_count(4);
        Self { sel, dirty: true }
    }
    pub fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        let party = g.party();
        if self.sel.count != party.len() as i32 {
            self.sel.set_count(party.len() as i32);
            self.dirty = true;
        }
        if self.dirty {
            self.sel.win.contents.clear();
            for (k, &a) in party.iter().enumerate() {
                let y = k as i32 * 58 + 2;
                let face = g.actor(a).map(|s| (g.text(&s.face_name), s.face_id));
                if let Some((name, id)) = face {
                    let img = ctx.assets.try_image("FaceSet", &name);
                    draw_face(&mut self.sel.win.contents, img.as_deref(), id, 0, y + 3, false);
                }
                let mut t = ctx.text();
                draw_actor_status(&mut t, &mut self.sel.win.contents, g, a, 56, y, true);
                self.dirty = !t.complete;
            }
        }
        // Rows are 58 pixels; the cursor covers the whole row.
        self.sel.draw(ctx);
        if self.sel.index >= 0 && self.sel.count > 0 {
            let r = self.sel.item_rect(self.sel.index);
            self.sel.win.cursor = [r[0], r[1], r[2], 58];
        }
    }
}

/// Name, title, level, condition, HP, SP and (optionally) EXP block.
pub fn draw_actor_status(t: &mut crate::gfx::Text<'_>, c: &mut crate::gfx::Canvas, g: &Game, a: i32, x: i32, y: i32, exp: bool) {
    t.draw(c, x, y, &g.actor_name(a), COLOR_DEFAULT);
    t.draw(c, x + 80, y, &g.actor_title(a), COLOR_DEFAULT);
    t.draw(c, x, y + 16, &g.term(|t| &t.lvl_short, "L"), COLOR_SYSTEM);
    draw_number(t, c, x + 24, y + 16, g.level(a), COLOR_DEFAULT);
    let (state, color) = match g.display_state(a) {
        Some(st) => (g.text(&st.name), st.color),
        None => (g.term(|t| &t.normal_status, "Normal"), COLOR_DEFAULT),
    };
    t.draw(c, x + 32, y + 16, &state, color);
    t.draw(c, x + 80, y + 16, &g.term(|t| &t.hp_short, "HP"), COLOR_SYSTEM);
    let hp = g.hp(a);
    let mhp = g.max_hp(a);
    let hp_color = if hp == 0 { COLOR_KNOCKOUT } else if hp <= mhp / 4 { COLOR_CRITICAL } else { COLOR_DEFAULT };
    draw_number(t, c, x + 122, y + 16, hp, hp_color);
    t.draw(c, x + 122, y + 16, "/", COLOR_DEFAULT);
    draw_number(t, c, x + 152, y + 16, mhp, COLOR_DEFAULT);
    if exp {
        t.draw(c, x, y + 32, &g.term(|t| &t.exp_short, "E"), COLOR_SYSTEM);
        let next = g.next_exp(a);
        let s = if next < 0 { "-------/-------".to_owned() } else { format!("{:>7}/{:>7}", g.exp(a), next) };
        t.draw(c, x + 12, y + 32, &s, COLOR_DEFAULT);
    }
    t.draw(c, x + 80, y + 32, &g.term(|t| &t.sp_short, "MP"), COLOR_SYSTEM);
    draw_number(t, c, x + 122, y + 32, g.sp(a), COLOR_DEFAULT);
    t.draw(c, x + 122, y + 32, "/", COLOR_DEFAULT);
    draw_number(t, c, x + 152, y + 32, g.max_sp(a), COLOR_DEFAULT);
}

fn gold_window(ctx: &mut Ctx<'_>, w: &mut Help, g: &Game) {
    w.set(&format!("{}{}", g.gold(), g.term(|t| &t.gold, "G")), 2);
    w.draw(ctx);
}

// ---- main menu -------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum MenuCmd {
    Item,
    Skill,
    Equip,
    Save,
    Status,
    Row,
    Order,
    Wait,
    Quit,
}
pub struct Menu {
    cmds: Vec<MenuCmd>,
    cmd: Command,
    gold: Help,
    status: PartyStatus,
    choosing_actor: Option<MenuCmd>,
}
impl Menu {
    pub fn new(g: &Game) -> Self {
        let mut cmds = Vec::new();
        if g.is2k3 {
            for &c in &g.db.system.menu_commands {
                cmds.push(match c {
                    1 => MenuCmd::Item,
                    2 => MenuCmd::Skill,
                    3 => MenuCmd::Equip,
                    4 => MenuCmd::Save,
                    5 => MenuCmd::Status,
                    6 => MenuCmd::Row,
                    7 => MenuCmd::Order,
                    8 => MenuCmd::Wait,
                    _ => continue,
                });
            }
        } else {
            cmds = vec![MenuCmd::Item, MenuCmd::Skill, MenuCmd::Equip, MenuCmd::Save];
        }
        cmds.push(MenuCmd::Quit);
        let items: Vec<Entry> = cmds
            .iter()
            .map(|c| {
                let t = match c {
                    MenuCmd::Item => g.term(|t| &t.command_item, "Item"),
                    MenuCmd::Skill => g.term(|t| &t.command_skill, "Skill"),
                    MenuCmd::Equip => g.term(|t| &t.menu_equipment, "Equipment"),
                    MenuCmd::Save => g.term(|t| &t.menu_save, "Save"),
                    MenuCmd::Status => g.term(|t| &t.status, "Status"),
                    MenuCmd::Row => g.term(|t| &t.row, "Row"),
                    MenuCmd::Order => g.term(|t| &t.order, "Order"),
                    MenuCmd::Wait => {
                        if g.s.system.atb_mode == 1 {
                            g.term(|t| &t.wait_on, "Wait ON")
                        } else {
                            g.term(|t| &t.wait_off, "Wait OFF")
                        }
                    }
                    MenuCmd::Quit => g.term(|t| &t.menu_quit, "Quit"),
                };
                let enabled = match c {
                    MenuCmd::Save => g.s.system.save_allowed,
                    MenuCmd::Order => g.party().len() > 1,
                    _ => true,
                };
                Entry::new(t, enabled)
            })
            .collect();
        let mut cmd = Command::new(items, 88, None);
        cmd.sel.win.z = wz(0);
        let mut gold = Help::new(0, 208, 88, 32);
        gold.win.z = wz(0);
        let mut status = PartyStatus::new(88, 0, 232, 240);
        status.sel.win.active = false;
        status.sel.index = -1;
        Self { cmds, cmd, gold, status, choosing_actor: None }
    }
}
impl Scene for Menu {
    fn name(&self) -> &'static str {
        "menu"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> Act {
        if let Some(which) = self.choosing_actor {
            if self.status.sel.update(&g.input) {
                g.system_se(SystemSe::Cursor);
            }
            if g.input.triggered(Key::Cancel) {
                g.system_se(SystemSe::Cancel);
                self.choosing_actor = None;
                self.status.sel.index = -1;
                self.status.sel.win.active = false;
                self.cmd.sel.win.active = true;
                return Act::None;
            }
            if g.input.triggered(Key::Decision) {
                let party = g.party();
                let Some(&actor) = party.get(self.status.sel.index as usize) else { return Act::None };
                match which {
                    MenuCmd::Skill => {
                        g.system_se(SystemSe::Decision);
                        return Act::Push(Box::new(SkillScene::new(g, actor)));
                    }
                    MenuCmd::Equip => {
                        g.system_se(SystemSe::Decision);
                        return Act::Push(Box::new(EquipScene::new(g, actor)));
                    }
                    MenuCmd::Status => {
                        g.system_se(SystemSe::Decision);
                        return Act::Push(Box::new(StatusScene::new(actor)));
                    }
                    MenuCmd::Row => {
                        g.system_se(SystemSe::Decision);
                        if let Some(a) = g.actor_mut(actor) {
                            a.row = 1 - a.row.clamp(0, 1);
                        }
                        self.status.dirty = true;
                    }
                    MenuCmd::Order => {
                        g.system_se(SystemSe::Decision);
                        // Moves the chosen actor to the front.
                        let p = &mut g.s.inventory.party;
                        let i = self.status.sel.index as usize;
                        if i < p.len() {
                            let a = p.remove(i);
                            p.insert(0, a);
                        }
                        g.refresh_player_graphic();
                        self.status.dirty = true;
                    }
                    _ => {}
                }
            }
            return Act::None;
        }
        if self.cmd.sel.update(&g.input) {
            g.system_se(SystemSe::Cursor);
        }
        if g.input.triggered(Key::Cancel) {
            g.system_se(SystemSe::Cancel);
            return Act::Pop;
        }
        if g.input.triggered(Key::Decision) {
            let c = self.cmds[self.cmd.index() as usize];
            if !self.cmd.enabled() {
                g.system_se(SystemSe::Buzzer);
                return Act::None;
            }
            match c {
                MenuCmd::Item => {
                    g.system_se(SystemSe::Decision);
                    return Act::Push(Box::new(ItemScene::new(g)));
                }
                MenuCmd::Save => {
                    g.system_se(SystemSe::Decision);
                    return Act::Push(Box::new(FileScene::new(g, _sys.assets, true)));
                }
                MenuCmd::Quit => {
                    g.system_se(SystemSe::Decision);
                    return Act::Push(Box::new(EndScene::new(g)));
                }
                MenuCmd::Wait => {
                    g.system_se(SystemSe::Decision);
                    g.s.system.atb_mode = 1 - g.s.system.atb_mode.clamp(0, 1);
                    let t = if g.s.system.atb_mode == 1 { g.term(|t| &t.wait_on, "Wait ON") } else { g.term(|t| &t.wait_off, "Wait OFF") };
                    let i = self.cmd.index() as usize;
                    self.cmd.items[i].text = t;
                    self.cmd.sel.dirty = true;
                }
                other => {
                    if g.party().is_empty() {
                        g.system_se(SystemSe::Buzzer);
                        return Act::None;
                    }
                    g.system_se(SystemSe::Decision);
                    self.choosing_actor = Some(other);
                    self.cmd.sel.win.active = false;
                    self.status.sel.win.active = true;
                    self.status.sel.index = 0;
                }
            }
        }
        Act::None
    }
    fn resumed(&mut self, g: &mut Game) {
        self.status.dirty = true;
        let _ = g;
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        self.cmd.draw(ctx);
        gold_window(ctx, &mut self.gold, g);
        self.status.draw(ctx, g);
    }
}

// ---- actor target ----------------------------------------------------------------

/// Applies an item or skill to party members from the field.
fn use_on_actor(g: &mut Game, user: Option<i32>, item: Option<i32>, skill: Option<i32>, target: i32) -> bool {
    use crate::battle::B;
    // Field use runs through the shared action resolution without a battle.
    if let Some(id) = item {
        let Some(it) = elem(&g.db.items, id).cloned() else { return false };
        match it.type_ {
            6 => {
                let dead = g.is_dead(target);
                if it.ko_only && !dead {
                    return false;
                }
                let mut changed = false;
                for (si, &on) in it.state_set.iter().enumerate() {
                    if on && g.has_state(target, si as i32 + 1) {
                        g.remove_state(target, si as i32 + 1);
                        changed = true;
                    }
                }
                if g.is_dead(target) {
                    return changed;
                }
                let hp = g.max_hp(target) * it.recover_hp_rate / 100 + it.recover_hp;
                let sp = g.max_sp(target) * it.recover_sp_rate / 100 + it.recover_sp;
                if hp > 0 && g.hp(target) < g.max_hp(target) {
                    let v = g.hp(target);
                    g.set_hp(target, v + hp);
                    changed = true;
                }
                if sp > 0 && g.sp(target) < g.max_sp(target) {
                    let v = g.sp(target);
                    g.set_sp(target, v + sp);
                    changed = true;
                }
                changed
            }
            7 => g.learn_skill(target, it.skill_id),
            8 => {
                if let Some(s) = g.actor_mut(target) {
                    s.hp_mod += it.max_hp_points;
                    s.sp_mod += it.max_sp_points;
                    s.attack_mod += it.atk_points2;
                    s.defense_mod += it.def_points2;
                    s.spirit_mod += it.spi_points2;
                    s.agility_mod += it.agi_points2;
                }
                true
            }
            _ => false,
        }
    } else if let Some(sid) = skill {
        let Some(sk) = elem(&g.db.skills, sid).cloned() else { return false };
        let src = user.map(B::Actor).unwrap_or(B::Actor(target));
        let mut effect = sk.power + sk.physical_rate * g.base_param(user.unwrap_or(target), 0) / 20 + sk.magical_rate * g.base_param(user.unwrap_or(target), 2) / 40;
        effect = effect.max(0);
        let _ = src;
        let mut changed = false;
        for (si, &on) in sk.state_effects.iter().enumerate() {
            let s = si as i32 + 1;
            if on && g.has_state(target, s) && !sk.reverse_state_effect {
                g.remove_state(target, s);
                changed = true;
            }
        }
        if g.is_dead(target) {
            return changed;
        }
        if sk.affect_hp && effect > 0 {
            let v = g.hp(target);
            g.set_hp(target, v + effect);
            changed = true;
        }
        if sk.affect_sp && effect > 0 {
            let v = g.sp(target);
            g.set_sp(target, v + effect);
            changed = true;
        }
        changed
    } else {
        false
    }
}

pub struct TargetScene {
    item: Option<i32>,
    skill: Option<i32>,
    user: Option<i32>,
    all: bool,
    status: PartyStatus,
    help: Help,
}
impl TargetScene {
    fn new(g: &Game, item: Option<i32>, skill: Option<i32>, user: Option<i32>, all: bool) -> Self {
        let mut status = PartyStatus::new(136, 0, 184, 240);
        status.sel.row_h = 58;
        status.sel.index = 0;
        let mut help = Help::new(0, 0, 136, 64);
        help.win.z = wz(2);
        let name = item.and_then(|i| elem(&g.db.items, i)).map(|i| g.text(&i.name)).or_else(|| skill.and_then(|s| elem(&g.db.skills, s)).map(|s| g.text(&s.name))).unwrap_or_default();
        help.set(&name, 0);
        Self { item, skill, user, all, status, help }
    }
}
impl Scene for TargetScene {
    fn name(&self) -> &'static str {
        "target"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> Act {
        if !self.all && self.status.sel.update(&g.input) {
            g.system_se(SystemSe::Cursor);
        }
        if g.input.triggered(Key::Cancel) {
            g.system_se(SystemSe::Cancel);
            return Act::Pop;
        }
        if g.input.triggered(Key::Decision) {
            if let Some(i) = self.item
                && g.item_count(i) == 0
            {
                g.system_se(SystemSe::Buzzer);
                return Act::None;
            }
            if let (Some(s), Some(u)) = (self.skill, self.user) {
                let Some(sk) = elem(&g.db.skills, s).cloned() else { return Act::Pop };
                if g.skill_cost(crate::battle::B::Actor(u), &sk) > g.sp(u) {
                    g.system_se(SystemSe::Buzzer);
                    return Act::None;
                }
            }
            let party = g.party();
            let targets: Vec<i32> = if self.all { party.clone() } else { party.get(self.status.sel.index as usize).copied().into_iter().collect() };
            let mut used = false;
            for t in targets {
                used |= use_on_actor(g, self.user, self.item, self.skill, t);
            }
            if used {
                if let Some(i) = self.item {
                    g.system_se(SystemSe::UseItem);
                    g.consume_item(i);
                }
                if let (Some(s), Some(u)) = (self.skill, self.user) {
                    let sk = elem(&g.db.skills, s).cloned().unwrap();
                    let cost = g.skill_cost(crate::battle::B::Actor(u), &sk);
                    let v = g.sp(u);
                    g.set_sp(u, v - cost);
                    g.play_se(&sk.sound_effect);
                }
                self.status.dirty = true;
            } else {
                g.system_se(SystemSe::Buzzer);
            }
        }
        Act::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        self.help.draw(ctx);
        if self.all {
            self.status.sel.win.cursor = [0, 0, 168, (g.party().len() as i32 * 58).max(16)];
        }
        self.status.draw(ctx, g);
    }
}

// ---- items ----------------------------------------------------------------------

pub struct ItemScene {
    list: Selectable,
    help: Help,
    items: Vec<(i32, i32)>,
}
impl ItemScene {
    pub fn new(g: &Game) -> Self {
        let mut list = Selectable::new(0, 32, 320, 208, 2);
        list.win.z = wz(0);
        let mut help = Help::new(0, 0, 320, 32);
        help.win.z = wz(0);
        let mut s = Self { list, help, items: Vec::new() };
        s.refresh(g);
        s
    }
    fn refresh(&mut self, g: &Game) {
        self.items = g.items();
        self.list.set_count(self.items.len() as i32);
    }
    fn usable(g: &Game, id: i32) -> bool {
        elem(&g.db.items, id).is_some_and(|i| match i.type_ {
            6 | 7 | 8 => !g.party().is_empty(),
            9 => elem(&g.db.skills, i.skill_id).is_some_and(|s| s.type_ != 0 || s.scope >= 2),
            10 => i.occasion_field2,
            _ => false,
        })
    }
}
impl Scene for ItemScene {
    fn name(&self) -> &'static str {
        "item"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> Act {
        if self.list.update(&g.input) {
            g.system_se(SystemSe::Cursor);
        }
        if g.input.triggered(Key::Cancel) {
            g.system_se(SystemSe::Cancel);
            return Act::Pop;
        }
        if g.input.triggered(Key::Decision) {
            let Some(&(id, _)) = self.items.get(self.list.index as usize) else { return Act::None };
            if !Self::usable(g, id) {
                g.system_se(SystemSe::Buzzer);
                return Act::None;
            }
            let it = elem(&g.db.items, id).cloned().unwrap();
            g.system_se(SystemSe::Decision);
            if it.type_ == 10 {
                g.consume_item(id);
                g.set_switch(it.switch_id, true);
                return Act::ToMap;
            }
            if it.type_ == 9 {
                let sk = elem(&g.db.skills, it.skill_id).cloned().unwrap();
                if sk.type_ == 3 {
                    g.consume_item(id);
                    g.set_switch(sk.switch_id, true);
                    return Act::ToMap;
                }
                return Act::Push(Box::new(TargetScene::new(g, None, Some(it.skill_id), None, sk.scope == 4)));
            }
            return Act::Push(Box::new(TargetScene::new(g, Some(id), None, None, it.entire_party)));
        }
        Act::None
    }
    fn resumed(&mut self, g: &mut Game) {
        self.refresh(g);
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        if let Some(&(id, _)) = self.items.get(self.list.index as usize) {
            let d = elem(&g.db.items, id).map(|i| g.text(&i.description)).unwrap_or_default();
            self.help.set(&d, 0);
        }
        self.help.draw(ctx);
        if self.list.dirty {
            self.list.win.contents.clear();
            let mut t = ctx.text();
            for (k, &(id, n)) in self.items.iter().enumerate() {
                let r = self.list.item_rect(k as i32);
                let color = if Self::usable(g, id) { COLOR_DEFAULT } else { COLOR_DISABLED };
                let name = elem(&g.db.items, id).map(|i| g.text(&i.name)).unwrap_or_default();
                t.draw(&mut self.list.win.contents, r[0] + 4, r[1] + 2, &name, color);
                t.draw(&mut self.list.win.contents, r[0] + r[2] - 28, r[1] + 2, &format!(":{n:>2}"), color);
            }
            self.list.dirty = !t.complete;
        }
        self.list.draw(ctx);
    }
}

// ---- skills ----------------------------------------------------------------------

pub struct SkillScene {
    actor: i32,
    list: Selectable,
    help: Help,
    info: Help,
    skills: Vec<i32>,
}
impl SkillScene {
    pub fn new(g: &Game, actor: i32) -> Self {
        let mut list = Selectable::new(0, 64, 320, 176, 2);
        list.win.z = wz(0);
        let mut help = Help::new(0, 0, 320, 32);
        help.win.z = wz(0);
        let mut info = Help::new(0, 32, 320, 32);
        info.win.z = wz(0);
        let mut s = Self { actor, list, help, info, skills: Vec::new() };
        s.refresh(g);
        s
    }
    fn refresh(&mut self, g: &Game) {
        self.skills = g.actor(self.actor).map(|a| a.skills.iter().map(|&s| i32::from(s)).collect()).unwrap_or_default();
        self.list.set_count(self.skills.len() as i32);
    }
}
impl Scene for SkillScene {
    fn name(&self) -> &'static str {
        "skill"
    }
    fn update(&mut self, g: &mut Game, sys: &mut Sys<'_>) -> Act {
        if self.list.update(&g.input) {
            g.system_se(SystemSe::Cursor);
        }
        if g.input.triggered(Key::Cancel) {
            g.system_se(SystemSe::Cancel);
            return Act::Pop;
        }
        if g.input.triggered(Key::Decision) {
            let Some(&sid) = self.skills.get(self.list.index as usize) else { return Act::None };
            let b = crate::battle::B::Actor(self.actor);
            if !g.skill_usable(b, sid, false) {
                g.system_se(SystemSe::Buzzer);
                return Act::None;
            }
            let sk = elem(&g.db.skills, sid).cloned().unwrap();
            g.system_se(SystemSe::Decision);
            match sk.type_ {
                3 => {
                    let cost = g.skill_cost(b, &sk);
                    let v = g.sp(self.actor);
                    g.set_sp(self.actor, v - cost);
                    g.play_se(&sk.sound_effect);
                    g.set_switch(sk.switch_id, true);
                    return Act::ToMap;
                }
                1 | 2 => {
                    // Teleport/escape: use the first registered target.
                    let target = if sk.type_ == 2 { g.s.targets.iter().find(|t| t.id == 0).cloned() } else { g.s.targets.iter().find(|t| t.id > 0).cloned() };
                    if let Some(t) = target {
                        let cost = g.skill_cost(b, &sk);
                        let v = g.sp(self.actor);
                        g.set_sp(self.actor, v - cost);
                        g.play_se(&sk.sound_effect);
                        if t.switch_on {
                            g.set_switch(t.switch_id, true);
                        }
                        g.async_op = Some(crate::game::AsyncOp::Teleport { map: t.map_id, x: t.map_x, y: t.map_y, dir: -1 });
                        let _ = sys;
                        return Act::ToMap;
                    }
                    g.system_se(SystemSe::Buzzer);
                }
                _ => return Act::Push(Box::new(TargetScene::new(g, None, Some(sid), Some(self.actor), sk.scope == 4))),
            }
        }
        Act::None
    }
    fn resumed(&mut self, g: &mut Game) {
        self.refresh(g);
        self.list.dirty = true;
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        let a = self.actor;
        if let Some(&sid) = self.skills.get(self.list.index as usize) {
            let d = elem(&g.db.skills, sid).map(|s| g.text(&s.description)).unwrap_or_default();
            self.help.set(&d, 0);
        }
        self.help.draw(ctx);
        let line = format!("{}  {}{}  {}{}/{}  {}{}/{}", g.actor_name(a), g.term(|t| &t.lvl_short, "L"), g.level(a), g.term(|t| &t.hp_short, "HP"), g.hp(a), g.max_hp(a), g.term(|t| &t.sp_short, "MP"), g.sp(a), g.max_sp(a));
        self.info.set(&line, 0);
        self.info.draw(ctx);
        if self.list.dirty {
            self.list.win.contents.clear();
            let mut t = ctx.text();
            for (k, &sid) in self.skills.iter().enumerate() {
                let r = self.list.item_rect(k as i32);
                let Some(sk) = elem(&g.db.skills, sid) else { continue };
                let usable = g.skill_usable(crate::battle::B::Actor(a), sid, false);
                let color = if usable { COLOR_DEFAULT } else { COLOR_DISABLED };
                t.draw(&mut self.list.win.contents, r[0] + 4, r[1] + 2, &g.text(&sk.name), color);
                let cost = g.skill_cost(crate::battle::B::Actor(a), sk);
                t.draw(&mut self.list.win.contents, r[0] + r[2] - 28, r[1] + 2, &format!("-{cost:>3}"), color);
            }
            self.list.dirty = !t.complete;
        }
        self.list.draw(ctx);
    }
}

// ---- equipment --------------------------------------------------------------------

pub struct EquipScene {
    actor: i32,
    slots: Selectable,
    items: Selectable,
    help: Help,
    params: Window,
    choosing: bool,
    candidates: Vec<i32>,
    dirty: bool,
}
impl EquipScene {
    pub fn new(g: &Game, actor: i32) -> Self {
        let mut slots = Selectable::new(124, 32, 196, 96, 1);
        slots.win.z = wz(0);
        slots.set_count(5);
        let mut items = Selectable::new(0, 128, 320, 112, 2);
        items.win.z = wz(0);
        items.win.active = false;
        items.index = -1;
        let mut help = Help::new(0, 0, 320, 32);
        help.win.z = wz(0);
        let mut params = Window::new(0, 32, 124, 96);
        params.z = wz(0);
        let _ = g;
        Self { actor, slots, items, help, params, choosing: false, candidates: Vec::new(), dirty: true }
    }
    fn refresh_candidates(&mut self, g: &Game) {
        let slot = self.slots.index + 1;
        let two = g.actor(self.actor).is_some_and(|a| a.two_weapon);
        let want = if slot == 2 && two { 1 } else { slot };
        self.candidates = g.items().into_iter().filter(|&(id, _)| elem(&g.db.items, id).is_some_and(|i| i.type_ == want) && g.can_equip(self.actor, id)).map(|(id, _)| id).collect();
        self.candidates.push(0);
        self.items.set_count(self.candidates.len() as i32);
    }
}
impl Scene for EquipScene {
    fn name(&self) -> &'static str {
        "equip"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> Act {
        if self.choosing {
            if self.items.update(&g.input) {
                g.system_se(SystemSe::Cursor);
            }
            if g.input.triggered(Key::Cancel) {
                g.system_se(SystemSe::Cancel);
                self.choosing = false;
                self.items.win.active = false;
                self.items.index = -1;
                self.slots.win.active = true;
                return Act::None;
            }
            if g.input.triggered(Key::Decision) {
                let id = self.candidates.get(self.items.index as usize).copied().unwrap_or(0);
                g.system_se(SystemSe::Decision);
                g.change_equipment(self.actor, self.slots.index as usize + 1, id);
                self.choosing = false;
                self.items.win.active = false;
                self.items.index = -1;
                self.slots.win.active = true;
                self.dirty = true;
                self.refresh_candidates(g);
            }
            return Act::None;
        }
        if self.slots.update(&g.input) {
            g.system_se(SystemSe::Cursor);
            self.refresh_candidates(g);
        }
        if g.input.triggered(Key::Cancel) {
            g.system_se(SystemSe::Cancel);
            return Act::Pop;
        }
        if g.input.triggered(Key::Decision) {
            if g.actor(self.actor).is_some_and(|a| a.lock_equipment) {
                g.system_se(SystemSe::Buzzer);
                return Act::None;
            }
            g.system_se(SystemSe::Decision);
            self.refresh_candidates(g);
            self.choosing = true;
            self.slots.win.active = false;
            self.items.win.active = true;
            self.items.index = 0;
        }
        Act::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        let a = self.actor;
        let eq = g.actor(a).map(|s| s.equipped.clone()).unwrap_or_default();
        let cur = if self.choosing { self.candidates.get(self.items.index as usize).copied() } else { eq.get(self.slots.index as usize).map(|&v| i32::from(v)) };
        let desc = cur.and_then(|i| elem(&g.db.items, i)).map(|i| g.text(&i.description)).unwrap_or_default();
        self.help.set(&desc, 0);
        self.help.draw(ctx);
        if self.items.count == 0 {
            self.refresh_candidates(g);
        }
        if self.dirty || self.slots.dirty {
            self.slots.win.contents.clear();
            let two = g.actor(a).is_some_and(|s| s.two_weapon);
            let labels = [g.term(|t| &t.weapon, "Weapon"), if two { g.term(|t| &t.weapon, "Weapon") } else { g.term(|t| &t.shield, "Shield") }, g.term(|t| &t.armor, "Armor"), g.term(|t| &t.helmet, "Helmet"), g.term(|t| &t.accessory, "Other")];
            let mut t = ctx.text();
            for (k, l) in labels.iter().enumerate() {
                let y = k as i32 * 16 + 2;
                t.draw(&mut self.slots.win.contents, 0, y, l, COLOR_SYSTEM);
                let name = eq.get(k).and_then(|&i| elem(&g.db.items, i32::from(i))).map(|i| g.text(&i.name)).unwrap_or_default();
                t.draw(&mut self.slots.win.contents, 60, y, &name, COLOR_DEFAULT);
            }
            self.slots.dirty = !t.complete;
        }
        if self.dirty || self.items.dirty {
            self.items.win.contents.clear();
            let mut t = ctx.text();
            for (k, &id) in self.candidates.iter().enumerate() {
                if id == 0 {
                    continue;
                }
                let r = self.items.item_rect(k as i32);
                let name = elem(&g.db.items, id).map(|i| g.text(&i.name)).unwrap_or_default();
                t.draw(&mut self.items.win.contents, r[0] + 4, r[1] + 2, &name, COLOR_DEFAULT);
                t.draw(&mut self.items.win.contents, r[0] + r[2] - 28, r[1] + 2, &format!(":{:>2}", g.item_count(id)), COLOR_DEFAULT);
            }
            self.items.dirty = !t.complete;
        }
        // Parameters with the candidate's change.
        self.params.contents.clear();
        {
            let mut t = ctx.text();
            t.draw(&mut self.params.contents, 0, 2, &g.actor_name(a), COLOR_DEFAULT);
            let names = [g.term(|t| &t.attack, "Atk"), g.term(|t| &t.defense, "Def"), g.term(|t| &t.spirit, "Int"), g.term(|t| &t.agility, "Agi")];
            for (k, n) in names.iter().enumerate() {
                let y = 18 + k as i32 * 16;
                t.draw(&mut self.params.contents, 0, y, n, COLOR_SYSTEM);
                let v = g.base_param(a, k);
                draw_number(&mut t, &mut self.params.contents, 60, y, v, COLOR_DEFAULT);
                if self.choosing
                    && let Some(id) = self.candidates.get(self.items.index as usize)
                {
                    let old = eq.get(self.slots.index as usize).and_then(|&i| elem(&g.db.items, i32::from(i)));
                    let new = elem(&g.db.items, *id);
                    let pick = |i: Option<&crate::lcf::Item>| i.map_or(0, |i| [i.atk_points1, i.def_points1, i.spi_points1, i.agi_points1][k]);
                    let nv = (v - pick(old) + pick(new)).clamp(1, 999);
                    let color = if nv > v { 2 } else if nv < v { 3 } else { COLOR_DEFAULT };
                    t.draw(&mut self.params.contents, 64, y, "→", COLOR_SYSTEM);
                    draw_number(&mut t, &mut self.params.contents, 104, y, nv, color);
                }
            }
        }
        self.dirty = false;
        ctx.draw_window(&mut self.params);
        self.slots.draw(ctx);
        self.items.draw(ctx);
    }
}

// ---- status ------------------------------------------------------------------------

pub struct StatusScene {
    actor: i32,
    win: Window,
    dirty: bool,
}
impl StatusScene {
    pub fn new(actor: i32) -> Self {
        let mut win = Window::new(0, 0, 320, 240);
        win.z = wz(0);
        win.resize_contents(304, 224);
        Self { actor, win, dirty: true }
    }
}
impl Scene for StatusScene {
    fn name(&self) -> &'static str {
        "status"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> Act {
        if g.input.triggered(Key::Cancel) || g.input.triggered(Key::Decision) {
            g.system_se(SystemSe::Cancel);
            return Act::Pop;
        }
        let party = g.party();
        let i = party.iter().position(|&a| a == self.actor).unwrap_or(0);
        if party.len() > 1 && (g.input.triggered(Key::Right) || g.input.triggered(Key::Left)) {
            let n = party.len();
            let j = if g.input.triggered(Key::Right) { (i + 1) % n } else { (i + n - 1) % n };
            self.actor = party[j];
            self.dirty = true;
            g.system_se(SystemSe::Cursor);
        }
        Act::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        if self.dirty {
            let a = self.actor;
            self.win.contents.clear();
            let face = g.actor(a).map(|s| (g.text(&s.face_name), s.face_id));
            if let Some((n, id)) = face {
                let img = ctx.assets.try_image("FaceSet", &n);
                draw_face(&mut self.win.contents, img.as_deref(), id, 0, 0, false);
            }
            let mut t = ctx.text();
            draw_actor_status(&mut t, &mut self.win.contents, g, a, 56, 2, true);
            let names = [g.term(|t| &t.attack, "Atk"), g.term(|t| &t.defense, "Def"), g.term(|t| &t.spirit, "Int"), g.term(|t| &t.agility, "Agi")];
            for (k, n) in names.iter().enumerate() {
                let y = 72 + k as i32 * 16;
                t.draw(&mut self.win.contents, 0, y, n, COLOR_SYSTEM);
                draw_number(&mut t, &mut self.win.contents, 90, y, g.base_param(a, k), COLOR_DEFAULT);
            }
            let labels = [g.term(|t| &t.weapon, "Weapon"), g.term(|t| &t.shield, "Shield"), g.term(|t| &t.armor, "Armor"), g.term(|t| &t.helmet, "Helmet"), g.term(|t| &t.accessory, "Other")];
            let eq = g.actor(a).map(|s| s.equipped.clone()).unwrap_or_default();
            for (k, l) in labels.iter().enumerate() {
                let y = 72 + k as i32 * 16;
                t.draw(&mut self.win.contents, 120, y, l, COLOR_SYSTEM);
                let name = eq.get(k).and_then(|&i| elem(&g.db.items, i32::from(i))).map(|i| g.text(&i.name)).unwrap_or_default();
                t.draw(&mut self.win.contents, 184, y, &name, COLOR_DEFAULT);
            }
            self.dirty = !t.complete;
        }
        ctx.draw_window(&mut self.win);
    }
}

// ---- end -------------------------------------------------------------------------

pub struct EndScene {
    help: Help,
    cmd: Command,
}
impl EndScene {
    pub fn new(g: &Game) -> Self {
        let mut help = Help::new(0, 0, 320, 32);
        help.win.z = wz(0);
        help.set(&g.term(|t| &t.exit_game_message, "Return to the title?"), 1);
        let items = vec![Entry::new(g.term(|t| &t.yes, "Yes"), true), Entry::new(g.term(|t| &t.no, "No"), true)];
        let mut cmd = Command::new(items, 64, None);
        cmd.sel.win.x = 128;
        cmd.sel.win.y = 88;
        cmd.sel.win.z = wz(1);
        cmd.align = 1;
        Self { help, cmd }
    }
}
impl Scene for EndScene {
    fn name(&self) -> &'static str {
        "end"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> Act {
        if self.cmd.sel.update(&g.input) {
            g.system_se(SystemSe::Cursor);
        }
        if g.input.triggered(Key::Cancel) {
            g.system_se(SystemSe::Cancel);
            return Act::Pop;
        }
        if g.input.triggered(Key::Decision) {
            g.system_se(SystemSe::Decision);
            if self.cmd.index() == 0 {
                g.music.push(crate::game::MusicCmd::Fade(1000));
                return Act::ToTitle;
            }
            return Act::Pop;
        }
        Act::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, _g: &Game) {
        self.help.draw(ctx);
        self.cmd.draw(ctx);
    }
}

// ---- shop ------------------------------------------------------------------------

#[derive(PartialEq)]
enum ShopState {
    Choose,
    Buy,
    BuyCount,
    Sell,
    SellCount,
}
pub struct Shop {
    template: i32,
    buy_only: bool,
    sell_only: bool,
    goods: Vec<i32>,
    state: ShopState,
    help: Help,
    cmd: Command,
    list: Selectable,
    gold: Help,
    count: i32,
    count_win: Help,
    party_win: Help,
    sell_items: Vec<(i32, i32)>,
    message: Help,
}
impl Shop {
    pub fn new(g: &Game, kind: i32, template: i32, items: Vec<i32>) -> Self {
        let t = |f: [fn(&crate::lcf::Terms) -> &crate::lcf::Bytes; 3]| g.term(f[template.clamp(0, 2) as usize], "");
        let items_cmd = vec![
            Entry::new(t([|t| &t.shop_buy1, |t| &t.shop_buy2, |t| &t.shop_buy3]), kind != 2),
            Entry::new(t([|t| &t.shop_sell1, |t| &t.shop_sell2, |t| &t.shop_sell3]), kind != 1),
            Entry::new(t([|t| &t.shop_leave1, |t| &t.shop_leave2, |t| &t.shop_leave3]), true),
        ];
        let mut cmd = Command::new(items_cmd, 320, None);
        cmd.sel.win.y = 160;
        cmd.sel.win.h = 80;
        cmd.sel.win.z = wz(1);
        let mut help = Help::new(0, 0, 320, 32);
        help.win.z = wz(0);
        let mut message = Help::new(0, 160, 320, 80);
        message.win.z = wz(0);
        message.set(&t([|t| &t.shop_greeting1, |t| &t.shop_greeting2, |t| &t.shop_greeting3]), 0);
        let mut list = Selectable::new(0, 32, 184, 128, 1);
        list.win.z = wz(0);
        list.win.visible = false;
        let mut gold = Help::new(184, 128, 136, 32);
        gold.win.z = wz(0);
        let mut count_win = Help::new(0, 32, 184, 128);
        count_win.win.z = wz(1);
        count_win.win.visible = false;
        let mut party_win = Help::new(184, 32, 136, 96);
        party_win.win.z = wz(0);
        Self { template, buy_only: kind == 1, sell_only: kind == 2, goods: items, state: ShopState::Choose, help, cmd, list, gold, count: 1, count_win, party_win, sell_items: Vec::new(), message }
    }
    fn t(&self, g: &Game, f: [fn(&crate::lcf::Terms) -> &crate::lcf::Bytes; 3]) -> String {
        g.term(f[self.template.clamp(0, 2) as usize], "")
    }
    fn selected(&self) -> i32 {
        match self.state {
            ShopState::Buy | ShopState::BuyCount => self.goods.get(self.list.index as usize).copied().unwrap_or(0),
            _ => self.sell_items.get(self.list.index as usize).map_or(0, |i| i.0),
        }
    }
}
impl Scene for Shop {
    fn name(&self) -> &'static str {
        "shop"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> Act {
        match self.state {
            ShopState::Choose => {
                if self.cmd.sel.update(&g.input) {
                    g.system_se(SystemSe::Cursor);
                }
                if g.input.triggered(Key::Cancel) {
                    g.system_se(SystemSe::Cancel);
                    return Act::Pop;
                }
                if g.input.triggered(Key::Decision) {
                    if !self.cmd.enabled() {
                        g.system_se(SystemSe::Buzzer);
                        return Act::None;
                    }
                    g.system_se(SystemSe::Decision);
                    match self.cmd.index() {
                        0 => {
                            self.state = ShopState::Buy;
                            self.list.set_count(self.goods.len() as i32);
                            self.list.index = 0;
                            self.list.dirty = true;
                            self.message.set(&self.t(g, [|t| &t.shop_buy_select1, |t| &t.shop_buy_select2, |t| &t.shop_buy_select3]), 0);
                        }
                        1 => {
                            self.state = ShopState::Sell;
                            self.sell_items = g.items();
                            self.list.set_count(self.sell_items.len() as i32);
                            self.list.index = 0;
                            self.list.dirty = true;
                            self.message.set(&self.t(g, [|t| &t.shop_sell_select1, |t| &t.shop_sell_select2, |t| &t.shop_sell_select3]), 0);
                        }
                        _ => return Act::Pop,
                    }
                }
            }
            ShopState::Buy | ShopState::Sell => {
                if self.list.update(&g.input) {
                    g.system_se(SystemSe::Cursor);
                }
                if g.input.triggered(Key::Cancel) {
                    g.system_se(SystemSe::Cancel);
                    self.state = ShopState::Choose;
                    self.message.set(&self.t(g, [|t| &t.shop_regreeting1, |t| &t.shop_regreeting2, |t| &t.shop_regreeting3]), 0);
                    return Act::None;
                }
                if g.input.triggered(Key::Decision) {
                    let id = self.selected();
                    let Some(it) = elem(&g.db.items, id) else { return Act::None };
                    let ok = if self.state == ShopState::Buy { it.price <= g.gold() && g.item_count(id) < 99 } else { it.price > 0 };
                    if !ok {
                        g.system_se(SystemSe::Buzzer);
                        return Act::None;
                    }
                    g.system_se(SystemSe::Decision);
                    self.count = 1;
                    self.state = if self.state == ShopState::Buy { ShopState::BuyCount } else { ShopState::SellCount };
                    self.message.set(&if self.state == ShopState::BuyCount {
                        self.t(g, [|t| &t.shop_buy_number1, |t| &t.shop_buy_number2, |t| &t.shop_buy_number3])
                    } else {
                        self.t(g, [|t| &t.shop_sell_number1, |t| &t.shop_sell_number2, |t| &t.shop_sell_number3])
                    }, 0);
                }
            }
            ShopState::BuyCount | ShopState::SellCount => {
                let id = self.selected();
                let price = elem(&g.db.items, id).map_or(0, |i| i.price);
                let max = if self.state == ShopState::BuyCount { (99 - g.item_count(id)).min(if price > 0 { g.gold() / price } else { 99 }) } else { g.item_count(id) };
                let old = self.count;
                if g.input.repeated(Key::Up) {
                    self.count = (self.count + 10).min(max.max(1));
                }
                if g.input.repeated(Key::Down) {
                    self.count = (self.count - 10).max(1);
                }
                if g.input.repeated(Key::Right) {
                    self.count = (self.count + 1).min(max.max(1));
                }
                if g.input.repeated(Key::Left) {
                    self.count = (self.count - 1).max(1);
                }
                if old != self.count {
                    g.system_se(SystemSe::Cursor);
                }
                if g.input.triggered(Key::Cancel) {
                    g.system_se(SystemSe::Cancel);
                    self.state = if self.state == ShopState::BuyCount { ShopState::Buy } else { ShopState::Sell };
                    return Act::None;
                }
                if g.input.triggered(Key::Decision) {
                    g.system_se(SystemSe::Decision);
                    if self.state == ShopState::BuyCount {
                        g.add_gold(-price * self.count);
                        g.add_item(id, self.count);
                        self.state = ShopState::Buy;
                        self.message.set(&self.t(g, [|t| &t.shop_purchased1, |t| &t.shop_purchased2, |t| &t.shop_purchased3]), 0);
                    } else {
                        g.add_gold(price / 2 * self.count);
                        g.add_item(id, -self.count);
                        self.sell_items = g.items();
                        self.list.set_count(self.sell_items.len() as i32);
                        self.state = ShopState::Sell;
                        self.message.set(&self.t(g, [|t| &t.shop_sold1, |t| &t.shop_sold2, |t| &t.shop_sold3]), 0);
                    }
                    self.list.dirty = true;
                    g.last_shop_transaction = true;
                }
            }
        }
        let _ = (self.buy_only, self.sell_only);
        Act::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        let id = self.selected();
        let desc = elem(&g.db.items, id).map(|i| g.text(&i.description)).unwrap_or_default();
        self.help.set(&desc, 0);
        self.help.draw(ctx);
        let listing = self.state != ShopState::Choose;
        self.list.win.visible = listing;
        if listing && self.list.dirty {
            self.list.win.contents.clear();
            let mut t = ctx.text();
            let buying = matches!(self.state, ShopState::Buy | ShopState::BuyCount);
            let rows: Vec<(i32, i32)> = if buying { self.goods.iter().map(|&i| (i, elem(&g.db.items, i).map_or(0, |x| x.price))).collect() } else { self.sell_items.clone() };
            for (k, (iid, v)) in rows.iter().enumerate() {
                let r = self.list.item_rect(k as i32);
                let it = elem(&g.db.items, *iid);
                let name = it.map(|i| g.text(&i.name)).unwrap_or_default();
                let enabled = if buying { *v <= g.gold() } else { it.is_some_and(|i| i.price > 0) };
                let color = if enabled { COLOR_DEFAULT } else { COLOR_DISABLED };
                t.draw(&mut self.list.win.contents, r[0] + 4, r[1] + 2, &name, color);
                let right = if buying { v.to_string() } else { format!(":{v:>2}") };
                t.draw(&mut self.list.win.contents, r[0] + r[2] - text_width(&right) - 4, r[1] + 2, &right, color);
            }
            self.list.dirty = !t.complete;
        }
        if listing {
            self.list.draw(ctx);
            let have = format!("{} {:>2}", g.term(|t| &t.possessed_items, "Owned"), g.item_count(id));
            let eq = format!("{} {:>2}", g.term(|t| &t.equipped_items, "Equipped"), g.equipped_count(id));
            self.party_win.set(&format!("{have}  {eq}"), 0);
            self.party_win.draw(ctx);
        }
        if matches!(self.state, ShopState::BuyCount | ShopState::SellCount) {
            let price = elem(&g.db.items, id).map_or(0, |i| i.price);
            let total = if self.state == ShopState::BuyCount { price * self.count } else { price / 2 * self.count };
            self.count_win.win.visible = true;
            self.count_win.set(&format!("x {:>2}   {}{}", self.count, total, g.term(|t| &t.gold, "G")), 0);
            self.count_win.draw(ctx);
        }
        gold_window(ctx, &mut self.gold, g);
        if self.state == ShopState::Choose {
            self.message.draw(ctx);
            self.cmd.sel.win.y = 192;
            self.cmd.sel.win.h = 48;
            self.cmd.draw(ctx);
        } else {
            self.message.draw(ctx);
        }
    }
}

// ---- name input ------------------------------------------------------------------

const HIRAGANA: &str = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよわんらりるれろがぎぐげござじずぜぞだぢづでどばびぶべぼぱぴぷぺぽぁぃぅぇぉっゃゅょゎ";
const KATAKANA: &str = "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨワンラリルレロガギグゲゴザジズゼゾダヂヅデドバビブベボパピプペポァィゥェォッャュョヮヴ";
const LATIN: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!?.,-+=/*'\"&%#() ";

pub struct NameInput {
    actor: i32,
    name: Vec<char>,
    page: usize,
    pages: Vec<Vec<char>>,
    grid: Selectable,
    name_win: Help,
    face: Window,
    dirty: bool,
}
impl NameInput {
    pub fn new(g: &Game, actor: i32, charset: i32, use_default: bool) -> Self {
        let pages: Vec<Vec<char>> = if g.enc == encoding_rs::SHIFT_JIS { vec![HIRAGANA.chars().collect(), KATAKANA.chars().collect(), LATIN.chars().collect()] } else { vec![LATIN.chars().collect()] };
        let page = (charset.max(0) as usize).min(pages.len() - 1);
        let name: Vec<char> = if use_default { g.actor_name(actor).chars().collect() } else { Vec::new() };
        let mut grid = Selectable::new(0, 80, 320, 160, 10);
        grid.win.z = wz(0);
        let mut name_win = Help::new(96, 40, 192, 32);
        name_win.win.z = wz(0);
        let mut face = Window::new(32, 8, 64, 64);
        face.z = wz(0);
        let mut s = Self { actor, name, page, pages, grid, name_win, face, dirty: true };
        let n = s.pages[s.page].len() as i32 + 1;
        s.grid.set_count(n);
        s
    }
}
impl Scene for NameInput {
    fn name(&self) -> &'static str {
        "name"
    }
    fn update(&mut self, g: &mut Game, _sys: &mut Sys<'_>) -> Act {
        if self.grid.update(&g.input) {
            g.system_se(SystemSe::Cursor);
        }
        if g.input.triggered(Key::Cancel) {
            if self.name.pop().is_some() {
                g.system_se(SystemSe::Cancel);
                self.dirty = true;
            } else {
                g.system_se(SystemSe::Buzzer);
            }
        }
        if g.input.triggered(Key::Shift) && self.pages.len() > 1 {
            self.page = (self.page + 1) % self.pages.len();
            let n = self.pages[self.page].len() as i32 + 1;
            self.grid.set_count(n);
            g.system_se(SystemSe::Cursor);
        }
        if g.input.triggered(Key::Decision) {
            let i = self.grid.index as usize;
            let chars = &self.pages[self.page];
            if i >= chars.len() {
                // Final cell: confirm.
                g.system_se(SystemSe::Decision);
                let name: String = self.name.iter().collect();
                let bytes = g.bytes(&name);
                if let Some(a) = g.actor_mut(self.actor) {
                    a.name = bytes;
                }
                return Act::Pop;
            }
            if self.name.len() < 12 {
                g.system_se(SystemSe::Decision);
                self.name.push(chars[i]);
                self.dirty = true;
            } else {
                g.system_se(SystemSe::Buzzer);
            }
        }
        Act::None
    }
    fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        if self.dirty {
            let s: String = self.name.iter().collect();
            self.name_win.set(&s, 0);
            self.face.contents.clear();
            if let Some(a) = g.actor(self.actor) {
                let img = ctx.assets.try_image("FaceSet", &g.text(&a.face_name));
                draw_face(&mut self.face.contents, img.as_deref(), a.face_id, 0, 0, false);
            }
            self.dirty = false;
        }
        ctx.draw_window(&mut self.face);
        self.name_win.draw(ctx);
        if self.grid.dirty {
            self.grid.win.contents.clear();
            let mut t = ctx.text();
            for (k, ch) in self.pages[self.page].iter().enumerate() {
                let r = self.grid.item_rect(k as i32);
                t.draw(&mut self.grid.win.contents, r[0] + 8, r[1] + 2, &ch.to_string(), COLOR_DEFAULT);
            }
            let r = self.grid.item_rect(self.pages[self.page].len() as i32);
            t.draw(&mut self.grid.win.contents, r[0] + 4, r[1] + 2, "OK", COLOR_SYSTEM);
            self.grid.dirty = !t.complete;
        }
        self.grid.draw(ctx);
    }
}
