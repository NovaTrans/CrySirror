// SPDX-License-Identifier: MPL-2.0
//! Map spriteset: panorama, tiles, characters, pictures, weather, battle
//! animations, timers and screen effects, submitted as ordered layers.
use crate::assets::{Assets, Image};
use crate::game::Game;
use crate::gfx::{Canvas, Frame, Src, Style};
use crate::map::{Ch, LAYER_ABOVE, LAYER_BELOW, LAYER_SAME};
use crate::tiles::{MapTiles, TileLayers};
use std::rc::Rc;

pub const Z_PANORAMA: i32 = 10;
pub const Z_TILES_BELOW: i32 = 20;
pub const Z_EVENTS_BELOW: i32 = 30;
pub const Z_PLAYER: i32 = 40;
pub const Z_TILES_ABOVE: i32 = 50;
pub const Z_EVENTS_ABOVE: i32 = 60;
pub const Z_FLYING: i32 = 70;
pub const Z_WEATHER: i32 = 80;
pub const Z_SCREEN: i32 = 90;
pub const Z_PICTURE: i32 = 100;
pub const Z_ANIMATION: i32 = 110;
pub const Z_WINDOW: i32 = 130;
pub const Z_TIMER: i32 = 140;

/// Major order for a band plus a sub-position (screen y for characters).
pub fn z(band: i32, sub: i32) -> i32 {
    band * 1_000_000 + (sub + 100_000).clamp(0, 999_999)
}

#[derive(Default)]
pub struct MapView {
    pub tiles: TileLayers,
    weather: Option<Canvas>,
}

fn tone_style(tone: [i32; 4]) -> Option<Style> {
    (tone != [100; 4]).then(|| Style { tone: Some(tone), ..Style::plain() })
}

