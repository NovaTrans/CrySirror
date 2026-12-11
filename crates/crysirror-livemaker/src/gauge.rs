// SPDX-License-Identifier: MPL-2.0
//! TLiveGauge. The two halves of SOURCE are the fill and the delayed loss.
//! Native setters 0x147df8–0x147e94, tick 0x14855c, draw 0x147fe4.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Gauge {
    fill: i32,
    loss: i32,
    accumulator: f64,
    hold_ms: u64,
    phase: Phase,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
enum Phase {
    #[default]
    Idle,
    Rise,
    Fall,
}

impl Gauge {
    pub fn settle(&mut self, value: i32) {
        *self = Self {
            fill: value,
            ..Self::default()
        };
    }

    pub fn change(&mut self, old: i32, value: i32, hold_ms: i32) {
        if value < old {
            self.fill = value;
            self.loss = old.saturating_sub(value);
            self.accumulator = f64::from(self.loss);
            self.hold_ms = hold_ms.max(0) as u64;
            self.phase = Phase::Fall;
        } else {
            self.loss = 0;
            self.accumulator = f64::from(self.fill);
            self.phase = Phase::Rise;
        }
    }

    pub fn playing(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn tick(&mut self, target: i32, limits: [i32; 2], delay: i32, dt: u64) {
        if !self.playing() {
            return;
        }
        if self.phase == Phase::Fall && self.hold_ms > 0 {
            self.hold_ms = self.hold_ms.saturating_sub(dt);
            return;
        }
        let range = f64::from(limits[1]) - f64::from(limits[0]);
        if delay <= 0 || range <= 0.0 {
            self.settle(target);
            return;
        }
        let step = range * dt as f64 / f64::from(delay);
        match self.phase {
            Phase::Rise => {
                self.accumulator += step;
                self.fill = self.accumulator.trunc() as i32;
                if self.fill >= target {
                    self.settle(target);
                }
            }
            Phase::Fall => {
                self.accumulator -= step;
                self.loss = self.accumulator.trunc() as i32;
                if self.loss <= 0 {
                    self.settle(target);
                }
            }
            Phase::Idle => {}
        }
    }

    /// Each strip carries a destination offset and the corresponding subrect
    /// in the original two-cell sheet. Repeating a region preserves texels.
    pub fn strips(
        &self,
        sheet: [i32; 2],
        size: [i32; 2],
        vertical: bool,
        reverse: bool,
        limits: [i32; 2],
    ) -> Vec<([i32; 4], [f64; 4])> {
        let [sw, sh] = sheet;
        let (cw, ch) = (sw / 2, sh);
        let axis = usize::from(vertical);
        let extent = size[axis];
        let period = if vertical { ch } else { cw };
        let range = f64::from(limits[1]) - f64::from(limits[0]);
        if cw <= 0 || ch <= 0 || !(1..=16384).contains(&extent) || range <= 0.0 {
            return Vec::new();
        }
        let length = |v| {
            (f64::from(v) * f64::from(extent) / range)
                .round_ties_even()
                .clamp(0., f64::from(extent)) as i32
        };
        let fill = length(self.fill);
        let loss = length(self.loss).min(extent - fill);
        let mut strips = Vec::new();
        for (cell, begin, end) in [(0, 0, fill), (1, fill, fill + loss)] {
            let mut pos = begin;
            while pos < end {
                let phase = pos % period;
                let n = (end - pos).min(period - phase);
                let mut rect = [0, 0, cw, ch];
                rect[axis] = if vertical != reverse {
                    extent - pos - n
                } else {
                    pos
                };
                rect[2 + axis] = n;
                let mut uv = [cell * cw, 0, (cell + 1) * cw, sh];
                let base = uv[axis];
                let (lo, hi) = if vertical {
                    (period - phase - n, period - phase)
                } else {
                    (phase, phase + n)
                };
                uv[axis] = base + if reverse { hi } else { lo };
                uv[axis + 2] = base + if reverse { lo } else { hi };
                strips.push((
                    rect,
                    [
                        f64::from(uv[0]) / f64::from(sw),
                        f64::from(uv[1]) / f64::from(sh),
                        f64::from(uv[2]) / f64::from(sw),
                        f64::from(uv[3]) / f64::from(sh),
                    ],
                ));
                pos += n;
            }
        }
        strips
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn damage_holds_the_second_strip_then_decays_and_healing_uses_the_first() {
        let mut g = Gauge::default();
        g.settle(80);
        g.change(80, 40, 50);
        let slices = g.strips([200, 10], [100, 10], false, false, [0, 100]);
        assert_eq!(
            slices,
            vec![
                ([0, 0, 40, 10], [0., 0., 0.2, 1.]),
                ([40, 0, 40, 10], [0.7, 0., 0.9, 1.])
            ]
        );
        g.tick(40, [0, 100], 200, 60);
        assert_eq!(g.loss, 40);
        g.tick(40, [0, 100], 200, 40);
        assert_eq!(g.loss, 20);
        g.tick(40, [0, 100], 200, 40);
        assert!(!g.playing());
        g.change(40, 60, 0);
        g.tick(60, [0, 100], 200, 20);
        assert_eq!(g.fill, 50);
        let vertical = g.strips([20, 100], [10, 100], true, false, [0, 100]);
        assert_eq!(vertical, vec![([0, 50, 10, 50], [0., 0.5, 0.5, 1.])]);
    }
}
