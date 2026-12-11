// SPDX-License-Identifier: MPL-2.0
//! Character movement: player input, autonomous movement, routes and
//! touch triggers.
//!
//! Positions are in half tiles. A step moves one half tile ("half step")
//! or two (Game.dat setting 8: 0 half, 1 full; route codes 48/49 and 290
//! code 18 change it per character), as `Game.exe` adds the character's
//! step width (`+176`) in the step functions (`0x9F04B0` and siblings).
//! Players move in 4 or 8 directions (setting 2).
//!
//! Route codes (`Game.exe` 3.739 `0xA031C0`): 0–7 move down, left, right,
//! up, down-left, down-right, up-left, up-right; 8–15 face those ways
//! (4-direction characters take the nearer of the two); 16 random move;
//! 17/18 toward/away from the player; 19/20 forward/backward; 21 jump by
//! (int 0, int 1); 22/23 turn right/left; 24 turn left or right at random;
//! 25 face a random way; 26/27 face toward/away from the player; 28
//! variable int 0 = int 1; 29/30/31 move speed / frequency / animation
//! frequency; 32/33 idle animation on/off; 34/35 move animation on/off;
//! 36/37 fixed direction on/off; 38/39 through on/off; 40/41 above the
//! player on/off; 44 graphic (system database type 8 entry); 45 opacity;
//! 46 a sound effect (list number); 47 wait frames; 48/49 half/full steps;
//! 50/51/52/56/57 animation pattern 1–5; 53 approach event int 0; 54
//! approach position (int 0, int 1); 55 variable int 0 += int 1; 58 height;
//! 62 move to position (int 0, int 1).
//!
//! Timing (speed levels 0–6 slowest to fastest, frequency and animation
//! frequency 0–6 fastest to slowest) uses these frame tables; the per-frame
//! motion of `Game.exe` was not recovered, so they are an inference from
//! the documented levels (3 standard).

use crate::data::command::RouteCommand;
use crate::game::*;
use crate::vars::Scope;

/// Frames to cross one full tile at speed level 0–6.
const SPEED_FRAMES: [u32; 7] = [128, 64, 32, 16, 8, 4, 2];
/// Frames between autonomous moves at frequency level 0–6.
const FREQUENCY_FRAMES: [u32; 7] = [0, 8, 16, 32, 64, 128, 256];
/// Frames per animation pattern at animation frequency 0–6.
pub const ANIMATION_FRAMES: [u32; 7] = [2, 4, 6, 8, 12, 16, 24];

impl Character {
    /// Half tiles per step.
    pub fn step(&self) -> i32 {
        if self.half_step { 1 } else { 2 }
    }
}

pub fn pressed_dir(keys: Keys, eight: bool) -> u8 {
    let (d, l, r, u) = (keys.down & KEY_DOWN != 0, keys.down & KEY_LEFT != 0, keys.down & KEY_RIGHT != 0, keys.down & KEY_UP != 0);
    if eight {
        match (d, l, r, u) {
            (true, true, false, _) => return 1,
            (true, false, true, _) => return 3,
            (false, true, false, true) => return 7,
            (false, false, true, true) => return 9,
            _ => {}
        }
    }
    if d {
        2
    } else if l {
        4
    } else if r {
        6
    } else if u {
        8
    } else {
        0
    }
}

fn eight_way(g: &Game) -> bool {
    g.project.game.settings.get(2).copied() == Some(8)
}

