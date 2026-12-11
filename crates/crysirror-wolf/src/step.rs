// SPDX-License-Identifier: MPL-2.0
//! One frame of play: messages and choices, the interpreters (the
//! foreground event, parallel map events, parallel and auto common
//! events), player input and triggers, character movement and routes,
//! picture tweens and screen effects.
use crate::game::*;
use crate::host::{Run, update_choice};
use crate::interp::{Flow, Frame, Interp, Origin};
use crate::vars::Scope;

/// Commands one interpreter may run per frame before yielding.
const BUDGET: u32 = 100_000;

/// What the adapter must do after a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    /// Load map, place the player at half tiles (x, y).
    Transfer { map: i32, x: i32, y: i32, mode: u8 },
    Title,
    End,
    Save { name: String, save: bool },
}

pub fn frame(g: &mut Game) -> Outcome {
    g.frame += 1;
    g.commands_this_frame = 0;
    // Delayed SE (140 delay frames).
    for d in &mut g.delayed_sounds {
        d.frames = d.frames.saturating_sub(1);
    }
    let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut g.delayed_sounds).into_iter().partition(|d| d.frames == 0);
    g.delayed_sounds = waiting;
    g.sounds.extend(due.into_iter().map(|d| d.sound));
    update_message(g);
    if let Some(c) = &mut g.choice {
        let (before, decided) = (c.cursor, c.result.is_some());
        update_choice(c, g.keys.pressed, &mut g.stop_choice);
        // Choice sounds: Sys17 decide, Sys18 move, Sys19 cancel (SE list).
        let se = match (&c.result, decided) {
            (Some(r), false) if *r == c.cancel && g.keys.pressed & KEY_CANCEL != 0 => Some(19),
            (Some(_), false) => Some(17),
            _ if c.cursor != before => Some(18),
            _ => None,
        };
        if let Some(i) = se {
            let n = g.vars.sys(i);
            if n >= 0 {
                let db = &g.vars.sysdb;
                let n = n as usize;
                g.sounds.push(Sound::Play { kind: 2, file: db.string(3, n, 0), volume: db.int(3, n, 1), frequency: db.int(3, n, 2), loop_ms: 0, start_ms: 0, fade_frames: 0, pan: 0, channel: 0 });
            }
        }
    }
    run_interpreters(g);
    if g.title_requested {
        g.title_requested = false;
        return Outcome::Title;
    }
    if g.end_requested {
        return Outcome::End;
    }
    if let Some((map, x, y, mode)) = g.transfer.take() {
        return Outcome::Transfer { map, x, y, mode };
    }
    if let Some((name, save)) = g.save_request.take() {
        return Outcome::Save { name, save };
    }
    let busy = g.main.is_running() || g.message.is_some() || g.choice.is_some();
    if !busy {
        crate::movement::player_input(g);
        crate::movement::touch_and_auto(g);
    }
    if !busy || g.move_during_event {
        crate::movement::move_characters(g);
    } else {
        // Forced routes still run while events are processing.
        crate::movement::move_forced(g);
    }
    update_camera(g);
    update_pictures(g);
    update_fx(g);
    crate::sysvars::sync_strings(g);
    crate::sysvars::sync_backdrops(g);
    g.refresh_all_pages();
    Outcome::Continue
}

/// Reveals the message at Sys9 characters per second (`\\sp` overrides),
/// handling its events as their position is reached; OK shows the rest up
/// to the next key wait, OK at a wait continues, `\\^` closes alone.
fn update_message(g: &mut Game) {
    let pressed = g.keys.pressed;
    let speed = g.vars.sys(9);
    let Game { message, sounds, .. } = g;
    let Some(m) = message else { return };
    if m.done {
        return;
    }
    if m.timer > 0 {
        m.timer -= 1;
        return;
    }
    let layout = m.layout.clone();
    if m.wait_key {
        if pressed & KEY_OK != 0 {
            m.wait_key = false;
            if m.shown >= layout.units && m.next_event >= layout.events.len() {
                m.done = true;
            }
        }
        return;
    }
    let skip = pressed & (KEY_OK | KEY_CANCEL) != 0;
    loop {
        // Events at the current position.
        while let Some((at, ev)) = layout.events.get(m.next_event) {
            if *at > m.shown {
                break;
            }
            m.next_event += 1;
            match ev {
                crate::textlayout::Event::WaitKey => {
                    m.wait_key = true;
                    return;
                }
                crate::textlayout::Event::Pause(f) => {
                    if !m.instant && !skip {
                        m.timer = *f;
                        return;
                    }
                }
                crate::textlayout::Event::AutoClose => m.auto_close = true,
                crate::textlayout::Event::Instant(on) => m.instant = *on,
                crate::textlayout::Event::Speed(s) => m.speed = Some(*s),
                crate::textlayout::Event::Sound { file, volume, frequency } => sounds.push(crate::game::Sound::Play { kind: 2, file: file.clone(), volume: *volume, frequency: *frequency, loop_ms: 0, start_ms: 0, fade_frames: 0, pan: 0, channel: 0 }),
            }
        }
        if m.shown >= layout.units {
            break;
        }
        let cps = m.speed.unwrap_or(speed);
        if m.instant || skip || cps <= 0 {
            m.shown += 1;
            continue;
        }
        m.progress += cps as f32 / 60.;
        if m.progress < 1. {
            return;
        }
        m.progress -= 1.;
        m.shown += 1;
    }
    // Everything shown: wait for OK unless `\\^` closes it.
    if m.auto_close {
        m.done = true;
    } else {
        m.wait_key = true;
    }
}

