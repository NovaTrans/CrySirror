// SPDX-License-Identifier: MPL-2.0
//! Chipset tiles. A chipset is 480x256 in 16-pixel cells:
//!
//! * A (ids 0..2999): two animated water autotiles plus deep-water mixing.
//!   Columns 0..2 hold the three frames of the first water, 3..5 the second;
//!   rows 0..3 are outer corner, vertical edge, horizontal edge and inner
//!   corner pieces, rows 4..7 the shallow, deep and ocean fills.
//! * C (3000..3149): three tiles animated over four rows from (3..5, 4).
//! * D (4000..4599): twelve terrain autotiles, each a 3x4 cell block.
//! * E (5000..5143) and F (10000..10143): plain lower and upper tiles.
//!
//! The editor stores one of 50 (47 for water) neighbour variants in each map
//! cell. The variant enumerates edges and inner corners; quadrant sources
//! follow from them below.
use crate::assets::Image;
use crate::gfx::Canvas;

pub const BLOCK_C: i32 = 3000;
pub const BLOCK_D: i32 = 4000;
pub const BLOCK_E: i32 = 5000;
pub const BLOCK_F: i32 = 10000;

pub const PASS_DOWN: u8 = 1;
pub const PASS_LEFT: u8 = 2;
pub const PASS_RIGHT: u8 = 4;
pub const PASS_UP: u8 = 8;
pub const PASS_ABOVE: u8 = 0x10;
pub const PASS_WALL: u8 = 0x20;
pub const PASS_COUNTER: u8 = 0x40;

/// Edges (left, top, right, bottom) and inner corner bits (TL=1, TR=2, BR=4,
/// BL=8) of an autotile variant.
fn variant(v: i32) -> ([bool; 4], u8) {
    const L: [bool; 4] = [true, false, false, false];
    const T: [bool; 4] = [false, true, false, false];
    const R: [bool; 4] = [false, false, true, false];
    const B: [bool; 4] = [false, false, false, true];
    let or = |a: [bool; 4], b: [bool; 4]| [a[0] | b[0], a[1] | b[1], a[2] | b[2], a[3] | b[3]];
    match v {
        0..=15 => ([false; 4], v as u8),
        16..=19 => (L, [0, 2, 4, 6][(v - 16) as usize]),
        20..=23 => (T, [0, 4, 8, 12][(v - 20) as usize]),
        24..=27 => (R, [0, 8, 1, 9][(v - 24) as usize]),
        28..=31 => (B, [0, 1, 2, 3][(v - 28) as usize]),
        32 => (or(L, R), 0),
        33 => (or(T, B), 0),
        34 | 35 => (or(L, T), if v == 35 { 4 } else { 0 }),
        36 | 37 => (or(T, R), if v == 37 { 8 } else { 0 }),
        38 | 39 => (or(R, B), if v == 39 { 1 } else { 0 }),
        40 | 41 => (or(B, L), if v == 41 { 2 } else { 0 }),
        42 => (or(or(L, T), R), 0),
        43 => (or(or(L, T), B), 0),
        44 => (or(or(L, B), R), 0),
        45 => (or(or(T, R), B), 0),
        46 => ([true; 4], 0),
        _ => ([false; 4], 0),
    }
}
fn corner_bit(c: usize, r: usize) -> u8 {
    match (c, r) {
        (0, 0) => 1,
        (1, 0) => 2,
        (1, 1) => 4,
        _ => 8,
    }
}

/// Source cell (in 16-pixel units) of quadrant (c, r) for terrain variant `v`.
pub fn d_quadrant(v: i32, c: usize, r: usize) -> (i32, i32) {
    if v == 49 {
        return (0, 0);
    }
    let ([l, t, rr, b], corners) = variant(v);
    if corners & corner_bit(c, r) != 0 {
        return (2, 0);
    }
    let x = if l && rr { if c == 0 { 0 } else { 2 } } else if l { 0 } else if rr { 2 } else { 1 };
    let y = if t && b { if r == 0 { 1 } else { 3 } } else if t { 1 } else if b { 3 } else { 2 };
    (x, y)
}

/// Source cell of water quadrant (c, r) for id < 3000 at animation frame `anim`.
pub fn ab_quadrant(id: i32, anim: i32, c: usize, r: usize) -> (i32, i32) {
    let block = id / 1000;
    let deep = (id % 1000) / 50;
    let v = id % 50;
    let bit = ((deep >> (r * 2 + c)) & 1) as i32;
    let ([l, t, rr, b], corners) = variant(v.min(46));
    let h = if c == 0 { l } else { rr };
    let vv = if r == 0 { t } else { b };
    let piece = match (h, vv) {
        (true, true) => Some(0),
        (true, false) => Some(1),
        (false, true) => Some(2),
        _ if corners & corner_bit(c, r) != 0 => Some(3),
        _ => None,
    };
    let fill = |t: i32| (anim, 4 + t);
    let mut out = match piece {
        Some(p) => (anim + if block == 1 { 3 } else { 0 }, p),
        None => fill(if block == 2 { bit ^ 3 } else { bit }),
    };
    if deep != 0 && v != 0 {
        let t = if block == 2 { bit * 2 } else { bit };
        if t != 0 {
            out = fill(t);
        }
    }
    out
}

