// SPDX-License-Identifier: MPL-2.0
//! Persistent game state. Everything a save slot holds lives in the original
//! `lcf::Save` records, so saving writes them back and loading resumes them.
use crate::lcf::{self, Bytes, Database, Save, SaveActor, enums};
use std::rc::Rc;

pub const MAX_VAR: i32 = 9_999_999;
pub const MIN_VAR: i32 = -9_999_999;

/// Small deterministic generator; RPG_RT's own generator is not reproduced.
#[derive(Clone)]
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed | 1)
    }
    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    /// Inclusive range.
    pub fn range(&mut self, a: i32, b: i32) -> i32 {
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        let span = (i64::from(hi) - i64::from(lo) + 1) as u64;
        lo + (u64::from(self.next()) % span) as i32
    }
    pub fn chance(&mut self, n: i32, d: i32) -> bool {
        d > 0 && self.range(0, d - 1) < n
    }
    pub fn percent(&mut self, p: i32) -> bool {
        self.range(0, 99) < p
    }
}

pub fn elem<T: lcf::Chunks>(v: &[T], id: i32) -> Option<&T> {
    if id <= 0 {
        return None;
    }
    // Database arrays are dense and 1-based; fall back to a search for sparse data.
    v.get(id as usize - 1).filter(|e| e.id() == id).or_else(|| v.iter().find(|e| e.id() == id))
}

