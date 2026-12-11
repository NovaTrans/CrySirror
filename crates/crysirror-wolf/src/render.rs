// SPDX-License-Identifier: MPL-2.0
//! The frame's draw list: map tiles (two canvases, below and above
//! characters), characters, pictures, the message and choice windows and
//! screen color. Picture numbers order layers as the manual's "picture
//! behavior Ver2": ≥ 100000 above windows, 0–99999 below them, negative
//! ranges between the map layers.
//!
//! Tiles: base chips are 8 per row of the base image; autotiles
//! (value ≥ 100000) take quarter tiles from rows 0–4 of the autotile image
//! (one digit per quarter: top-left, top-right, bottom-left, bottom-right),
//! animation frames side by side.
use crate::game::*;
use crate::gfx::*;
use std::rc::Rc;

/// Layer bands, bottom to top (manual `04ev_effect`, picture behaviour
/// Ver2): pictures ≤ −400000, panorama, pictures −300000…−399999, map
/// chips, pictures −200000…−299999, characters and ▲ chips, pictures
/// −100000…−199999, ★ chips, pictures −1…−99999, fog, screen colour,
/// pictures 0…99999, windows, pictures ≥ 100000. Within a picture band the
/// Z order (290) sorts first, then the number.
const Z_PANORAMA: i32 = 1;
const Z_MAP: i32 = 3;
const Z_CHARS: i32 = 5;
const Z_ABOVE: i32 = 7;
const Z_FOG: i32 = 9;
const Z_WINDOW: i32 = 12;

/// The band of picture number `n`.
fn picture_band(n: i32) -> i32 {
    match n {
        n if n <= -400_000 => 0,
        -399_999..=-300_000 => 2,
        -299_999..=-200_000 => 4,
        -199_999..=-100_000 => 6,
        -99_999..=-1 => 8,
        0..=99_999 => 11,
        _ => 13,
    }
}

/// The order key inside a band: Z order, then the number.
fn picture_key(n: i32, z_order: i32) -> i32 {
    let base = match picture_band(n) {
        0 | 13 => 0,
        _ => n.div_euclid(100_000) * 100_000,
    };
    let within = (n - base).clamp(-999_999, 999_999);
    z_order.clamp(-1000, 1000).saturating_mul(2_000_000).saturating_add(within)
}
/// The 151 screen colour layer.
const Z_TONE: i32 = 10;

pub struct Renderer {
    pub client: crysirror_core::state::ClientId,
    pub glyphs: Glyphs,
    pub meta: Option<std::sync::Arc<dyn crysirror_core::service::ImageMetadata>>,
    pub fonts: Option<std::sync::Arc<dyn crysirror_core::service::FontLibrary>>,
    below: Option<Canvas>,
    above: Option<Canvas>,
    built: Option<(i32, u64, u64)>,
    texts: std::collections::HashMap<i32, (String, Canvas)>,
    /// 290 transforms of picture images, by picture number.
    transforms: std::collections::HashMap<i32, (String, Vec<crate::picfx::Transform>, Rc<Canvas>)>,
    message: Option<(String, usize, Canvas)>,
    choice: Option<(Vec<String>, Canvas)>,
    pub incomplete: bool,
    /// Game.dat settings (character sheet layout).
    settings: Vec<u8>,
    /// Map and character draws kept while 177 freezes them.
    frozen_world: Option<Vec<crysirror_runtime::layer_presenter::Draw>>,
}

impl Renderer {
    pub fn new(client: crysirror_core::state::ClientId, font: String) -> Self {
        Self { client, glyphs: Glyphs::new(font), meta: None, fonts: None, below: None, above: None, built: None, texts: Default::default(), transforms: Default::default(), message: None, choice: None, incomplete: false, settings: Vec::new(), frozen_world: None }
    }