/// Cell origin (16-pixel units) of terrain autotile `block` (0..11).
fn d_block(block: i32) -> (i32, i32) {
    if block < 4 { ((block % 2) * 3, 8 + (block / 2) * 4) } else { (6 + (block % 2) * 3, ((block - 4) / 2) * 4) }
}

/// Plain lower (E) tile cell.
pub fn e_cell(id: i32) -> (i32, i32) {
    if id < 96 { (12 + id % 6, id / 6) } else { (18 + (id - 96) % 6, (id - 96) / 6) }
}
/// Plain upper (F) tile cell.
pub fn f_cell(id: i32) -> (i32, i32) {
    if id < 48 { (18 + id % 6, 8 + id / 6) } else { (24 + (id - 48) % 6, (id - 48) / 6) }
}

/// Index into the 162-entry lower passability table.
pub fn chip_index(id: i32, lower_subst: &[u8]) -> usize {
    (if id >= BLOCK_F {
        0
    } else if id >= BLOCK_E {
        18 + i32::from(*lower_subst.get((id - BLOCK_E) as usize).unwrap_or(&((id - BLOCK_E) as u8)))
    } else if id >= BLOCK_D {
        6 + (id - BLOCK_D) / 50
    } else if id >= BLOCK_C {
        3 + (id - BLOCK_C) / 50
    } else {
        id / 1000
    }) as usize
}

/// Draws one cell of a tile into `dst` at (x, y).
pub fn draw_tile(dst: &mut Canvas, chipset: &Image, id: i32, x: i32, y: i32, anim_ab: i32, anim_c: i32, subst: &[u8]) {
    let s = &chipset.surface;
    let quad = |dst: &mut Canvas, cx: i32, cy: i32, c: usize, r: usize| {
        dst.blit(s, [cx * 16 + c as i32 * 8, cy * 16 + r as i32 * 8, 8, 8], x + c as i32 * 8, y + r as i32 * 8, 255);
    };
    if id >= BLOCK_F {
        let i = id - BLOCK_F;
        if !(0..144).contains(&i) {
            return;
        }
        let i = i32::from(*subst.get(i as usize).unwrap_or(&(i as u8)));
        let (cx, cy) = f_cell(i);
        dst.blit(s, [cx * 16, cy * 16, 16, 16], x, y, 255);
    } else if id >= BLOCK_E {
        let i = id - BLOCK_E;
        if !(0..144).contains(&i) {
            return;
        }
        let i = i32::from(*subst.get(i as usize).unwrap_or(&(i as u8)));
        let (cx, cy) = e_cell(i);
        dst.blit(s, [cx * 16, cy * 16, 16, 16], x, y, 255);
    } else if id >= BLOCK_D {
        let block = (id - BLOCK_D) / 50;
        let v = (id - BLOCK_D) % 50;
        if block >= 12 {
            return;
        }
        let (bx, by) = d_block(block);
        for r in 0..2 {
            for c in 0..2 {
                let (qx, qy) = d_quadrant(v, c, r);
                quad(dst, bx + qx, by + qy, c, r);
            }
        }
    } else if id >= BLOCK_C {
        let col = 3 + (id - BLOCK_C) / 50;
        if col > 5 {
            return;
        }
        dst.blit(s, [col * 16, (4 + anim_c) * 16, 16, 16], x, y, 255);
    } else {
        if (id % 1000) / 50 >= 16 || id % 50 >= 47 {
            return;
        }
        for r in 0..2 {
            for c in 0..2 {
                let (qx, qy) = ab_quadrant(id, anim_ab, c, r);
                quad(dst, qx, qy, c, r);
            }
        }
    }
}

/// Visible tiles rendered into two canvases: below and above characters.
pub struct TileLayers {
    pub below: Canvas,
    pub above: Canvas,
    key: Option<(u32, i32, i32, i32, i32, u64)>,
}
pub const VIEW_TILES_X: i32 = 21;
pub const VIEW_TILES_Y: i32 = 16;

pub struct MapTiles<'a> {
    pub width: i32,
    pub height: i32,
    pub lower: &'a [i16],
    pub upper: &'a [i16],
    pub lower_subst: &'a [u8],
    pub upper_subst: &'a [u8],
    pub pass_lower: &'a [u8],
    pub pass_upper: &'a [u8],
    pub loop_x: bool,
    pub loop_y: bool,
    /// Bumped when tiles or substitutions change.
    pub revision: u64,
}