/// Scene-level work requested by event commands; the map scene performs it
/// and the interpreter resumes afterwards.
#[derive(Clone, Debug, PartialEq)]
pub enum AsyncOp {
    Teleport { map: i32, x: i32, y: i32, dir: i32 },
    EraseScreen(i32),
    ShowScreen(i32),
    Battle(BattleArgs),
    Shop { kind: i32, template: i32, items: Vec<i32> },
    Inn { kind: i32, price: i32 },
    NameInput { actor: i32, charset: i32, use_default: bool },
    SaveMenu,
    LoadMenu,
    MainMenu,
    GameOver,
    ToTitle,
    ExitGame,
    ToggleFullscreen,
    Movie { name: String, x: i32, y: i32, w: i32, h: i32 },
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct BattleArgs {
    pub troop: i32,
    pub background: Option<String>,
    pub terrain: i32,
    pub first_strike: bool,
    pub escape_mode: i32,
    pub defeat_mode: i32,
    pub formation: i32,
    pub condition: i32,
    pub from_event: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub enum MusicCmd {
    Play(lcf::Music),
    Fade(i32),
    Stop,
}
/// Text and inputs of one message box, built by Show Message.
#[derive(Clone, Debug, Default)]
pub struct Message {
    pub lines: Vec<String>,
    pub choices: Vec<String>,
    pub choice_start: usize,
    pub choice_cancel: i32,
    pub choice_disabled: Vec<bool>,
    pub number_digits: i32,
    pub number_var: i32,
    pub number_start: Option<usize>,
    pub gold: bool,
    pub word_wrap: bool,
    /// Interpreter frame indent that receives the choice.
    pub choice_indent: i32,
}

pub struct Game {
    pub db: Rc<Database>,
    pub tree: Rc<lcf::TreeMap>,
    pub is2k3: bool,
    pub enc: &'static encoding_rs::Encoding,
    pub s: Save,
    pub rng: Rng,
    /// Set when switches or variables changed; map events re-evaluate pages.
    pub need_refresh: bool,
    pub frame: u32,
    pub map: Option<crate::map::MapRt>,
    pub fg_running: bool,
    pub message_active: bool,
    pub pending_message: Option<Message>,
    pub choice_result: Option<i32>,
    pub input: crate::input::Input,
    pub input_dir: Option<i32>,
    pub input_decision: bool,
    pub sounds: Vec<lcf::Sound>,
    pub music: Vec<MusicCmd>,
    pub request_menu: bool,
    pub request_encounter: Option<i32>,
    pub async_op: Option<AsyncOp>,
    pub battle: Option<Box<crate::battle::Battle>>,
    /// Battle animation shown on the map (Show Battle Animation).
    pub map_animation: Option<crate::screen::MapAnimation>,
    pub weather: crate::screen::Weather,
    pub transition: Option<crate::screen::TransitionRequest>,
    pub screen_erased: bool,
    pub foreground: crate::interp::Interp,
    pub parallel_common: Vec<crate::interp::Interp>,
    pub parallel_events: Vec<Option<crate::interp::Interp>>,
    pub fullscreen_toggles: u32,
    pub midi_ticks: i32,
    pub bgm_looped_once: bool,
    pub has_savegame: bool,
    pub last_battle_result: Option<i32>,
    pub last_shop_transaction: bool,
    pub restore_map_music: bool,
}

impl Game {
    pub fn new(db: Rc<Database>, tree: Rc<lcf::TreeMap>, enc: &'static encoding_rs::Encoding, seed: u64) -> Self {
        let is2k3 = db.is2k3();
        Self {
            db,
            tree,
            is2k3,
            enc,
            s: Save::default(),
            rng: Rng::new(seed),
            need_refresh: true,
            frame: 0,
            map: None,
            fg_running: false,
            message_active: false,
            pending_message: None,
            choice_result: None,
            input: Default::default(),
            input_dir: None,
            input_decision: false,
            sounds: Vec::new(),
            music: Vec::new(),
            request_menu: false,
            request_encounter: None,
            async_op: None,
            battle: None,
            map_animation: None,
            weather: Default::default(),
            transition: None,
            screen_erased: false,
            foreground: crate::interp::Interp::new(true),
            parallel_common: Vec::new(),
            parallel_events: Vec::new(),
            fullscreen_toggles: 0,
            midi_ticks: 0,
            bgm_looped_once: false,
            has_savegame: false,
            last_battle_result: None,
            last_shop_transaction: false,
            restore_map_music: false,
        }
    }
    pub fn text(&self, b: &Bytes) -> String {
        self.enc.decode_without_bom_handling(&b.0).0.into_owned()
    }
    pub fn bytes(&self, s: &str) -> Bytes {
        Bytes(self.enc.encode(s).0.into_owned())
    }

    /// New game: party, actors and system settings from the database.
    pub fn setup_new_game(&mut self) {
        let db = self.db.clone();
        let mut s = Save::default();
        s.system.switches = vec![false; db.switches.len()];
        s.system.variables = vec![0; db.variables.len()];
        s.inventory.party = db.system.party.clone();
        s.actors = db.actors.iter().map(|a| SaveActor { id: a.id, ..Default::default() }).collect();
        self.s = s;
        for i in 0..self.s.actors.len() {
            self.init_actor(i);
        }
        self.s.system.graphics_name = db.system.system_name.clone();
        self.s.system.message_stretch = db.system.message_stretch;
        self.s.system.font_id = db.system.font_id;
        self.s.system.transition_out = -1;
        self.s.system.transition_in = -1;
        self.s.system.battle_start_fadeout = -1;
        self.s.system.battle_start_fadein = -1;
        self.s.system.battle_end_fadeout = -1;
        self.s.system.battle_end_fadein = -1;
        self.s.system.save_count = 0;
        self.s.party_location.base.move_speed = 4;
        self.s.party_location.base.map_id = self.tree.start.party_map_id;
        self.s.party_location.base.position_x = self.tree.start.party_x;
        self.s.party_location.base.position_y = self.tree.start.party_y;
        self.s.party_location.base.direction = 2;
        self.s.party_location.base.facing = 2;
        self.s.party_location.base.animation_type = enums::event_page_anim_type::NON_CONTINUOUS;
        for (loc, kind, (map, x, y), name, index) in [
            (0, 1, (self.tree.start.boat_map_id, self.tree.start.boat_x, self.tree.start.boat_y), db.system.boat_name.clone(), db.system.boat_index),
            (1, 2, (self.tree.start.ship_map_id, self.tree.start.ship_x, self.tree.start.ship_y), db.system.ship_name.clone(), db.system.ship_index),
            (2, 3, (self.tree.start.airship_map_id, self.tree.start.airship_x, self.tree.start.airship_y), db.system.airship_name.clone(), db.system.airship_index),
        ] {
            let v = self.vehicle_mut(loc);
            v.vehicle = kind;
            v.base.map_id = map;
            v.base.position_x = x;
            v.base.position_y = y;
            v.base.direction = crate::map::LEFT;
            v.base.facing = crate::map::LEFT;
            v.base.sprite_name = name;
            v.base.sprite_id = index;
            v.base.move_speed = if kind == 3 { 5 } else { 4 };
            v.base.animation_type = enums::event_page_anim_type::NON_CONTINUOUS;
            v.base.layer = 1;
        }
        self.s.system.current_music = Default::default();
        self.need_refresh = true;
    }
    pub fn vehicle_mut(&mut self, i: usize) -> &mut lcf::SaveVehicleLocation {
        match i {
            0 => &mut self.s.boat_location,
            1 => &mut self.s.ship_location,
            _ => &mut self.s.airship_location,
        }
    }
    pub fn vehicle(&self, i: usize) -> &lcf::SaveVehicleLocation {
        match i {
            0 => &self.s.boat_location,
            1 => &self.s.ship_location,
            _ => &self.s.airship_location,
        }
    }

    // ---- switches and variables -------------------------------------------------
    pub fn switch(&self, id: i32) -> bool {
        id > 0 && self.s.system.switches.get(id as usize - 1).copied().unwrap_or(false)
    }
    pub fn set_switch(&mut self, id: i32, v: bool) {
        if id <= 0 || id > 100_000 {
            return;
        }
        let sw = &mut self.s.system.switches;
        if sw.len() < id as usize {
            sw.resize(id as usize, false);
        }
        sw[id as usize - 1] = v;
        self.need_refresh = true;
    }
    pub fn var(&self, id: i32) -> i32 {
        if id <= 0 { 0 } else { self.s.system.variables.get(id as usize - 1).copied().unwrap_or(0) }
    }
    pub fn set_var(&mut self, id: i32, v: i32) {
        if id <= 0 || id > 100_000 {
            return;
        }
        let vars = &mut self.s.system.variables;
        if vars.len() < id as usize {
            vars.resize(id as usize, 0);
        }
        vars[id as usize - 1] = v.clamp(MIN_VAR, MAX_VAR);
        self.need_refresh = true;
    }
    /// Operand helper: 0 constant, otherwise a variable id.
    pub fn value_or_var(&self, mode: i32, v: i32) -> i32 {
        match mode {
            0 => v,
            1 => self.var(v),
            2 => self.var(self.var(v)),
            _ => v,
        }
    }

    // ---- party --------------------------------------------------------------------
    pub fn party(&self) -> Vec<i32> {
        self.s.inventory.party.iter().map(|&i| i32::from(i)).collect()
    }
    pub fn in_party(&self, actor: i32) -> bool {
        self.s.inventory.party.iter().any(|&a| i32::from(a) == actor)
    }
    pub fn add_actor(&mut self, actor: i32) {
        if self.in_party(actor) || self.s.inventory.party.len() >= 4 || self.actor_index(actor).is_none() {
            return;
        }
        self.s.inventory.party.push(actor as i16);
        self.need_refresh = true;
    }
    pub fn remove_actor(&mut self, actor: i32) {
        self.s.inventory.party.retain(|&a| i32::from(a) != actor);
        self.need_refresh = true;
    }
    pub fn gold(&self) -> i32 {
        self.s.inventory.gold
    }
    pub fn add_gold(&mut self, n: i32) {
        self.s.inventory.gold = (self.s.inventory.gold.saturating_add(n)).clamp(0, 999_999);
    }
    pub fn item_count(&self, id: i32) -> i32 {
        let inv = &self.s.inventory;
        inv.item_ids.iter().position(|&i| i32::from(i) == id).map_or(0, |p| i32::from(*inv.item_counts.get(p).unwrap_or(&0)))
    }
    pub fn equipped_count(&self, id: i32) -> i32 {
        self.party().iter().map(|&a| self.actor(a).map_or(0, |s| s.equipped.iter().filter(|&&e| i32::from(e) == id).count() as i32)).sum()
    }
    pub fn add_item(&mut self, id: i32, n: i32) {
        if elem(&self.db.items, id).is_none() {
            return;
        }
        let inv = &mut self.s.inventory;
        let pos = match inv.item_ids.iter().position(|&i| i32::from(i) == id) {
            Some(p) => p,
            None => {
                if n <= 0 {
                    return;
                }
                let at = inv.item_ids.partition_point(|&i| i32::from(i) < id);
                inv.item_ids.insert(at, id as i16);
                inv.item_counts.insert(at, 0);
                inv.item_usage.insert(at.min(inv.item_usage.len()), 0);
                at
            }
        };
        let count = (i32::from(inv.item_counts[pos]) + n).clamp(0, 99);
        if count == 0 {
            inv.item_ids.remove(pos);
            inv.item_counts.remove(pos);
            if pos < inv.item_usage.len() {
                inv.item_usage.remove(pos);
            }
        } else {
            inv.item_counts[pos] = count as u8;
        }
        self.need_refresh = true;
    }
    /// Uses left on a multi-use item (0 for single use).
    pub fn item_uses(&self, id: i32) -> i32 {
        let inv = &self.s.inventory;
        inv.item_ids.iter().position(|&i| i32::from(i) == id).and_then(|p| inv.item_usage.get(p)).map_or(0, |&u| i32::from(u))
    }
    /// Consumes one use; removes one item when its uses run out.
    pub fn consume_item(&mut self, id: i32) {
        let Some(item) = elem(&self.db.items, id) else { return };
        let uses = item.uses;
        if uses == 0 {
            return;
        }
        let inv = &mut self.s.inventory;
        let Some(p) = inv.item_ids.iter().position(|&i| i32::from(i) == id) else { return };
        while inv.item_usage.len() <= p {
            inv.item_usage.push(0);
        }
        let used = i32::from(inv.item_usage[p]) + 1;
        if used >= uses {
            inv.item_usage[p] = 0;
            self.add_item(id, -1);
        } else {
            inv.item_usage[p] = used as u8;
        }
    }
    pub fn items(&self) -> Vec<(i32, i32)> {
        let inv = &self.s.inventory;
        inv.item_ids.iter().zip(&inv.item_counts).map(|(&i, &c)| (i32::from(i), i32::from(c))).filter(|&(_, c)| c > 0).collect()
    }

    // ---- actors -------------------------------------------------------------------
    pub fn actor_index(&self, id: i32) -> Option<usize> {
        self.s.actors.iter().position(|a| a.id == id)
    }
    pub fn actor(&self, id: i32) -> Option<&SaveActor> {
        self.actor_index(id).map(|i| &self.s.actors[i])
    }
    pub fn actor_mut(&mut self, id: i32) -> Option<&mut SaveActor> {
        let i = self.actor_index(id)?;
        Some(&mut self.s.actors[i])
    }
    pub fn db_actor(&self, id: i32) -> Option<&lcf::Actor> {
        elem(&self.db.actors, id)
    }
    fn init_actor(&mut self, i: usize) {
        let db = self.db.clone();
        let id = self.s.actors[i].id;
        let Some(a) = elem(&db.actors, id) else { return };
        let is2k3 = self.is2k3;
        {
            let s = &mut self.s.actors[i];
            s.name = Bytes(vec![1]);
            s.title = Bytes(vec![1]);
            s.sprite_name = a.character_name.clone();
            s.sprite_id = a.character_index;
            s.transparency = if a.transparent { 3 } else { 0 };
            s.face_name = a.face_name.clone();
            s.face_id = a.face_index;
            s.level = a.initial_level.max(1);
            s.equipped = a.initial_equipment.slots().to_vec();
            s.class_id = if is2k3 { a.class_id } else { 0 };
            s.two_weapon = a.two_weapon;
            s.lock_equipment = a.lock_equipment;
            s.auto_battle = a.auto_battle;
            s.super_guard = a.super_guard;
            s.battle_commands = if a.battle_commands.is_empty() { vec![-1; 7] } else { a.battle_commands.clone() };
            s.hp_mod = 0;
            s.sp_mod = 0;
            s.skills.clear();
            s.status.clear();
        }
        let level = self.s.actors[i].level;
        self.s.actors[i].exp = self.exp_for_level(id, level);
        let learn: Vec<i32> = self.learnings(id).iter().filter(|l| l.level <= level).map(|l| l.skill_id).collect();
        for skill in learn {
            self.learn_skill(id, skill);
        }
        self.s.actors[i].current_hp = self.max_hp(id);
        self.s.actors[i].current_sp = self.max_sp(id);
    }
    pub fn class_of(&self, id: i32) -> Option<&lcf::Class> {
        let c = self.actor(id)?.class_id;
        elem(&self.db.classes, c)
    }
    fn learnings(&self, id: i32) -> Vec<lcf::Learning> {
        if let Some(c) = self.class_of(id) {
            return c.skills.clone();
        }
        self.db_actor(id).map(|a| a.skills.clone()).unwrap_or_default()
    }
    pub fn actor_name(&self, id: i32) -> String {
        let Some(s) = self.actor(id) else { return String::new() };
        if s.name.0 == [1] {
            self.db_actor(id).map(|a| self.text(&a.name)).unwrap_or_default()
        } else {
            self.text(&s.name)
        }
    }
    pub fn actor_title(&self, id: i32) -> String {
        let Some(s) = self.actor(id) else { return String::new() };
        if s.title.0 == [1] {
            if let Some(c) = self.class_of(id) {
                return self.text(&c.name);
            }
            self.db_actor(id).map(|a| self.text(&a.title)).unwrap_or_default()
        } else {
            self.text(&s.title)
        }
    }
    pub fn max_level(&self, id: i32) -> i32 {
        let cap = if self.is2k3 { 99 } else { 50 };
        self.db_actor(id).map_or(cap, |a| a.final_level.clamp(1, cap))
    }
    pub fn level(&self, id: i32) -> i32 {
        self.actor(id).map_or(1, |a| a.level.max(1))
    }
    fn curve(&self, id: i32, f: impl Fn(&lcf::Parameters) -> &Vec<i16>) -> i32 {
        let level = self.level(id);
        let params = self.class_of(id).map(|c| &c.parameters).or_else(|| self.db_actor(id).map(|a| &a.parameters));
        params.and_then(|p| f(p).get(level as usize - 1)).map_or(0, |&v| i32::from(v))
    }
    pub fn max_hp_value(&self) -> i32 {
        if self.is2k3 { 9999 } else { 999 }
    }
    pub fn base_max_hp(&self, id: i32) -> i32 {
        let m = self.actor(id).map_or(0, |a| a.hp_mod);
        (self.curve(id, |p| &p.maxhp) + m).clamp(1, self.max_hp_value())
    }
    pub fn base_max_sp(&self, id: i32) -> i32 {
        let m = self.actor(id).map_or(0, |a| a.sp_mod);
        (self.curve(id, |p| &p.maxsp) + m).clamp(0, 999)
    }
    pub fn max_hp(&self, id: i32) -> i32 {
        self.base_max_hp(id)
    }
    pub fn max_sp(&self, id: i32) -> i32 {
        self.base_max_sp(id)
    }
    pub fn equipment_items(&self, id: i32) -> Vec<&lcf::Item> {
        self.actor(id).map(|a| a.equipped.iter().filter_map(|&e| elem(&self.db.items, i32::from(e))).collect()).unwrap_or_default()
    }
    /// Attack, defense, spirit, agility (index 0..3) with modifiers and equipment.
    pub fn base_param(&self, id: i32, which: usize) -> i32 {
        let base = match which {
            0 => self.curve(id, |p| &p.attack),
            1 => self.curve(id, |p| &p.defense),
            2 => self.curve(id, |p| &p.spirit),
            _ => self.curve(id, |p| &p.agility),
        };
        let a = self.actor(id);
        let m = a.map_or(0, |a| [a.attack_mod, a.defense_mod, a.spirit_mod, a.agility_mod][which.min(3)]);
        let eq: i32 = self.equipment_items(id).iter().map(|i| [i.atk_points1, i.def_points1, i.spi_points1, i.agi_points1][which.min(3)]).sum();
        (base + m + eq).clamp(1, 999)
    }
    pub fn hp(&self, id: i32) -> i32 {
        self.actor(id).map_or(0, |a| a.current_hp)
    }
    pub fn sp(&self, id: i32) -> i32 {
        self.actor(id).map_or(0, |a| a.current_sp)
    }
    pub fn set_hp(&mut self, id: i32, v: i32) {
        let max = self.max_hp(id);
        if let Some(a) = self.actor_mut(id) {
            a.current_hp = v.clamp(0, max);
        }
        if self.hp(id) == 0 {
            self.add_state(id, 1);
        }
    }
    pub fn set_sp(&mut self, id: i32, v: i32) {
        let max = self.max_sp(id);
        if let Some(a) = self.actor_mut(id) {
            a.current_sp = v.clamp(0, max);
        }
    }
    /// Changes HP; a non-lethal change leaves at least 1 HP.
    pub fn change_hp(&mut self, id: i32, delta: i32, lethal: bool) {
        if self.is_dead(id) {
            return;
        }
        let mut v = self.hp(id).saturating_add(delta);
        if !lethal {
            v = v.max(1);
        }
        self.set_hp(id, v);
    }
    pub fn exp_for_level(&self, id: i32, level: i32) -> i32 {
        if level <= 1 {
            return 0;
        }
        let (mut base, mut inflation, correction) = match self.class_of(id) {
            Some(c) => (f64::from(c.exp_base), f64::from(c.exp_inflation), f64::from(c.exp_correction)),
            None => self.db_actor(id).map_or((30., 30., 0.), |a| (f64::from(a.exp_base), f64::from(a.exp_inflation), f64::from(a.exp_correction))),
        };
        let level = level - 1;
        let mut result: i64 = 0;
        if !self.is2k3 {
            inflation = 1.5 + inflation * 0.01;
            for _ in (1..=level).rev() {
                result += (correction + base) as i64;
                base *= inflation;
                inflation = (f64::from(level + 1) * 0.002 + 0.8) * (inflation - 1.) + 1.;
            }
        } else {
            for i in 1..=level {
                result += base as i64 + i64::from(i) * inflation as i64 + correction as i64;
            }
        }
        result.min(self.max_exp() as i64) as i32
    }
    pub fn max_exp(&self) -> i32 {
        if self.is2k3 { 9_999_999 } else { 999_999 }
    }
    pub fn exp(&self, id: i32) -> i32 {
        self.actor(id).map_or(0, |a| a.exp)
    }
    pub fn next_exp(&self, id: i32) -> i32 {
        let l = self.level(id);
        if l >= self.max_level(id) { -1 } else { self.exp_for_level(id, l + 1) }
    }
    /// Sets experience, adjusting the level; returns messages for level-ups.
    pub fn change_exp(&mut self, id: i32, exp: i32, msgs: Option<&mut Vec<String>>) {
        let exp = exp.clamp(0, self.max_exp());
        let mut level = self.level(id);
        let max = self.max_level(id);
        if exp > self.exp(id) {
            while level < max && self.exp_for_level(id, level + 1) <= exp {
                level += 1;
            }
        } else {
            while level > 1 && exp < self.exp_for_level(id, level) {
                level -= 1;
            }
        }
        if let Some(a) = self.actor_mut(id) {
            a.exp = exp;
        }
        if level != self.level(id) {
            self.change_level(id, level, msgs);
        }
    }
    pub fn change_level(&mut self, id: i32, level: i32, mut msgs: Option<&mut Vec<String>>) {
        let old = self.level(id);
        let level = level.clamp(1, self.max_level(id));
        if let Some(a) = self.actor_mut(id) {
            a.level = level;
        }
        let (hp, sp) = (self.hp(id), self.sp(id));
        self.set_hp(id, hp);
        self.set_sp(id, sp);
        if level > old {
            if let Some(m) = msgs.as_deref_mut() {
                let t = &self.db.terms;
                let name = self.actor_name(id);
                if self.is2k3 {
                    m.push(format!("{} {} {}{}", name, self.text(&t.level), level, self.text(&t.level_up)));
                } else {
                    m.push(format!("{}{}{}{}", name, self.text(&t.level), level, self.text(&t.level_up)));
                }
            }
            let learn: Vec<i32> = self.learnings(id).iter().filter(|l| l.level > old && l.level <= level).map(|l| l.skill_id).collect();
            for s in learn {
                if self.learn_skill(id, s)
                    && let Some(m) = msgs.as_deref_mut()
                {
                    let name = elem(&self.db.skills, s).map(|k| self.text(&k.name)).unwrap_or_default();
                    m.push(format!("{}{}", name, self.text(&self.db.terms.skill_learned)));
                }
            }
            let base = self.exp_for_level(id, level);
            if let Some(a) = self.actor_mut(id) {
                a.exp = a.exp.max(base);
            }
        } else if level < old {
            let next = self.next_exp(id);
            let base = self.exp_for_level(id, level);
            if let Some(a) = self.actor_mut(id)
                && next >= 0
                && a.exp >= next
            {
                a.exp = base;
            }
        }
    }
    pub fn learn_skill(&mut self, id: i32, skill: i32) -> bool {
        if skill <= 0 || elem(&self.db.skills, skill).is_none() {
            return false;
        }
        let Some(a) = self.actor_mut(id) else { return false };
        if a.skills.iter().any(|&s| i32::from(s) == skill) {
            return false;
        }
        a.skills.push(skill as i16);
        a.skills.sort();
        true
    }
    pub fn unlearn_skill(&mut self, id: i32, skill: i32) {
        if let Some(a) = self.actor_mut(id) {
            a.skills.retain(|&s| i32::from(s) != skill);
        }
    }
    pub fn has_skill(&self, id: i32, skill: i32) -> bool {
        self.actor(id).is_some_and(|a| a.skills.iter().any(|&s| i32::from(s) == skill))
    }

    // ---- states ------------------------------------------------------------------
    pub fn states(&self, id: i32) -> Vec<i32> {
        self.actor(id).map(|a| a.status.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, _)| i as i32 + 1).collect()).unwrap_or_default()
    }
    pub fn has_state(&self, id: i32, state: i32) -> bool {
        state > 0 && self.actor(id).is_some_and(|a| a.status.get(state as usize - 1).is_some_and(|&n| n > 0))
    }
    pub fn is_dead(&self, id: i32) -> bool {
        self.has_state(id, 1)
    }
    pub fn add_state(&mut self, id: i32, state: i32) {
        let n = self.db.states.len();
        let Some(st) = elem(&self.db.states, state) else { return };
        let hold = st.hold_turn.max(1);
        let Some(a) = self.actor_mut(id) else { return };
        if a.status.len() < n {
            a.status.resize(n, 0);
        }
        if state == 1 {
            a.status.iter_mut().for_each(|s| *s = 0);
            a.current_hp = 0;
        }
        if let Some(s) = a.status.get_mut(state as usize - 1) {
            *s = hold as i16;
        }
    }
    pub fn remove_state(&mut self, id: i32, state: i32) {
        let max_hp_after = state == 1;
        if let Some(a) = self.actor_mut(id)
            && let Some(s) = a.status.get_mut(state as usize - 1)
        {
            *s = 0;
        }
        if max_hp_after && self.hp(id) == 0 {
            self.set_hp(id, 1);
        }
    }
    /// Highest-priority state for display, if any.
    pub fn display_state(&self, id: i32) -> Option<&lcf::State> {
        self.states(id).into_iter().filter_map(|s| elem(&self.db.states, s)).max_by_key(|s| s.priority)
    }
    pub fn full_heal(&mut self, id: i32) {
        if let Some(a) = self.actor_mut(id) {
            a.status.iter_mut().for_each(|s| *s = 0);
        }
        let (h, s) = (self.max_hp(id), self.max_sp(id));
        self.set_hp(id, h);
        self.set_sp(id, s);
    }
    pub fn party_alive(&self) -> bool {
        self.party().iter().any(|&a| !self.is_dead(a))
    }
    /// Removes non-persistent states after battle.
    pub fn clear_battle_states(&mut self) {
        let db = self.db.clone();
        for id in self.party() {
            if let Some(a) = self.actor_mut(id) {
                for (i, s) in a.status.iter_mut().enumerate() {
                    if *s > 0 && elem(&db.states, i as i32 + 1).is_some_and(|st| st.type_ == 0) {
                        *s = 0;
                    }
                }
            }
        }
    }

