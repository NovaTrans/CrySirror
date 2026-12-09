// SPDX-License-Identifier: MPL-2.0
//! Battle model shared by the 2000 (turn) and 2003 (active time) systems:
//! battlers, action resolution, enemy action selection, troop event pages
//! and the battle event commands. Presentation lives in `battle_scene.rs`.
use crate::game::{BattleArgs, Game, SystemSe, elem};
use crate::interp::Interp;
use crate::lcf::{self, EventCommand};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum B {
    Actor(i32),
    Enemy(usize),
}

#[derive(Clone, Debug, Default)]
pub struct Enemy {
    pub id: i32,
    pub hp: i32,
    pub sp: i32,
    pub states: Vec<i16>,
    pub hidden: bool,
    pub x: i32,
    pub y: i32,
    pub mods: [i32; 4],
    pub defending: bool,
    pub charged: bool,
    pub escaped: bool,
    pub atb: i32,
    pub flash: i32,
    pub blink: i32,
    pub death_fade: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Attack(B),
    DualAttack(B),
    Defend,
    Observe,
    Charge,
    SelfDestruct,
    Escape,
    Nothing,
    Skill(i32, Vec<B>),
    Item(i32, Vec<B>),
    Transform(i32),
    /// Restricted (confused/berserk) attack on a random target.
    Random(bool),
    RowChange,
}

/// Visual consequence of one resolved action for the scene to show.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub lines: Vec<String>,
    pub animation: Option<(i32, Vec<B>)>,
    pub damages: Vec<(B, i32, bool)>,
    pub sounds: Vec<SystemSe>,
    pub flash_targets: Vec<B>,
    pub killed: Vec<B>,
    pub escaped: bool,
    pub critical: bool,
}

pub const RESULT_VICTORY: i32 = 0;
pub const RESULT_ESCAPE: i32 = 1;
pub const RESULT_DEFEAT: i32 = 2;
pub const RESULT_ABORT: i32 = 3;

pub struct Battle {
    pub args: BattleArgs,
    pub troop: lcf::Troop,
    pub enemies: Vec<Enemy>,
    pub turn: i32,
    pub result: Option<i32>,
    pub interp: Interp,
    pub page_done: Vec<bool>,
    pub background: Option<String>,
    pub actor_defending: Vec<i32>,
    pub actor_charged: Vec<i32>,
    pub actor_atb: std::collections::HashMap<i32, i32>,
    pub actor_turns: std::collections::HashMap<i32, i32>,
    pub enemy_turns: Vec<i32>,
    pub last_command: std::collections::HashMap<i32, i32>,
    pub attribute_shift: std::collections::HashMap<(B, i32), i32>,
    pub combo: std::collections::HashMap<i32, (i32, i32)>,
    pub escape_attempts: i32,
    pub animation: Option<(i32, Vec<B>, i32, bool)>,
    pub force_flee: bool,
    pub target_enemy: Option<usize>,
    pub current_actor: i32,
    pub enemy_count_alive_at_start: usize,
}

impl Battle {
    pub fn ended(&self) -> bool {
        self.result.is_some()
    }
}

fn rank_rate(st: &lcf::State, rank: i32) -> i32 {
    match rank {
        0 => st.a_rate,
        1 => st.b_rate,
        2 => st.c_rate,
        3 => st.d_rate,
        _ => st.e_rate,
    }
}

impl Game {
    pub fn battle(&self) -> &Battle {
        self.battle.as_ref().expect("battle")
    }
    pub fn battle_mut(&mut self) -> &mut Battle {
        self.battle.as_mut().expect("battle")
    }
    pub fn start_battle(&mut self, args: BattleArgs) -> bool {
        let Some(troop) = elem(&self.db.troops, args.troop).cloned() else { return false };
        let db = self.db.clone();
        let mut enemies = Vec::new();
        for m in &troop.members {
            let Some(e) = elem(&db.enemies, m.enemy_id) else { continue };
            enemies.push(Enemy { id: e.id, hp: e.max_hp, sp: e.max_sp, hidden: m.invisible, x: m.x, y: m.y, ..Default::default() });
        }
        let background = args.background.clone().or_else(|| {
            let t = if args.terrain > 0 { args.terrain } else if self.has_map() {
                let (x, y) = self.player_pos();
                self.terrain_id(x, y)
            } else {
                1
            };
            let from_map = self.has_map().then(|| self.battle_back_for_map()).flatten();
            from_map.or_else(|| elem(&db.terrains, t).map(|t| self.text(&t.background_name)))
        });
        let n_pages = troop.pages.len();
        let n_enemies = enemies.len();
        self.battle = Some(Box::new(Battle {
            args,
            troop,
            enemies,
            turn: 0,
            result: None,
            interp: Interp::battle(),
            page_done: vec![false; n_pages],
            background,
            actor_defending: Vec::new(),
            actor_charged: Vec::new(),
            actor_atb: Default::default(),
            actor_turns: Default::default(),
            enemy_turns: vec![0; n_enemies],
            last_command: Default::default(),
            attribute_shift: Default::default(),
            combo: Default::default(),
            escape_attempts: 0,
            animation: None,
            force_flee: false,
            target_enemy: None,
            current_actor: 0,
            enemy_count_alive_at_start: n_enemies,
        }));
        self.s.inventory.battles += 1;
        true
    }
    fn battle_back_for_map(&self) -> Option<String> {
        let mut id = self.map().id;
        for _ in 0..32 {
            let info = elem(&self.tree.maps, id)?;
            match info.background_type {
                2 => return Some(self.text(&info.background_name)),
                1 => return None,
                _ => {}
            }
            if info.parent_map == 0 {
                return None;
            }
            id = info.parent_map;
        }
        None
    }

