// SPDX-License-Identifier: MPL-2.0
//! 290 effects (`Game.exe` 3.739 `loc_A32FD0`; manual `04ev_effect`).
//!
//! Int 0 bits 0–3 select the target, bits 4–11 the effect; int 1 is the
//! frames, ints 4–6 the parameters.
//!
//! - Target 0, pictures ints 2–3 (a range), delay int 7: see
//!   [`crate::picfx`]. Codes 15/16 copy / move picture int 4 to the range.
//! - Target 1, character int 2 (−1 this event, −2 the player, −3… party):
//!   codes 0 flash (R/G/B ±100), 1 shake (X, Y, count; frames per swing),
//!   2/3 blink A/B, 4 opacity correction, 5 forced picture pattern (0 =
//!   none), 6 height, 7 pixel move (X, Y), 8 forced move animation, 9
//!   direction, 10/11/12/13/14 idle animation / move animation / fixed
//!   direction / through / front display (0/1), 15/16/17 move speed /
//!   frequency / animation frequency (0–6), 18 half (0) or full (1)
//!   steps, 19 animation pattern (1–5), 50 chip change (string 0), 51
//!   overlay chip (layer int 4, string 0; empty clears), 52 picture link
//!   (picture int 4, layer int 5: 0 front, 1 back, 2 shadow layer, 3 as a
//!   picture, 4 unlink, 5 unlink all; int 6: 0 position and zoom, 1
//!   position only). The character table is `0xA34A5C` (codes 0–19 and
//!   50–52).
//! - Target 2, map: code 0 zooms about (int 4, int 5) to int 6 percent.
//! - Target 3, [Pro] masks and filters: logged, not drawn (Pro games are
//!   unsupported).

use crate::data::command::Command;
use crate::host::Run;
use crate::picfx::{Blink, Pulse, ShakeFx, Tween};
use crate::vars::{Scope, Vars};

/// Effects on a character.
#[derive(Clone, Debug, Default)]
pub struct CharFx {
    pub flash: Option<Pulse>,
    pub shake: Option<ShakeFx>,
    pub blink: Option<Blink>,
    pub opacity: Tween<f32>,
    /// Forced picture pattern (1-based over the sheet's cells), 0 none.
    pub pattern: i32,
    /// Forced move animation.
    pub move_anim: bool,
    /// Pixel offset inside the half tile (7: pixel move).
    pub pixel: [f32; 2],
    /// Overlay chips by layer (negative behind the body).
    pub overlays: std::collections::BTreeMap<i32, String>,
    /// Linked pictures: number, layer (0 front, 1 back, 2 shadow, 3 as a
    /// picture), position-only.
    pub links: Vec<(i32, u8, bool)>,
}

impl CharFx {
    pub fn tick(&mut self) {
        if let Some(f) = &mut self.flash {
            f.left = f.left.saturating_sub(1);
            if f.left == 0 {
                self.flash = None;
            }
        }
        if let Some(s) = &mut self.shake {
            s.t += 1;
            if s.count < 100_000 && s.t >= s.count * s.period {
                self.shake = None;
            }
        }
        if let Some(b) = &mut self.blink {
            b.t += 1;
        }
        self.opacity.left = self.opacity.left.saturating_sub(1);
    }

    /// The colour offset (percent, ±100) now.
    pub fn color(&self) -> [i32; 3] {
        let mut c = [0.; 3];
        if let Some(f) = &self.flash {
            let k = f.left as f32 / f.total as f32;
            (0..3).for_each(|i| c[i] += f.color[i] * k);
        }
        if let Some(b) = &self.blink {
            let k = if b.alternate {
                if (b.t / b.period) % 2 == 1 { 1. } else { 0. }
            } else {
                1. - (b.t % b.period) as f32 / b.period as f32
            };
            (0..3).for_each(|i| c[i] += b.color[i] * k);
        }
        c.map(|v| v.round() as i32)
    }

    /// The shake offset in pixels now.
    pub fn shake_offset(&self) -> [f32; 2] {
        self.shake.map_or([0.; 2], |s| {
            let k = (std::f32::consts::TAU * s.t as f32 / (2 * s.period) as f32).sin();
            [s.amp[0] * k, s.amp[1] * k]
        })
    }

    pub fn opacity_offset(&self) -> f32 {
        let t = &self.opacity;
        if t.total == 0 || t.left == 0 { t.to } else { t.from + (t.to - t.from) * (1. - t.left as f32 / t.total as f32) }
    }
}