pub fn player_input(g: &mut Game) {
    if g.player.moving {
        return;
    }
    let dir = pressed_dir(g.keys, eight_way(g));
    if dir != 0 {
        if g.player.flags & PAGE_FIXED_DIR == 0 {
            g.player.dir = dir;
        }
        let step = g.player.step();
        if g.can_move(None, g.player.x, g.player.y, dir, step) {
            start_step(&mut g.player, dir, step);
        }
        touch_from_player(g, dir, step);
        return;
    }
    if g.keys.pressed & KEY_OK != 0 {
        // Action: events under the player (through) or in front.
        let (dx, dy) = dir_delta(g.player.dir);
        let (fx, fy) = (g.player.x + 2 * dx, g.player.y + 2 * dy);
        let hit = |e: &Character, x: i32, y: i32| {
            let (rx, ry) = (i32::from(e.collision[0]), i32::from(e.collision[1]));
            (e.x - x).abs() <= 1 + rx && (e.y - y).abs() <= 1 + ry
        };
        let found = g
            .events
            .iter()
            .position(|e| !e.erased && e.page.is_some() && e.trigger == TRIGGER_ACTION && e.through() && (e.x - g.player.x).abs() < 2 && (e.y - g.player.y).abs() < 2)
            .or_else(|| g.events.iter().position(|e| !e.erased && e.page.is_some() && e.trigger == TRIGGER_ACTION && hit(e, fx, fy)));
        if let Some(i) = found {
            g.start_event(i);
        }
    }
}

fn touch_from_player(g: &mut Game, dir: u8, step: i32) {
    let (dx, dy) = dir_delta(dir);
    let (tx, ty) = (g.player.x + step * dx, g.player.y + step * dy);
    if let Some(i) = g.events.iter().position(|e| {
        !e.erased
            && e.page.is_some()
            && matches!(e.trigger, TRIGGER_PLAYER_TOUCH | TRIGGER_EVENT_TOUCH)
            && (e.x - tx).abs() <= 1 + i32::from(e.collision[0])
            && (e.y - ty).abs() <= 1 + i32::from(e.collision[1])
    }) {
        g.start_event(i);
    }
}

pub fn touch_and_auto(g: &mut Game) {
    for i in 0..g.events.len() {
        let e = &g.events[i];
        if e.erased || e.page.is_none() {
            continue;
        }
        if e.trigger == TRIGGER_AUTO {
            g.start_event(i);
            return;
        }
        if e.trigger == TRIGGER_EVENT_TOUCH && !g.player.moving && (e.x - g.player.x).abs() < 2 + i32::from(e.collision[0]) && (e.y - g.player.y).abs() < 2 + i32::from(e.collision[1]) {
            g.start_event(i);
            return;
        }
    }
}

pub fn start_step(c: &mut Character, dir: u8, step: i32) {
    let (dx, dy) = dir_delta(dir);
    c.x += dx * step;
    c.y += dy * step;
    // The offset (half tiles) decays to 0 over the move.
    c.off = [-(dx * step) as f32, -(dy * step) as f32];
    c.moving = true;
}

/// Advances a moving character (and its jump arc) by one frame.
fn advance(c: &mut Character) {
    c.anim_count += 1;
    if !c.moving {
        return;
    }
    // Two half tiles per SPEED_FRAMES frames.
    let per = 2. / SPEED_FRAMES[c.move_speed.min(6) as usize] as f32;
    for o in &mut c.off {
        *o = if *o > 0. { (*o - per).max(0.) } else { (*o + per).min(0.) };
    }
    if c.off == [0.; 2] {
        c.moving = false;
        c.jump = 0;
    }
}

pub fn move_characters(g: &mut Game) {
    advance(&mut g.player);
    for m in &mut g.party {
        advance(m);
    }
    follow_party(g);
    for i in 0..g.events.len() {
        advance(&mut g.events[i]);
        if g.events[i].moving || g.events[i].erased || g.events[i].page.is_none() {
            continue;
        }
        if g.events[i].custom.is_some() {
            step_route(g, Some(i), true);
            continue;
        }
        let wait = FREQUENCY_FRAMES[g.events[i].frequency.min(6) as usize];
        g.events[i].stop_count += 1;
        if g.events[i].stop_count < wait {
            continue;
        }
        // Page movement types: 0 none, 1 random, 2 toward the player,
        // 3 custom route.
        match g.events[i].move_type {
            1 => {
                g.events[i].stop_count = 0;
                let dir = [2u8, 4, 6, 8][(g.next_random() % 4) as usize];
                move_dir(g, Some(i), dir);
            }
            2 => {
                g.events[i].stop_count = 0;
                let d = toward(g, Some(i), g.player.x, g.player.y, false);
                move_dir(g, Some(i), d);
            }
            3 if g.events[i].route.is_some() => step_route(g, Some(i), false),
            _ => {}
        }
    }
    if g.player.custom.is_some() && !g.player.moving {
        step_route(g, None, true);
    }
}