    // ---- battler queries ---------------------------------------------------------
    pub fn db_enemy(&self, i: usize) -> Option<&lcf::Enemy> {
        elem(&self.db.enemies, self.battle().enemies.get(i)?.id)
    }
    pub fn b_name(&self, b: B) -> String {
        match b {
            B::Actor(a) => self.actor_name(a),
            B::Enemy(i) => {
                let base = self.db_enemy(i).map(|e| self.text(&e.name)).unwrap_or_default();
                // Duplicate names get a letter suffix in 2000.
                let same: Vec<usize> = (0..self.battle().enemies.len()).filter(|&j| self.battle().enemies[j].id == self.battle().enemies[i].id).collect();
                if same.len() > 1 && !self.is2k3 {
                    let k = same.iter().position(|&j| j == i).unwrap_or(0);
                    format!("{base}{}", (b'A' + k as u8) as char)
                } else {
                    base
                }
            }
        }
    }
    pub fn b_hp(&self, b: B) -> i32 {
        match b {
            B::Actor(a) => self.hp(a),
            B::Enemy(i) => self.battle().enemies[i].hp,
        }
    }
    pub fn b_sp(&self, b: B) -> i32 {
        match b {
            B::Actor(a) => self.sp(a),
            B::Enemy(i) => self.battle().enemies[i].sp,
        }
    }
    pub fn b_max_hp(&self, b: B) -> i32 {
        match b {
            B::Actor(a) => self.max_hp(a),
            B::Enemy(i) => self.db_enemy(i).map_or(1, |e| e.max_hp),
        }
    }
    pub fn b_max_sp(&self, b: B) -> i32 {
        match b {
            B::Actor(a) => self.max_sp(a),
            B::Enemy(i) => self.db_enemy(i).map_or(0, |e| e.max_sp),
        }
    }
    pub fn b_states(&self, b: B) -> Vec<i32> {
        match b {
            B::Actor(a) => self.states(a),
            B::Enemy(i) => self.battle().enemies[i].states.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, _)| i as i32 + 1).collect(),
        }
    }
    pub fn b_has_state(&self, b: B, s: i32) -> bool {
        self.b_states(b).contains(&s)
    }
    pub fn b_dead(&self, b: B) -> bool {
        self.b_has_state(b, 1)
    }
    pub fn b_exists(&self, b: B) -> bool {
        match b {
            B::Actor(a) => self.in_party(a) && !self.is_dead(a),
            B::Enemy(i) => {
                let e = &self.battle().enemies[i];
                !e.hidden && !e.escaped && !self.b_dead(b)
            }
        }
    }
    fn state_param_factor(&self, b: B, which: usize) -> (i32, i32) {
        // Halve or double from states; the strongest wins.
        let mut num = 1;
        let mut den = 1;
        for s in self.b_states(b) {
            if let Some(st) = elem(&self.db.states, s) {
                let affects = [st.affect_attack, st.affect_defense, st.affect_spirit, st.affect_agility][which];
                if affects {
                    match st.affect_type {
                        0 => {
                            num = 1;
                            den = 2;
                        }
                        1 => {
                            num = 2;
                            den = 1;
                        }
                        _ => {}
                    }
                }
            }
        }
        (num, den)
    }
    /// Battle parameter (0 attack, 1 defense, 2 spirit, 3 agility).
    pub fn b_param(&self, b: B, which: usize) -> i32 {
        let base = match b {
            B::Actor(a) => self.base_param(a, which),
            B::Enemy(i) => {
                let e = self.db_enemy(i);
                e.map_or(1, |e| [e.attack, e.defense, e.spirit, e.agility][which]) + self.battle().enemies[i].mods[which]
            }
        };
        let (n, d) = self.state_param_factor(b, which);
        (base * n / d).clamp(1, 9999)
    }
    pub fn b_restriction(&self, b: B) -> i32 {
        self.b_states(b).iter().filter_map(|&s| elem(&self.db.states, s)).map(|s| s.restriction).max().unwrap_or(0)
    }
    pub fn b_can_act(&self, b: B) -> bool {
        self.b_exists(b) && self.b_restriction(b) != 1
    }
    fn hit_rate(&self, b: B) -> i32 {
        match b {
            B::Actor(a) => {
                let w = self.equipment_items(a).into_iter().find(|i| i.type_ == 1);
                w.map_or(90, |w| w.hit)
            }
            B::Enemy(i) => {
                if self.db_enemy(i).is_some_and(|e| e.miss) {
                    70
                } else {
                    90
                }
            }
        }
    }
    fn crit_chance(&self, b: B) -> i32 {
        match b {
            B::Actor(a) => {
                let base = self.db_actor(a).map_or(0, |d| if d.critical_hit { 100 / d.critical_hit_chance.max(1) } else { 0 });
                let bonus = self.equipment_items(a).iter().map(|i| i.critical_hit).max().unwrap_or(0);
                base + bonus
            }
            B::Enemy(i) => self.db_enemy(i).map_or(0, |e| if e.critical_hit { 100 / e.critical_hit_chance.max(1) } else { 0 }),
        }
    }
    fn prevents_critical(&self, b: B) -> bool {
        matches!(b, B::Actor(a) if self.equipment_items(a).iter().any(|i| i.prevent_critical))
    }
    fn raises_evasion(&self, b: B) -> bool {
        matches!(b, B::Actor(a) if self.equipment_items(a).iter().any(|i| i.raise_evasion))
    }
    fn ignores_evasion(&self, b: B) -> bool {
        matches!(b, B::Actor(a) if self.equipment_items(a).iter().any(|i| i.type_ == 1 && i.ignore_evasion))
    }
    fn evades_physical(&self, b: B) -> bool {
        self.b_states(b).iter().filter_map(|&s| elem(&self.db.states, s)).any(|s| s.avoid_attacks)
    }
    fn hit_modifier_from_states(&self, b: B) -> i32 {
        self.b_states(b).iter().filter_map(|&s| elem(&self.db.states, s)).map(|s| s.reduce_hit_ratio).min().unwrap_or(100)
    }
    fn is_defending(&self, b: B) -> bool {
        match b {
            B::Actor(a) => self.battle().actor_defending.contains(&a),
            B::Enemy(i) => self.battle().enemies[i].defending,
        }
    }
    fn strong_defense(&self, b: B) -> bool {
        match b {
            B::Actor(a) => self.actor(a).is_some_and(|s| s.super_guard),
            B::Enemy(_) => false,
        }
    }
    fn attribute_rank(&self, b: B, attr: i32) -> i32 {
        let base = match b {
            B::Actor(a) => {
                let ranks = self.class_of(a).map(|c| c.attribute_ranks.clone()).or_else(|| self.db_actor(a).map(|d| d.attribute_ranks.clone())).unwrap_or_default();
                // Armor resistances shift the rank by one step.
                let mut r = i32::from(*ranks.get(attr as usize - 1).unwrap_or(&2));
                if self.equipment_items(a).iter().any(|i| i.type_ >= 2 && i.attribute_set.get(attr as usize - 1).copied().unwrap_or(false)) {
                    r += 1;
                }
                r
            }
            B::Enemy(i) => self.db_enemy(i).map_or(2, |e| i32::from(*e.attribute_ranks.get(attr as usize - 1).unwrap_or(&2))),
        };
        let shift = self.battle.as_ref().and_then(|bt| bt.attribute_shift.get(&(b, attr)).copied()).unwrap_or(0);
        (base + shift).clamp(0, 4)
    }
    fn attribute_multiplier(&self, effect: i32, target: B, sets: &[&[bool]]) -> i32 {
        let n = sets.iter().map(|s| s.len()).max().unwrap_or(0);
        let (mut physical, mut magical) = (i32::MIN, i32::MIN);
        for i in 0..n {
            if !sets.iter().any(|s| s.get(i).copied().unwrap_or(false)) {
                continue;
            }
            let id = i as i32 + 1;
            let Some(attr) = elem(&self.db.attributes, id) else { break };
            let rank = self.attribute_rank(target, id);
            let m = [attr.a_rate, attr.b_rate, attr.c_rate, attr.d_rate, attr.e_rate][rank as usize];
            if attr.type_ == 0 {
                physical = physical.max(m);
            } else {
                magical = magical.max(m);
            }
        }
        let limit = if self.is2k3 { i32::MIN } else { -1 };
        if physical > limit && magical > limit {
            if physical >= 0 && magical >= 0 { magical * (physical * effect / 100) / 100 } else { effect * physical.max(magical) / 100 }
        } else if physical > limit {
            physical * effect / 100
        } else if magical > limit {
            magical * effect / 100
        } else {
            effect
        }
    }
    fn variance(&mut self, base: i32, var: i32) -> i32 {
        if var > 0 && base > 0 {
            let adj = (var * base / 10).max(1);
            base + self.rng.range(0, adj) - adj / 2
        } else {
            base
        }
    }
    fn state_rate(&self, b: B, state: i32) -> i32 {
        let Some(st) = elem(&self.db.states, state) else { return 0 };
        let rank = match b {
            B::Actor(a) => {
                let ranks = self.class_of(a).map(|c| c.state_ranks.clone()).or_else(|| self.db_actor(a).map(|d| d.state_ranks.clone())).unwrap_or_default();
                let mut r = i32::from(*ranks.get(state as usize - 1).unwrap_or(&2));
                if self.equipment_items(a).iter().any(|i| i.type_ >= 2 && i.state_set.get(state as usize - 1).copied().unwrap_or(false)) {
                    r = 4;
                }
                r
            }
            B::Enemy(i) => self.db_enemy(i).map_or(1, |e| i32::from(*e.state_ranks.get(state as usize - 1).unwrap_or(&1))),
        };
        rank_rate(st, rank)
    }
    pub fn b_add_state(&mut self, b: B, state: i32) {
        match b {
            B::Actor(a) => self.add_state(a, state),
            B::Enemy(i) => {
                let n = self.db.states.len();
                let hold = elem(&self.db.states, state).map_or(1, |s| s.hold_turn.max(1)) as i16;
                let e = &mut self.battle_mut().enemies[i];
                if e.states.len() < n {
                    e.states.resize(n, 0);
                }
                if state == 1 {
                    e.states.iter_mut().for_each(|s| *s = 0);
                    e.hp = 0;
                }
                if let Some(s) = e.states.get_mut(state as usize - 1) {
                    *s = hold;
                }
            }
        }
    }
    pub fn b_remove_state(&mut self, b: B, state: i32) {
        match b {
            B::Actor(a) => self.remove_state(a, state),
            B::Enemy(i) => {
                let e = &mut self.battle_mut().enemies[i];
                if let Some(s) = e.states.get_mut(state as usize - 1) {
                    *s = 0;
                }
                if state == 1 && e.hp == 0 {
                    e.hp = 1;
                }
            }
        }
    }
    pub fn b_set_hp(&mut self, b: B, v: i32) {
        let max = self.b_max_hp(b);
        match b {
            B::Actor(a) => self.set_hp(a, v),
            B::Enemy(i) => {
                let e = &mut self.battle_mut().enemies[i];
                e.hp = v.clamp(0, max);
                if e.hp == 0 {
                    self.b_add_state(b, 1);
                }
            }
        }
    }
    pub fn b_set_sp(&mut self, b: B, v: i32) {
        let max = self.b_max_sp(b);
        match b {
            B::Actor(a) => self.set_sp(a, v),
            B::Enemy(i) => self.battle_mut().enemies[i].sp = v.clamp(0, max),
        }
    }
    pub fn party_battlers(&self) -> Vec<B> {
        self.party().into_iter().map(B::Actor).collect()
    }
    pub fn enemy_battlers(&self) -> Vec<B> {
        (0..self.battle().enemies.len()).map(B::Enemy).collect()
    }
    pub fn allies_of(&self, b: B) -> Vec<B> {
        match b {
            B::Actor(_) => self.party_battlers(),
            B::Enemy(_) => self.enemy_battlers(),
        }
    }
    pub fn opponents_of(&self, b: B) -> Vec<B> {
        match b {
            B::Actor(_) => self.enemy_battlers(),
            B::Enemy(_) => self.party_battlers(),
        }
    }
    pub fn random_target(&mut self, among: &[B]) -> Option<B> {
        let alive: Vec<B> = among.iter().copied().filter(|&b| self.b_exists(b)).collect();
        if alive.is_empty() {
            return None;
        }
        let i = self.rng.range(0, alive.len() as i32 - 1) as usize;
        Some(alive[i])
    }

    // ---- skills ------------------------------------------------------------------
    pub fn skill_cost(&self, b: B, skill: &lcf::Skill) -> i32 {
        let half = matches!(b, B::Actor(a) if self.equipment_items(a).iter().any(|i| i.half_sp_cost));
        let div = if half { 2 } else { 1 };
        if self.is2k3 && skill.sp_type == 1 { self.b_max_sp(b) * skill.sp_percent / 100 / div } else { (skill.sp_cost + i32::from(half)) / div }
    }
    pub fn skill_usable(&self, b: B, skill_id: i32, in_battle: bool) -> bool {
        let Some(sk) = elem(&self.db.skills, skill_id) else { return false };
        if self.skill_cost(b, sk) > self.b_sp(b) {
            return false;
        }
        for s in self.b_states(b) {
            if let Some(st) = elem(&self.db.states, s) {
                if st.restrict_skill && sk.physical_rate >= st.restrict_skill_level {
                    return false;
                }
                if st.restrict_magic && sk.magical_rate >= st.restrict_magic_level {
                    return false;
                }
            }
        }
        match sk.type_ {
            1 => !in_battle && self.s.system.teleport_allowed && self.s.targets.iter().any(|t| t.id > 0),
            2 => !in_battle && self.s.system.escape_allowed && self.s.targets.iter().any(|t| t.id == 0),
            3 => {
                if in_battle {
                    sk.occasion_battle
                } else {
                    sk.occasion_field
                }
            }
            _ => {
                if in_battle {
                    true
                } else {
                    !(sk.scope == 0 || sk.scope == 1) && (sk.affect_hp || sk.affect_sp || sk.state_effects.iter().any(|&e| e))
                }
            }
        }
    }
    pub fn skill_targets_allies(skill: &lcf::Skill) -> bool {
        skill.scope >= 2
    }

    // ---- action resolution -------------------------------------------------------
    /// Resolves `act` from `src` and applies its effects.
    pub fn execute_action(&mut self, src: B, act: Act) -> Outcome {
        let mut o = Outcome::default();
        let name = self.b_name(src);
        let t = |g: &Game, f: fn(&lcf::Terms) -> &lcf::Bytes, d: &str| g.term(f, d);
        match act {
            Act::Defend => {
                match src {
                    B::Actor(a) => self.battle_mut().actor_defending.push(a),
                    B::Enemy(i) => self.battle_mut().enemies[i].defending = true,
                }
                o.lines.push(format!("{name}{}", t(self, |t| &t.defending, " is defending.")));
            }
            Act::Observe => o.lines.push(format!("{name}{}", t(self, |t| &t.observing, " is observing."))),
            Act::Charge => {
                if let B::Enemy(i) = src {
                    self.battle_mut().enemies[i].charged = true;
                }
                o.lines.push(format!("{name}{}", t(self, |t| &t.focus, " is focusing.")));
            }
            Act::Nothing | Act::RowChange => {}
            Act::Escape => {
                if let B::Enemy(i) = src {
                    self.battle_mut().enemies[i].escaped = true;
                    o.lines.push(format!("{name}{}", t(self, |t| &t.enemy_escape, " escaped.")));
                    o.sounds.push(SystemSe::Escape);
                }
            }
            Act::Transform(id) => {
                if let B::Enemy(i) = src
                    && let Some(e) = elem(&self.db.enemies, id)
                {
                    let (hp, sp) = (e.max_hp, e.max_sp);
                    let en = &mut self.battle_mut().enemies[i];
                    en.id = id;
                    en.hp = en.hp.min(hp);
                    en.sp = en.sp.min(sp);
                    o.lines.push(format!("{name}{}", t(self, |t| &t.enemy_transform, " transformed.")));
                }
            }
            Act::SelfDestruct => {
                o.lines.push(format!("{name}{}", t(self, |t| &t.autodestruction, " self-destructs!")));
                for target in self.opponents_of(src) {
                    if !self.b_exists(target) {
                        continue;
                    }
                    let atk = self.b_param(src, 0);
                    let def = self.b_param(target, 1);
                    let dmg = (atk - def / 2).max(0);
                    let dmg = self.variance(dmg, 4);
                    self.apply_damage(src, target, dmg, false, &mut o);
                }
                if let B::Enemy(i) = src {
                    self.battle_mut().enemies[i].hidden = true;
                    self.b_add_state(src, 1);
                }
            }
            Act::Attack(target) | Act::DualAttack(target) => {
                let hits = if matches!(act, Act::DualAttack(_)) { 2 } else { self.attack_count(src) };
                let all = matches!(src, B::Actor(a) if self.equipment_items(a).iter().any(|i| i.type_ == 1 && i.attack_all));
                let targets = if all { self.opponents_of(src).into_iter().filter(|&b| self.b_exists(b)).collect() } else { vec![self.retarget(src, target)] };
                o.lines.push(format!("{name}{}", t(self, |t| &t.attacking, " attacks!")));
                if let B::Actor(a) = src {
                    let anim = self.equipment_items(a).into_iter().find(|i| i.type_ == 1).map(|w| w.animation_id).unwrap_or_else(|| self.db_actor(a).map_or(1, |d| d.unarmed_animation));
                    o.animation = Some((anim, targets.clone()));
                } else {
                    o.sounds.push(SystemSe::EnemyAttack);
                }
                for _ in 0..hits {
                    for &target in &targets {
                        if self.b_exists(target) {
                            self.normal_attack(src, target, &mut o);
                        }
                    }
                }
            }
            Act::Random(allies) => {
                let pool = if allies { self.allies_of(src) } else { self.opponents_of(src) };
                if let Some(target) = self.random_target(&pool) {
                    o.lines.push(format!("{name}{}", t(self, |t| &t.attacking, " attacks!")));
                    self.normal_attack(src, target, &mut o);
                }
            }
            Act::Skill(id, targets) => self.use_skill(src, id, targets, &mut o, None),
            Act::Item(id, targets) => {
                let Some(item) = elem(&self.db.items, id).cloned() else { return o };
                if matches!(src, B::Actor(_)) {
                    if self.item_count(id) == 0 {
                        return o;
                    }
                    self.consume_item(id);
                }
                if item.type_ == 9 || (item.type_ == 1 && item.use_skill) || (item.type_ >= 2 && item.type_ <= 5 && item.use_skill) {
                    self.use_skill(src, item.skill_id, targets, &mut o, Some(&item));
                } else if item.type_ == 10 {
                    o.lines.push(format!("{name}{}{}", self.text(&item.name), t(self, |t| &t.use_item, " used.")));
                    self.set_switch(item.switch_id, true);
                } else {
                    o.lines.push(format!("{name}{}{}", self.text(&item.name), t(self, |t| &t.use_item, " used.")));
                    o.sounds.push(SystemSe::UseItem);
                    for target in targets {
                        self.apply_item(target, &item, &mut o);
                    }
                }
            }
        }
        o
    }
    fn attack_count(&self, b: B) -> i32 {
        match b {
            B::Actor(a) => self.equipment_items(a).into_iter().find(|i| i.type_ == 1).map_or(1, |w| if w.dual_attack { 2 } else { 1 }),
            B::Enemy(_) => 1,
        }
    }
    fn retarget(&mut self, src: B, target: B) -> B {
        if self.b_exists(target) {
            return target;
        }
        let pool = if std::mem::discriminant(&src) == std::mem::discriminant(&target) { self.allies_of(src) } else { self.opponents_of(src) };
        self.random_target(&pool).unwrap_or(target)
    }
    fn normal_attack(&mut self, src: B, target: B, o: &mut Outcome) {
        let mut to_hit = self.hit_rate(src);
        let hit = if self.evades_physical(target) {
            false
        } else if !self.b_can_act(target) {
            true
        } else {
            to_hit = to_hit * self.hit_modifier_from_states(src) / 100;
            if !self.ignores_evasion(src) {
                let sa = self.b_param(src, 3).max(1) as f32;
                let ta = self.b_param(target, 3) as f32;
                to_hit = 100 - ((100 - to_hit) as f32 * (1. + (ta / sa - 1.) / 2.)) as i32;
                if self.raises_evasion(target) {
                    to_hit -= 25;
                }
            }
            self.rng.range(0, 99) < to_hit
        };
        if !hit {
            o.lines.push(format!("{}{}", self.b_name(target), self.term(|t| &t.dodge, " dodged.")));
            o.sounds.push(SystemSe::Evasion);
            o.damages.push((target, -1, false));
            return;
        }
        let mut crit = self.crit_chance(src);
        if self.prevents_critical(target) || std::mem::discriminant(&src) == std::mem::discriminant(&target) {
            crit = 0;
        }
        let is_crit = self.rng.range(0, 99) < crit;
        let atk = self.b_param(src, 0);
        let def = self.b_param(target, 1);
        let mut dmg = (atk / 2 - def / 4).max(0);
        let sets: Vec<Vec<bool>> = match src {
            B::Actor(a) => self.equipment_items(a).into_iter().filter(|i| i.type_ == 1).map(|i| i.attribute_set.clone()).collect(),
            B::Enemy(_) => Vec::new(),
        };
        let refs: Vec<&[bool]> = sets.iter().map(|v| v.as_slice()).collect();
        dmg = self.attribute_multiplier(dmg, target, &refs);
        let charged = matches!(src, B::Enemy(i) if std::mem::take(&mut self.battle_mut().enemies[i].charged));
        if is_crit {
            dmg *= 3;
            o.critical = true;
            o.lines.push(match src {
                B::Actor(_) => self.term(|t| &t.actor_critical, "A critical hit!"),
                B::Enemy(_) => self.term(|t| &t.enemy_critical, "A critical hit!"),
            });
        } else if charged {
            dmg *= 2;
        }
        dmg = self.variance(dmg, 4);
        if self.is_defending(target) {
            dmg /= 2;
            if self.strong_defense(target) {
                dmg /= 2;
            }
        }
        self.apply_damage(src, target, dmg, is_crit, o);
        // Weapon state infliction.
        if let B::Actor(a) = src {
            let weapons: Vec<lcf::Item> = self.equipment_items(a).into_iter().filter(|i| i.type_ == 1).cloned().collect();
            for w in weapons {
                for (si, &on) in w.state_set.iter().enumerate() {
                    if on && self.b_exists(target) {
                        let p = w.state_chance * self.state_rate(target, si as i32 + 1) / 100;
                        if self.rng.range(0, 99) < p {
                            self.inflict(target, si as i32 + 1, o);
                        }
                    }
                }
            }
        }
    }
    fn apply_damage(&mut self, _src: B, target: B, dmg: i32, crit: bool, o: &mut Outcome) {
        let name = self.b_name(target);
        if dmg <= 0 {
            o.lines.push(match target {
                B::Actor(_) => format!("{name}{}", self.term(|t| &t.actor_undamaged, " took no damage.")),
                B::Enemy(_) => format!("{name}{}", self.term(|t| &t.enemy_undamaged, " took no damage.")),
            });
            o.damages.push((target, 0, crit));
            return;
        }
        let hp = self.b_hp(target);
        self.b_set_hp(target, hp - dmg);
        o.damages.push((target, dmg, crit));
        o.flash_targets.push(target);
        match target {
            B::Actor(_) => {
                o.sounds.push(SystemSe::ActorDamaged);
                o.lines.push(self.damage_line(&name, dmg, true));
            }
            B::Enemy(_) => {
                o.sounds.push(SystemSe::EnemyDamaged);
                o.lines.push(self.damage_line(&name, dmg, false));
            }
        }
        // Damage can release states.
        for s in self.b_states(target) {
            if let Some(st) = elem(&self.db.states, s)
                && st.release_by_damage > 0
                && s != 1
                && self.rng.range(0, 99) < st.release_by_damage
            {
                self.b_remove_state(target, s);
            }
        }
        if self.b_dead(target) {
            o.killed.push(target);
            o.lines.push(match target {
                B::Actor(_) => format!("{name}{}", elem(&self.db.states, 1).map(|s| self.text(&s.message_actor)).unwrap_or_default()),
                B::Enemy(_) => format!("{name}{}", elem(&self.db.states, 1).map(|s| self.text(&s.message_enemy)).unwrap_or_default()),
            });
            if matches!(target, B::Enemy(_)) {
                o.sounds.push(SystemSe::EnemyKill);
            }
        }
    }
    fn damage_line(&self, name: &str, dmg: i32, actor: bool) -> String {
        let term = if actor { self.term(|t| &t.actor_damaged, " damage.") } else { self.term(|t| &t.enemy_damaged, " damage.") };
        self.value_message(name, dmg, &term, if actor { "は " } else { "に " })
    }
    /// "<name><particle><value><term>", or placeholder terms (%S %V %U).
    pub fn value_message(&self, name: &str, value: i32, term: &str, particle: &str) -> String {
        if term.contains("%S") || term.contains("%V") {
            return term.replace("%S", name).replace("%V", &value.to_string()).replace("%U", &self.term(|t| &t.health_points, "HP"));
        }
        // Japanese terms read "<name>は <n> <term>"; translated terms carry their own words.
        if self.enc == encoding_rs::SHIFT_JIS && !term.is_ascii() { format!("{name}{particle}{value} {term}") } else { format!("{name} {value}{term}") }
    }
    fn inflict(&mut self, target: B, state: i32, o: &mut Outcome) {
        if self.b_has_state(target, state) {
            return;
        }
        self.b_add_state(target, state);
        let name = self.b_name(target);
        if let Some(st) = elem(&self.db.states, state) {
            let m = match target {
                B::Actor(_) => self.text(&st.message_actor),
                B::Enemy(_) => self.text(&st.message_enemy),
            };
            if !m.is_empty() {
                o.lines.push(format!("{name}{m}"));
            }
        }
        if state == 1 {
            o.killed.push(target);
        }
    }
    fn use_skill(&mut self, src: B, id: i32, mut targets: Vec<B>, o: &mut Outcome, item: Option<&lcf::Item>) {
        let Some(sk) = elem(&self.db.skills, id).cloned() else { return };
        let name = self.b_name(src);
        if item.is_none() {
            let cost = self.skill_cost(src, &sk);
            let sp = self.b_sp(src);
            self.b_set_sp(src, sp - cost);
        }
        let m1 = item.map(|i| format!("{}{}", self.text(&i.name), self.term(|t| &t.use_item, " used."))).unwrap_or_else(|| self.text(&sk.using_message1));
        o.lines.push(format!("{name}{m1}"));
        let m2 = self.text(&sk.using_message2);
        if !m2.is_empty() && item.is_none() {
            o.lines.push(m2);
        }
        o.animation = Some((sk.animation_id, targets.clone()));
        self.play_se(&sk.sound_effect);
        if sk.type_ == 3 {
            self.set_switch(sk.switch_id, true);
            return;
        }
        if targets.is_empty() {
            targets = match sk.scope {
                0 => self.opponents_of(src).into_iter().filter(|&b| self.b_exists(b)).take(1).collect(),
                1 => self.opponents_of(src),
                2 => vec![src],
                3 => vec![src],
                _ => self.allies_of(src),
            };
        }
        let allies = Self::skill_targets_allies(&sk);
        for target in targets {
            let revive = sk.state_effects.first().copied().unwrap_or(false) && allies && !sk.reverse_state_effect;
            if !self.b_exists(target) && !(revive && self.b_dead(target)) {
                continue;
            }
            let mut to_hit = if sk.hit == -1 { self.hit_rate(src) } else { sk.hit };
            if sk.failure_message == 3 && !allies && self.b_can_act(target) {
                to_hit = to_hit * self.hit_modifier_from_states(src) / 100;
                let sa = self.b_param(src, 3).max(1) as f32;
                let ta = self.b_param(target, 3) as f32;
                to_hit = 100 - ((100 - to_hit) as f32 * (1. + (ta / sa - 1.) / 2.)) as i32;
                if self.raises_evasion(target) {
                    to_hit -= 25;
                }
            }
            if self.rng.range(0, 99) >= to_hit {
                let msg = match sk.failure_message {
                    1 => self.term(|t| &t.skill_failure_b, " resisted."),
                    2 => self.term(|t| &t.skill_failure_c, " was unaffected."),
                    3 => self.term(|t| &t.dodge, " dodged."),
                    _ => self.term(|t| &t.skill_failure_a, " is unaffected."),
                };
                o.lines.push(format!("{}{msg}", self.b_name(target)));
                o.damages.push((target, -1, false));
                continue;
            }
            let mut effect = sk.power + sk.physical_rate * self.b_param(src, 0) / 20 + sk.magical_rate * self.b_param(src, 2) / 40;
            if !allies && !sk.ignore_defense {
                effect -= sk.physical_rate * self.b_param(target, 1) / 40 + sk.magical_rate * self.b_param(target, 2) / 80;
            }
            effect = effect.max(0);
            effect = self.attribute_multiplier(effect, target, &[sk.attribute_effects.as_slice()]);
            effect = self.variance(effect, sk.variance);
            let tname = self.b_name(target);
            if allies {
                if sk.affect_hp && effect > 0 && !self.b_dead(target) {
                    let hp = self.b_hp(target);
                    self.b_set_hp(target, hp + effect);
                    let term = self.term(|t| &t.hp_recovery, " recovered.");
                    o.lines.push(self.value_message(&tname, effect, &term, "の"));
                    o.damages.push((target, -effect - 1, false));
                }
                if sk.affect_sp && effect > 0 {
                    let sp = self.b_sp(target);
                    self.b_set_sp(target, sp + effect);
                }
                for (si, &on) in sk.state_effects.iter().enumerate() {
                    let s = si as i32 + 1;
                    if !on {
                        continue;
                    }
                    if sk.reverse_state_effect {
                        self.inflict(target, s, o);
                    } else if self.b_has_state(target, s) {
                        self.b_remove_state(target, s);
                        if s == 1 {
                            let mh = self.b_max_hp(target);
                            self.b_set_hp(target, (effect.max(1)).min(mh).max(1));
                        }
                        if let Some(st) = elem(&self.db.states, s) {
                            let m = self.text(&st.message_recovery);
                            if !m.is_empty() {
                                o.lines.push(format!("{tname}{m}"));
                            }
                        }
                    }
                }
            } else {
                if sk.affect_hp {
                    let mut dmg = effect;
                    if self.is_defending(target) {
                        dmg /= 2;
                    }
                    if sk.absorb_damage {
                        let hp = self.b_hp(src);
                        self.b_set_hp(src, hp + dmg.min(self.b_hp(target)));
                    }
                    self.apply_damage(src, target, dmg, false, o);
                }
                if sk.affect_sp && self.b_exists(target) {
                    let sp = self.b_sp(target);
                    let d = effect.min(sp);
                    self.b_set_sp(target, sp - d);
                    if sk.absorb_damage {
                        let ssp = self.b_sp(src);
                        self.b_set_sp(src, ssp + d);
                    }
                }
                for (which, on) in [sk.affect_attack, sk.affect_defense, sk.affect_spirit, sk.affect_agility].into_iter().enumerate() {
                    if on && let B::Enemy(i) = target {
                        let cut = effect.min(self.b_param(target, which) / 2);
                        self.battle_mut().enemies[i].mods[which] -= cut;
                    }
                }
                for (si, &on) in sk.state_effects.iter().enumerate() {
                    let s = si as i32 + 1;
                    if !on || !self.b_exists(target) && s != 1 {
                        continue;
                    }
                    if sk.reverse_state_effect {
                        self.b_remove_state(target, s);
                    } else {
                        let p = sk.hit * self.state_rate(target, s) / 100;
                        if self.rng.range(0, 99) < p {
                            self.inflict(target, s, o);
                        }
                    }
                }
                if sk.affect_attr_defence {
                    for (ai, &on) in sk.attribute_effects.iter().enumerate() {
                        if on {
                            let key = (target, ai as i32 + 1);
                            let e = self.battle_mut().attribute_shift.entry(key).or_insert(0);
                            *e = (*e + if sk.reverse_state_effect { -1 } else { 1 }).clamp(-1, 1);
                        }
                    }
                }
            }
        }
    }
    pub fn apply_item(&mut self, target: B, item: &lcf::Item, o: &mut Outcome) {
        let name = self.b_name(target);
        match item.type_ {
            6 => {
                let dead = self.b_dead(target);
                if item.ko_only && !dead {
                    return;
                }
                for (si, &on) in item.state_set.iter().enumerate() {
                    if on && self.b_has_state(target, si as i32 + 1) {
                        self.b_remove_state(target, si as i32 + 1);
                    }
                }
                if dead && !self.b_dead(target) {
                    self.b_set_hp(target, 1);
                }
                if self.b_dead(target) {
                    return;
                }
                let mh = self.b_max_hp(target);
                let ms = self.b_max_sp(target);
                let hp = mh * item.recover_hp_rate / 100 + item.recover_hp;
                let sp = ms * item.recover_sp_rate / 100 + item.recover_sp;
                if hp > 0 {
                    let cur = self.b_hp(target);
                    self.b_set_hp(target, cur + hp);
                    o.damages.push((target, -hp - 1, false));
                    let term = self.term(|t| &t.hp_recovery, " recovered.");
                    o.lines.push(self.value_message(&name, hp, &term, "の"));
                }
                if sp > 0 {
                    let cur = self.b_sp(target);
                    self.b_set_sp(target, cur + sp);
                }
            }
            7 => {
                if let B::Actor(a) = target {
                    if item.skill_id > 0 {
                        self.learn_skill(a, item.skill_id);
                    }
                }
            }
            8 => {
                if let B::Actor(a) = target
                    && let Some(s) = self.actor_mut(a)
                {
                    s.hp_mod += item.max_hp_points;
                    s.sp_mod += item.max_sp_points;
                    s.attack_mod += item.atk_points2;
                    s.defense_mod += item.def_points2;
                    s.spirit_mod += item.spi_points2;
                    s.agility_mod += item.agi_points2;
                }
            }
            _ => {}
        }
    }

    // ---- turn processing ---------------------------------------------------------
    /// End-of-turn state processing for one battler; returns messages.
    pub fn battler_turn_end(&mut self, b: B) -> Vec<String> {
        let mut lines = Vec::new();
        let db = self.db.clone();
        for s in self.b_states(b) {
            let Some(st) = elem(&db.states, s) else { continue };
            if !self.b_exists(b) && s != 1 {
                break;
            }
            // Turn countdown and release probability.
            let left = match b {
                B::Actor(a) => self.actor(a).and_then(|x| x.status.get(s as usize - 1)).map_or(0, |&n| i32::from(n)),
                B::Enemy(i) => self.battle().enemies[i].states.get(s as usize - 1).map_or(0, |&n| i32::from(n)),
            };
            if s != 1 && left > 0 {
                let next = (left - 1).max(1);
                match b {
                    B::Actor(a) => {
                        if let Some(x) = self.actor_mut(a)
                            && let Some(v) = x.status.get_mut(s as usize - 1)
                        {
                            *v = next as i16;
                        }
                    }
                    B::Enemy(i) => {
                        if let Some(v) = self.battle_mut().enemies[i].states.get_mut(s as usize - 1) {
                            *v = next as i16;
                        }
                    }
                }
                if left <= 1 && self.rng.range(0, 99) < st.auto_release_prob {
                    self.b_remove_state(b, s);
                    let m = self.text(&st.message_recovery);
                    if !m.is_empty() {
                        lines.push(format!("{}{m}", self.b_name(b)));
                    }
                    continue;
                }
            }
            if st.hp_change_type != 0 && self.b_exists(b) {
                let v = self.b_max_hp(b) * st.hp_change_max / 100 + st.hp_change_val;
                let hp = self.b_hp(b);
                if st.hp_change_type == 1 {
                    self.b_set_hp(b, hp + v);
                } else {
                    self.b_set_hp(b, (hp - v).max(1));
                }
            }
            if st.sp_change_type != 0 && self.b_exists(b) {
                let v = self.b_max_sp(b) * st.sp_change_max / 100 + st.sp_change_val;
                let sp = self.b_sp(b);
                self.b_set_sp(b, if st.sp_change_type == 1 { sp + v } else { sp - v });
            }
        }
        lines
    }
    /// Escape probability (percent) for the party.
    pub fn escape_chance(&self) -> i32 {
        let alive_enemies: Vec<B> = self.enemy_battlers().into_iter().filter(|&b| self.b_exists(b)).collect();
        if alive_enemies.is_empty() {
            return 100;
        }
        let avg = |v: &[B]| v.iter().map(|&b| self.b_param(b, 3)).sum::<i32>() as f32 / v.len().max(1) as f32;
        let party: Vec<B> = self.party_battlers().into_iter().filter(|&b| self.b_exists(b)).collect();
        let (pa, ea) = (avg(&party), avg(&alive_enemies));
        let attempts = self.battle().escape_attempts;
        ((1.5 - ea / pa.max(1.)) * 100. + attempts as f32 * 10.) as i32
    }
    pub fn all_enemies_gone(&self) -> bool {
        self.enemy_battlers().iter().all(|&b| !self.b_exists(b))
    }
    /// Victory rewards; returns the messages.
    pub fn victory_rewards(&mut self) -> Vec<String> {
        let mut exp = 0;
        let mut gold = 0;
        let mut drops = Vec::new();
        for i in 0..self.battle().enemies.len() {
            let e = &self.battle().enemies[i];
            if e.hidden || e.escaped {
                continue;
            }
            let Some(d) = self.db_enemy(i).cloned() else { continue };
            exp += d.exp;
            gold += d.gold;
            if d.drop_id > 0 && self.rng.range(0, 99) < d.drop_prob {
                drops.push(d.drop_id);
            }
        }
        let mut lines = vec![self.term(|t| &t.victory, "Victory!")];
        if exp > 0 {
            lines.push(format!("{exp}{}", self.term(|t| &t.exp_received, " EXP received.")));
        }
        if gold > 0 {
            lines.push(format!("{}{gold}{}{}", self.term(|t| &t.gold_recieved_a, ""), self.term(|t| &t.gold, "G"), self.term(|t| &t.gold_recieved_b, " obtained.")));
        }
        self.add_gold(gold);
        for d in drops {
            self.add_item(d, 1);
            let name = elem(&self.db.items, d).map(|i| self.text(&i.name)).unwrap_or_default();
            lines.push(format!("{name}{}", self.term(|t| &t.item_recieved, " found.")));
        }
        for a in self.party() {
            if !self.is_dead(a) {
                let e = self.exp(a);
                let mut msgs = Vec::new();
                self.change_exp(a, e.saturating_add(exp), Some(&mut msgs));
                lines.extend(msgs);
            }
        }
        self.s.inventory.victories += 1;
        lines
    }

    // ---- enemy decisions ---------------------------------------------------------
    pub fn choose_enemy_action(&mut self, i: usize) -> Act {
        let src = B::Enemy(i);
        let Some(e) = self.db_enemy(i).cloned() else { return Act::Nothing };
        let restriction = self.b_restriction(src);
        if restriction == 1 {
            return Act::Nothing;
        }
        if restriction >= 2 {
            return Act::Random(restriction == 3);
        }
        let mut prios: Vec<i32> = e.actions.iter().map(|a| if self.enemy_action_valid(i, a) { a.rating } else { 0 }).collect();
        let max = prios.iter().copied().max().unwrap_or(0);
        if max > 0 {
            for p in &mut prios {
                if *p > 0 {
                    *p = (*p - max + 10).max(0);
                }
            }
        }
        let sum: i32 = prios.iter().sum();
        if sum == 0 {
            return Act::Nothing;
        }
        let mut which = self.rng.range(0, sum - 1);
        let mut chosen = &e.actions[0];
        for (k, a) in e.actions.iter().enumerate() {
            chosen = a;
            which -= prios[k];
            if which < 0 {
                break;
            }
        }
        if chosen.switch_on {
            self.set_switch(chosen.switch_on_id, true);
        }
        if chosen.switch_off {
            self.set_switch(chosen.switch_off_id, false);
        }
        match chosen.kind {
            1 => {
                let Some(sk) = elem(&self.db.skills, chosen.skill_id).cloned() else { return Act::Nothing };
                let targets = match sk.scope {
                    0 => self.random_target(&self.opponents_of(src)).into_iter().collect(),
                    1 => self.opponents_of(src).into_iter().filter(|&b| self.b_exists(b)).collect(),
                    2 => vec![src],
                    3 => {
                        let allies: Vec<B> = self.allies_of(src);
                        self.random_target(&allies).into_iter().collect()
                    }
                    _ => self.allies_of(src).into_iter().filter(|&b| self.b_exists(b)).collect(),
                };
                Act::Skill(chosen.skill_id, targets)
            }
            2 => Act::Transform(chosen.enemy_id),
            _ => match chosen.basic {
                0 => self.random_target(&self.opponents_of(src)).map_or(Act::Nothing, Act::Attack),
                1 => self.random_target(&self.opponents_of(src)).map_or(Act::Nothing, Act::DualAttack),
                2 => Act::Defend,
                3 => Act::Observe,
                4 => Act::Charge,
                5 => Act::SelfDestruct,
                6 => Act::Escape,
                _ => Act::Nothing,
            },
        }
    }
    fn enemy_action_valid(&self, i: usize, a: &lcf::EnemyAction) -> bool {
        let src = B::Enemy(i);
        if a.kind == 1 && !self.skill_usable(src, a.skill_id, true) {
            return false;
        }
        let turn = self.battle().turn;
        let (p1, p2) = (a.condition_param1, a.condition_param2);
        match a.condition_type {
            0 => true,
            1 => self.switch(a.switch_id),
            2 => check_turns(turn, p2, p1),
            3 => {
                let n = self.enemy_battlers().iter().filter(|&&b| self.b_exists(b)).count() as i32;
                (p1..=p2).contains(&n)
            }
            4 => {
                let hp = self.b_hp(src) * 100 / self.b_max_hp(src).max(1);
                (p1..=p2).contains(&hp)
            }
            5 => {
                let ms = self.b_max_sp(src);
                let sp = if ms > 0 { self.b_sp(src) * 100 / ms } else { 0 };
                (p1..=p2).contains(&sp)
            }
            6 => {
                let party = self.party();
                let avg = if party.is_empty() { 0 } else { party.iter().map(|&a| self.level(a)).sum::<i32>() / party.len() as i32 };
                (p1..=p2).contains(&avg)
            }
            7 => {
                let party = self.party();
                let fatigue = if party.is_empty() {
                    0
                } else {
                    let (mut hp, mut mhp, mut sp, mut msp) = (0, 0, 0, 0);
                    for &a in &party {
                        hp += self.hp(a);
                        mhp += self.max_hp(a);
                        sp += self.sp(a);
                        msp += self.max_sp(a);
                    }
                    100 - (200 * hp / mhp.max(1) + 100 * sp / msp.max(1)) / 3
                };
                (p1..=p2).contains(&fatigue)
            }
            _ => true,
        }
    }

    // ---- troop event pages -------------------------------------------------------
    fn troop_page_conditions(&self, page: &lcf::TroopPage) -> bool {
        use crate::lcf::flag_bits::troop_page_condition as f;
        let c = &page.condition;
        if c.flags & 0x3ff == 0 {
            return false;
        }
        let bt = self.battle();
        if c.flags & f::SWITCH_A != 0 && !self.switch(c.switch_a_id) {
            return false;
        }
        if c.flags & f::SWITCH_B != 0 && !self.switch(c.switch_b_id) {
            return false;
        }
        if c.flags & f::VARIABLE != 0 && self.var(c.variable_id) < c.variable_value {
            return false;
        }
        if c.flags & f::TURN != 0 && !check_turns(bt.turn, c.turn_b, c.turn_a) {
            return false;
        }
        if c.flags & f::FATIGUE != 0 {
            let party = self.party();
            let (mut hp, mut mhp, mut sp, mut msp) = (0, 0, 0, 0);
            for &a in &party {
                hp += self.hp(a);
                mhp += self.max_hp(a);
                sp += self.sp(a);
                msp += self.max_sp(a);
            }
            let fatigue = 100 - (200 * hp / mhp.max(1) + 100 * sp / msp.max(1)) / 3;
            if !(c.fatigue_min..=c.fatigue_max).contains(&fatigue) {
                return false;
            }
        }
        if c.flags & f::ENEMY_HP != 0 {
            let i = c.enemy_id as usize;
            if i >= bt.enemies.len() {
                return false;
            }
            let hp = self.b_hp(B::Enemy(i)) * 100 / self.b_max_hp(B::Enemy(i)).max(1);
            if !(c.enemy_hp_min..=c.enemy_hp_max).contains(&hp) {
                return false;
            }
        }
        if c.flags & f::ACTOR_HP != 0 {
            let a = c.actor_id;
            if !self.in_party(a) {
                return false;
            }
            let hp = self.hp(a) * 100 / self.max_hp(a).max(1);
            if !(c.actor_hp_min..=c.actor_hp_max).contains(&hp) {
                return false;
            }
        }
        if self.is2k3 {
            if c.flags & f::TURN_ENEMY != 0 {
                let i = c.turn_enemy_id as usize;
                let t = bt.enemy_turns.get(i).copied().unwrap_or(0);
                if !check_turns(t, c.turn_enemy_b, c.turn_enemy_a) {
                    return false;
                }
            }
            if c.flags & f::TURN_ACTOR != 0 {
                let t = bt.actor_turns.get(&c.turn_actor_id).copied().unwrap_or(0);
                if !check_turns(t, c.turn_actor_b, c.turn_actor_a) {
                    return false;
                }
            }
            if c.flags & f::COMMAND_ACTOR != 0 && bt.last_command.get(&c.command_actor_id) != Some(&c.command_id) {
                return false;
            }
        }
        true
    }
    /// Starts the first troop page whose conditions hold; true if one runs.
    pub fn start_troop_page(&mut self) -> bool {
        if self.battle().interp.running() {
            return true;
        }
        let pages = self.battle().troop.pages.clone();
        for (i, p) in pages.iter().enumerate() {
            if self.battle().page_done[i] || !self.troop_page_conditions(p) {
                continue;
            }
            self.battle_mut().page_done[i] = true;
            let mut it = std::mem::take(&mut self.battle_mut().interp);
            it.push(p.event_commands.clone(), 0, false);
            self.battle_mut().interp = it;
            return true;
        }
        false
    }
    /// Pages with span "battle" (0) reset every turn; "turn" (1) once per turn.
    pub fn reset_troop_pages(&mut self) {
        let pages = self.battle().troop.pages.clone();
        for (i, p) in pages.iter().enumerate() {
            let _ = p;
            self.battle_mut().page_done[i] = false;
        }
    }
    pub fn run_battle_interpreter(&mut self) {
        let mut it = std::mem::take(&mut self.battle_mut().interp);
        it.kind = crate::interp::Kind::Battle;
        it.main = true;
        it.update(self, true);
        if let Some(b) = self.battle.as_mut() {
            b.interp = it;
        }
    }
}