    pub fn frame(&mut self, g: &Game, assets: &Assets) -> Frame {
        if self.glyphs.poll() {
            self.texts.clear();
            self.message = None;
            self.choice = None;
        }
        self.incomplete = false;
        if self.settings.is_empty() {
            self.settings = g.project.game.settings.clone();
        }
        let mut f = Frame::new(self.client);
        let [sw, sh] = g.project.screen;
        let tile = g.project.tile as i32;
        let cam = [g.camera[0] as i32, g.camera[1] as i32];
        let [shake, shake_y] = g.fx.shake.map_or([0, 0], |s| s.offset());
        // Panorama (below the map) and fog (above ★ chips): system
        // database type 13 images tiled over the screen, linked ones moving
        // with the map; the fog uses Sys64 blend and Sys65 opacity.
        for (layer, band, blend, opacity) in [(&g.panorama, Z_PANORAMA, 0, 255), (&g.fog, Z_FOG, g.vars.sys(64), g.vars.sys(65))] {
            if layer.file.is_empty() || opacity <= 0 {
                continue;
            }
            let Some(img) = assets.image(&layer.file) else { continue };
            let (iw, ih) = (img.width() as i32, img.height() as i32);
            let link = if layer.linked { [cam[0], cam[1]] } else { [0, 0] };
            let ox = (layer.offset[0] as i32 - link[0]).rem_euclid(iw.max(1));
            let oy = (layer.offset[1] as i32 - link[1]).rem_euclid(ih.max(1));
            let style = Style { blend: match blend { 1 => Some("add"), 2 => Some("subtract"), _ => None }, ..Style::plain() };
            let mut k = 0;
            let mut ty = oy - ih;
            while ty < sh as i32 {
                let mut tx = ox - iw;
                while tx < sw as i32 {
                    f.draw_ordered(Src::Image(&img), [0, 0, iw, ih], [tx, ty, iw, ih], [band, k], opacity.clamp(0, 255) as u8, Some(&style));
                    k += 1;
                    tx += iw;
                }
                ty += ih;
            }
        }
        let world_start = f.draws.len();
        let reuse = g.fx.non_picture_frozen && self.frozen_world.is_some();
        if reuse {
            f.draws.extend(self.frozen_world.iter().flatten().cloned());
        } else if g.map.is_some() {
            let anim = g.frame / 30;
            if self.built != Some((g.map_id, anim, g.map_version)) {
                self.build_map(g, assets, anim);
                self.built = Some((g.map_id, anim, g.map_version));
            }
            let src = [cam[0], cam[1], sw as i32, sh as i32];
            let dst = [shake, shake_y, sw as i32, sh as i32];
            if let Some(c) = &self.below {
                f.draw(Src::Canvas(c), src, dst, Z_MAP, 255, None);
            }
            if let Some(c) = &self.above {
                f.draw(Src::Canvas(c), src, dst, Z_ABOVE, 255, None);
            }
            // Characters by screen y.
            let mut chars: Vec<&Character> = g.events.iter().filter(|e| !e.erased && e.page.is_some()).collect();
            chars.push(&g.player);
            chars.extend(g.party.iter());
            chars.sort_by_key(|c| c.y);
            for c in chars {
                self.character(&mut f, g, c, assets, tile, [cam[0], cam[1] - shake_y], shake);
            }
        }
        // 177: the map and characters stay as they were.
        if !g.fx.non_picture_frozen {
            self.frozen_world = None;
        } else if !reuse {
            self.frozen_world = Some(f.draws[world_start..].to_vec());
        }
        // 290 map zoom over the map and characters.
        let z = g.map_zoom.value() / 100.;
        if (z - 1.).abs() > f32::EPSILON {
            let [cx, cy] = g.map_zoom.center;
            for d in &mut f.draws[world_start..] {
                let r = d.rect;
                let nx = cx + (r[0] as f32 - cx) * z;
                let ny = cy + (r[1] as f32 - cy) * z;
                d.rect = [nx.round() as i32, ny.round() as i32, (r[2] as f32 * z).round() as i32, (r[3] as f32 * z).round() as i32];
            }
        }
        // Pictures linked "as a picture" add their character's feet;
        // other linked pictures draw with the character.
        let mut linked: std::collections::HashMap<i32, Option<[f32; 2]>> = Default::default();
        let half = tile as f32 / 2.;
        for c in g.events.iter().chain(std::iter::once(&g.player)).chain(g.party.iter()) {
            for &(n, layer, _) in &c.fx.links {
                let feet = [(c.x as f32 + c.off[0]) * half + half - cam[0] as f32, (c.y as f32 + c.off[1]) * half + tile as f32 - cam[1] as f32];
                linked.entry(n).or_insert(if layer == 3 { Some(feet) } else { None });
            }
        }
        for (&n, p) in &g.pictures {
            match linked.get(&n) {
                Some(None) => {}
                Some(Some(feet)) => self.picture_at(&mut f, g, n, p, assets, *feet, None),
                None => self.picture(&mut f, g, n, p, assets),
            }
        }
        self.windows(&mut f, g, assets);
        // Screen colour and flash: additive/subtractive offsets above the
        // map and negative pictures, below pictures 0 and up (z 0).
        let mut offset = g.fx.tone;
        if let Some((c, left, total)) = g.fx.flash {
            for i in 0..3 {
                offset[i] += c[i] * left as i32 / total.max(1) as i32;
            }
        }
        let add = offset.map(|v| v.clamp(0, 255) as u8);
        let sub = offset.map(|v| (-v).clamp(0, 255) as u8);
        for (rgb, blend) in [(add, "add"), (sub, "subtract")] {
            if rgb != [0; 3] {
                let mut overlay = Canvas::new(1, 1);
                overlay.fill([0, 0, 1, 1], [rgb[0], rgb[1], rgb[2], 255]);
                let style = Style { blend: Some(blend), ..Style::plain() };
                f.draw(Src::Canvas(&overlay), [0, 0, 1, 1], [0, 0, sw as i32, sh as i32], Z_TONE, 255, Some(&style));
            }
        }
        f
    }

