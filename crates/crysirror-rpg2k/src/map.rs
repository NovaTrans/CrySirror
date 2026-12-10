// SPDX-License-Identifier: MPL-2.0
//! The current map: tiles, events and the characters that move on it. All
//! characters (player, vehicles, events) share one movement model over their
//! `SaveMapEventBase` records.
use crate::game::{Game, elem};
use crate::lcf::{self, SaveMapEventBase, enums::event_page_anim_type as anim, enums::move_command_code as mc};
use crate::tiles::*;
use std::rc::Rc;

pub const TILE: i32 = 256; // map units per tile (1/16 pixel)
pub const UP: i32 = 0;
pub const RIGHT: i32 = 1;
pub const DOWN: i32 = 2;
pub const LEFT: i32 = 3;

pub const TRIGGER_ACTION: i32 = 0;
pub const TRIGGER_TOUCHED: i32 = 1;
pub const TRIGGER_COLLISION: i32 = 2;
pub const TRIGGER_AUTO: i32 = 3;
pub const TRIGGER_PARALLEL: i32 = 4;
pub const LAYER_BELOW: i32 = 0;
pub const LAYER_SAME: i32 = 1;
pub const LAYER_ABOVE: i32 = 2;

pub fn dx(d: i32) -> i32 {
    match d {
        RIGHT | 4 | 5 => 1,
        LEFT | 6 | 7 => -1,
        _ => 0,
    }
}
pub fn dy(d: i32) -> i32 {
    match d {
        DOWN | 5 | 6 => 1,
        UP | 4 | 7 => -1,
        _ => 0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ch {
    Player,
    Vehicle(usize),
    Event(usize),
}

/// Runtime information that the save record does not carry.
#[derive(Clone, Default)]
pub struct EventRt {
    pub page: Option<usize>,
    pub original_move_frequency: i32,
    pub move_failures: i32,
}

pub struct MapRt {
    pub id: i32,
    pub map: Rc<lcf::Map>,
    pub chipset: lcf::Chipset,
    pub events: Vec<EventRt>,
    pub revision: u64,
    pub player_original_frequency: i32,
    pub parallax_ox: i32,
    pub parallax_oy: i32,
}

impl MapRt {
    pub fn width(&self) -> i32 {
        self.map.width
    }
    pub fn height(&self) -> i32 {
        self.map.height
    }
    pub fn loop_x(&self) -> bool {
        self.map.scroll_type == 2 || self.map.scroll_type == 3
    }
    pub fn loop_y(&self) -> bool {
        self.map.scroll_type == 1 || self.map.scroll_type == 3
    }
}

/// Map wrapper used while game state and map runtime are borrowed together.
impl Game {
    pub fn map(&self) -> &MapRt {
        self.map.as_ref().expect("map loaded")
    }
    pub fn has_map(&self) -> bool {
        self.map.is_some()
    }
    pub fn ch(&self, c: Ch) -> &SaveMapEventBase {
        match c {
            Ch::Player => &self.s.party_location.base,
            Ch::Vehicle(i) => &self.vehicle(i).base,
            Ch::Event(i) => &self.s.map_info.events[i].base,
        }
    }
    pub fn ch_mut(&mut self, c: Ch) -> &mut SaveMapEventBase {
        match c {
            Ch::Player => &mut self.s.party_location.base,
            Ch::Vehicle(i) => &mut self.vehicle_mut(i).base,
            Ch::Event(i) => &mut self.s.map_info.events[i].base,
        }
    }
    pub fn event_index(&self, id: i32) -> Option<usize> {
        self.s.map_info.events.iter().position(|e| e.id == id)
    }
    /// Event id 10005 is the player, 10001..10003 the vehicles, 10004 this event.
    pub fn character_by_id(&self, id: i32, this_event: i32) -> Option<Ch> {
        match id {
            10001 => Some(self.player_or_vehicle()),
            10002 => Some(Ch::Vehicle(0)),
            10003 => Some(Ch::Vehicle(1)),
            10004 => Some(Ch::Vehicle(2)),
            10005 => self.event_index(this_event).map(Ch::Event),
            0 => self.event_index(this_event).map(Ch::Event),
            id => self.event_index(id).map(Ch::Event),
        }
    }
    fn player_or_vehicle(&self) -> Ch {
        Ch::Player
    }
    pub fn event_page(&self, i: usize) -> Option<&lcf::EventPage> {
        let m = self.map.as_ref()?;
        let p = m.events.get(i)?.page?;
        m.map.events.get(i)?.pages.get(p)
    }
    pub fn trigger(&self, i: usize) -> Option<i32> {
        self.event_page(i).map(|p| p.trigger)
    }

    // ---- loading -----------------------------------------------------------------
    /// Installs a freshly loaded map. `restore` keeps the saved event records.
    pub fn setup_map(&mut self, id: i32, map: lcf::Map, restore: bool) {
        let db = self.db.clone();
        let map = Rc::new(map);
        let chipset_id = if restore && self.s.map_info.chipset_id > 0 { self.s.map_info.chipset_id } else { map.chipset_id };
        let chipset = elem(&db.chipsets, chipset_id).cloned().unwrap_or_default();
        if !restore {
            let mi = &mut self.s.map_info;
            mi.position_x = 0;
            mi.position_y = 0;
            mi.chipset_id = map.chipset_id;
            mi.lower_tiles = (0..144).collect();
            mi.upper_tiles = (0..144).collect();
            mi.encounter_steps = elem(&self.tree.maps, id).map_or(25, |m| m.encounter_steps);
            mi.parallax_name = map.parallax_name.clone();
            mi.parallax_horz = map.parallax_loop_x;
            mi.parallax_vert = map.parallax_loop_y;
            mi.parallax_horz_auto = map.parallax_auto_loop_x;
            mi.parallax_vert_auto = map.parallax_auto_loop_y;
            mi.parallax_horz_speed = map.parallax_sx;
            mi.parallax_vert_speed = map.parallax_sy;
            if !map.parallax_flag {
                mi.parallax_name = Default::default();
            }
            mi.events = map
                .events
                .iter()
                .map(|e| {
                    let mut s = lcf::SaveMapEvent { id: e.id, ..Default::default() };
                    s.base.map_id = id;
                    s.base.position_x = e.x;
                    s.base.position_y = e.y;
                    s.base.active = true;
                    s
                })
                .collect();
            self.s.panorama = Default::default();
        } else {
            // Saved event records may be missing for events added later.
            for e in &map.events {
                if !self.s.map_info.events.iter().any(|s| s.id == e.id) {
                    let mut s = lcf::SaveMapEvent { id: e.id, ..Default::default() };
                    s.base.map_id = id;
                    s.base.position_x = e.x;
                    s.base.position_y = e.y;
                    s.base.active = true;
                    self.s.map_info.events.push(s);
                }
            }
            let order: Vec<i32> = map.events.iter().map(|e| e.id).collect();
            self.s.map_info.events.retain(|s| order.contains(&s.id));
            self.s.map_info.events.sort_by_key(|s| order.iter().position(|&o| o == s.id));
        }
        let n = map.events.len();
        self.map = Some(MapRt { id, map, chipset, events: vec![EventRt::default(); n], revision: 0, player_original_frequency: 2, parallax_ox: 0, parallax_oy: 0 });
        self.refresh_pages(!restore);
        if !restore {
            self.center_on_player();
        }
    }
    pub fn set_chipset(&mut self, id: i32) {
        let db = self.db.clone();
        self.s.map_info.chipset_id = id;
        if let Some(m) = self.map.as_mut() {
            m.chipset = elem(&db.chipsets, id).cloned().unwrap_or_default();
            m.revision += 1;
        }
    }

    // ---- pages -------------------------------------------------------------------
    fn page_conditions(&self, p: &lcf::EventPage) -> bool {
        use crate::lcf::flag_bits::event_page_condition as f;
        let c = &p.condition;
        if c.flags & f::SWITCH_A != 0 && !self.switch(c.switch_a_id) {
            return false;
        }
        if c.flags & f::SWITCH_B != 0 && !self.switch(c.switch_b_id) {
            return false;
        }
        if c.flags & f::VARIABLE != 0 {
            let v = self.var(c.variable_id);
            let ok = if self.is2k3 { crate::interp::compare(v, c.variable_value, c.compare_operator) } else { v >= c.variable_value };
            if !ok {
                return false;
            }
        }
        if c.flags & f::ITEM != 0 && self.item_count(c.item_id) + self.equipped_count(c.item_id) == 0 {
            return false;
        }
        if c.flags & f::ACTOR != 0 && !self.in_party(c.actor_id) {
            return false;
        }
        if c.flags & f::TIMER != 0 && self.timer_seconds(0) > c.timer_sec {
            return false;
        }
        if self.is2k3 && c.flags & f::TIMER2 != 0 && self.timer_seconds(1) > c.timer2_sec {
            return false;
        }
        true
    }
    /// Re-evaluates every event's page. `fresh` applies page settings even if
    /// the page did not change (map entry).
    pub fn refresh_pages(&mut self, fresh: bool) {
        self.need_refresh = false;
        let Some(m) = self.map.as_ref() else { return };
        let map = m.map.clone();
        for (i, ev) in map.events.iter().enumerate() {
            let new = if self.s.map_info.events[i].base.active { ev.pages.iter().rposition(|p| self.page_conditions(p)) } else { None };
            let old = self.map.as_ref().unwrap().events[i].page;
            if new == old && !fresh {
                continue;
            }
            self.map.as_mut().unwrap().events[i].page = new;
            let s = &mut self.s.map_info.events[i];
            s.waiting_execution = false;
            s.base.pause = false;
            let Some(pi) = new else {
                s.base.through = true;
                continue;
            };
            let p = &ev.pages[pi];
            let old_page = old.map(|o| &ev.pages[o]);
            s.base.sprite_name = p.character_name.clone();
            s.base.sprite_id = p.character_index;
            let stopping = s.base.remaining_step == 0 && !s.base.jumping;
            if stopping && old_page.is_none_or(|o| o.character_direction != p.character_direction || o.character_pattern != p.character_pattern) || fresh && old.is_none() {
                s.base.facing = p.character_direction;
                s.base.direction = p.character_direction;
            }
            s.base.transparency = if p.translucent { 3 } else { 0 };
            s.base.move_frequency = p.move_frequency;
            s.base.layer = p.layer;
            s.base.overlap_forbidden = p.overlap_forbidden;
            s.base.animation_type = p.animation_type;
            s.base.move_speed = p.move_speed;
            if s.base.lock_facing {
                s.base.facing = p.character_direction;
            }
            if p.animation_type == anim::FIXED_GRAPHIC || p.animation_type == anim::SPIN {
                s.base.anim_frame = p.character_pattern;
            } else if fresh {
                s.base.anim_frame = p.character_pattern;
            }
            s.base.max_stop_count = match p.move_type {
                1 => step_count(p.move_frequency) * (self.rng.range(0, 3) + 3) / 5,
                6 => turn_count(p.move_frequency),
                _ => step_count(p.move_frequency),
            };
            let same_route = old_page.is_some_and(|o| o.move_route.move_commands.iter().map(|c| c.command_id).eq(p.move_route.move_commands.iter().map(|c| c.command_id)));
            if !same_route {
                s.original_move_route_index = 0;
            }
            s.base.through = s.base.move_route_through;
            s.parallel_event_execstate = Default::default();
            let rt = &mut self.map.as_mut().unwrap().events[i];
            rt.original_move_frequency = p.move_frequency;
        }
    }

    // ---- geometry ----------------------------------------------------------------
    pub fn valid(&self, x: i32, y: i32) -> bool {
        let m = self.map();
        x >= 0 && y >= 0 && x < m.width() && y < m.height()
    }
    pub fn round_x(&self, x: i32) -> i32 {
        let m = self.map();
        if m.loop_x() { x.rem_euclid(m.width()) } else { x }
    }
    pub fn round_y(&self, y: i32) -> i32 {
        let m = self.map();
        if m.loop_y() { y.rem_euclid(m.height()) } else { y }
    }
    fn lower_pass(&self, x: i32, y: i32, bit: u8) -> bool {
        let m = self.map();
        let idx = (x + y * m.width()) as usize;
        let raw = i32::from(*m.map.lower_layer.get(idx).unwrap_or(&0));
        let pass = &m.chipset.passable_data_lower;
        let get = |i: usize| *pass.get(i).unwrap_or(&15);
        let tile = if raw >= BLOCK_E {
            18 + i32::from(*self.s.map_info.lower_tiles.get((raw - BLOCK_E) as usize).unwrap_or(&((raw - BLOCK_E) as u8)))
        } else if raw >= BLOCK_D {
            let t = (raw - BLOCK_D) / 50 + 6;
            let v = (raw - BLOCK_D) % 50;
            if get(t as usize) & PASS_WALL != 0 && matches!(v, 20..=23 | 33..=37 | 42 | 43 | 45 | 46) {
                return true;
            }
            t
        } else if raw >= BLOCK_C {
            (raw - BLOCK_C) / 50 + 3
        } else {
            raw / 1000
        };
        get(tile as usize) & bit != 0
    }
    fn upper_tile(&self, x: i32, y: i32) -> usize {
        let m = self.map();
        let raw = i32::from(*m.map.upper_layer.get((x + y * m.width()) as usize).unwrap_or(&(BLOCK_F as i16)));
        let i = (raw - BLOCK_F).clamp(0, 143) as usize;
        usize::from(*self.s.map_info.upper_tiles.get(i).unwrap_or(&(i as u8)))
    }
    fn upper_pass(&self, tile: usize) -> u8 {
        *self.map().chipset.passable_data_upper.get(tile).unwrap_or(&15)
    }
    pub fn terrain_id(&self, x: i32, y: i32) -> i32 {
        let m = self.map();
        let data = &m.chipset.terrain_data;
        if data.is_empty() {
            return 1;
        }
        let (x, y) = (self.round_x(x), self.round_y(y));
        let mut idx = 0usize;
        if self.valid(x, y) {
            let raw = i32::from(m.map.lower_layer[(x + y * m.width()) as usize]);
            idx = chip_index(raw, &self.s.map_info.lower_tiles);
        }
        i32::from(*data.get(idx).unwrap_or(&1))
    }
    pub fn terrain(&self, x: i32, y: i32) -> Option<&lcf::Terrain> {
        elem(&self.db.terrains, self.terrain_id(x, y))
    }
    pub fn is_counter(&self, x: i32, y: i32) -> bool {
        if !self.valid(x, y) {
            return false;
        }
        let m = self.map();
        let raw = i32::from(m.map.upper_layer[(x + y * m.width()) as usize]);
        raw >= BLOCK_F && self.upper_pass(self.upper_tile(x, y)) & PASS_COUNTER != 0
    }
    fn vehicle_type(&self, c: Ch) -> i32 {
        match c {
            Ch::Vehicle(i) => i as i32 + 1,
            _ => 0,
        }
    }
    pub fn has_tile_sprite(&self, c: Ch) -> bool {
        let b = self.ch(c);
        b.sprite_name.is_empty() && matches!(c, Ch::Event(_))
    }
    fn tile_passable(&self, c: Option<Ch>, bit: u8, x: i32, y: i32) -> bool {
        if !self.valid(x, y) {
            return false;
        }
        let vt = c.map_or(0, |c| self.vehicle_type(c));
        if vt != 0 {
            let Some(t) = self.terrain(x, y) else { return false };
            match vt {
                1 if !t.boat_pass => return false,
                2 if !t.ship_pass => return false,
                3 => return t.airship_pass,
                _ => {}
            }
        }
        let mut event_tile: Option<usize> = None;
        for (i, e) in self.s.map_info.events.iter().enumerate() {
            if c == Some(Ch::Event(i)) || !e.base.active || self.map().events[i].page.is_none() || e.base.through {
                continue;
            }
            if e.base.position_x == x && e.base.position_y == y && e.base.layer == LAYER_BELOW && e.base.sprite_name.is_empty() {
                event_tile = Some(e.base.sprite_id.clamp(0, 143) as usize);
            }
        }
        if let Some(t) = event_tile.filter(|&t| t > 0)
            && self.upper_pass(t) & PASS_ABOVE == 0
        {
            return match vt {
                0 => self.upper_pass(t) & bit != 0,
                1 | 2 => false,
                _ => true,
            };
        }
        let up = self.upper_pass(self.upper_tile(x, y));
        if vt == 1 || vt == 2 {
            return up & PASS_ABOVE != 0;
        }
        if up & bit == 0 {
            return false;
        }
        if up & PASS_ABOVE == 0 {
            return true;
        }
        self.lower_pass(x, y, bit)
    }
    fn would_collide(&self, me: Ch, other: Ch, self_conflict: bool) -> bool {
        let (a, b) = (self.ch(me), self.ch(other));
        if a.through || b.through || a.flying || b.flying || !a.active || !b.active {
            return false;
        }
        if matches!(me, Ch::Event(_)) && matches!(other, Ch::Event(_)) && (a.overlap_forbidden || b.overlap_forbidden) {
            return true;
        }
        if b.layer == LAYER_SAME && self_conflict {
            return true;
        }
        a.layer == b.layer
    }
    fn in_position(&self, c: Ch, x: i32, y: i32) -> bool {
        let b = self.ch(c);
        b.position_x == x && b.position_y == y
    }
    fn vehicle_here(&self, i: usize) -> bool {
        self.vehicle(i).base.map_id == self.map().id
    }
    /// Movement test from (fx, fy) to (tx, ty). `make` updates blocking
    /// events first so they can step aside, as the original does.
    pub fn check_way(&mut self, me: Ch, fx: i32, fy: i32, tx: i32, ty: i32, make: bool) -> bool {
        let mask = |ox: i32, oy: i32, nx: i32, ny: i32| -> u8 {
            let mut b = 0;
            if nx > ox {
                b |= PASS_RIGHT;
            }
            if nx < ox {
                b |= PASS_LEFT;
            }
            if ny > oy {
                b |= PASS_DOWN;
            }
            if ny < oy {
                b |= PASS_UP;
            }
            b
        };
        let bit_from = mask(fx, fy, tx, ty);
        let bit_to = mask(tx, ty, fx, fy);
        let (tx, ty) = (self.round_x(tx), self.round_y(ty));
        if !self.valid(tx, ty) {
            return false;
        }
        let me_b = self.ch(me).clone();
        if me_b.through {
            return true;
        }
        let vt = self.vehicle_type(me);
        let mut self_conflict = false;
        if !me_b.jumping {
            if me_b.layer == LAYER_BELOW && me_b.sprite_name.is_empty() && matches!(me, Ch::Event(_)) && me_b.sprite_id != 0 {
                let t = me_b.sprite_id.clamp(0, 143) as usize;
                if self.upper_pass(t) & bit_from == 0 {
                    self_conflict = true;
                }
            }
            if vt == 0 {
                let (fx, fy) = (self.round_x(fx), self.round_y(fy));
                if !self.tile_passable(Some(me), bit_from, fx, fy) {
                    return false;
                }
            }
        }
        if vt != 3 {
            let mut others: Vec<Ch> = (0..self.s.map_info.events.len()).map(Ch::Event).collect();
            if self.s.party_location.vehicle == 0 {
                others.push(Ch::Player);
            }
            for v in 0..2 {
                if self.vehicle_here(v) {
                    others.push(Ch::Vehicle(v));
                }
            }
            if self.vehicle_here(2) && me != Ch::Player {
                others.push(Ch::Vehicle(2));
            }
            for o in others {
                if o == me || !self.in_position(o, tx, ty) {
                    continue;
                }
                if make && let Ch::Event(i) = o {
                    self.update_character(Ch::Event(i));
                    if !self.in_position(o, tx, ty) {
                        continue;
                    }
                }
                if self.would_collide(me, o, self_conflict) {
                    return false;
                }
            }
        }
        let bit = if me_b.jumping { PASS_DOWN | PASS_UP | PASS_LEFT | PASS_RIGHT } else { bit_to };
        self.tile_passable(Some(me), bit, tx, ty)
    }

    // ---- character state ---------------------------------------------------------
    pub fn is_moving(&self, c: Ch) -> bool {
        let b = self.ch(c);
        !b.jumping && b.remaining_step > 0
    }
    pub fn is_stopping(&self, c: Ch) -> bool {
        let b = self.ch(c);
        !(b.remaining_step > 0 || b.jumping)
    }
    pub fn sprite_x(&self, c: Ch) -> i32 {
        let b = self.ch(c);
        let mut x = b.position_x * TILE;
        if self.is_moving(c) {
            x -= dx(b.direction) * b.remaining_step;
        } else if b.jumping {
            x -= (b.position_x - b.begin_jump_x) * b.remaining_step;
        }
        x
    }
    pub fn sprite_y(&self, c: Ch) -> i32 {
        let b = self.ch(c);
        let mut y = b.position_y * TILE;
        if self.is_moving(c) {
            y -= dy(b.direction) * b.remaining_step;
        } else if b.jumping {
            y -= (b.position_y - b.begin_jump_y) * b.remaining_step;
        }
        y
    }
    pub fn jump_height(&self, c: Ch) -> i32 {
        let b = self.ch(c);
        if !b.jumping {
            return 0;
        }
        let s = b.remaining_step;
        let h = (if s > TILE / 2 { TILE - s } else { s }) / 8;
        if h < 5 { h * 2 } else if h < 13 { h + 4 } else { 16 }
    }
    pub fn screen_x(&self, c: Ch) -> i32 {
        let m = self.map();
        let mut x = self.sprite_x(c) / 16 - self.s.map_info.position_x / 16 + 16;
        if m.loop_x() {
            x = x.rem_euclid(m.width() * 16);
        }
        x - 8
    }
    pub fn screen_y(&self, c: Ch, jump: bool) -> i32 {
        let m = self.map();
        let mut y = self.sprite_y(c) / 16 - self.s.map_info.position_y / 16 + 16;
        if jump {
            y -= self.jump_height(c);
        }
        if m.loop_y() {
            y = y.rem_euclid(m.height() * 16);
        }
        if let Ch::Vehicle(i) = c {
            y -= self.altitude(i);
        }
        y
    }
    pub fn altitude(&self, i: usize) -> i32 {
        let v = self.vehicle(i);
        if !v.base.flying {
            0
        } else if v.remaining_ascent > 0 {
            (TILE - v.remaining_ascent) / 16
        } else if v.remaining_descent > 0 {
            v.remaining_descent / 16
        } else {
            16
        }
    }
    pub fn opacity(&self, c: Ch) -> u8 {
        ((8 - self.ch(c).transparency) * 32 - 1).clamp(0, 255) as u8
    }
    pub fn bush_depth(&self, c: Ch) -> i32 {
        let b = self.ch(c);
        if b.layer != LAYER_SAME || b.jumping || b.flying {
            return 0;
        }
        let d = self.terrain(b.position_x, b.position_y).map_or(0, |t| t.bush_depth);
        if d > 0 && self.is_moving(c) {
            let (ox, oy) = (b.position_x - dx(b.direction), b.position_y - dy(b.direction));
            let prev = if self.valid(ox, oy) { self.terrain(ox, oy).map_or(0, |t| t.bush_depth) } else { 0 };
            return if b.remaining_step > TILE / 2 { prev } else { d };
        }
        d
    }

    fn update_facing(&mut self, c: Ch) {
        let b = self.ch_mut(c);
        if b.lock_facing || b.animation_type == anim::SPIN {
            return;
        }
        let d = b.direction;
        if d >= 4 {
            let f1 = ((d + i32::from(d >= 6)) % 2) * 2;
            let f2 = d / 2 - i32::from(d < 6);
            if b.facing != f1 && b.facing != f2 {
                b.facing = (b.facing + 2) % 4;
            }
        } else {
            b.facing = d;
        }
    }
    /// One step in direction `d`; returns whether the step started.
    pub fn move_dir(&mut self, c: Ch, d: i32) -> bool {
        if !self.is_stopping(c) {
            return true;
        }
        self.ch_mut(c).direction = d;
        self.update_facing(c);
        let (x, y) = (self.ch(c).position_x, self.ch(c).position_y);
        let (ddx, ddy) = (dx(d), dy(d));
        let ok = if ddx != 0 && ddy != 0 {
            (self.check_way(c, x, y, x, y + ddy, true) && self.check_way(c, x, y + ddy, x + ddx, y + ddy, true))
                || (self.check_way(c, x, y, x + ddx, y, true) && self.check_way(c, x + ddx, y, x + ddx, y + ddy, true))
        } else {
            self.check_way(c, x, y, x + ddx, y + ddy, true)
        };
        if !ok {
            if let Ch::Event(i) = c {
                self.collide_on_failure(i);
            }
            return false;
        }
        let (nx, ny) = (self.round_x(x + ddx), self.round_y(y + ddy));
        let b = self.ch_mut(c);
        b.position_x = nx;
        b.position_y = ny;
        b.remaining_step = TILE;
        if c == Ch::Player {
            self.on_player_step();
        }
        true
    }
    pub fn jump(&mut self, c: Ch, x: i32, y: i32) -> bool {
        if !self.is_stopping(c) {
            return true;
        }
        let (bx, by) = (self.ch(c).position_x, self.ch(c).position_y);
        let (ddx, ddy) = (x - bx, y - by);
        let dir = if ddy.abs() >= ddx.abs() { if ddy >= 0 { DOWN } else { UP } } else if ddx >= 0 { RIGHT } else { LEFT };
        self.ch_mut(c).direction = dir;
        self.ch_mut(c).jumping = true;
        if ddx != 0 || ddy != 0 {
            if !self.ch(c).lock_facing {
                self.ch_mut(c).facing = dir;
            }
            if !self.check_way(c, bx, by, x, y, true) {
                self.ch_mut(c).jumping = false;
                return false;
            }
        }
        let (rx, ry) = (self.round_x(x), self.round_y(y));
        let b = self.ch_mut(c);
        b.begin_jump_x = bx + (rx - x);
        b.begin_jump_y = by + (ry - y);
        b.position_x = rx;
        b.position_y = ry;
        b.jumping = true;
        b.remaining_step = TILE;
        true
    }
    pub fn player_pos(&self) -> (i32, i32) {
        (self.s.party_location.base.position_x, self.s.party_location.base.position_y)
    }
    fn distance_to_player(&self, c: Ch) -> (i32, i32) {
        let m = self.map();
        let b = self.ch(c);
        let (px, py) = self.player_pos();
        let mut sx = b.position_x - px;
        let mut sy = b.position_y - py;
        if m.loop_x() && sx.abs() > m.width() / 2 {
            sx -= sx.signum() * m.width();
        }
        if m.loop_y() && sy.abs() > m.height() / 2 {
            sy -= sy.signum() * m.height();
        }
        (sx, sy)
    }
    pub fn dir_toward_player(&self, c: Ch) -> i32 {
        let (sx, sy) = self.distance_to_player(c);
        if sx.abs() > sy.abs() { if sx > 0 { LEFT } else { RIGHT } } else if sy > 0 { UP } else { DOWN }
    }
    fn dir_away_player(&self, c: Ch) -> i32 {
        let (sx, sy) = self.distance_to_player(c);
        if sx.abs() > sy.abs() { if sx > 0 { RIGHT } else { LEFT } } else if sy > 0 { DOWN } else { UP }
    }

    /// Forces a move route (Move Event command).
    pub fn force_move_route(&mut self, c: Ch, route: lcf::MoveRoute, frequency: i32) {
        let overwritten = self.ch(c).move_route_overwrite;
        if !overwritten {
            let f = self.ch(c).move_frequency;
            self.set_original_frequency(c, f);
        }
        let empty = route.move_commands.is_empty();
        let b = self.ch_mut(c);
        b.pause = false;
        b.stop_count = 0xFFFF;
        b.move_route_index = 0;
        b.move_route_finished = false;
        b.move_frequency = frequency;
        b.move_route_overwrite = true;
        b.move_route = route;
        if frequency != self.original_frequency(c) {
            let b = self.ch_mut(c);
            b.max_stop_count = step_count(b.move_frequency);
        }
        if empty {
            self.cancel_move_route(c);
        }
    }
    fn original_frequency(&self, c: Ch) -> i32 {
        match c {
            Ch::Event(i) => self.map().events[i].original_move_frequency,
            _ => self.map.as_ref().map_or(2, |m| m.player_original_frequency),
        }
    }
    fn set_original_frequency(&mut self, c: Ch, f: i32) {
        let Some(m) = self.map.as_mut() else { return };
        match c {
            Ch::Event(i) => m.events[i].original_move_frequency = f,
            _ => m.player_original_frequency = f,
        }
    }
    pub fn cancel_move_route(&mut self, c: Ch) {
        if self.ch(c).move_route_overwrite {
            let f = self.original_frequency(c);
            let b = self.ch_mut(c);
            b.move_frequency = f;
            b.max_stop_count = step_count(f);
        }
        let b = self.ch_mut(c);
        b.move_route_overwrite = false;
        b.move_route_finished = false;
    }
    pub fn any_move_pending(&self) -> bool {
        let mut all = vec![Ch::Player, Ch::Vehicle(0), Ch::Vehicle(1), Ch::Vehicle(2)];
        all.extend((0..self.s.map_info.events.len()).map(Ch::Event));
        all.into_iter().any(|c| {
            let b = self.ch(c);
            b.move_route_overwrite && !b.move_route_finished
        })
    }

    /// Executes move commands until the character starts moving or waits.
    fn update_move_route(&mut self, c: Ch, overwrite: bool) {
        let route = if overwrite {
            if !self.ch(c).move_route_overwrite {
                return;
            }
            self.ch(c).move_route.clone()
        } else {
            match c {
                Ch::Event(i) => match self.event_page(i) {
                    Some(p) => p.move_route.clone(),
                    None => return,
                },
                _ => return,
            }
        };
        if route.move_commands.is_empty() {
            return;
        }
        let n = route.move_commands.len() as i32;
        let idx = |g: &Game| -> i32 {
            match (overwrite, c) {
                (true, _) => g.ch(c).move_route_index,
                (false, Ch::Event(i)) => g.s.map_info.events[i].original_move_route_index,
                _ => 0,
            }
        };
        let set_idx = |g: &mut Game, v: i32| match (overwrite, c) {
            (true, _) => g.ch_mut(c).move_route_index = v,
            (false, Ch::Event(i)) => g.s.map_info.events[i].original_move_route_index = v,
            _ => {}
        };
        let start = idx(self).clamp(0, n);
        set_idx(self, start);
        loop {
            {
                let b = self.ch(c);
                if !self.is_stopping(c) || b.stop_count < b.max_stop_count {
                    return;
                }
            }
            let mut cur = idx(self);
            if cur >= n {
                if overwrite {
                    self.ch_mut(c).move_route_finished = true;
                }
                if !route.repeat {
                    if overwrite {
                        self.cancel_move_route(c);
                    }
                    return;
                }
                cur = 0;
                set_idx(self, 0);
                if cur == start {
                    return;
                }
            }
            let cmd = &route.move_commands[cur as usize];
            let (prev_dir, prev_facing) = (self.ch(c).direction, self.ch(c).facing);
            let id = cmd.command_id;
            if (mc::MOVE_UP..=mc::MOVE_FORWARD).contains(&id) {
                match id {
                    0..=7 => self.ch_mut(c).direction = id,
                    mc::MOVE_RANDOM => self.ch_mut(c).direction = self.rng.range(0, 3),
                    mc::MOVE_TOWARDS_HERO => self.ch_mut(c).direction = self.dir_toward_player(c),
                    mc::MOVE_AWAY_FROM_HERO => self.ch_mut(c).direction = self.dir_away_player(c),
                    _ => {}
                }
                let d = self.ch(c).direction;
                self.move_dir(c, d);
                if self.is_stopping(c) {
                    if route.skippable {
                        let b = self.ch_mut(c);
                        b.direction = prev_dir;
                        b.facing = prev_facing;
                    } else {
                        return;
                    }
                }
                if id == mc::MOVE_FORWARD {
                    self.ch_mut(c).facing = prev_facing;
                }
                let b = self.ch_mut(c);
                b.max_stop_count = step_count(b.move_frequency);
            } else if (mc::FACE_UP..=mc::FACE_AWAY_FROM_HERO).contains(&id) {
                let f = self.ch(c).facing;
                self.ch_mut(c).direction = f;
                let d = self.ch(c).direction;
                let nd = match id {
                    mc::FACE_UP => UP,
                    mc::FACE_RIGHT => RIGHT,
                    mc::FACE_DOWN => DOWN,
                    mc::FACE_LEFT => LEFT,
                    mc::TURN_90_DEGREE_RIGHT => (d + 1) % 4,
                    mc::TURN_90_DEGREE_LEFT => (d + 3) % 4,
                    mc::TURN_180_DEGREE => (d + 2) % 4,
                    mc::TURN_90_DEGREE_RANDOM => {
                        if self.rng.chance(1, 2) {
                            (d + 3) % 4
                        } else {
                            (d + 1) % 4
                        }
                    }
                    mc::FACE_RANDOM_DIRECTION => self.rng.range(0, 3),
                    mc::FACE_HERO => self.dir_toward_player(c),
                    _ => self.dir_away_player(c),
                };
                let b = self.ch_mut(c);
                b.direction = nd;
                b.facing = nd;
                b.max_stop_count = turn_count(b.move_frequency);
                b.stop_count = 0;
            } else {
                match id {
                    mc::WAIT => {
                        let b = self.ch_mut(c);
                        b.max_stop_count = 20 + turn_count(b.move_frequency);
                        b.stop_count = 0;
                    }
                    mc::BEGIN_JUMP => {
                        let mut j = cur + 1;
                        let (mut jdx, mut jdy) = (0, 0);
                        let mut ended = false;
                        while j < n {
                            let k = route.move_commands[j as usize].command_id;
                            if (0..=11).contains(&k) {
                                match k {
                                    0..=7 => self.ch_mut(c).direction = k,
                                    8 => self.ch_mut(c).direction = self.rng.range(0, 3),
                                    9 => self.ch_mut(c).direction = self.dir_toward_player(c),
                                    10 => self.ch_mut(c).direction = self.dir_away_player(c),
                                    _ => {}
                                }
                                let d = self.ch(c).direction;
                                jdx += dx(d);
                                jdy += dy(d);
                            } else if (12..=22).contains(&k) {
                                let d = self.ch(c).direction;
                                self.ch_mut(c).direction = match k {
                                    12 => UP,
                                    13 => RIGHT,
                                    14 => DOWN,
                                    15 => LEFT,
                                    16 => (d + 1) % 4,
                                    17 => (d + 3) % 4,
                                    18 => (d + 2) % 4,
                                    19 => (d + if self.rng.chance(1, 2) { 1 } else { 3 }) % 4,
                                    20 => self.rng.range(0, 3),
                                    21 => self.dir_toward_player(c),
                                    _ => self.dir_away_player(c),
                                };
                            }
                            if k == mc::END_JUMP {
                                ended = true;
                                break;
                            }
                            j += 1;
                        }
                        if ended {
                            let (x, y) = (self.ch(c).position_x + jdx, self.ch(c).position_y + jdy);
                            set_idx(self, j);
                            if self.jump(c, x, y) {
                                let b = self.ch_mut(c);
                                b.max_stop_count = step_count(b.move_frequency);
                            } else if route.skippable {
                                let b = self.ch_mut(c);
                                b.direction = prev_dir;
                                b.facing = prev_facing;
                            } else {
                                set_idx(self, cur);
                                return;
                            }
                        } else {
                            set_idx(self, j - 1);
                        }
                    }
                    mc::LOCK_FACING => self.ch_mut(c).lock_facing = true,
                    mc::UNLOCK_FACING => self.ch_mut(c).lock_facing = false,
                    mc::INCREASE_MOVEMENT_SPEED => {
                        let b = self.ch_mut(c);
                        b.move_speed = (b.move_speed + 1).min(6);
                    }
                    mc::DECREASE_MOVEMENT_SPEED => {
                        let b = self.ch_mut(c);
                        b.move_speed = (b.move_speed - 1).max(1);
                    }
                    mc::INCREASE_MOVEMENT_FREQUENCE => {
                        let b = self.ch_mut(c);
                        b.move_frequency = (b.move_frequency + 1).min(8);
                    }
                    mc::DECREASE_MOVEMENT_FREQUENCE => {
                        let b = self.ch_mut(c);
                        b.move_frequency = (b.move_frequency - 1).max(1);
                    }
                    mc::SWITCH_ON | mc::SWITCH_OFF => {
                        self.set_switch(cmd.parameter_a, id == mc::SWITCH_ON);
                        self.refresh_pages(false);
                    }
                    mc::CHANGE_GRAPHIC => {
                        let name = cmd.parameter_string.clone();
                        let index = cmd.parameter_a;
                        self.set_sprite(c, name, index);
                    }
                    mc::PLAY_SOUND_EFFECT => {
                        let s = &cmd.parameter_string;
                        if s.0 != b"(OFF)" && s.0 != b"(Brak)" && !s.is_empty() {
                            self.sounds.push(lcf::Sound { name: s.clone(), volume: cmd.parameter_a, tempo: cmd.parameter_b, balance: cmd.parameter_c });
                        }
                    }
                    mc::WALK_EVERYWHERE_ON | mc::WALK_EVERYWHERE_OFF => {
                        let b = self.ch_mut(c);
                        b.through = id == mc::WALK_EVERYWHERE_ON;
                        b.move_route_through = b.through;
                    }
                    mc::STOP_ANIMATION => self.ch_mut(c).anim_paused = 1,
                    mc::START_ANIMATION => self.ch_mut(c).anim_paused = 0,
                    mc::INCREASE_TRANSP => {
                        let b = self.ch_mut(c);
                        b.transparency = (b.transparency + 1).min(7);
                    }
                    mc::DECREASE_TRANSP => {
                        let b = self.ch_mut(c);
                        b.transparency = (b.transparency - 1).max(0);
                    }
                    _ => {}
                }
            }
            let next = idx(self) + 1;
            set_idx(self, next);
            if next == start {
                return;
            }
        }
    }
    /// Sprite change from a move route; the player changes its vehicle or actor graphic.
    fn set_sprite(&mut self, c: Ch, name: lcf::Bytes, index: i32) {
        let target = if c == Ch::Player && self.s.party_location.vehicle > 0 { Ch::Vehicle(self.s.party_location.vehicle as usize - 1) } else { c };
        let b = self.ch_mut(target);
        b.sprite_name = name;
        b.sprite_id = index;
    }

    fn update_animation(&mut self, c: Ch) {
        if let Ch::Vehicle(i) = c {
            let flying = self.vehicle(i).base.flying;
            let b = self.ch_mut(c);
            if !b.jumping && (i != 2 || flying) {
                let limit = if b.stop_count > 0 { 16 } else { 12 };
                b.anim_count += 1;
                if b.anim_count >= limit {
                    b.anim_frame = (b.anim_frame + 1) % 4;
                    b.anim_count = 0;
                }
            } else {
                b.anim_count = 0;
                if b.animation_type != anim::FIXED_GRAPHIC {
                    b.anim_frame = 1;
                }
            }
            return;
        }
        let b = self.ch_mut(c);
        let speed = b.move_speed.clamp(1, 6) as usize - 1;
        if b.animation_type == anim::SPIN {
            b.anim_count += 1;
            if b.anim_count >= [24, 16, 12, 8, 6, 4][speed] {
                b.facing = (b.facing + 1) % 4;
                b.anim_count = 0;
            }
            return;
        }
        if b.anim_paused != 0 || b.jumping {
            b.anim_count = 0;
            if b.animation_type != anim::FIXED_GRAPHIC {
                b.anim_frame = 1;
            }
            return;
        }
        if b.animation_type == anim::FIXED_GRAPHIC || b.animation_type == anim::STEP_FRAME_FIX {
            return;
        }
        let stationary = [12, 10, 8, 6, 5, 4][speed];
        let continuous = [16, 12, 10, 8, 7, 6][speed];
        let is_continuous = b.animation_type == anim::CONTINUOUS || b.animation_type == anim::FIXED_CONTINUOUS;
        if is_continuous || b.stop_count == 0 || b.anim_frame == 0 || b.anim_frame == 2 || b.anim_count < stationary - 1 {
            b.anim_count += 1;
        }
        if b.anim_count >= continuous || (b.stop_count == 0 && b.anim_count >= stationary) {
            b.anim_frame = (b.anim_frame + 1) % 4;
            b.anim_count = 0;
        }
    }
    fn update_flash(&mut self, c: Ch) {
        let b = self.ch_mut(c);
        if b.flash_time_left > 0 {
            b.flash_current_level -= b.flash_current_level / f64::from(b.flash_time_left);
            b.flash_time_left -= 1;
            if b.flash_time_left == 0 {
                b.flash_current_level = 0.;
            }
        }
    }
    /// Per-frame character update (movement, route, animation).
    pub fn update_character(&mut self, c: Ch) {
        if !self.ch(c).active || self.ch(c).processed {
            return;
        }
        self.ch_mut(c).processed = true;
        if self.is_stopping(c) {
            self.next_movement_action(c);
        }
        self.update_flash(c);
        let interp_running = self.fg_running;
        if self.is_stopping(c) {
            let b = self.ch(c);
            let continue_events = self.s.system.message_continue_events != 0;
            if b.stop_count == 0 || b.move_route_overwrite || ((continue_events || !interp_running) && !b.pause) {
                self.ch_mut(c).stop_count += 1;
            }
        } else {
            let was_jumping = self.ch(c).jumping;
            let amount = if was_jumping { [8, 12, 16, 24, 32, 64][self.ch(c).move_speed.clamp(1, 6) as usize - 1] } else { 1 << (1 + self.ch(c).move_speed.clamp(1, 6)) };
            {
                let b = self.ch_mut(c);
                b.remaining_step -= amount;
                if b.remaining_step <= 0 {
                    b.remaining_step = 0;
                    b.jumping = false;
                }
            }
            if self.ch(c).remaining_step == 0 {
                let n = self.ch(c).move_route.move_commands.len() as i32;
                let b = self.ch(c);
                if b.move_route_overwrite && b.move_route_index >= n {
                    let repeat = b.move_route.repeat;
                    let b = self.ch_mut(c);
                    b.move_route_finished = true;
                    b.move_route_index = 0;
                    if !repeat {
                        self.cancel_move_route(c);
                    }
                }
            }
            self.ch_mut(c).stop_count = 0;
            if c == Ch::Player {
                self.scroll_with_player(amount, was_jumping);
                if !self.ch(c).move_route_overwrite && self.is_stopping(c) {
                    self.check_trigger_here(&[TRIGGER_TOUCHED, TRIGGER_COLLISION], false);
                }
            }
        }
        self.update_animation(c);
    }
    fn next_movement_action(&mut self, c: Ch) {
        match c {
            Ch::Player => self.player_next_action(),
            Ch::Vehicle(_) => self.update_move_route(c, true),
            Ch::Event(i) => self.event_next_action(i),
        }
    }

    // ---- events ------------------------------------------------------------------
    pub fn schedule_event(&mut self, i: usize, by_key: bool, face_player: bool) -> bool {
        let has_list = self.event_page(i).is_some_and(|p| !p.event_commands.is_empty());
        let e = &mut self.s.map_info.events[i];
        e.triggered_by_decision_key = by_key;
        if !e.base.active || e.waiting_execution || !has_list {
            return false;
        }
        if face_player && !(e.base.lock_facing || e.base.animation_type == anim::SPIN) {
            let d = self.dir_toward_player(Ch::Event(i));
            self.s.map_info.events[i].base.facing = d;
        }
        let e = &mut self.s.map_info.events[i];
        e.waiting_execution = true;
        e.base.pause = true;
        true
    }
    fn collide_on_failure(&mut self, i: usize) {
        if self.fg_running {
            return;
        }
        let b = &self.s.map_info.events[i].base;
        let (fx, fy) = (self.round_x(b.position_x + dx(b.direction)), self.round_y(b.position_y + dy(b.direction)));
        if self.player_pos() == (fx, fy) && b.layer == LAYER_SAME && self.trigger(i) == Some(TRIGGER_COLLISION) {
            self.schedule_event(i, false, true);
            self.s.map_info.events[i].base.stop_count = 0;
        }
    }
    fn event_next_action(&mut self, i: usize) {
        if self.event_page(i).is_none() {
            return;
        }
        let c = Ch::Event(i);
        self.update_move_route(c, true);
        if self.trigger(i) == Some(TRIGGER_AUTO) {
            self.schedule_event(i, false, false);
        }
        if !self.is_stopping(c) {
            return;
        }
        // Collision with the player standing on a below/above event.
        if self.trigger(i) == Some(TRIGGER_COLLISION)
            && self.ch(c).layer != LAYER_SAME
            && !self.s.party_location.base.move_route_overwrite
            && !self.fg_running
            && self.player_pos() == (self.ch(c).position_x, self.ch(c).position_y)
        {
            self.schedule_event(i, false, true);
            self.ch_mut(c).stop_count = 0;
        }
        let b = self.ch(c);
        if self.event_page(i).is_none()
            || b.pause
            || b.move_route_overwrite
            || b.stop_count < b.max_stop_count
            || (self.s.system.message_continue_events == 0 && self.fg_running)
        {
            return;
        }
        let move_type = self.event_page(i).map_or(0, |p| p.move_type);
        match move_type {
            1 => self.move_random(i),
            2 => self.move_cycle(i, DOWN),
            3 => self.move_cycle(i, RIGHT),
            4 => self.move_toward(i, true),
            5 => self.move_toward(i, false),
            6 => self.update_move_route(c, false),
            _ => {}
        }
    }
    fn after_failed_move(&mut self, i: usize, prev: i32) {
        let c = Ch::Event(i);
        if self.is_stopping(c) {
            let e = &self.s.map_info.events[i];
            if e.waiting_execution || e.base.stop_count >= e.base.max_stop_count + 60 {
                self.ch_mut(c).stop_count = 0;
            } else {
                let b = self.ch_mut(c);
                b.direction = prev;
                if !b.lock_facing {
                    b.facing = prev;
                }
            }
        }
    }
    fn random_stop_count(&mut self, i: usize) {
        let f = self.s.map_info.events[i].base.move_frequency;
        let r = self.rng.range(0, 3) + 3;
        self.s.map_info.events[i].base.max_stop_count = step_count(f) * r / 5;
    }
    fn move_random(&mut self, i: usize) {
        let c = Ch::Event(i);
        let draw = self.rng.range(0, 9);
        let prev = self.ch(c).direction;
        let d = self.ch(c).direction;
        match draw {
            0..=2 => {}
            3 | 4 => self.ch_mut(c).direction = (d + 3) % 4,
            5 | 6 => self.ch_mut(c).direction = (d + 1) % 4,
            7 => self.ch_mut(c).direction = (d + 2) % 4,
            _ => {
                let m = self.ch(c).max_stop_count;
                let r = self.rng.range(0, m);
                self.ch_mut(c).stop_count = r;
                return;
            }
        }
        let d = self.ch(c).direction;
        self.move_dir(c, d);
        self.after_failed_move(i, prev);
        self.random_stop_count(i);
    }
    fn move_cycle(&mut self, i: usize, default: i32) {
        let c = Ch::Event(i);
        if self.ch(c).stop_count < self.ch(c).max_stop_count {
            return;
        }
        let prev = self.ch(c).direction;
        let reverse = (default + 2) % 4;
        let mut d = self.ch(c).direction;
        if d != reverse {
            d = default;
        }
        self.move_dir(c, d);
        if self.is_stopping(c) && self.ch(c).stop_count >= self.ch(c).max_stop_count + 20 {
            self.move_dir(c, (d + 2) % 4);
        }
        self.after_failed_move(i, prev);
        let b = self.ch_mut(c);
        b.max_stop_count = step_count(b.move_frequency);
    }
    fn move_toward(&mut self, i: usize, toward: bool) {
        let c = Ch::Event(i);
        let (sx, sy) = (self.screen_x(c), self.screen_y(c, true));
        let in_sight = sx >= -32 && sx <= 352 && sy >= -32 && sy <= 272;
        let prev = self.ch(c).direction;
        let d = if !in_sight {
            self.rng.range(0, 3)
        } else {
            match self.rng.range(0, 9) {
                0 => self.ch(c).direction,
                1 => self.rng.range(0, 3),
                _ => {
                    if toward {
                        self.dir_toward_player(c)
                    } else {
                        self.dir_away_player(c)
                    }
                }
            }
        };
        self.move_dir(c, d);
        self.after_failed_move(i, prev);
        let b = self.ch_mut(c);
        b.max_stop_count = step_count(b.move_frequency);
    }

    // ---- player ------------------------------------------------------------------
    pub fn check_trigger_here(&mut self, triggers: &[i32], by_key: bool) -> bool {
        if self.s.party_location.vehicle == 3 {
            return false;
        }
        let (px, py) = self.player_pos();
        let mut result = false;
        for i in 0..self.s.map_info.events.len() {
            let b = &self.s.map_info.events[i].base;
            if b.active && b.position_x == px && b.position_y == py && b.layer != LAYER_SAME && self.trigger(i).is_some_and(|t| triggers.contains(&t)) {
                self.s.party_location.encounter_calling = false;
                result |= self.schedule_event(i, by_key, true);
            }
        }
        result
    }
    pub fn check_trigger_there(&mut self, triggers: &[i32], x: i32, y: i32, by_key: bool) -> bool {
        if self.s.party_location.vehicle == 3 {
            return false;
        }
        let mut result = false;
        for i in 0..self.s.map_info.events.len() {
            let b = &self.s.map_info.events[i].base;
            if b.active && b.position_x == x && b.position_y == y && b.layer == LAYER_SAME && self.trigger(i).is_some_and(|t| triggers.contains(&t)) {
                self.s.party_location.encounter_calling = false;
                result |= self.schedule_event(i, by_key, true);
            }
        }
        result
    }
    fn front(&self) -> (i32, i32) {
        let b = &self.s.party_location.base;
        (self.round_x(b.position_x + dx(b.direction)), self.round_y(b.position_y + dy(b.direction)))
    }
    pub fn check_action_event(&mut self) -> bool {
        if self.s.party_location.base.flying {
            return false;
        }
        let (mut fx, mut fy) = self.front();
        let mut r = self.check_trigger_there(&[TRIGGER_TOUCHED, TRIGGER_COLLISION], fx, fy, true);
        r |= self.check_trigger_here(&[TRIGGER_ACTION], true);
        let mut got = self.check_trigger_there(&[TRIGGER_ACTION], fx, fy, true);
        let d = self.s.party_location.base.direction;
        for _ in 0..3 {
            if got || !self.is_counter(fx, fy) {
                break;
            }
            fx = self.round_x(fx + dx(d));
            fy = self.round_y(fy + dy(d));
            got |= self.check_trigger_there(&[TRIGGER_ACTION], fx, fy, true);
        }
        r || got
    }
    fn player_next_action(&mut self) {
        if self.update_airship() {
            return;
        }
        self.update_move_route(Ch::Player, true);
        if self.fg_running {
            self.s.party_location.menu_calling = false;
            return;
        }
        let b = &self.s.party_location.base;
        if b.pause || b.move_route_overwrite || self.message_active {
            return;
        }
        if self.s.party_location.encounter_calling {
            self.s.party_location.menu_calling = false;
            self.s.party_location.encounter_calling = false;
            if let Some(troop) = self.pick_encounter() {
                self.request_encounter = Some(troop);
                return;
            }
        }
        if self.s.party_location.menu_calling {
            self.s.party_location.menu_calling = false;
            let b = &mut self.s.party_location.base;
            b.anim_count = 0;
            b.anim_frame = 1;
            self.request_menu = true;
            return;
        }
        self.check_trigger_here(&[TRIGGER_COLLISION], false);
        if self.any_event_starting() {
            return;
        }
        if let Some(d) = self.input_dir {
            let through = self.s.party_location.base.move_route_through;
            self.s.party_location.base.through = through;
            self.move_player(d);
            self.s.party_location.base.through = self.s.party_location.base.move_route_through;
            if self.is_stopping(Ch::Player) {
                let (fx, fy) = self.front();
                self.check_trigger_there(&[TRIGGER_TOUCHED, TRIGGER_COLLISION], fx, fy, false);
            }
        }
        if self.is_stopping(Ch::Player) {
            if self.input_decision && !self.get_on_off_vehicle() {
                self.check_action_event();
            }
            return;
        }
        self.s.inventory.steps = (self.s.inventory.steps + 1).min(9_999_999);
        self.apply_step_states();
        self.update_encounter_steps();
    }
    fn move_player(&mut self, d: i32) {
        let vehicle = self.s.party_location.vehicle;
        if self.s.party_location.aboard && vehicle > 0 {
            // The vehicle checks passability with its own terrain rules.
            let v = Ch::Vehicle(vehicle as usize - 1);
            if !self.is_stopping(Ch::Player) {
                return;
            }
            self.ch_mut(Ch::Player).direction = d;
            self.update_facing(Ch::Player);
            let (x, y) = self.player_pos();
            if self.check_way(v, x, y, x + dx(d), y + dy(d), true) {
                let (nx, ny) = (self.round_x(x + dx(d)), self.round_y(y + dy(d)));
                let b = self.ch_mut(Ch::Player);
                b.position_x = nx;
                b.position_y = ny;
                b.remaining_step = TILE;
            }
            return;
        }
        if self.move_dir(Ch::Player, d) && !self.is_stopping(Ch::Player) {
            self.terrain_step_effects();
        }
    }
    fn on_player_step(&mut self) {}
    fn terrain_step_effects(&mut self) {
        let (x, y) = self.player_pos();
        let Some(t) = self.terrain(x, y).cloned() else { return };
        let mut red = false;
        if t.damage != 0 {
            for a in self.party() {
                let prevents = self.equipment_items(a).iter().any(|i| i.no_terrain_damage);
                if t.damage < 0 || !prevents {
                    if t.damage > 0 {
                        red = true;
                    }
                    self.change_hp(a, -t.damage, false);
                }
            }
        }
        if self.is2k3 && (!t.on_damage_se || red) && !t.footstep.name.is_empty() {
            self.sounds.push(t.footstep.clone());
        }
        if red {
            self.flash_step_damage();
        }
    }
    fn flash_step_damage(&mut self) {
        let sc = &mut self.s.screen;
        sc.flash_red = 31;
        sc.flash_green = 10;
        sc.flash_blue = 10;
        sc.flash_current_level = 31. * 0.5;
        sc.flash_time_left = 0.max(10);
    }
    fn apply_step_states(&mut self) {
        let db = self.db.clone();
        let mut damage = false;
        let steps = self.s.inventory.steps;
        for a in self.party() {
            for st in self.states(a) {
                let Some(s) = elem(&db.states, st) else { continue };
                if s.hp_change_map_steps > 0 && steps % s.hp_change_map_steps == 0 {
                    let v = s.hp_change_map_val;
                    match s.hp_change_type {
                        1 => self.change_hp(a, v, false),
                        2 => {
                            self.change_hp(a, -v, false);
                            damage = true;
                        }
                        _ => {}
                    }
                }
                if s.sp_change_map_steps > 0 && steps % s.sp_change_map_steps == 0 {
                    let v = s.sp_change_map_val;
                    let sp = self.sp(a);
                    match s.sp_change_type {
                        1 => self.set_sp(a, sp + v),
                        2 => self.set_sp(a, sp - v),
                        _ => {}
                    }
                }
            }
        }
        if damage {
            self.flash_step_damage();
        }
    }
    fn update_encounter_steps(&mut self) {
        if self.s.party_location.base.flying {
            return;
        }
        let steps = self.s.map_info.encounter_steps;
        if steps <= 0 {
            self.s.party_location.total_encounter_rate = 0;
            return;
        }
        let (x, y) = self.player_pos();
        let rate = self.terrain(x, y).map_or(100, |t| t.encounter_rate);
        self.s.party_location.total_encounter_rate += rate;
        let table: [(i32, f32); 9] = [(0, 0.0625), (20, 0.125), (40, 0.25), (60, 0.5), (100, 2.0), (140, 4.0), (160, 8.0), (180, 16.0), (i32::MAX, 16.0)];
        let ratio = self.s.party_location.total_encounter_rate / steps;
        let mut row = 0;
        while ratio >= table[row + 1].0 {
            row += 1;
        }
        let (r1, r2) = (table[row], table[row + 1]);
        let p = (r1.1 + (r2.1 - r1.1) * ((ratio - r1.0) as f32 / ((r2.0 - r1.0).max(1)) as f32).min(1.)) / steps as f32;
        if self.rng.range(0, 9999) < (p * 10000.) as i32 {
            self.s.party_location.total_encounter_rate = 0;
            self.s.party_location.encounter_calling = true;
        }
    }
    fn pick_encounter(&mut self) -> Option<i32> {
        let id = self.map().id;
        let mut troops = Vec::new();
        let mut m = id;
        let (px, py) = self.player_pos();
        // Area maps add their encounters when the player is inside the rectangle.
        for info in &self.tree.maps {
            if info.type_ == 2 && info.parent_map == id {
                let r = &info.area_rect;
                if (r.l as i32..r.r as i32).contains(&px) && (r.t as i32..r.b as i32).contains(&py) {
                    troops.extend(info.encounters.iter().map(|e| e.troop_id));
                }
            }
        }
        for _ in 0..32 {
            let Some(info) = elem(&self.tree.maps, m) else { break };
            if !info.encounters.is_empty() || info.parent_map == 0 {
                troops.extend(info.encounters.iter().map(|e| e.troop_id));
                break;
            }
            m = info.parent_map;
        }
        let terrain = self.terrain_id(px, py);
        troops.retain(|&t| elem(&self.db.troops, t).is_some_and(|tr| tr.terrain_set.get(terrain as usize - 1).copied().unwrap_or(true)));
        if troops.is_empty() {
            return None;
        }
        let i = self.rng.range(0, troops.len() as i32 - 1) as usize;
        Some(troops[i])
    }
    pub fn any_event_starting(&self) -> bool {
        self.s.map_info.events.iter().any(|e| e.waiting_execution) || self.s.common_events.iter().any(|_| false)
    }

    // ---- vehicles ----------------------------------------------------------------
    fn update_airship(&mut self) -> bool {
        let v = self.s.party_location.vehicle;
        if v != 3 || !self.vehicle(2).base.flying {
            return false;
        }
        let a = self.vehicle_mut(2);
        if a.remaining_ascent > 0 {
            a.remaining_ascent = (a.remaining_ascent - 8).max(0);
            return true;
        }
        if a.remaining_descent > 0 {
            a.remaining_descent = (a.remaining_descent - 8).max(0);
            if a.remaining_descent == 0 {
                a.base.flying = false;
                let (x, y) = (a.base.position_x, a.base.position_y);
                if self.can_land(x, y) {
                    let a = self.vehicle_mut(2);
                    a.base.direction = LEFT;
                    a.base.facing = LEFT;
                    self.s.party_location.base.flying = false;
                    self.s.party_location.aboard = false;
                    self.s.party_location.base.facing = DOWN;
                    self.s.party_location.vehicle = 0;
                    self.s.party_location.base.move_speed = self.s.party_location.preboard_move_speed;
                    let m = self.s.system.before_vehicle_music.clone();
                    self.play_bgm(m);
                } else {
                    let a = self.vehicle_mut(2);
                    a.remaining_ascent = TILE;
                    a.base.flying = true;
                }
            }
            return true;
        }
        false
    }
    fn can_land(&self, x: i32, y: i32) -> bool {
        if !self.valid(x, y) || !self.terrain(x, y).is_some_and(|t| t.airship_land) {
            return false;
        }
        for (i, e) in self.s.map_info.events.iter().enumerate() {
            if e.base.position_x == x && e.base.position_y == y && e.base.active && self.map().events[i].page.is_some() {
                return false;
            }
        }
        for v in 0..2 {
            if self.vehicle_here(v) && self.in_position(Ch::Vehicle(v), x, y) {
                return false;
            }
        }
        let bits = PASS_DOWN | PASS_LEFT | PASS_RIGHT | PASS_UP;
        self.lower_pass(x, y, bits) && self.upper_pass(self.upper_tile(x, y)) & bits != 0
    }
    pub fn get_on_off_vehicle(&mut self) -> bool {
        let b = &mut self.s.party_location.base;
        if b.direction >= 4 {
            b.direction = b.facing;
        }
        if self.s.party_location.aboard { self.get_off_vehicle() } else { self.get_on_vehicle() }
    }
    fn get_on_vehicle(&mut self) -> bool {
        let (px, py) = self.player_pos();
        let air_here = self.vehicle_here(2) && self.in_position(Ch::Vehicle(2), px, py);
        let kind;
        if air_here && self.is_stopping(Ch::Player) && self.is_stopping(Ch::Vehicle(2)) {
            kind = 3;
            let speed = self.s.party_location.base.move_speed;
            let vspeed = self.vehicle(2).base.move_speed;
            let pl = &mut self.s.party_location;
            pl.vehicle = 3;
            pl.aboard = true;
            pl.base.facing = LEFT;
            pl.preboard_move_speed = speed;
            pl.base.move_speed = vspeed;
            let a = self.vehicle_mut(2);
            a.remaining_ascent = TILE;
            a.base.flying = true;
            self.s.party_location.base.flying = true;
        } else {
            let (fx, fy) = self.front();
            let v = if self.vehicle_here(1) && self.in_position(Ch::Vehicle(1), fx, fy) {
                1
            } else if self.vehicle_here(0) && self.in_position(Ch::Vehicle(0), fx, fy) {
                0
            } else {
                return false;
            };
            let d = self.s.party_location.base.direction;
            let mask = match d {
                UP => PASS_UP,
                DOWN => PASS_DOWN,
                LEFT => PASS_LEFT,
                _ => PASS_RIGHT,
            };
            if !self.tile_passable(Some(Ch::Player), mask, px, py) {
                return false;
            }
            kind = v as i32 + 1;
            self.s.party_location.base.through = true;
            self.move_dir(Ch::Player, d);
            self.s.party_location.base.through = self.s.party_location.base.move_route_through;
            let speed = self.s.party_location.base.move_speed;
            let pl = &mut self.s.party_location;
            pl.vehicle = kind;
            pl.preboard_move_speed = speed;
            pl.boarding = true;
        }
        self.s.system.before_vehicle_music = self.s.system.current_music.clone();
        let m = match kind {
            1 => self.s.system.boat_music.clone(),
            2 => self.s.system.ship_music.clone(),
            _ => self.s.system.airship_music.clone(),
        };
        let m = if m.name.is_empty() { [&self.db.system.boat_music, &self.db.system.ship_music, &self.db.system.airship_music][kind as usize - 1].clone() } else { m };
        self.play_bgm(m);
        true
    }
    fn get_off_vehicle(&mut self) -> bool {
        let v = self.s.party_location.vehicle;
        if v == 0 {
            return false;
        }
        if v == 3 {
            let a = self.vehicle(2);
            if a.remaining_ascent > 0 || a.remaining_descent > 0 {
                return false;
            }
            self.s.party_location.base.facing = LEFT;
            let a = self.vehicle_mut(2);
            a.base.facing = LEFT;
            a.remaining_descent = TILE;
            return true;
        }
        let (fx, fy) = self.front();
        if !self.valid(fx, fy) {
            return false;
        }
        for (i, e) in self.s.map_info.events.iter().enumerate() {
            if e.base.position_x == fx && e.base.position_y == fy && e.base.layer == LAYER_SAME && e.base.active && self.map().events[i].page.is_some() {
                return false;
            }
        }
        let (px, py) = self.player_pos();
        let mask = if fx > px {
            PASS_LEFT
        } else if fx < px {
            PASS_RIGHT
        } else if fy > py {
            PASS_UP
        } else {
            PASS_DOWN
        };
        if !self.tile_passable(None, mask, fx, fy) {
            return false;
        }
        let vi = v as usize - 1;
        let veh = self.vehicle_mut(vi);
        veh.base.direction = LEFT;
        veh.base.facing = LEFT;
        let pl = &mut self.s.party_location;
        pl.aboard = false;
        pl.base.move_speed = pl.preboard_move_speed;
        pl.unboarding = true;
        pl.base.through = true;
        let d = pl.base.direction;
        self.move_dir(Ch::Player, d);
        self.s.party_location.base.through = self.s.party_location.base.move_route_through;
        self.s.party_location.vehicle = 0;
        let m = self.s.system.before_vehicle_music.clone();
        self.play_bgm(m);
        true
    }
    /// Player update after movement: boarding, vehicle sync, panning, menu key.
    pub fn update_player(&mut self, cancel: bool) {
        self.update_character(Ch::Player);
        if self.is_stopping(Ch::Player) {
            if self.s.party_location.boarding {
                let v = self.s.party_location.vehicle;
                let speed = if v > 0 { self.vehicle(v as usize - 1).base.move_speed } else { 4 };
                let pl = &mut self.s.party_location;
                pl.aboard = true;
                pl.boarding = false;
                pl.base.facing = LEFT;
                pl.base.move_speed = speed;
            }
            self.s.party_location.unboarding = false;
        }
        let v = self.s.party_location.vehicle;
        if self.s.party_location.aboard && v > 0 {
            let p = self.s.party_location.base.clone();
            let veh = &mut self.vehicle_mut(v as usize - 1).base;
            veh.processed = true;
            veh.map_id = p.map_id;
            veh.position_x = p.position_x;
            veh.position_y = p.position_y;
            veh.direction = p.direction;
            veh.facing = p.facing;
            veh.remaining_step = p.remaining_step;
            veh.anim_count += 1;
            if veh.anim_count >= 12 {
                veh.anim_frame = (veh.anim_frame + 1) % 4;
                veh.anim_count = 0;
            }
            veh.move_route_overwrite = false;
        }
        self.update_pan();
        if self.s.system.menu_allowed && !self.message_active && !self.fg_running && cancel {
            self.s.party_location.menu_calling = true;
        }
    }

    // ---- scrolling ---------------------------------------------------------------
    pub fn pan_x(&self) -> i32 {
        self.s.party_location.pan_current_x - crate::lcf::kPanXDefault
    }
    pub fn pan_y(&self) -> i32 {
        self.s.party_location.pan_current_y - crate::lcf::kPanYDefault
    }
    pub fn center_on_player(&mut self) {
        let x = self.sprite_x(Ch::Player) - 9 * TILE + 0 * self.pan_x() - self.pan_x();
        let y = self.sprite_y(Ch::Player) - 7 * TILE - self.pan_y();
        self.set_position(x, y);
    }
    pub fn set_position(&mut self, x: i32, y: i32) {
        let (nx, ny) = (self.clamp_scroll_x(x), self.clamp_scroll_y(y));
        let (ox, oy) = (self.s.map_info.position_x, self.s.map_info.position_y);
        self.s.map_info.position_x = nx;
        self.s.map_info.position_y = ny;
        self.on_scrolled(nx - ox, ny - oy);
    }
    fn clamp_scroll_x(&self, x: i32) -> i32 {
        let m = self.map();
        if m.loop_x() {
            x.rem_euclid(m.width() * TILE)
        } else {
            x.clamp(0, ((m.width() - 20) * TILE).max(0))
        }
    }
    fn clamp_scroll_y(&self, y: i32) -> i32 {
        let m = self.map();
        if m.loop_y() {
            y.rem_euclid(m.height() * TILE)
        } else {
            y.clamp(0, ((m.height() - 15) * TILE).max(0))
        }
    }
    pub fn scroll(&mut self, ddx: i32, ddy: i32) {
        let (x, y) = (self.s.map_info.position_x + ddx, self.s.map_info.position_y + ddy);
        self.set_position(x, y);
    }
    fn on_scrolled(&mut self, ddx: i32, ddy: i32) {
        if ddx == 0 && ddy == 0 {
            return;
        }
        let m = self.map.as_mut().unwrap();
        if self.s.map_info.parallax_horz {
            m.parallax_ox += ddx / 2;
        } else {
            m.parallax_ox += ddx;
        }
        if self.s.map_info.parallax_vert {
            m.parallax_oy += ddy / 2;
        } else {
            m.parallax_oy += ddy;
        }
        // Pictures fixed to the map move with it.
        for p in &mut self.s.pictures {
            if p.fixed_to_map {
                p.current_x -= f64::from(ddx) / 16.;
                p.current_y -= f64::from(ddy) / 16.;
                p.finish_x -= f64::from(ddx) / 16.;
                p.finish_y -= f64::from(ddy) / 16.;
            }
        }
    }
    fn scroll_with_player(&mut self, amount: i32, was_jumping: bool) {
        if self.s.party_location.pan_state == 0 {
            return;
        }
        let m = self.map();
        let (mw, mh) = (m.width() * TILE, m.height() * TILE);
        let (px, py) = self.player_pos();
        let mut ddx = px * TILE - self.s.map_info.position_x - self.pan_x() - 9 * TILE;
        let mut ddy = py * TILE - self.s.map_info.position_y - self.pan_y() - 7 * TILE;
        ddx = (ddx + mw / 2).rem_euclid(mw) - mw / 2;
        ddy = (ddy + mh / 2).rem_euclid(mh) - mh / 2;
        let (sx, sy) = (ddx.signum(), ddy.signum());
        if was_jumping {
            let b = &self.s.party_location.base;
            let jdx = sx * (b.position_x - b.begin_jump_x).abs();
            let jdy = sy * (b.position_y - b.begin_jump_y).abs();
            self.scroll(amount * jdx, amount * jdy);
            if !self.s.party_location.base.jumping {
                let x = TILE * ((self.s.map_info.position_x as f64 / TILE as f64).round() as i32);
                let y = TILE * ((self.s.map_info.position_y as f64 / TILE as f64).round() as i32);
                self.s.map_info.position_x = self.clamp_scroll_x(x);
                self.s.map_info.position_y = self.clamp_scroll_y(y);
            }
            return;
        }
        let d = self.s.party_location.base.direction;
        let mut mx = 0;
        let mut my = 0;
        if sy < 0 && matches!(d, UP | 4 | 7) || sy > 0 && matches!(d, DOWN | 5 | 6) {
            my = sy;
        }
        if sx > 0 && matches!(d, RIGHT | 4 | 5) || sx < 0 && matches!(d, LEFT | 6 | 7) {
            mx = sx;
        }
        self.scroll(mx * amount, my * amount);
    }
    fn update_pan(&mut self) {
        let pl = &mut self.s.party_location;
        let (cx, cy) = (pl.pan_current_x, pl.pan_current_y);
        let step = pl.pan_speed;
        let mv = |cur: i32, fin: i32| -> i32 {
            if cur < fin {
                (cur + step).min(fin)
            } else if cur > fin {
                (cur - step).max(fin)
            } else {
                cur
            }
        };
        pl.pan_current_x = mv(cx, pl.pan_finish_x);
        pl.pan_current_y = mv(cy, pl.pan_finish_y);
        let (ddx, ddy) = (cx - self.s.party_location.pan_current_x, cy - self.s.party_location.pan_current_y);
        if ddx != 0 || ddy != 0 {
            self.scroll(ddx, ddy);
        }
    }
    pub fn pan_pending(&self) -> bool {
        let pl = &self.s.party_location;
        pl.pan_current_x != pl.pan_finish_x || pl.pan_current_y != pl.pan_finish_y
    }

    // ---- per-frame map update ----------------------------------------------------
    pub fn reset_processed(&mut self) {
        self.s.party_location.base.processed = false;
        for v in 0..3 {
            self.vehicle_mut(v).base.processed = false;
        }
        for e in &mut self.s.map_info.events {
            e.base.processed = false;
        }
    }
    pub fn update_parallax(&mut self) {
        let mi = &self.s.map_info;
        let (hx, hy) = (mi.parallax_horz && mi.parallax_horz_auto, mi.parallax_vert && mi.parallax_vert_auto);
        let (sx, sy) = (mi.parallax_horz_speed, mi.parallax_vert_speed);
        let speed = |s: i32| if s > 0 { 1 << (s - 1).min(7) } else if s < 0 { -(1 << (-s - 1).min(7)) } else { 0 };
        let m = self.map.as_mut().unwrap();
        if hx {
            m.parallax_ox += speed(sx);
        }
        if hy {
            m.parallax_oy += speed(sy);
        }
    }
}

pub fn step_count(freq: i32) -> i32 {
    if freq >= 8 { 0 } else { 1 << (9 - freq.max(1)) }
}
pub fn turn_count(freq: i32) -> i32 {
    if freq >= 8 { 0 } else { 1 << (8 - freq.max(1)) }
}