impl Default for TileLayers {
    fn default() -> Self {
        Self { below: Canvas::new((VIEW_TILES_X * 16) as u32, (VIEW_TILES_Y * 16) as u32), above: Canvas::new((VIEW_TILES_X * 16) as u32, (VIEW_TILES_Y * 16) as u32), key: None }
    }
}

impl TileLayers {
    /// Renders tiles whose top-left map cell is (tx, ty).
    pub fn render(&mut self, chipset: &Image, m: &MapTiles<'_>, tx: i32, ty: i32, frame: u32, fast: bool, three_frames: bool) {
        let step = frame / if fast { 12 } else { 24 };
        let anim_ab = if three_frames {
            (step % 3) as i32
        } else {
            match step % 4 {
                3 => 1,
                s => s as i32,
            }
        };
        let anim_c = ((frame / 6) % 4) as i32;
        let key = (chipset.id, tx, ty, anim_ab, anim_c, m.revision);
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.below.clear();
        self.above.clear();
        for vy in 0..VIEW_TILES_Y {
            for vx in 0..VIEW_TILES_X {
                let (mut x, mut y) = (tx + vx, ty + vy);
                if m.loop_x {
                    x = x.rem_euclid(m.width);
                }
                if m.loop_y {
                    y = y.rem_euclid(m.height);
                }
                if x < 0 || y < 0 || x >= m.width || y >= m.height {
                    continue;
                }
                let i = (y * m.width + x) as usize;
                let (dx, dy) = (vx * 16, vy * 16);
                let lower = i32::from(*m.lower.get(i).unwrap_or(&0));
                let li = chip_index(lower, m.lower_subst);
                let lower_above = m.pass_lower.get(li).is_some_and(|p| p & (PASS_WALL | PASS_ABOVE) != 0);
                let target = if lower_above { &mut self.above } else { &mut self.below };
                draw_tile(target, chipset, lower, dx, dy, anim_ab, anim_c, m.lower_subst);
                let upper = i32::from(*m.upper.get(i).unwrap_or(&(BLOCK_F as i16)));
                if upper >= BLOCK_F {
                    let ui = (upper - BLOCK_F) as usize;
                    let sub = *m.upper_subst.get(ui).unwrap_or(&(ui as u8)) as usize;
                    // Upper tile 0 is the transparent "no tile" cell in stock chipsets.
                    let above = m.pass_upper.get(sub).is_some_and(|p| p & PASS_ABOVE != 0);
                    let target = if above { &mut self.above } else { &mut self.below };
                    draw_tile(target, chipset, upper, dx, dy, 0, 0, m.upper_subst);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn derived_terrain_variants_match_editor_enumeration_samples() {
        // Spot checks of the stored variant meaning: centre, single inner
        // corner, single edges, corners with an opposite inner corner, closed box.
        let all = |v| [[d_quadrant(v, 0, 0), d_quadrant(v, 1, 0)], [d_quadrant(v, 0, 1), d_quadrant(v, 1, 1)]];
        assert_eq!(all(0), [[(1, 2), (1, 2)], [(1, 2), (1, 2)]]);
        assert_eq!(all(4), [[(1, 2), (1, 2)], [(1, 2), (2, 0)]]);
        assert_eq!(all(16), [[(0, 2), (0, 2)], [(0, 2), (0, 2)]]);
        assert_eq!(all(17), [[(0, 2), (2, 0)], [(0, 2), (0, 2)]]);
        assert_eq!(all(26), [[(2, 0), (2, 2)], [(2, 2), (2, 2)]]);
        assert_eq!(all(32), [[(0, 2), (2, 2)], [(0, 2), (2, 2)]]);
        assert_eq!(all(35), [[(0, 1), (0, 1)], [(0, 1), (2, 0)]]);
        assert_eq!(all(42), [[(0, 1), (2, 1)], [(0, 1), (2, 1)]]);
        assert_eq!(all(46), [[(0, 1), (2, 1)], [(0, 3), (2, 3)]]);
        // Water: outer corner / edges / inner corner pieces; fills use row 4.
        assert_eq!(ab_quadrant(34, 1, 0, 0), (1, 0));
        assert_eq!(ab_quadrant(34, 1, 1, 0), (1, 2));
        assert_eq!(ab_quadrant(34, 1, 0, 1), (1, 1));
        assert_eq!(ab_quadrant(34, 1, 1, 1), (1, 4));
        assert_eq!(ab_quadrant(1000 + 34, 0, 0, 0), (3, 0));
        assert_eq!(ab_quadrant(50, 0, 0, 0), (0, 5));
        assert_eq!(ab_quadrant(2000, 2, 1, 1), (2, 7));
    }
}
