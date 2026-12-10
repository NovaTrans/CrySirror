// SPDX-License-Identifier: MPL-2.0
//! `TLiveFire` (FireNew, class 0x11E68C): an 8-bit heat buffer of
//! ORIGWIDTH × ORIGHEIGHT cells shown through a fire palette and scaled by
//! the zoom.
//!
//! * Reset (0x1315BC): every cell 16; a noise table of W·H values 0..8
//!   (RTL `Random(9)`; this generator's sequence is not the RTL one); row and
//!   column index tables `i mod H`, `i mod W` of twice the length.
//! * Decay (0x131950): `T[i] = min(254, round(i / (k − 0.05·((1023−i)/1023)³)))`
//!   for i < 1024, with k = 4.5 at creation and
//!   `k = (128 − POWER)/128·1.2825 + 4.2175` after POWER is set (0x131254).
//! * Step every 40 ms (0x1314B8 → 0x131708): the bottom four rows become 254;
//!   the row offset advances by one and the column offset whenever the row
//!   offset is a multiple of 8; then, top to bottom in place, each inner
//!   cell becomes `max(16, T[below2 + self + below-left + below-right] − noise)`.
//! * Palette (0x1C51BC, 32-bit modes): piecewise linear through six keys,
//!   within ±1 of every native entry.
use crate::lsb::Kind;

const KEYS: [(usize, [u8; 3]); 6] =
    [(0, [0, 0, 0]), (32, [102, 39, 3]), (112, [213, 97, 7]), (160, [243, 157, 13]), (192, [255, 192, 55]), (255, [255, 230, 175])];

pub fn palette(i: u8) -> [u8; 3] {
    let i = usize::from(i);
    let k = KEYS.windows(2).find(|w| i <= w[1].0).unwrap();
    let ((a, ca), (b, cb)) = (k[0], k[1]);
    let t = (i - a) as f64 / (b - a) as f64;
    [0, 1, 2].map(|c| (f64::from(ca[c]) + (f64::from(cb[c]) - f64::from(ca[c])) * t).round() as u8)
}

#[derive(Clone, Debug, Default)]
pub struct Fire {
    pub size: [usize; 2],
    pub cells: Vec<u8>,
    noise: Vec<u8>,
    decay: Vec<u8>,
    row: usize,
    col: usize,
    clock: u64,
    /// Bumped on every step; the adapter re-uploads when it changes.
    pub generation: u64,
}

impl Fire {
    pub fn new(size: [usize; 2], k: f64) -> Self {
        let [w, h] = size;
        let mut seed = 0x1234_5678u32;
        let noise = (0..w * h)
            .map(|_| {
                seed = seed.wrapping_mul(0x0808_8405).wrapping_add(1);
                ((u64::from(seed) * 9) >> 32) as u8
            })
            .collect();
        Fire { size, cells: vec![16; w * h], noise, decay: decay(k), row: 0, col: 0, clock: 0, generation: 0 }
    }
    pub fn set_power(&mut self, power: i32) {
        let p = f64::from(power.clamp(0, 255));
        self.decay = decay((128.0 - p) / 128.0 * 1.2825 + 4.2175);
    }
    /// Advance by `dt` ms; true when the buffer changed.
    pub fn advance(&mut self, dt: u64) -> bool {
        self.clock += dt;
        let mut changed = false;
        while self.clock >= 40 {
            self.clock -= 40;
            self.step();
            changed = true;
        }
        changed
    }
    fn step(&mut self) {
        let [w, h] = self.size;
        if w < 3 || h < 4 {
            return;
        }
        self.row = (self.row + 1) % h;
        if self.row % 8 == 0 {
            self.col = (self.col + 1) % w;
        }
        for c in &mut self.cells[(h - 4) * w..] {
            *c = 254;
        }
        for y in 0..h - 2 {
            let nrow = w * ((y + 1 + self.row) % h);
            for x in 1..w - 1 {
                let sum = usize::from(self.cells[(y + 2) * w + x])
                    + usize::from(self.cells[y * w + x])
                    + usize::from(self.cells[(y + 1) * w + x + 1])
                    + usize::from(self.cells[(y + 1) * w + x - 1]);
                let noise = self.noise[nrow + (x + self.col) % w];
                self.cells[y * w + x] = self.decay[sum.min(1023)].saturating_sub(noise).max(16);
            }
        }
        self.generation += 1;
    }
    pub fn rgba(&self) -> Vec<u8> {
        self.cells.iter().flat_map(|c| {
            let [r, g, b] = palette(*c);
            [r, g, b, 255]
        }).collect()
    }
}

fn decay(k: f64) -> Vec<u8> {
    (0..1024)
        .map(|i| {
            let v = f64::from(1023 - i) / 1023.0;
            (f64::from(i) / (k - 0.05 * v * v * v)).round_ties_even().min(254.0).max(0.0) as u8
        })
        .collect()
}

pub fn is_fire(kind: Kind) -> bool {
    kind == Kind::FireNew
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_keys_and_rising_heat() {
        assert_eq!(palette(0), [0, 0, 0]);
        assert_eq!(palette(112), [213, 97, 7]);
        assert_eq!(palette(255), [255, 230, 175]);
        let mut f = Fire::new([16, 16], 4.5);
        assert!(!f.advance(39));
        assert!(f.advance(1));
        for _ in 0..40 {
            f.advance(40);
        }
        // Heat at the base, cooling upward, never below 16.
        assert_eq!(f.cells[15 * 16 + 5], 254);
        assert!(f.cells[11 * 16 + 5] > f.cells[0 * 16 + 5]);
        assert!(f.cells.iter().all(|c| *c >= 16));
        assert_eq!(decay(4.5)[0], 0);
        assert_eq!(decay(4.5)[1016], 226);
    }
}