/// `a + b*n` turn checks (`b == 0` means exactly turn `a`).
pub fn check_turns(turn: i32, b: i32, a: i32) -> bool {
    if b == 0 { turn == a } else { turn >= a && (turn - a) % b == 0 }
}

// ---- interpreter hooks ---------------------------------------------------------

pub fn cmd_show_animation(g: &mut Game, it: &mut Interp, com: &EventCommand) -> bool {
    let p = &com.parameters;
    let targets: Vec<B> = if p[1] < 0 { g.enemy_battlers() } else { vec![B::Enemy(p[1] as usize)] };
    let allies = g.is2k3 && p.len() > 3 && p[3] != 0;
    let targets = if allies { if p[1] < 0 { g.party_battlers() } else { g.party().get(p[1] as usize).map(|&a| vec![B::Actor(a)]).unwrap_or_default() } } else { targets };
    let frames = g.animation(p[0]).map_or(0, |a| a.frames.len() as i32 * 2);
    g.battle_mut().animation = Some((p[0], targets, 0, p[1] < 0));
    if p[2] != 0 {
        it.state.wait_time = frames;
    }
    true
}

pub fn cmd_conditional(g: &mut Game, it: &mut Interp, com: &EventCommand) -> bool {
    let p = &com.parameters;
    let result = if g.battle.is_none() {
        false
    } else {
        match p[0] {
            0 => g.switch(p[1]) == (p[2] == 0),
            1 => crate::interp::compare(g.var(p[1]), if p[2] == 0 { p[3] } else { g.var(p[3]) }, p[4]),
            2 => g.in_party(p[1]) && g.b_can_act(B::Actor(p[1])),
            3 => (p[1] as usize) < g.battle().enemies.len() && g.b_can_act(B::Enemy(p[1] as usize)),
            4 => g.battle().target_enemy == Some(p[1] as usize),
            5 => g.battle().current_actor == p[1] && g.battle().last_command.get(&p[1]) == Some(&p[2]),
            _ => false,
        }
    };
    it_set_branch(it, com, result);
    true
}
fn it_set_branch(it: &mut Interp, com: &EventCommand, result: bool) {
    it.branch(com.indent, result, &[crate::interp::code::ELSE_BRANCH_B, crate::interp::code::END_BRANCH_B]);
}