    fn build_map(&mut self, g: &Game, assets: &Assets, anim: u64) {
        let Some(map) = &g.map else { return };
        let t = g.project.tile as i32;
        let (w, h) = (map.width as i32 * t, map.height as i32 * t);
        let mut below = Canvas::new(w as u32, h as u32);
        let mut above = Canvas::new(w as u32, h as u32);
        let Some(set) = g.tileset() else { return };
        let base = assets.image(&set.base);
        let autos: Vec<Option<Rc<Image>>> = set.autotiles.iter().map(|a| assets.image(a)).collect();
        let slots = if g.project.tilesets.version >= 0xd2 { 32 } else { 16 };
        for layer in 0..map.layer_count {
            for ty in 0..map.height {
                for tx in 0..map.width {
                    let v = map.tile(layer, tx, ty);
                    if v == 0 && layer > 0 {
                        continue;
                    }
                    let table = g.chip_flag_table();
                    let flags = if v >= 100_000 { table.get((v / 100_000) as usize) } else { table.get(slots + v as usize) }.copied().unwrap_or(0);
                    // ★ (always above) and ▲ (above when behind) tiles go
                    // to the upper canvas.
                    let dst = if flags & 0x10 != 0 && flags & TILE_BELOW_DECIDES == 0 { &mut above } else { &mut below };
                    let (dx, dy) = (tx as i32 * t, ty as i32 * t);
                    if v >= 100_000 {
                        let Some(Some(img)) = autos.get((v / 100_000) as usize - 1) else { continue };
                        let frames = (img.width() as i32 / t).max(1);
                        let fx = (anim as i32 % frames) * t;
                        let digits = v % 10_000;
                        let q = t / 2;
                        for (k, (ox, oy)) in [(0, 0), (q, 0), (0, q), (q, q)].into_iter().enumerate() {
                            let d = (digits / 10i32.pow(3 - k as u32) as u32 % 10) as i32;
                            dst.blit(&img.surface, [fx + ox, d * t + oy, q, q], dx + ox, dy + oy);
                        }
                    } else if let Some(b) = &base {
                        let (sx, sy) = ((v % 8) as i32 * t, (v / 8) as i32 * t);
                        dst.blit(&b.surface, [sx, sy, t, t], dx, dy);
                    }
                }
            }
        }
        if let Ok(dir) = std::env::var("WOLF_DUMP_MAP") {
            let path = format!("{dir}/map{}.rgba", g.map_id);
            let _ = std::fs::write(&path, &below.surface.rgba);
            let _ = std::fs::write(format!("{dir}/map{}a.rgba", g.map_id), &above.surface.rgba);
            log::info!("WOLF: dumped {path} {}x{}", below.width(), below.height());
        }
        self.below = Some(below);
        self.above = Some(above);
    }

    /// The sheet cell of a character: source rectangle in its image.
    fn sheet_cell(&self, c: &Character, iw: i32, ih: i32, graphic: &str) -> [i32; 4] {
        // Sheets have four rows. Columns are the pattern count (Game.dat
        // setting 7) per block; 8-direction games (setting 1) add a second
        // block with the diagonals (`Game.exe` 3.739 column count
        // 2 × patterns, `0x9C4BA0` region). Rows: down, left, right, up;
        // diagonal block down-left, up-left, down-right, up-right (from
        // the sample sheets). `T.png` puts a stop frame before the walk
        // frames, `TX.png` three; `$.png` is drawn whole.
        let name = graphic.to_ascii_lowercase();
        let patterns = i32::from(g_patterns(&self.settings));
        let eight = self.settings.get(1).copied().unwrap_or(4) == 8;
        let (stops, whole) = if name.ends_with("$.png") {
            (0, true)
        } else if name.ends_with("tx.png") {
            (patterns, false)
        } else if name.ends_with("t.png") {
            (1, false)
        } else {
            (0, false)
        };
        if whole {
            return [0, 0, iw, ih];
        }
        let per_block = patterns + stops;
        let cols = if eight { 2 * per_block } else { per_block };
        let (cw, ch) = (iw / cols.max(1), ih / 4);
        // 290 code 5: a forced pattern counts cells like a picture.
        if c.fx.pattern > 0 {
            let k = c.fx.pattern - 1;
            return [k % cols.max(1) * cw, (k / cols.max(1)).min(3) * ch, cw, ch];
        }
        let (block, row) = match c.dir {
            2 => (0, 0),
            4 => (0, 1),
            6 => (0, 2),
            8 => (0, 3),
            1 if eight => (1, 0),
            7 if eight => (1, 1),
            3 if eight => (1, 2),
            9 if eight => (1, 3),
            1 | 7 => (0, 1),
            _ => (0, 2),
        };
        let moving = c.moving || c.fx.move_anim;
        let animating = (moving && (c.flags & PAGE_MOVE_ANIM != 0 || c.page.is_none())) || c.flags & PAGE_IDLE_ANIM != 0 && c.page.is_some();
        let walk: &[i32] = if patterns == 5 { &[0, 1, 2, 3, 4, 3, 2, 1] } else { &[0, 1, 2, 1] };
        let stand = patterns / 2;
        let frame = if moving || stops == 0 {
            let per = crate::movement::ANIMATION_FRAMES[c.anim_speed.min(6) as usize];
            let k = if animating { walk[(c.anim_count / per) as usize % walk.len()] } else if c.frame == 1 { stand } else { i32::from(c.frame).min(patterns - 1) };
            stops + k
        } else if stops > 1 && animating {
            [1, 2, 1, 0][(c.anim_count / 16 % 4) as usize]
        } else {
            0
        };
        [(block * per_block + frame) * cw, row * ch, cw, ch]
    }