impl MapView {
    pub fn draw(&mut self, f: &mut Frame, g: &Game, assets: &Assets) {
        let Some(m) = g.map.as_ref() else { return };
        let tone = g.tone();
        let shake = g.s.screen.shake_position;
        let base_style = tone_style(tone);
        let mi = &g.s.map_info;
        // Panorama.
        let pano_name = g.text(&mi.parallax_name);
        if !pano_name.is_empty()
            && let Some(p) = assets.try_image("Panorama", &pano_name)
        {
            let (pw, ph) = (p.width() as i32, p.height() as i32);
            let ox = if mi.parallax_horz {
                (m.parallax_ox / 16 / 2).rem_euclid(pw.max(1))
            } else {
                let span = (m.width() * 16 - 320).max(1);
                mi.position_x / 16 * (pw - 320).max(0) / span
            };
            let oy = if mi.parallax_vert {
                (m.parallax_oy / 16 / 2).rem_euclid(ph.max(1))
            } else {
                let span = (m.height() * 16 - 240).max(1);
                mi.position_y / 16 * (ph - 240).max(0) / span
            };
            let mut y = -oy;
            while y < 240 {
                let mut x = -ox + shake;
                while x < 320 {
                    f.draw(Src::Image(&p), [0, 0, pw, ph], [x, y, pw, ph], z(Z_PANORAMA, 0), 255, base_style.as_ref());
                    x += pw;
                    if !mi.parallax_horz && x > -ox + shake {
                        break;
                    }
                }
                y += ph;
                if !mi.parallax_vert {
                    break;
                }
            }
        }
        // Tiles.
        let chipset_name = g.text(&m.chipset.chipset_name);
        let chipset = assets.try_image("ChipSet", &chipset_name);
        let (px, py) = (mi.position_x / 16, mi.position_y / 16);
        let (tx, ty) = (px.div_euclid(16), py.div_euclid(16));
        let (offx, offy) = (px.rem_euclid(16), py.rem_euclid(16));
        if let Some(cs) = &chipset {
            let mt = MapTiles {
                width: m.width(),
                height: m.height(),
                lower: &m.map.lower_layer,
                upper: &m.map.upper_layer,
                lower_subst: &mi.lower_tiles,
                upper_subst: &mi.upper_tiles,
                pass_lower: &m.chipset.passable_data_lower,
                pass_upper: &m.chipset.passable_data_upper,
                loop_x: m.loop_x(),
                loop_y: m.loop_y(),
                revision: m.revision,
            };
            self.tiles.render(cs, &mt, tx, ty, g.frame, m.chipset.animation_speed != 0, m.chipset.animation_type != 0);
            let rect = [-offx + shake, -offy, crate::tiles::VIEW_TILES_X * 16, crate::tiles::VIEW_TILES_Y * 16];
            let s = [0, 0, rect[2], rect[3]];
            f.draw(Src::Canvas(&self.tiles.below), s, rect, z(Z_TILES_BELOW, 0), 255, base_style.as_ref());
            f.draw(Src::Canvas(&self.tiles.above), s, rect, z(Z_TILES_ABOVE, 0), 255, base_style.as_ref());
        }
        // Characters.
        let mut chars: Vec<Ch> = (0..g.s.map_info.events.len()).map(Ch::Event).collect();
        for v in 0..3 {
            if g.vehicle(v).base.map_id == m.id {
                chars.push(Ch::Vehicle(v));
            }
        }
        chars.push(Ch::Player);
        for ch in chars {
            self.draw_character(f, g, assets, ch, chipset.as_deref(), tone, shake);
        }
        // Weather.
        self.draw_weather(f, g, assets);
        // Map battle animation.
        if let Some(a) = &g.map_animation {
            let target = if a.global { None } else { g.character_by_id(a.target, 0) };
            let pos = target.map(|ch| (g.screen_x(ch) + 8, g.screen_y(ch, true) - 16)).unwrap_or((160, 120));
            draw_animation(f, g, assets, a.id, a.frame / 2, pos, a.global);
        }
        // Screen flash.
        let sc = &g.s.screen;
        if sc.flash_current_level > 0. {
            let a = (sc.flash_current_level * 8.).min(255.) as u8;
            solid(f, [sc.flash_red * 8, sc.flash_green * 8, sc.flash_blue * 8].map(|v| v.clamp(0, 255) as u8), a, z(Z_SCREEN, 0));
        }
    }
    fn draw_character(&self, f: &mut Frame, g: &Game, assets: &Assets, ch: Ch, chipset: Option<&Image>, tone: [i32; 4], shake: i32) {
        let b = g.ch(ch);
        if !b.active || b.sprite_hidden {
            return;
        }
        if let Ch::Event(i) = ch
            && g.map().events[i].page.is_none()
        {
            return;
        }
        let op = g.opacity(ch);
        if op == 0 {
            return;
        }
        if ch == Ch::Player && g.s.party_location.aboard {
            return;
        }
        let (sx, sy) = (g.screen_x(ch) + 8 + shake, g.screen_y(ch, true));
        let band = if b.flying || matches!(ch, Ch::Vehicle(2)) && g.vehicle(2).base.flying {
            Z_FLYING
        } else {
            match b.layer {
                LAYER_BELOW => Z_EVENTS_BELOW,
                LAYER_SAME => Z_PLAYER,
                LAYER_ABOVE => Z_EVENTS_ABOVE,
                _ => Z_PLAYER,
            }
        };
        let order = z(band, g.screen_y(ch, false) * 64 + sx.clamp(-8, 63));
        let mut style = Style { tone: (tone != [100; 4]).then_some(tone), ..Style::plain() };
        if b.flash_current_level > 0. {
            style.flash = Some([b.flash_red, b.flash_green, b.flash_blue, (b.flash_current_level as i32).min(31)]);
        }
        let name = g.text(&b.sprite_name);
        if name.is_empty() {
            // Upper-layer tile graphic.
            let Some(cs) = chipset else { return };
            let id = b.sprite_id.clamp(0, 143);
            let (cx, cy) = crate::tiles::f_cell(id);
            f.draw(Src::Image(cs), [cx * 16, cy * 16, 16, 16], [sx - 8, sy - 16, 16, 16], order, op, Some(&style));
            return;
        }
        let Some(img) = assets.try_image("CharSet", &name) else { return };
        let (cw, chh) = if name.starts_with('$') { (img.width() as i32 / 12, img.height() as i32 / 8) } else { (24, 32) };
        let idx = b.sprite_id.clamp(0, 7);
        let frame = if b.anim_frame >= 3 { 1 } else { b.anim_frame.max(0) };
        let row = b.facing.clamp(0, 3);
        let src = [(idx % 4) * cw * 3 + frame * cw, (idx / 4) * chh * 4 + row * chh, cw, chh];
        let bush = g.bush_depth(ch).min(chh);
        if bush > 0 {
            f.draw(Src::Image(&img), [src[0], src[1], cw, chh - bush], [sx - cw / 2, sy - chh, cw, chh - bush], order, op, Some(&style));
            f.draw(Src::Image(&img), [src[0], src[1] + chh - bush, cw, bush], [sx - cw / 2, sy - bush, cw, bush], order, op / 2, Some(&style));
        } else {
            f.draw(Src::Image(&img), src, [sx - cw / 2, sy - chh, cw, chh], order, op, Some(&style));
        }
        // Airship shadow.
        if let Ch::Vehicle(2) = ch
            && g.vehicle(2).base.flying
            && let Some(sys) = assets.try_image("System", &g.system_graphic())
        {
            let alt = g.altitude(2);
            let op = (alt * 16).clamp(0, 255) as u8;
            f.draw(Src::Image(&sys), [128, 32, 16, 16], [sx - 8, sy + alt - 16, 16, 16], z(Z_FLYING, -1), op, None);
        }
    }
    fn draw_weather(&mut self, f: &mut Frame, g: &Game, assets: &Assets) {
        let kind = g.s.screen.weather;
        if kind == 0 {
            return;
        }
        match kind {
            1 | 2 => {
                let c = self.weather.get_or_insert_with(|| Canvas::new(4, 8));
                c.fill([0, 0, 4, 8], [0, 0, 0, 0]);
                if kind == 1 {
                    c.fill([1, 0, 1, 8], [255, 255, 255, 160]);
                } else {
                    c.fill([0, 0, 2, 2], [255, 255, 255, 220]);
                }
                for p in &g.weather.particles {
                    let (w, h) = if kind == 1 { (1, 8) } else { (2, 2) };
                    f.draw(Src::Canvas(c), [if kind == 1 { 1 } else { 0 }, 0, w, h], [p.x as i32, p.y as i32, w, h], z(Z_WEATHER, 0), 255, None);
                }
            }
            3 | 4 => {
                let tint = if kind == 3 { [255, 255, 255, 96] } else { [200, 160, 120, 96] };
                let alpha = [64u8, 96, 128][g.s.screen.weather_strength.clamp(0, 2) as usize];
                let _ = assets;
                solid(f, [tint[0], tint[1], tint[2]], alpha, z(Z_WEATHER, 0));
            }
            _ => {}
        }
    }
}