    // ---- equipment ---------------------------------------------------------------
    pub fn can_equip(&self, id: i32, item: i32) -> bool {
        let Some(it) = elem(&self.db.items, item) else { return false };
        if !(1..=5).contains(&it.type_) {
            return false;
        }
        if let Some(a) = self.actor(id)
            && a.two_weapon
            && it.type_ == 2
        {
            return false;
        }
        self.item_usable_by(id, item)
    }
    pub fn item_usable_by(&self, id: i32, item: i32) -> bool {
        let Some(it) = elem(&self.db.items, item) else { return false };
        if self.is2k3
            && let Some(c) = self.actor(id).map(|a| a.class_id).filter(|&c| c > 0)
            && !it.class_set.is_empty()
        {
            return it.class_set.get(c as usize - 1).copied().unwrap_or(false);
        }
        it.actor_set.get(id as usize - 1).copied().unwrap_or(true)
    }
    /// Equips `item` into slot 1..=5, returning the previous item to the inventory.
    pub fn change_equipment(&mut self, id: i32, slot: usize, item: i32) {
        if !(1..=5).contains(&slot) || (item != 0 && !self.item_usable_by(id, item)) {
            return;
        }
        let Some(a) = self.actor_mut(id) else { return };
        if a.equipped.len() < 5 {
            a.equipped.resize(5, 0);
        }
        let prev = i32::from(a.equipped[slot - 1]);
        a.equipped[slot - 1] = item as i16;
        if prev != 0 {
            self.add_item(prev, 1);
        }
        if item != 0 {
            self.add_item(item, -1);
        }
        // A two-handed weapon empties the shield slot.
        let eq = self.actor(id).map(|a| a.equipped.clone()).unwrap_or_default();
        let two_handed = |i: i16| elem(&self.db.items, i32::from(i)).is_some_and(|it| it.type_ == 1 && it.two_handed);
        if eq[0] != 0 && eq[1] != 0 && (two_handed(eq[0]) || two_handed(eq[1])) {
            let other = if slot == 1 { 2 } else { 1 };
            self.change_equipment(id, other, 0);
        }
    }