    #[allow(clippy::too_many_arguments)]
    fn character(&mut self, f: &mut Frame, g: &Game, c: &Character, assets: &Assets, tile: i32, cam: [i32; 2], shake: i32) {
        let half = tile as f32 / 2.;
        let sh = c.fx.shake_offset();
        let px = ((c.x as f32 + c.off[0]) * half + c.fx.pixel[0] + sh[0]) as i32 - cam[0] + shake;
        let py = ((c.y as f32 + c.off[1]) * half + c.fx.pixel[1] + sh[1]) as i32 - cam[1];
        let key = c.y * 16 + if c.flags & PAGE_ABOVE != 0 { 1 << 28 } else { 0 };
        let color = c.fx.color().map(|v| (100 + v).clamp(0, 200));
        let opacity = (f32::from(c.opacity) + c.fx.opacity_offset()).clamp(0., 255.) as u8;
        let style = Style { blend: match c.render_mode { 1 => Some("add"), 2 => Some("subtract"), _ => None }, color: (color != [100; 3]).then_some(color), ..Style::plain() };
        // A jump lifts the character along an arc over the move.
        let arc = if c.jump != 0 && c.moving {
            let left = c.off[0].abs().max(c.off[1].abs());
            let total = 2f32.max(left);
            ((1. - left / total) * std::f32::consts::PI).sin() * tile as f32 * 0.75
        } else {
            0.
        };
        let lift = c.height + arc as i32 + if c.flags & PAGE_HALF_UP != 0 { tile / 2 } else { 0 };
        // Linked pictures (290 code 52): front, back and shadow layers draw
        // with the character at its feet.
        for &(n, layer, _) in &c.fx.links {
            if layer > 2 {
                continue;
            }
            if let Some(p) = g.pictures.get(&n) {
                let order = match layer {
                    0 => [Z_CHARS, key + 8],
                    1 => [Z_CHARS, key - 8],
                    _ => [Z_CHARS, i32::MIN / 2 + c.y],
                };
                let feet = [(px + tile / 2) as f32, (py + tile - if layer == 2 { 0 } else { lift }) as f32];
                self.picture_at(f, g, n, p, assets, feet, Some(order));
            }
        }
        // A tile graphic (map chip events: chip numbers from 32).
        if c.graphic.is_empty() {
            if let (Some(t), Some(set)) = (c.tile, g.tileset())
                && let Some(base) = assets.image(&set.base)
            {
                let b = t as i32 - 32;
                if b >= 0 {
                    let (sx, sy) = ((b % 8) * tile, (b / 8) * tile);
                    f.draw_ordered(Src::Image(&base), [sx, sy, tile, tile], [px, py - lift, tile, tile], [Z_CHARS, key], opacity, Some(&style));
                }
            }
            return;
        }
        let Some(img) = assets.image(&c.graphic) else { return };
        let cell = self.sheet_cell(c, img.width() as i32, img.height() as i32, &c.graphic);
        let [_, _, cw, ch] = cell;
        let x = px + tile / 2 - cw / 2;
        let y = py + tile - ch - lift;
        // Overlay chips (290 code 51) share the body's cell; negative
        // layers behind it.
        for (layer, file) in c.fx.overlays.range(..0) {
            if let Some(o) = assets.image(file) {
                let oc = self.sheet_cell(c, o.width() as i32, o.height() as i32, file);
                f.draw_ordered(Src::Image(&o), oc, [px + tile / 2 - oc[2] / 2, py + tile - oc[3] - lift, oc[2], oc[3]], [Z_CHARS, key + (*layer).max(-7)], opacity, Some(&style));
            }
        }
        f.draw_ordered(Src::Image(&img), cell, [x, y, cw, ch], [Z_CHARS, key], opacity, Some(&style));
        for (layer, file) in c.fx.overlays.range(1..) {
            if let Some(o) = assets.image(file) {
                let oc = self.sheet_cell(c, o.width() as i32, o.height() as i32, file);
                f.draw_ordered(Src::Image(&o), oc, [px + tile / 2 - oc[2] / 2, py + tile - oc[3] - lift, oc[2], oc[3]], [Z_CHARS, key + (*layer).min(7)], opacity, Some(&style));
            }
        }
    }

    fn picture(&mut self, f: &mut Frame, g: &Game, n: i32, p: &Picture, assets: &Assets) {
        self.picture_at(f, g, n, p, assets, [0.; 2], None);
    }

