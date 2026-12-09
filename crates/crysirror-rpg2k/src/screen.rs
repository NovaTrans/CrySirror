// SPDX-License-Identifier: MPL-2.0
//! Screen tint, flash and shake, weather, pictures and battle animations
//! shown on the map. State lives in `SaveScreen`/`SavePicture`.
use crate::game::{Game, elem};
use crate::lcf;

fn interp(d: f64, x0: f64, x1: f64) -> f64 {
    (x0 * (d - 1.) + x1) / d
}
pub fn flash_update(level: &mut f64, time_left: &mut i32, continuous: bool, period: i32, sat: i32) {
    if *level > 0. || continuous {
        if *time_left > 0 {
            *level -= *level / f64::from(*time_left);
            *time_left -= 1;
        }
        if *time_left <= 0 {
            *time_left = 0;
            *level = 0.;
            if continuous {
                *time_left = period;
                *level = f64::from(sat);
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MapAnimation {
    pub id: i32,
    pub target: i32,
    pub global: bool,
    pub frame: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransitionRequest {
    pub kind: i32,
    pub erase: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Particle {
    pub x: f32,
    pub y: f32,
    pub life: i32,
}
#[derive(Clone, Debug, Default)]
pub struct Weather {
    pub particles: Vec<Particle>,
    pub fog_ox: f32,
    pub flash_period: i32,
    pub flash_sat: i32,
}

/// Picture effects and flags.
pub const EFFECT_ROTATION: i32 = 1;
pub const EFFECT_WAVE: i32 = 2;

impl Game {
    pub fn tint(&mut self, r: i32, g: i32, b: i32, s: i32, tenths: i32) {
        let sc = &mut self.s.screen;
        sc.tint_finish_red = r;
        sc.tint_finish_green = g;
        sc.tint_finish_blue = b;
        sc.tint_finish_sat = s;
        sc.tint_time_left = tenths * 6;
        if sc.tint_time_left == 0 {
            sc.tint_current_red = f64::from(r);
            sc.tint_current_green = f64::from(g);
            sc.tint_current_blue = f64::from(b);
            sc.tint_current_sat = f64::from(s);
        }
    }
    pub fn flash_screen(&mut self, r: i32, g: i32, b: i32, s: i32, frames: i32, continuous: bool) {
        let sc = &mut self.s.screen;
        sc.flash_red = r;
        sc.flash_green = g;
        sc.flash_blue = b;
        sc.flash_current_level = f64::from(s);
        sc.flash_time_left = frames;
        sc.flash_continuous = continuous;
        self.weather.flash_period = if continuous { frames } else { 0 };
        self.weather.flash_sat = s;
    }
    pub fn shake(&mut self, strength: i32, speed: i32, frames: i32, continuous: bool) {
        let sc = &mut self.s.screen;
        sc.shake_strength = strength;
        sc.shake_speed = speed;
        sc.shake_time_left = if continuous { 65535 } else { frames };
        sc.shake_continuous = continuous;
        if !continuous && frames == 0 {
            sc.shake_position = 0;
        }
    }
    pub fn tone(&self) -> [i32; 4] {
        let sc = &self.s.screen;
        [sc.tint_current_red, sc.tint_current_green, sc.tint_current_blue, sc.tint_current_sat].map(|v| v.round() as i32)
    }
    pub fn update_screen(&mut self) {
        let sc = &mut self.s.screen;
        if sc.tint_time_left > 0 {
            let d = f64::from(sc.tint_time_left);
            sc.tint_current_red = interp(d, sc.tint_current_red, f64::from(sc.tint_finish_red));
            sc.tint_current_green = interp(d, sc.tint_current_green, f64::from(sc.tint_finish_green));
            sc.tint_current_blue = interp(d, sc.tint_current_blue, f64::from(sc.tint_finish_blue));
            sc.tint_current_sat = interp(d, sc.tint_current_sat, f64::from(sc.tint_finish_sat));
            sc.tint_time_left -= 1;
        }
        flash_update(&mut sc.flash_current_level, &mut sc.flash_time_left, sc.flash_continuous, self.weather.flash_period, self.weather.flash_sat);
        if sc.shake_time_left > 0 {
            sc.shake_time_left -= 1;
            if sc.shake_time_left <= 0 && sc.shake_continuous {
                sc.shake_time_left = 65535;
            }
            if sc.shake_time_left > 0 {
                let amplitude = 1 + 2 * sc.shake_strength;
                let phase = (sc.shake_time_left * 4 * (sc.shake_speed + 2)) % 256;
                let newpos = -(f64::from(amplitude) * (f64::from(phase) * std::f64::consts::PI / 128.).sin()) as i32;
                let cutoff = sc.shake_speed * amplitude / 8 + 1;
                sc.shake_position = newpos.clamp(sc.shake_position - cutoff, sc.shake_position + cutoff);
            } else {
                sc.shake_position = 0;
                sc.shake_time_left = 0;
            }
        }
        self.update_weather();
        if let Some(a) = &mut self.map_animation {
            a.frame += 1;
        }
    }
    fn update_weather(&mut self) {
        let kind = self.s.screen.weather;
        let strength = self.s.screen.weather_strength.clamp(0, 2);
        let w = &mut self.weather;
        match kind {
            1 | 2 => {
                let max = [40, 80, 120][strength as usize];
                if w.particles.len() < max {
                    let (x, y) = ((self.rng.range(0, 380)) as f32, (self.rng.range(-40, 240)) as f32);
                    w.particles.push(Particle { x, y, life: self.rng.range(30, 60) });
                }
                for p in &mut w.particles {
                    if kind == 1 {
                        p.x -= 2.;
                        p.y += 6.;
                    } else {
                        p.x -= 1.;
                        p.y += 2.;
                    }
                    p.life -= 1;
                }
                w.particles.retain(|p| p.life > 0 && p.y < 260.);
            }
            3 | 4 => {
                w.particles.clear();
                w.fog_ox += if kind == 3 { 0.5 } else { 1.5 };
            }
            _ => w.particles.clear(),
        }
    }

    // ---- pictures ----------------------------------------------------------------
    pub fn picture_mut(&mut self, id: i32) -> Option<&mut lcf::SavePicture> {
        if id <= 0 || id > 2000 {
            return None;
        }
        let pics = &mut self.s.pictures;
        if pics.len() < id as usize {
            let start = pics.len() as i32 + 1;
            pics.extend((start..=id).map(|i| lcf::SavePicture { id: i, ..Default::default() }));
        }
        pics.get_mut(id as usize - 1)
    }
    pub fn update_pictures(&mut self, in_battle: bool) {
        let is2k3 = self.is2k3;
        for p in &mut self.s.pictures {
            if p.name.is_empty() {
                continue;
            }
            let on_battle = !is2k3 || p.flags & lcf::flag_bits::save_picture::ERASE_ON_BATTLE_END == 0 || true;
            if in_battle && !on_battle {
                continue;
            }
            p.frames += 1;
            if p.time_left > 0 {
                p.time_left -= 1;
            }
            let dt = f64::from(p.time_left + 1);
            let lerp = |c: f64, f: f64| (f - c) / dt + c;
            if p.time_left <= 0 {
                p.current_x = p.finish_x;
                p.current_y = p.finish_y;
                p.current_red = f64::from(p.finish_red);
                p.current_green = f64::from(p.finish_green);
                p.current_blue = f64::from(p.finish_blue);
                p.current_sat = f64::from(p.finish_sat);
                p.current_magnify = f64::from(p.finish_magnify);
                p.current_top_trans = f64::from(p.finish_top_trans);
                p.current_bot_trans = f64::from(p.finish_bot_trans);
            } else {
                p.current_x = lerp(p.current_x, p.finish_x);
                p.current_y = lerp(p.current_y, p.finish_y);
                p.current_red = lerp(p.current_red, f64::from(p.finish_red));
                p.current_green = lerp(p.current_green, f64::from(p.finish_green));
                p.current_blue = lerp(p.current_blue, f64::from(p.finish_blue));
                p.current_sat = lerp(p.current_sat, f64::from(p.finish_sat));
                p.current_magnify = lerp(p.current_magnify, f64::from(p.finish_magnify));
                p.current_top_trans = lerp(p.current_top_trans, f64::from(p.finish_top_trans));
                p.current_bot_trans = lerp(p.current_bot_trans, f64::from(p.finish_bot_trans));
            }
            if p.effect_mode == 0 && p.current_effect_power > 0. {
                let et = 256 / (p.current_effect_power as i32).max(1);
                if et < p.time_left || p.current_rotation > 0. {
                    p.current_rotation %= 256.;
                    p.current_rotation += p.current_effect_power;
                    if et >= p.time_left && p.current_rotation >= 256. {
                        p.current_rotation = 0.;
                    }
                }
            }
            if p.effect_mode != 0 {
                p.current_effect_power = lerp(p.current_effect_power, f64::from(p.finish_effect_power));
            }
            if p.effect_mode == EFFECT_ROTATION {
                p.current_rotation += p.current_effect_power;
            }
            if p.effect_mode == EFFECT_WAVE {
                p.current_waver += 8;
            }
            if p.spritesheet_speed > 0 && p.frames > p.spritesheet_speed {
                p.frames = 1;
                p.spritesheet_frame += 1;
                if p.spritesheet_frame >= p.spritesheet_rows * p.spritesheet_cols {
                    p.spritesheet_frame = 0;
                    if p.spritesheet_play_once {
                        p.name = Default::default();
                    }
                }
            }
        }
    }
    pub fn erase_pictures_on(&mut self, map_change: bool) {
        if !self.is2k3 {
            return;
        }
        use lcf::flag_bits::save_picture as f;
        let bit = if map_change { f::ERASE_ON_MAP_CHANGE } else { f::ERASE_ON_BATTLE_END };
        for p in &mut self.s.pictures {
            if p.flags & bit != 0 {
                p.name = Default::default();
            }
        }
    }
    pub fn animation(&self, id: i32) -> Option<&lcf::Animation> {
        elem(&self.db.animations, id)
    }
    pub fn map_animation_done(&self) -> bool {
        match &self.map_animation {
            Some(a) => self.animation(a.id).is_none_or(|anim| a.frame >= anim.frames.len() as i32 * 2),
            None => true,
        }
    }
}