    // ---- timers ------------------------------------------------------------------
    pub fn update_timers(&mut self, in_battle: bool) {
        let inv = &mut self.s.inventory;
        for (frames, active, battle) in [(&mut inv.timer1_frames, inv.timer1_active, inv.timer1_battle), (&mut inv.timer2_frames, inv.timer2_active, inv.timer2_battle)] {
            if active && (!in_battle || battle) && *frames > 0 {
                *frames -= 1;
                if *frames % 60 == 0 {
                    self.need_refresh = true;
                }
            }
        }
    }
    pub fn timer_seconds(&self, which: usize) -> i32 {
        let f = if which == 0 { self.s.inventory.timer1_frames } else { self.s.inventory.timer2_frames };
        (f + 59) / 60
    }

    // ---- terms -------------------------------------------------------------------
    pub fn term(&self, f: impl Fn(&lcf::Terms) -> &Bytes, fallback: &str) -> String {
        let t = f(&self.db.terms);
        if t.is_empty() || t.0 == b"default_term" { fallback.to_owned() } else { self.text(t) }
    }
}

impl Game {
    // ---- audio -------------------------------------------------------------------
    pub fn play_bgm(&mut self, m: lcf::Music) {
        self.s.system.current_music = m.clone();
        self.music.push(MusicCmd::Play(m));
    }
    pub fn play_se(&mut self, s: &lcf::Sound) {
        if !s.name.is_empty() && s.name.0 != b"(OFF)" {
            self.sounds.push(s.clone());
        }
    }
    /// System sound effect: the event-changed one, else the database default.
    pub fn system_se(&mut self, which: SystemSe) {
        let sys = &self.s.system;
        let dbs = &self.db.system;
        let (cur, def) = match which {
            SystemSe::Cursor => (&sys.cursor_se, &dbs.cursor_se),
            SystemSe::Decision => (&sys.decision_se, &dbs.decision_se),
            SystemSe::Cancel => (&sys.cancel_se, &dbs.cancel_se),
            SystemSe::Buzzer => (&sys.buzzer_se, &dbs.buzzer_se),
            SystemSe::BeginBattle => (&sys.battle_se, &dbs.battle_se),
            SystemSe::Escape => (&sys.escape_se, &dbs.escape_se),
            SystemSe::EnemyAttack => (&sys.enemy_attack_se, &dbs.enemy_attack_se),
            SystemSe::EnemyDamaged => (&sys.enemy_damaged_se, &dbs.enemy_damaged_se),
            SystemSe::ActorDamaged => (&sys.actor_damaged_se, &dbs.actor_damaged_se),
            SystemSe::Evasion => (&sys.dodge_se, &dbs.dodge_se),
            SystemSe::EnemyKill => (&sys.enemy_death_se, &dbs.enemy_death_se),
            SystemSe::UseItem => (&sys.item_se, &dbs.item_se),
        };
        let s = if cur.name.is_empty() { def.clone() } else { cur.clone() };
        self.play_se(&s);
    }
    pub fn system_bgm(&self, which: SystemBgm) -> lcf::Music {
        let sys = &self.s.system;
        let dbs = &self.db.system;
        let (cur, def) = match which {
            SystemBgm::Title => (&sys.title_music, &dbs.title_music),
            SystemBgm::Battle => (&sys.battle_music, &dbs.battle_music),
            SystemBgm::Victory => (&sys.battle_end_music, &dbs.battle_end_music),
            SystemBgm::Inn => (&sys.inn_music, &dbs.inn_music),
            SystemBgm::Boat => (&sys.boat_music, &dbs.boat_music),
            SystemBgm::Ship => (&sys.ship_music, &dbs.ship_music),
            SystemBgm::Airship => (&sys.airship_music, &dbs.airship_music),
            SystemBgm::GameOver => (&sys.gameover_music, &dbs.gameover_music),
        };
        if cur.name.is_empty() { def.clone() } else { cur.clone() }
    }
    pub fn system_graphic(&self) -> String {
        let n = &self.s.system.graphics_name;
        self.text(if n.is_empty() { &self.db.system.system_name } else { n })
    }
    pub fn transition_type(&self, which: usize) -> i32 {
        let sys = &self.s.system;
        let dbs = &self.db.system;
        let (cur, def) = match which {
            0 => (i32::from(sys.transition_out), dbs.transition_out),
            1 => (i32::from(sys.transition_in), dbs.transition_in),
            2 => (i32::from(sys.battle_start_fadeout), dbs.battle_start_fadeout),
            3 => (i32::from(sys.battle_start_fadein), dbs.battle_start_fadein),
            4 => (i32::from(sys.battle_end_fadeout), dbs.battle_end_fadeout),
            _ => (i32::from(sys.battle_end_fadein), dbs.battle_end_fadein),
        };
        if cur >= 0 { cur } else { def }
    }
}
#[derive(Clone, Copy, Debug)]
pub enum SystemSe {
    Cursor,
    Decision,
    Cancel,
    Buzzer,
    BeginBattle,
    Escape,
    EnemyAttack,
    EnemyDamaged,
    ActorDamaged,
    Evasion,
    EnemyKill,
    UseItem,
}
#[derive(Clone, Copy, Debug)]
pub enum SystemBgm {
    Title,
    Battle,
    Victory,
    Inn,
    Boat,
    Ship,
    Airship,
    GameOver,
}