/// Runs an interpreter with the game as its host.
fn run(g: &mut Game, interp: &mut Interp) -> Flow {
    let mut vars = std::mem::take(&mut g.vars);
    let this = interp.stack.last().and_then(|f| f.scope.map_event);
    let before = interp.executed;
    let flow = {
        let mut host = Run { game: g, this_event: this };
        interp.run(&mut vars, &mut host, BUDGET)
    };
    g.commands_this_frame = g.commands_this_frame.wrapping_add(interp.executed.wrapping_sub(before));
    g.vars = vars;
    flow
}

fn run_interpreters(g: &mut Game) {
    // Foreground.
    let mut main = std::mem::take(&mut g.main);
    if main.is_running() {
        run(g, &mut main);
    }
    if g.main.is_running() {
        // An event started from inside (e.g. by a reserve) replaces it.
    } else {
        g.main = main;
    }
    if !g.main.is_running() {
        if let Some(target) = (!g.reserved.is_empty()).then(|| g.reserved.remove(0)) {
            if target >= 500_000 {
                g.start_common((target - 500_000) as usize);
            } else if let Some(i) = g.event_index(target as usize) {
                g.start_event(i);
            }
        }
    }
    // Parallel map events.
    for i in 0..g.events.len() {
        let e = &g.events[i];
        if e.erased || e.page.is_none() || e.trigger != TRIGGER_PARALLEL {
            continue;
        }
        let id = e.id;
        let page = e.page.unwrap();
        let slot = g.parallel.iter().position(|(ev, _)| *ev == id);
        let mut interp = match slot {
            Some(s) => std::mem::take(&mut g.parallel[s].1),
            None => Interp::default(),
        };
        if !interp.is_running() {
            if let Some((list, _)) = g.page_commands(id, page + 1) {
                interp.start(Frame::new(list, Origin::Map { event: id, page }, Scope { map_event: Some(id), common_event: None }));
            }
        }
        run(g, &mut interp);
        match g.parallel.iter().position(|(ev, _)| *ev == id) {
            Some(s) => g.parallel[s].1 = interp,
            None => g.parallel.push((id, interp)),
        }
    }
    // Common events with auto or parallel triggers whose condition holds.
    let project = g.project.clone();
    for (id, c) in project.commons.iter().enumerate() {
        let trigger = c.trigger & 0x0f;
        if trigger == 0 {
            continue;
        }
        let holds = {
            let scope = Scope { map_event: None, common_event: Some(id) };
            let vars = std::mem::take(&mut g.vars);
            let a = vars.get(&mut WorldView::new(g), c.variable, scope);
            g.vars = vars;
            let b = c.value;
            match c.trigger >> 4 {
                0 => a > b,
                1 => a >= b,
                2 => a == b,
                3 => a <= b,
                4 => a < b,
                5 => a != b,
                6 => a & b == b,
                _ => false,
            }
        };
        if !holds {
            continue;
        }
        if trigger == 1 {
            // Auto: runs in the foreground when nothing else does.
            if !g.main.is_running() && g.message.is_none() {
                g.start_common(id);
                let mut main = std::mem::take(&mut g.main);
                run(g, &mut main);
                if !g.main.is_running() {
                    g.main = main;
                }
            }
            continue;
        }
        // Parallel (2 also pauses during events; 3 always runs).
        if trigger == 2 && g.main.is_running() {
            continue;
        }
        let slot = g.common_parallel.iter().position(|(ce, _)| *ce == id);
        let mut interp = match slot {
            Some(s) => std::mem::take(&mut g.common_parallel[s].1),
            None => Interp::default(),
        };
        if !interp.is_running() {
            interp.start(Frame::new(c.list.clone(), Origin::Common { id, result: None }, Scope { map_event: None, common_event: Some(id) }));
        }
        run(g, &mut interp);
        match g.common_parallel.iter().position(|(ce, _)| *ce == id) {
            Some(s) => g.common_parallel[s].1 = interp,
            None => g.common_parallel.push((id, interp)),
        }
    }
}