/// Party members follow the one in front (Sys37 steps apart).
fn follow_party(g: &mut Game) {
    let gap = g.vars.sys(37).max(0);
    let mut leader = (g.player.x, g.player.y);
    for m in &mut g.party {
        if m.moving {
            leader = (m.x, m.y);
            continue;
        }
        let (dx, dy) = (leader.0 - m.x, leader.1 - m.y);
        if dx.abs() + dy.abs() > gap.max(1) {
            let dir = if dx.abs() > dy.abs() { if dx > 0 { 6 } else { 4 } } else if dy > 0 { 2 } else { 8 };
            m.dir = dir;
            let step = m.step();
            start_step(m, dir, step);
        }
        leader = (m.x, m.y);
    }
}

pub fn move_forced(g: &mut Game) {
    advance(&mut g.player);
    for i in 0..g.events.len() {
        advance(&mut g.events[i]);
        if !g.events[i].moving && g.events[i].custom.is_some() {
            step_route(g, Some(i), true);
        }
    }
    if g.player.custom.is_some() && !g.player.moving {
        step_route(g, None, true);
    }
}

fn ch(g: &mut Game, who: Option<usize>) -> &mut Character {
    match who {
        Some(i) => &mut g.events[i],
        None => &mut g.player,
    }
}

/// Turns (unless fixed) and steps; whether the step happened.
fn move_dir(g: &mut Game, who: Option<usize>, d: u8) -> bool {
    if d == 0 {
        return false;
    }
    let c = ch(g, who);
    if c.flags & PAGE_FIXED_DIR == 0 {
        c.dir = d;
    }
    let (x, y, step) = (c.x, c.y, c.step());
    if g.can_move(who, x, y, d, step) {
        start_step(ch(g, who), d, step);
        true
    } else {
        false
    }
}

/// The direction toward (or away from) a half-tile position.
fn toward(g: &mut Game, who: Option<usize>, tx: i32, ty: i32, away: bool) -> u8 {
    let c = ch(g, who);
    let (dx, dy) = (tx - c.x, ty - c.y);
    let (dx, dy) = if away { (-dx, -dy) } else { (dx, dy) };
    if dx == 0 && dy == 0 {
        return 0;
    }
    if dx.abs() > dy.abs() {
        if dx > 0 { 6 } else { 4 }
    } else if dy > 0 {
        2
    } else {
        8
    }
}

fn turn(d: u8, right: bool, eight: bool) -> u8 {
    const RING: [u8; 8] = [2, 1, 4, 7, 8, 9, 6, 3];
    let i = RING.iter().position(|&x| x == d).unwrap_or(0);
    let step = if eight { 1 } else { 2 };
    // Right turns go clockwise (down → left → up → right).
    let j = if right { (i + step) % 8 } else { (i + 8 - step) % 8 };
    RING[j]
}

fn operand(g: &mut Game, who: Option<usize>, v: i32) -> i32 {
    let scope = Scope { map_event: who.map(|i| g.events[i].id), common_event: None };
    let vars = std::mem::take(&mut g.vars);
    let r = vars.get(&mut WorldView::new(g), v, scope);
    g.vars = vars;
    r
}

fn set_operand(g: &mut Game, who: Option<usize>, target: i32, value: i32, add: bool) {
    let scope = Scope { map_event: who.map(|i| g.events[i].id), common_event: None };
    let mut vars = std::mem::take(&mut g.vars);
    let cur = vars.get(&mut WorldView::new(g), target, scope);
    vars.set(&mut WorldView::new(g), target, scope, if add { cur.wrapping_add(value) } else { value });
    g.vars = vars;
}