    /// A picture moved by `offset`, in its band or at `order`.
    #[allow(clippy::too_many_arguments)]
    fn picture_at(&mut self, f: &mut Frame, g: &Game, n: i32, p: &Picture, assets: &Assets, offset: [f32; 2], order: Option<[i32; 2]>) {
        let order = order.unwrap_or([picture_band(n), picture_key(n, p.z_order)]);
        // The 150 state with its 290 effects.
        let d = crate::picfx::compose(p);
        let composed = Picture { x: d.x + offset[0], y: d.y + offset[1], zoom: d.zoom, angle: d.angle, opacity: d.opacity, color: d.color, pattern: d.pattern, ..p.clone() };
        let p = &composed;
        let style = Style {
            blend: match p.blend {
                1 => Some("add"),
                2 => Some("subtract"),
                3 => Some("multiply"),
                _ => None,
            },
            color: Some(p.color),
            angle: p.angle,
            zoom: p.zoom,
            pivot: None,
        };
        let opacity = p.opacity.clamp(0., 255.) as u8;
        if p.kind == 2 {
            // Text pictures reveal at Sys11 characters per second.
            let style_t = g.text_style(&g.vars);
            let reveal = p.text_shown.map_or(usize::MAX, |s| s as usize);
            let key = format!("{}#{}#{reveal}", p.text, style_t.size);
            if self.texts.get(&n).is_none_or(|(k, _)| *k != key) {
                let l = crate::textlayout::layout(&p.text, style_t);
                let canvas = self.draw_layout(g, &l, reveal, assets);
                self.texts.insert(n, (key, canvas));
            }
            let Some((_, c)) = self.texts.get(&n) else { return };
            let (cw, ch) = (c.width() as i32, c.height() as i32);
            // Anchored by the text's extent; the canvas has a 6 px margin.
            let (w, h) = (cw - 12, ch - 12);
            let [x, y] = anchor(p, w, h);
            let zoomed = |v: i32, z: f32| (v as f32 * z) as i32;
            f.draw_ordered(Src::Canvas(c), [0, 0, cw, ch], [x - zoomed(6, p.zoom[0]), y - zoomed(6, p.zoom[1]), cw, ch], order, opacity, Some(&style));
            return;
        }
        if p.kind >= 3 && p.file.starts_with('<') {
            let [w, h] = p.divide;
            let key = format!("{}#{w}x{h}", p.file);
            if self.texts.get(&n).is_none_or(|(k, _)| *k != key) {
                match shape(&p.file, w, h) {
                    Some(c) => {
                        self.texts.insert(n, (key, c));
                    }
                    None => {
                        log::warn!("WOLF: unknown picture shape {:?}", p.file);
                        return;
                    }
                }
            }
            let Some((_, c)) = self.texts.get(&n) else { return };
            let (cw, ch) = (c.width() as i32, c.height() as i32);
            // Lines may run up or left: the canvas covers the box.
            let [x, y] = anchor(p, w.abs().max(1), h.abs().max(1));
            let (x, y) = (x + w.min(0), y + h.min(0));
            let style = Style { blend: style.blend, color: style.color, ..Style::plain() };
            f.draw_ordered(Src::Canvas(c), [0, 0, cw, ch], [x, y, cw, ch], order, opacity, Some(&style));
            return;
        }
        let Some(img) = assets.image(&p.file) else { return };
        if p.kind >= 3 {
            // An "easy window": nine slices of the base image's thirds at
            // the size in the division fields.
            let [w, h] = p.divide;
            let [x, y] = anchor(p, w, h);
            nine_slice_styled(f, &img, [x, y, w, h], order, opacity, Some(&style));
            return;
        }
        let [dx, dy] = p.divide;
        let (cw, ch) = (img.width() as i32 / dx.max(1), img.height() as i32 / dy.max(1));
        let k = (p.pattern - 1).max(0);
        let (sx, sy) = (k % dx.max(1) * cw, k / dx.max(1) * ch);
        let [x, y] = anchor(p, cw, ch);
        match self.transformed(n, &img, &p.file, &p.fx.transforms) {
            Some(c) => f.draw_ordered(Src::Canvas(&c), [sx, sy, cw, ch], [x, y, cw, ch], order, opacity, Some(&style)),
            None => f.draw_ordered(Src::Image(&img), [sx, sy, cw, ch], [x, y, cw, ch], order, opacity, Some(&style)),
        }
    }

    /// The picture's image with its 290 transforms (hue-saturation-value,
    /// monotone, blur, invert, levels in order), cached until they change.
    fn transformed(&mut self, n: i32, img: &Image, file: &str, list: &[crate::picfx::Transform]) -> Option<Rc<Canvas>> {
        if list.is_empty() {
            self.transforms.remove(&n);
            return None;
        }
        if let Some((f, l, c)) = self.transforms.get(&n)
            && f == file
            && l == list
        {
            return Some(c.clone());
        }
        let mut surface = img.surface.clone();
        for t in list {
            if let crate::picfx::Transform::Hsv(h, ..) = t {
                crysirror_image::integer_color::rotate_hue_degrees(&mut surface, *h);
            }
            if let Some(m) = crate::picfx::transform_matrix(t) {
                match (crysirror_image::integer_color::RgbaColorMatrix { matrix: m }).apply(&surface, &|| Ok(())) {
                    Ok(s) => surface = s,
                    Err(e) => log::warn!("WOLF: picture transform: {e:#}"),
                }
            }
            if let crate::picfx::Transform::Blur(r) = t {
                let (w, h) = (surface.width as usize, surface.height as usize);
                let mut work = vec![0u8; surface.rgba.len()];
                let mut out = vec![0u8; surface.rgba.len()];
                if crysirror_image::fixed_raster::gaussian_box_blur(&surface.rgba, &mut work, &mut out, w, h, *r as f32, *r as f32).is_ok() {
                    surface.rgba = out;
                }
            }
        }
        let mut c = Canvas::new(surface.width, surface.height);
        c.surface = surface;
        let c = Rc::new(c);
        self.transforms.insert(n, (file.to_owned(), list.to_vec(), c.clone()));
        Some(c)
    }