fn update_camera(g: &mut Game) {
    if let Some((target, speed)) = g.scroll_target {
        let mut done = true;
        for i in 0..2 {
            let d = target[i] - g.scroll[i];
            if speed <= 0. || d.abs() <= speed {
                g.scroll[i] = target[i];
            } else {
                g.scroll[i] += speed * d.signum();
                done = false;
            }
        }
        if done {
            g.scroll_target = None;
        }
    }
    if g.camera_fixed {
        return;
    }
    let t = g.project.tile as f32;
    let [w, h] = g.project.screen;
    let half = t / 2.;
    let px = (g.player.x as f32 + g.player.off[0]) * half;
    let py = (g.player.y as f32 + g.player.off[1]) * half;
    let (mw, mh) = g.map.as_ref().map_or((0., 0.), |m| (m.width as f32 * t, m.height as f32 * t));
    let cx = (px + half - w as f32 / 2. + g.scroll[0]).clamp(0., (mw - w as f32).max(0.));
    let cy = (py + half - h as f32 / 2. + g.scroll[1]).clamp(0., (mh - h as f32).max(0.));
    // Locked axes keep their position (281 locks).
    if g.scroll_lock & 1 == 0 {
        g.camera[0] = cx;
    }
    if g.scroll_lock & 2 == 0 {
        g.camera[1] = cy;
    }
}

fn update_pictures(g: &mut Game) {
    for d in &mut g.picture_delays {
        d.frames = d.frames.saturating_sub(1);
    }
    let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut g.picture_delays).into_iter().partition(|d| d.frames == 0);
    g.picture_delays = waiting;
    for d in due {
        match d.op {
            crate::game::PictureOp::Effect { code, p, frames } => crate::host_effect::apply_picture_effect(&mut g.pictures, d.lo, d.hi, code, p, frames),
            crate::game::PictureOp::Show(p) => {
                for n in d.lo..=d.hi {
                    g.pictures.insert(n, (*p).clone());
                }
            }
            crate::game::PictureOp::Move(m) => {
                for (_, p) in g.pictures.range_mut(d.lo..=d.hi) {
                    crate::host::apply_move(p, &m);
                }
            }
            crate::game::PictureOp::Erase { frames } => crate::host::erase_pictures(&mut g.pictures, d.lo, d.hi, frames),
        }
    }
    let picture_speed = g.vars.sys(11) as f32 / 60.;
    for p in g.pictures.values_mut() {
        p.fx.tick();
        if let Some(s) = &mut p.text_shown {
            *s += picture_speed.max(0.);
            if picture_speed <= 0. || *s as usize > p.text.chars().count() {
                p.text_shown = None;
            }
        }
    }
    for c in g.events.iter_mut().chain(std::iter::once(&mut g.player)).chain(g.party.iter_mut()) {
        c.fx.tick();
    }
    g.map_zoom.left = g.map_zoom.left.saturating_sub(1);
    for p in g.pictures.values_mut() {
        let Some(t) = &mut p.tween else { continue };
        let n = t.frames as f32;
        p.x += (t.x - p.x) / n;
        p.y += (t.y - p.y) / n;
        p.zoom[0] += (t.zoom[0] - p.zoom[0]) / n;
        p.zoom[1] += (t.zoom[1] - p.zoom[1]) / n;
        p.angle += (t.angle - p.angle) / n;
        p.opacity += (t.opacity - p.opacity) / n;
        for i in 0..3 {
            p.color[i] += ((t.color[i] - p.color[i]) as f32 / n).round() as i32;
        }
        t.frames -= 1;
        if t.frames == 0 {
            p.tween = None;
        }
    }
    g.pictures.retain(|_, p| !(p.erasing && p.tween.is_none()));
}

fn update_fx(g: &mut Game) {
    g.fx.blackout = g.fx.blackout.saturating_sub(1);
    if let Some(t) = &mut g.fx.transition {
        t.elapsed += 1;
        if t.elapsed >= t.frames {
            g.fx.transition = None;
            g.fx.frozen_shown = false;
        }
    }
    if let Some((target, frames)) = g.fx.tone_target {
        if frames <= 1 {
            g.fx.tone = target;
            g.fx.tone_target = None;
        } else {
            for i in 0..3 {
                g.fx.tone[i] += (target[i] - g.fx.tone[i]) / frames as i32;
            }
            g.fx.tone_target = Some((target, frames - 1));
        }
    }
    if let Some((c, left, total)) = g.fx.flash {
        g.fx.flash = (left > 1).then_some((c, left - 1, total));
    }
    if let Some(mut sh) = g.fx.shake {
        sh.phase += 0.25 + sh.speed as f32 * 0.15;
        if !sh.endless {
            sh.frames = sh.frames.saturating_sub(1);
        }
        g.fx.shake = (sh.endless || sh.frames > 0).then_some(sh);
    }
}