/// One step of a route (forced from 201, or the page's custom route).
pub fn step_route(g: &mut Game, who: Option<usize>, forced: bool) {
    let state = if forced { ch(g, who).custom.take() } else { ch(g, who).route.take() };
    let Some(mut r) = state else { return };
    if r.wait > 0 {
        r.wait -= 1;
        put_back(ch(g, who), r, forced);
        return;
    }
    if r.at >= r.steps.len() {
        if r.flags & 1 != 0 && !r.steps.is_empty() {
            r.at = 0;
        } else {
            if !forced {
                put_back(ch(g, who), r, forced);
            }
            return;
        }
    }
    let step: RouteCommand = r.steps[r.at].clone();
    let arg = |k: usize| step.args.get(k).copied().unwrap_or(0);
    let skip = r.flags & 2 != 0;
    let eight = eight_way(g);
    let mut done = true;
    let set_flag = |c: &mut Character, bit: u8, on: bool| if on { c.flags |= bit } else { c.flags &= !bit };
    match step.code {
        0..=7 => done = move_dir(g, who, [2u8, 4, 6, 8, 1, 3, 7, 9][step.code as usize]) || skip,
        8..=11 => face(ch(g, who), [2u8, 4, 6, 8][(step.code - 8) as usize]),
        12..=15 => {
            let d = [1u8, 3, 7, 9][(step.code - 12) as usize];
            let c = ch(g, who);
            if c.flags & PAGE_FIXED_DIR == 0 {
                // A 4-direction character takes the horizontal neighbour,
                // or down/up when already facing that side.
                c.dir = if eight { d } else { match d {
                    1 => if c.dir == 6 { 2 } else { 4 },
                    3 => if c.dir == 4 { 2 } else { 6 },
                    7 => if c.dir == 6 { 8 } else { 4 },
                    _ => if c.dir == 4 { 8 } else { 6 },
                } };
            }
        }
        16 => {
            let d = [2u8, 4, 6, 8][(g.next_random() % 4) as usize];
            move_dir(g, who, d);
        }
        17 | 18 => {
            let (px, py) = (g.player.x, g.player.y);
            let d = toward(g, who, px, py, step.code == 18);
            move_dir(g, who, d);
        }
        19 => {
            let d = ch(g, who).dir;
            done = move_dir(g, who, d) || skip;
        }
        20 => {
            let d = ch(g, who).dir;
            let c = ch(g, who);
            let (x, y, s) = (c.x, c.y, c.step());
            if g.can_move(who, x, y, opposite(d), s) {
                start_step(ch(g, who), opposite(d), s);
            } else {
                done = skip;
            }
        }
        21 => {
            let (dx, dy) = (operand(g, who, arg(0)), operand(g, who, arg(1)));
            let c = ch(g, who);
            c.x += 2 * dx;
            c.y += 2 * dy;
            c.off = [-(2 * dx) as f32, -(2 * dy) as f32];
            c.moving = dx != 0 || dy != 0;
            c.jump = 1;
            if !c.moving {
                // A jump in place still takes a step's time.
                c.off = [0.001, 0.];
                c.moving = true;
            }
        }
        22 | 23 => {
            let c = ch(g, who);
            if c.flags & PAGE_FIXED_DIR == 0 {
                c.dir = turn(c.dir, step.code == 22, eight);
            }
        }
        24 => {
            let right = g.next_random() % 2 == 0;
            let c = ch(g, who);
            if c.flags & PAGE_FIXED_DIR == 0 {
                c.dir = turn(c.dir, right, eight);
            }
        }
        25 => {
            let d = if eight { [1u8, 2, 3, 4, 6, 7, 8, 9][(g.next_random() % 8) as usize] } else { [2u8, 4, 6, 8][(g.next_random() % 4) as usize] };
            face(ch(g, who), d);
        }
        26 | 27 => {
            let (px, py) = (g.player.x, g.player.y);
            let d = toward(g, who, px, py, step.code == 27);
            if d != 0 {
                face(ch(g, who), d);
            }
        }
        28 | 55 => {
            let value = operand(g, who, arg(1));
            set_operand(g, who, arg(0), value, step.code == 55);
        }
        29 => ch(g, who).move_speed = arg(0).clamp(0, 6) as u8,
        30 => ch(g, who).frequency = arg(0).clamp(0, 6) as u8,
        31 => ch(g, who).anim_speed = arg(0).clamp(0, 6) as u8,
        32 | 33 => set_flag(ch(g, who), PAGE_IDLE_ANIM, step.code == 32),
        34 | 35 => set_flag(ch(g, who), PAGE_MOVE_ANIM, step.code == 34),
        36 | 37 => set_flag(ch(g, who), PAGE_FIXED_DIR, step.code == 36),
        38 | 39 => set_flag(ch(g, who), PAGE_THROUGH, step.code == 38),
        40 | 41 => set_flag(ch(g, who), PAGE_ABOVE, step.code == 40),
        44 => {
            let n = operand(g, who, arg(0)).max(0) as usize;
            let file = g.vars.sysdb.string(8, n, 0);
            let c = ch(g, who);
            c.graphic = file;
            c.tile = None;
        }
        45 => {
            let v = operand(g, who, arg(0)).clamp(0, 255) as u8;
            ch(g, who).opacity = v;
        }
        46 => {
            let n = operand(g, who, arg(0));
            if n >= 0 {
                let db = &g.vars.sysdb;
                let n = n as usize;
                let s = Sound::Play { kind: 2, file: db.string(3, n, 0), volume: db.int(3, n, 1), frequency: db.int(3, n, 2), loop_ms: 0, start_ms: 0, fade_frames: 0, pan: 0, channel: 0 };
                g.sounds.push(s);
            }
        }
        47 => r.wait = operand(g, who, arg(0)).max(0) as u32,
        48 | 49 => ch(g, who).half_step = step.code == 48,
        50..=52 | 56 | 57 => {
            let p = match step.code {
                50 => 0,
                51 => 1,
                52 => 2,
                56 => 3,
                _ => 4,
            };
            ch(g, who).frame = p;
        }
        53 => {
            let id = operand(g, who, arg(0));
            if let Some(e) = g.events.iter().find(|e| e.id as i32 == id).map(|e| (e.x, e.y)) {
                let d = toward(g, who, e.0, e.1, false);
                move_dir(g, who, d);
            }
        }
        54 => {
            let (tx, ty) = (2 * operand(g, who, arg(0)), 2 * operand(g, who, arg(1)));
            let d = toward(g, who, tx, ty, false);
            move_dir(g, who, d);
        }
        58 => {
            let h = operand(g, who, arg(0));
            ch(g, who).height = h;
        }
        62 => {
            let (tx, ty) = (2 * operand(g, who, arg(0)), 2 * operand(g, who, arg(1)));
            let c = ch(g, who);
            let (dx, dy) = (tx - c.x, ty - c.y);
            c.x = tx;
            c.y = ty;
            c.off = [-dx as f32, -dy as f32];
            c.moving = dx != 0 || dy != 0;
        }
        c => log::warn!("WOLF: route command {c} {:?}", step.args),
    }
    if done {
        r.at += 1;
    }
    if forced && r.at >= r.steps.len() && r.flags & 1 == 0 {
        return;
    }
    put_back(ch(g, who), r, forced);
}

fn face(c: &mut Character, d: u8) {
    if c.flags & PAGE_FIXED_DIR == 0 {
        c.dir = d;
    }
}

fn put_back(c: &mut Character, r: RouteState, forced: bool) {
    if forced {
        c.custom = Some(r);
    } else {
        c.route = Some(r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_follow_the_ring() {
        assert_eq!(turn(2, true, false), 4);
        assert_eq!(turn(4, true, false), 8);
        assert_eq!(turn(2, false, false), 6);
        assert_eq!(turn(2, true, true), 1);
    }
}