    /// Lays out and draws `text` at font size `size`.
    fn text_canvas(&mut self, g: &Game, text: &str, size: u32, assets: &Assets) -> Canvas {
        let style = crate::textlayout::Style { size, ..g.text_style(&g.vars) };
        let l = crate::textlayout::layout(text, style);
        self.draw_layout(g, &l, usize::MAX, assets)
    }

    /// Draws the first `reveal` units of a layout (ruby rides with its
    /// base): edges (`\\E`), the shadow at Sys21 pixels, icons and images.
    fn draw_layout(&mut self, g: &Game, l: &crate::textlayout::Layout, reveal: usize, assets: &Assets) -> Canvas {
        use crate::textlayout::{Item, Source};
        let pad = 6;
        let shadow = g.vars.sys(21).max(0);
        let mut canvas = Canvas::new((l.width + 2 * pad) as u32, (l.height + 2 * pad) as u32);
        let mut units = 0usize;
        for item in &l.items {
            let counts = !matches!(item, Item::Glyph(gl) if gl.ruby);
            if counts {
                if units >= reveal {
                    break;
                }
                units += 1;
            }
            match item {
                Item::Glyph(gl) => {
                    if gl.c.is_whitespace() {
                        continue;
                    }
                    let Some(m) = self.glyphs.get(gl.c, gl.size, self.meta.as_ref(), self.fonts.as_ref()) else {
                        if !self.glyphs.is_failed(gl.c, gl.size) {
                            self.incomplete = true;
                        }
                        continue;
                    };
                    let (x, y) = (gl.x + pad, gl.y + pad);
                    if shadow > 0 {
                        put_glyph(&mut canvas, &m, x + shadow, y + shadow, if gl.shadow > 0 { text_color(g, gl.shadow) } else { [0, 0, 0] });
                    }
                    if let Some((w, c)) = gl.edge {
                        let ec = if c > 0 { text_color(g, c) } else { [0, 0, 0] };
                        let w = i32::from(w);
                        for dy in -w..=w {
                            for dx in -w..=w {
                                if dx != 0 || dy != 0 {
                                    put_glyph(&mut canvas, &m, x + dx, y + dy, ec);
                                }
                            }
                        }
                    }
                    put_glyph(&mut canvas, &m, x, y, text_color(g, gl.color));
                }
                Item::Image(p) => {
                    let Some(img) = assets.image(&p.file) else { continue };
                    let (iw, ih) = (img.width() as i32, img.height() as i32);
                    let src = match p.source {
                        Source::Whole => [0, 0, iw, ih],
                        Source::Div(cx, cy, k) => {
                            let (cw, ch) = (iw / cx, ih / cy);
                            let k = k - 1;
                            [k % cx * cw, k / cx * ch, cw, ch]
                        }
                        Source::Cut(x0, x1, y0, y1) => [x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)],
                        Source::Anime(cx, cy, f) => {
                            let (cw, ch) = (iw / cx, ih / cy);
                            let k = (g.frame / f.max(1) as u64 % (cx * cy).max(1) as u64) as i32;
                            [k % cx * cw, k / cx * ch, cw, ch]
                        }
                    };
                    // Icons are scaled to the font size; images keep their
                    // size scaled by \\isize (stored as a negative width).
                    let (w, h) = if p.w < 0 { (src[2] * -p.w / 100, src[3] * -p.w / 100) } else { (p.w, p.h) };
                    canvas.stretch(&img.surface, src, [p.x + pad, p.y + pad, w, h]);
                }
            }
        }
        canvas
    }

    /// The built-in message draws text only (games draw their windows as
    /// pictures) at Sys1/Sys2 (−1 = default); the choice window uses system
    /// database type 10 entries 1 (window, nine slices of thirds) and 2
    /// (cursor).
    fn windows(&mut self, f: &mut Frame, g: &Game, assets: &Assets) {
        let [sw, sh] = g.project.screen;
        let size = g.vars.sys(8).clamp(8, 96) as u32;
        if let Some(m) = &g.message {
            if self.message.as_ref().is_none_or(|(t, s, _)| *t != m.text || *s != m.shown) {
                let c = self.draw_layout(g, &m.layout, m.shown, assets);
                self.message = Some((m.text.clone(), m.shown, c));
            }
            let (mx, my) = (g.vars.sys(1), g.vars.sys(2));
            let x = if mx < 0 { 16 } else { mx };
            let y = if my < 0 { sh as i32 - (sh as i32) / 4 - 8 } else { my };
            if let Some((_, _, c)) = &self.message {
                // The canvas has a 6 px margin for edges and shadows.
                f.draw_ordered(Src::Canvas(c), [0, 0, c.width() as i32, c.height() as i32], [x - 6, y - 6, c.width() as i32, c.height() as i32], [Z_WINDOW, 1], 255, None);
            }
            // The pause cursor (system database type 10 datum 0, vertical
            // patterns in field 1) at Sys1+Sys5, Sys2+Sys6, top centre.
            if m.wait_key
                && let Some(img) = assets.image(&g.vars.sysdb.string(10, 0, 0))
            {
                let rows = g.vars.sysdb.int(10, 0, 1).max(1);
                let (iw, ih) = (img.width() as i32, img.height() as i32 / rows);
                let k = (g.frame / 4 % rows as u64) as i32;
                let (px, py) = (x + g.vars.sys(5), y + g.vars.sys(6));
                f.draw_ordered(Src::Image(&img), [0, k * ih, iw, ih], [px - iw / 2, py, iw, ih], [Z_WINDOW, 3], 255, None);
            }
        } else {
            self.message = None;
        }
        if let Some(k) = &g.keyboard {
            let c = self.text_canvas(g, &format!("{}_", k.text), size, assets);
            let (w, h) = (sw as i32 - 32, c.height() as i32 + 16);
            let rect = [16, (sh as i32 - h) / 2, w, h];
            match assets.image(&g.vars.sysdb.string(10, 1, 0)) {
                Some(img) => nine_slice(f, &img, rect, [Z_WINDOW, 0]),
                None => {
                    let mut b = Canvas::new(1, 1);
                    b.fill([0, 0, 1, 1], [0, 0, 64, 200]);
                    f.draw_ordered(Src::Canvas(&b), [0, 0, 1, 1], rect, [Z_WINDOW, 0], 255, None);
                }
            }
            f.draw_ordered(Src::Canvas(&c), [0, 0, c.width() as i32, c.height() as i32], [24, rect[1] + 8, c.width() as i32, c.height() as i32], [Z_WINDOW, 2], 255, None);
        }
        if let Some(ch) = &g.choice {
            if self.choice.as_ref().is_none_or(|(o, _)| *o != ch.options) {
                let c = self.text_canvas(g, &ch.options.join("\n"), size, assets);
                log::info!("WOLF: choice text canvas {}x{}, {} ink pixels", c.width(), c.height(), c.surface.rgba.chunks_exact(4).filter(|p| p[3] > 0).count());
                self.choice = Some((ch.options.clone(), c));
            }
            let window = assets.image(&g.vars.sysdb.string(10, 1, 0));
            let cursor = assets.image(&g.vars.sysdb.string(10, 2, 0));
            if let Some((_, c)) = &self.choice {
                let (pad_x, pad_y) = (g.vars.sys(26).max(8), g.vars.sys(27).max(8));
                let (w, h) = (c.width() as i32 + 2 * pad_x, c.height() as i32 + 2 * pad_y);
                let (cx, cy) = (g.vars.sys(3), g.vars.sys(4));
                let left = if cx < 0 { (sw as i32 - w) / 2 } else { cx - w / 2 };
                let top = if cy < 0 { (sh as i32 - h) / 2 } else { cy };
                let rect = [left, top, w, h];
                {
                    match &window {
                        Some(img) => nine_slice(f, img, rect, [Z_WINDOW, 0]),
                        None => {
                            let mut b = Canvas::new(1, 1);
                            b.fill([0, 0, 1, 1], [0, 0, 64, 200]);
                            f.draw_ordered(Src::Canvas(&b), [0, 0, 1, 1], rect, [Z_WINDOW, 0], 255, None);
                        }
                    }
                }
                let line = (size + size / 4) as i32;
                let cur = [left + pad_x - 4, top + pad_y + ch.cursor as i32 * line, w - 2 * pad_x + 8, line];
                match &cursor {
                    Some(img) => nine_slice(f, img, cur, [Z_WINDOW, 1]),
                    None => {
                        let mut b = Canvas::new(1, 1);
                        b.fill([0, 0, 1, 1], [255, 255, 255, 80]);
                        f.draw_ordered(Src::Canvas(&b), [0, 0, 1, 1], cur, [Z_WINDOW, 1], 255, None);
                    }
                }
                f.draw_ordered(Src::Canvas(c), [0, 0, c.width() as i32, c.height() as i32], [left + pad_x, top + pad_y, c.width() as i32, c.height() as i32], [Z_WINDOW, 2], 255, None);
            }
        } else {
            self.choice = None;
        }
    }
}