impl Run<'_> {
    pub(crate) fn effect(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) {
        let o = cmd.arg(0);
        let code = (o >> 4) & 0xff;
        let get = |vars: &Vars, run: &mut Self, i: usize| if i < cmd.args.len() { vars.get(run, cmd.arg(i), scope) } else { 0 };
        let frames = get(vars, self, 1).max(0) as u32;
        let p = [get(vars, self, 4), get(vars, self, 5), get(vars, self, 6)];
        match o & 0xf {
            0 => {
                let (a, b) = (get(vars, self, 2), get(vars, self, 3));
                let (lo, hi) = (a.min(b), a.max(b));
                let delay = get(vars, self, 7).max(0) as u32;
                match code {
                    15 | 16 => self.copy_pictures(p[0], lo, hi, code == 16),
                    _ => {
                        if delay > 0 {
                            self.game.picture_delays.push(crate::game::DelayedPicture { frames: delay, lo, hi, op: crate::game::PictureOp::Effect { code, p, frames } });
                        } else {
                            apply_picture_effect(&mut self.game.pictures, lo, hi, code, p, frames);
                        }
                    }
                }
            }
            1 => {
                let target = get(vars, self, 2);
                let graphic = if cmd.strings.is_empty() { String::new() } else { crate::text::expand_plain(vars, self, cmd.string(0), scope) };
                let raw = |i: usize| if i < cmd.args.len() { cmd.arg(i) } else { 0 };
                let this = scope.map_event;
                let Some(c) = self.game.character_by_target(target, this) else { return };
                let clamp100 = |v: i32| v.clamp(-100, 100) as f32;
                match code {
                    0 => c.fx.flash = Some(Pulse { color: p.map(clamp100), left: frames.max(1), total: frames.max(1), in_out: false }),
                    1 => c.fx.shake = (p[2] > 0).then_some(ShakeFx { amp: [p[0] as f32, p[1] as f32], count: p[2] as u32, period: frames.max(1), t: 0 }),
                    2 | 3 => c.fx.blink = (frames > 0 && p != [0; 3]).then_some(Blink { color: p.map(clamp100), period: frames, alternate: code == 2, t: 0 }),
                    4 => {
                        let cur = c.fx.opacity_offset();
                        c.fx.opacity = Tween { from: cur, to: p[0] as f32, left: frames, total: frames };
                    }
                    5 => c.fx.pattern = p[0].max(0),
                    6 => c.height = p[0],
                    7 => {
                        c.fx.pixel[0] += p[0] as f32;
                        c.fx.pixel[1] += p[1] as f32;
                    }
                    8 => c.fx.move_anim = raw(4) != 0,
                    9 if (1..=9).contains(&p[0]) && p[0] != 5 => c.dir = p[0] as u8,
                    10..=14 => {
                        let bit = match code {
                            10 => crate::game::PAGE_IDLE_ANIM,
                            11 => crate::game::PAGE_MOVE_ANIM,
                            12 => crate::game::PAGE_FIXED_DIR,
                            13 => crate::game::PAGE_THROUGH,
                            _ => crate::game::PAGE_ABOVE,
                        };
                        if raw(4) != 0 { c.flags |= bit } else { c.flags &= !bit }
                    }
                    15 => c.move_speed = p[0].clamp(0, 6) as u8,
                    16 => c.frequency = p[0].clamp(0, 6) as u8,
                    17 => c.anim_speed = p[0].clamp(0, 6) as u8,
                    18 => c.half_step = raw(4) == 0,
                    19 => c.frame = (p[0] - 1).clamp(0, 4) as u8,
                    50 => {
                        if graphic.is_empty() {
                            c.fx.overlays.clear();
                        }
                        c.graphic = graphic;
                        c.tile = None;
                    }
                    51 => {
                        if graphic.is_empty() {
                            c.fx.overlays.remove(&p[0]);
                        } else {
                            c.fx.overlays.insert(p[0], graphic);
                        }
                    }
                    52 => match p[1] {
                        0..=3 => {
                            c.fx.links.retain(|l| l.0 != p[0]);
                            c.fx.links.push((p[0], p[1] as u8, p[2] == 1));
                        }
                        4 => c.fx.links.retain(|l| l.0 != p[0]),
                        _ => c.fx.links.clear(),
                    },
                    c => log::warn!("WOLF: character effect {c}"),
                }
            }
            2 => {
                if code == 0 {
                    let cur = self.game.map_zoom.value();
                    self.game.map_zoom = crate::game::MapZoom { center: [p[0] as f32, p[1] as f32], from: cur, to: p[2].max(1) as f32, left: frames, total: frames };
                } else {
                    log::warn!("WOLF: map effect {code}");
                }
            }
            t => log::warn!("WOLF: [Pro] mask/filter effect {t}/{code} ignored"),
        }
    }

    /// 290 codes 15/16 (`0x9A64F0`): picture `src` is copied to every
    /// number of the range (moved: the source is removed).
    fn copy_pictures(&mut self, src: i32, lo: i32, hi: i32, mv: bool) {
        let Some(p) = self.game.pictures.get(&src).cloned() else { return };
        if lo == src && hi == src {
            return;
        }
        if mv {
            self.game.pictures.remove(&src);
        }
        for n in lo..=hi.min(lo + 100_000) {
            self.game.pictures.insert(n, p.clone());
        }
    }
}

/// Applies a picture effect to every shown picture of the range.
pub fn apply_picture_effect(pictures: &mut std::collections::BTreeMap<i32, crate::game::Picture>, lo: i32, hi: i32, code: i32, p: [i32; 3], frames: u32) {
    for (_, pic) in pictures.range_mut(lo..=hi) {
        if code == 28 {
            pic.z_order = p[0];
        } else {
            pic.fx.apply(code, p, frames, frames as i32);
        }
    }
}