pub fn cmd_battle(g: &mut Game, it: &mut Interp, com: &EventCommand) -> bool {
    use crate::interp::code as c;
    let p = &com.parameters;
    if g.battle.is_none() {
        return true;
    }
    match com.code {
        c::CHANGE_MONSTER_HP => {
            let i = p[0] as usize;
            if i >= g.battle().enemies.len() {
                return true;
            }
            let b = B::Enemy(i);
            let hp = g.b_hp(b);
            let change = match p[2] {
                0 => p[3],
                1 => g.var(p[3]),
                _ => p[3] * hp / 100,
            };
            let v = if p[1] > 0 { hp - change } else { hp + change };
            let lethal = p.get(4).copied().unwrap_or(0) > 0;
            g.b_set_hp(b, if lethal || p[1] == 0 { v } else { v.max(1) });
        }
        c::CHANGE_MONSTER_MP => {
            let i = p[0] as usize;
            if i >= g.battle().enemies.len() {
                return true;
            }
            let b = B::Enemy(i);
            let sp = g.b_sp(b);
            let change = if p[2] == 0 { p[3] } else { g.var(p[3]) };
            g.b_set_sp(b, if p[1] > 0 { sp - change } else { sp + change });
        }
        c::CHANGE_MONSTER_CONDITION => {
            let i = p[0] as usize;
            if i < g.battle().enemies.len() {
                if p[1] > 0 {
                    g.b_remove_state(B::Enemy(i), p[2]);
                } else {
                    g.b_add_state(B::Enemy(i), p[2]);
                }
            }
        }
        c::SHOW_HIDDEN_MONSTER => {
            if let Some(e) = g.battle_mut().enemies.get_mut(p[0] as usize) {
                e.hidden = false;
            }
        }
        c::CHANGE_BATTLE_BG => g.battle_mut().background = Some(g.text(&com.string)),
        c::SHOW_BATTLE_ANIMATION_B => return cmd_show_animation(g, it, com),
        c::TERMINATE_BATTLE => g.battle_mut().result = Some(RESULT_ABORT),
        c::FORCE_FLEE => {
            match p[0] {
                0 => {
                    if p[2] != 0 || g.battle().args.escape_mode != 0 {
                        g.battle_mut().result = Some(RESULT_ESCAPE);
                    }
                }
                1 => {
                    for e in &mut g.battle_mut().enemies {
                        e.escaped = true;
                    }
                }
                _ => {
                    if let Some(e) = g.battle_mut().enemies.get_mut(p[1] as usize) {
                        e.escaped = true;
                    }
                }
            }
        }
        c::ENABLE_COMBO => {
            g.battle_mut().combo.insert(p[0], (p[1], p[2]));
        }
        _ => {}
    }
    true
}