fn anchor(p: &Picture, w: i32, h: i32) -> [i32; 2] {
    let (w, h) = ((w as f32 * p.zoom[0]) as i32, (h as f32 * p.zoom[1]) as i32);
    let (x, y) = (p.x as i32, p.y as i32);
    match p.anchor {
        1 => [x - w / 2, y - h / 2],
        2 => [x, y - h],
        3 => [x - w, y],
        4 => [x - w, y - h],
        _ => [x, y],
    }
}

/// The window graphic as nine slices of its thirds.
fn nine_slice(f: &mut Frame, img: &Image, r: [i32; 4], order: [i32; 2]) {
    nine_slice_styled(f, img, r, order, 255, None);
}

/// Nine slices with a picture's blend and colour (zoom and angle do not
/// apply to windows).
fn nine_slice_styled(f: &mut Frame, img: &Image, r: [i32; 4], order: [i32; 2], opacity: u8, style: Option<&Style>) {
    let style = style.map(|s| Style { blend: s.blend, color: s.color, ..Style::plain() });
    let style = style.as_ref();
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let (cw, chh) = (iw / 3, ih / 3);
    let xs = [(0, r[0], cw), (cw, r[0] + cw, r[2] - 2 * cw), (2 * cw, r[0] + r[2] - cw, cw)];
    let ys = [(0, r[1], chh), (chh, r[1] + chh, r[3] - 2 * chh), (2 * chh, r[1] + r[3] - chh, chh)];
    for (sy, dy, dh) in ys {
        for (sx, dx, dw) in xs {
            f.draw_ordered(Src::Image(img), [sx, sy, cw, chh], [dx, dy, dw, dh], order, opacity, style);
        }
    }
}