/// Full-screen solid colour layer.
pub fn solid(f: &mut Frame, rgb: [u8; 3], alpha: u8, order: i32) {
    thread_local! {
        static WHITE: Canvas = {
            let mut c = Canvas::new(1, 1);
            c.fill([0, 0, 1, 1], [255, 255, 255, 255]);
            c
        };
    }
    WHITE.with(|w| {
        let style = Style { flash: Some([i32::from(rgb[0]) / 8, i32::from(rgb[1]) / 8, i32::from(rgb[2]) / 8, 31]), ..Style::plain() };
        f.draw(Src::Canvas(w), [0, 0, 1, 1], [0, 0, 320, 240], order, alpha, Some(&style));
    });
}

/// Pictures for the map (`battle` false) or battle scene.
pub fn draw_pictures(f: &mut Frame, g: &Game, assets: &Assets, battle: bool) {
    let tone = g.tone();
    for p in &g.s.pictures {
        if p.name.is_empty() {
            continue;
        }
        let name = g.text(&p.name);
        let keyed = p.use_transparent_color;
        let img = match assets.image("Picture", &name, keyed) {
            Ok(i) => i,
            Err(_) => continue,
        };
        let (cols, rows) = (p.spritesheet_cols.max(1), p.spritesheet_rows.max(1));
        let (fw, fh) = (img.width() as i32 / cols, img.height() as i32 / rows);
        let fr = p.spritesheet_frame.clamp(0, cols * rows - 1);
        let src = [fr % cols * fw, fr / cols * fh, fw, fh];
        let zoom = (p.current_magnify / 100.) as f32;
        let (w, h) = (fw, fh);
        let (cx, cy) = (p.current_x as i32, p.current_y as i32);
        let top = ((100. - p.current_top_trans.clamp(0., 100.)) * 2.55) as u8;
        let bottom = ((100. - p.current_bot_trans.clamp(0., 100.)) * 2.55) as u8;
        let mut style = Style::plain();
        let ptone = [p.current_red, p.current_green, p.current_blue, p.current_sat].map(|v| v.round() as i32);
        let tinted = g.is2k3 && p.flags & crate::lcf::flag_bits::save_picture::AFFECTED_BY_TINT != 0;
        let mut t = ptone;
        if tinted {
            for k in 0..4 {
                t[k] = t[k] * tone[k] / 100;
            }
        }
        if t != [100; 4] {
            style.tone = Some(t);
        }
        style.zoom = [zoom, zoom];
        if p.effect_mode == crate::screen::EFFECT_ROTATION || p.current_rotation != 0. {
            style.angle = (p.current_rotation * 360. / 256.) as f32;
        }
        let order = z(Z_PICTURE, p.id);
        let dst = [cx - w / 2, cy - h / 2, w, h];
        if top == bottom {
            f.draw(Src::Image(&img), src, dst, order, top, Some(&style));
        } else {
            let half = h / 2;
            f.draw(Src::Image(&img), [src[0], src[1], w, half], [dst[0], dst[1], w, half], order, top, Some(&style));
            f.draw(Src::Image(&img), [src[0], src[1] + half, w, h - half], [dst[0], dst[1] + half, w, h - half], order, bottom, Some(&style));
        }
        let _ = battle;
    }
}