pub fn change_class(g: &mut Game, actor: i32, class: i32, level1: bool, skill_mode: i32, param_mode: i32) {
    let old_level = g.level(actor);
    let (hp, sp) = (g.hp(actor), g.sp(actor));
    if let Some(a) = g.actor_mut(actor) {
        a.class_id = class;
    }
    if level1 {
        g.change_level(actor, 1, None);
        if let Some(a) = g.actor_mut(actor) {
            a.exp = 0;
        }
    }
    match skill_mode {
        1 => {
            if let Some(a) = g.actor_mut(actor) {
                a.skills.clear();
            }
            let level = g.level(actor);
            let learn: Vec<i32> = g.class_of(actor).map(|c| c.skills.iter().filter(|l| l.level <= level).map(|l| l.skill_id).collect()).unwrap_or_default();
            for s in learn {
                g.learn_skill(actor, s);
            }
        }
        2 => {
            let level = g.level(actor);
            let learn: Vec<i32> = g.class_of(actor).map(|c| c.skills.iter().filter(|l| l.level <= level).map(|l| l.skill_id).collect()).unwrap_or_default();
            for s in learn {
                g.learn_skill(actor, s);
            }
        }
        _ => {}
    }
    match param_mode {
        1 => {
            if let Some(a) = g.actor_mut(actor) {
                a.hp_mod /= 2;
                a.sp_mod /= 2;
                a.attack_mod /= 2;
                a.defense_mod /= 2;
                a.spirit_mod /= 2;
                a.agility_mod /= 2;
            }
        }
        2 => g.change_level(actor, 1, None),
        3 => g.change_level(actor, old_level, None),
        _ => {}
    }
    g.set_hp(actor, hp);
    g.set_sp(actor, sp);
}

pub fn enemy_value(g: &Game, enemy: i32, field: i32) -> i32 {
    let Some(bt) = g.battle.as_ref() else { return 0 };
    let i = enemy as usize;
    if i >= bt.enemies.len() {
        return 0;
    }
    let b = B::Enemy(i);
    match field {
        0 => g.b_hp(b),
        1 => g.b_sp(b),
        2 => g.b_max_hp(b),
        3 => g.b_max_sp(b),
        4 => g.b_param(b, 0),
        5 => g.b_param(b, 1),
        6 => g.b_param(b, 2),
        7 => g.b_param(b, 3),
        _ => 0,
    }
}