/// A text picture's size as the renderer lays it out (from its first
/// character, as `Game.exe` reports it).
pub fn text_extent(text: &str, style: crate::textlayout::Style) -> (i32, i32) {
    let l = crate::textlayout::layout(text, style);
    (l.width, l.height)
}

/// The "easy window" shapes of the manual (`04ev_picture`, hidden shape
/// display): `<LINE>`, `<LINE-n>`, `<SQUARE>`, `<CIRCLE>`, `<TRI-UP|DOWN|
/// LEFT|RIGHT>`, `<GRADX-rgb-rgb>`, `<GRADY-rgb-rgb>` (digits 0–9 per
/// channel), white unless a gradient; a trailing `FRAME` strokes the
/// outline. Lines go from the origin to (w, h), which may be negative.
fn shape(spec: &str, w: i32, h: i32) -> Option<Canvas> {
    use crysirror_image::canvas2d::{Canvas2d, Style as Paint};
    let end = spec.find('>')?;
    let name = &spec[1..end];
    let frame = spec[end + 1..].trim().eq_ignore_ascii_case("FRAME");
    let (cw, ch) = (w.unsigned_abs().max(1), h.unsigned_abs().max(1));
    let mut c = Canvas2d::new(cw, ch).ok()?;
    let white = Paint::Color([255; 4]);
    c.state.fill = white.clone();
    c.state.stroke = white;
    let (fw, fh) = (cw as f32, ch as f32);
    let digits = |s: &str| -> Option<[u8; 4]> {
        let b = s.as_bytes();
        (b.len() == 3 && b.iter().all(u8::is_ascii_digit)).then(|| [b[0], b[1], b[2]].map(|d| ((d - b'0') as u32 * 255 / 9) as u8)).map(|[r, g, b]| [r, g, b, 255])
    };
    let mut parts = name.split('-');
    match parts.next()? {
        "LINE" => {
            c.state.line_width = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1.0);
            let (x0, x1) = if w < 0 { (fw, 0.) } else { (0., fw) };
            let (y0, y1) = if h < 0 { (fh, 0.) } else { (0., fh) };
            c.begin_path();
            c.move_to(x0, y0);
            c.line_to(x1, y1);
            c.stroke();
        }
        "SQUARE" => {
            if frame {
                c.stroke_rect(0.5, 0.5, fw - 1., fh - 1.);
            } else {
                c.fill_rect(0., 0., fw, fh);
            }
        }
        "CIRCLE" => {
            c.begin_path();
            c.ellipse(fw / 2., fh / 2., (fw - 1.) / 2., (fh - 1.) / 2., 0., 0., std::f32::consts::TAU, false);
            if frame { c.stroke() } else { c.fill(false) }
        }
        "TRI" => {
            let pts = match parts.next()? {
                "UP" => [(fw / 2., 0.), (fw, fh), (0., fh)],
                "DOWN" => [(0., 0.), (fw, 0.), (fw / 2., fh)],
                "LEFT" => [(0., fh / 2.), (fw, 0.), (fw, fh)],
                "RIGHT" => [(0., 0.), (fw, fh / 2.), (0., fh)],
                _ => return None,
            };
            c.begin_path();
            c.move_to(pts[0].0, pts[0].1);
            c.line_to(pts[1].0, pts[1].1);
            c.line_to(pts[2].0, pts[2].1);
            c.close_path();
            if frame { c.stroke() } else { c.fill(false) }
        }
        g @ ("GRADX" | "GRADY") => {
            let (a, b) = (digits(parts.next()?)?, digits(parts.next()?)?);
            let to = if g == "GRADX" { [fw, 0.] } else { [0., fh] };
            c.state.fill = Paint::Linear { from: [0., 0.], to, stops: vec![(0., a), (1., b)] };
            c.fill_rect(0., 0., fw, fh);
        }
        _ => return None,
    }
    let mut out = Canvas::new(cw, ch);
    out.surface.rgba.copy_from_slice(&c.to_rgba());
    Some(out)
}

fn g_patterns(settings: &[u8]) -> u8 {
    match settings.get(7) {
        Some(5) => 5,
        _ => 3,
    }
}

fn text_color(g: &Game, color: i32) -> [u8; 3] {
    if color <= 0 {
        return [255, 255, 255];
    }
    let db = &g.vars.sysdb;
    let c = color as usize;
    [db.int(12, c, 0), db.int(12, c, 1), db.int(12, c, 2)].map(|v| v.clamp(0, 255) as u8)
}