/// Battle animation frame `frame` centred at `pos`.
pub fn draw_animation(f: &mut Frame, g: &Game, assets: &Assets, id: i32, frame: i32, pos: (i32, i32), screen: bool) {
    let Some(anim) = g.animation(id) else { return };
    let Some(fr) = anim.frames.get(frame as usize) else { return };
    let name = g.text(&anim.animation_name);
    let Some(img) = assets.try_image("Battle", &name) else { return };
    let cell = if anim.large { 128 } else { 96 };
    let per_row = (img.width() as i32 / cell).max(1);
    let (cx, cy) = if screen || anim.scope == 1 { (160, 120) } else { (pos.0, pos.1 + [-24, 0, 24][anim.position.clamp(0, 2) as usize]) };
    for c in &fr.cells {
        if c.valid == 0 {
            continue;
        }
        let src = [c.cell_id % per_row * cell, c.cell_id / per_row * cell, cell, cell];
        let zoom = c.zoom as f32 / 100.;
        let style = Style { tone: Some([c.tone_red, c.tone_green, c.tone_blue, c.tone_gray]), zoom: [zoom, zoom], ..Style::plain() };
        let op = (255 * (100 - c.transparency.clamp(0, 100)) / 100) as u8;
        f.draw(Src::Image(&img), src, [cx + c.x - cell / 2, cy + c.y - cell / 2, cell, cell], z(Z_ANIMATION, 0), op, Some(&style));
    }
}

/// Timers as MM:SS from the system graphic digits.
pub fn draw_timers(f: &mut Frame, g: &Game, system: Option<&Rc<Image>>, in_battle: bool) {
    let Some(sys) = system else { return };
    let inv = &g.s.inventory;
    for (which, frames, visible, battle) in [(0, inv.timer1_frames, inv.timer1_visible, inv.timer1_battle), (1, inv.timer2_frames, inv.timer2_visible, inv.timer2_battle)] {
        if !visible || frames <= 0 || (in_battle && !battle) {
            continue;
        }
        let secs = (frames + 59) / 60;
        let (m, s) = (secs / 60, secs % 60);
        let digits = [m / 10 % 10, m % 10, 10, s / 10, s % 10];
        let x0 = if which == 0 { 4 } else { 320 - 40 - 4 };
        for (k, d) in digits.into_iter().enumerate() {
            if d == 10 && (frames / 30) % 2 == 0 {
                continue;
            }
            f.draw(Src::Image(sys), [32 + 8 * d, 32, 8, 16], [x0 + k as i32 * 8, 4, 8, 16], z(Z_TIMER, k as i32), 255, None);
        }
    }
}
