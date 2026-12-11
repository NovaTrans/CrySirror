// SPDX-License-Identifier: MPL-2.0
//! `TLiveParticle` (ParticleNew, class 0x11FDA8) and its particles
//! (`TLiveMotionParticle`, 0x11F524).
//!
//! Emitter (0x133708 → 0x1334C4), clock in 16 ms ticks (global 0x1C30F8):
//! state 0 pre-rolls INDEX ms (+276) and enters state 1; state 1 emits while
//! DURATION (+288) counts down (0 = forever), then state 2 only moves the
//! remaining particles. Emission requires PARTMOTION (+224) ≠ 0; each spawn
//! re-evaluates the DELAY expression (interval ms, at least 2; one tick when
//! empty) and APPEARX/APPEARY (the particle centre, relative to the
//! emitter), then pre-advances the particle by the overshoot.
//!
//! Particle motions (spawn 0x1329F0, step 0x1324E4), with P0..P2 =
//! PARAM/PARAM2/PARAM3 and `dt` in ticks:
//! 1. sway-fall: ω = 0.02 + 0.02·rnd, amplitude P1 + rnd·(P2 − P1);
//!    x = base + round(sin θ·amp), y grows by P0 per tick (P0 ≤ 0 → 0.1);
//!    dead below the emitter.
//! 2. burst: θ random, distance P0 + 0.1, ×P1 per tick, θ += P2·(0.7 + 0.3·rnd);
//!    dead past the farthest emitter corner.
//! 3. fall: x += v·dt with v in [P1, P2]; y = base − P0·t²; dead outside.
//! 4. rise: spin P2·(0.5 + 0.5·rnd); scale s = |cos(θ/2)|/2 + 1/2;
//!    x = base + trunc(sin θ·amp·s), amp = P1/2·(0.95 + 0.05·rnd); y −= P0
//!    per step; z = round((s − 0.5)/0.5·2000 − 1000); dead above the top.
use std::f64::consts::{PI, TAU};

pub const TICK_MS: i64 = 16;

#[derive(Clone, Debug, Default)]
pub struct Particle {
    pub motion: u8,
    p: [f64; 3],
    pub x: i32,
    pub y: i32,
    base: [i32; 2],
    acc400: f64,
    acc410: f64,
    amp: f64,
    omega: f64,
    angle: f64,
    dist: f64,
    limit: f64,
    pub scale: f64,
    pub z: i32,
    pub dead: bool,
    /// Milliseconds since the spawn (the clock of a LiveMotion picture).
    pub age_ms: i64,
}

/// Values the emitter supplies per spawn.
pub struct Spawn {
    pub x: i32,
    pub y: i32,
    pub interval_ms: Option<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct Emitter {
    state: u8,
    countdown: i64,
    acc: i64,
    remaining: i64,
    pub particles: Vec<Particle>,
}

/// Emitter configuration read from the component each frame.
pub struct Config {
    pub motion: u8,
    pub params: [f64; 3],
    pub preroll_ms: i64,
    pub duration_ms: i64,
    /// Emitter size (death bounds) and particle picture size.
    pub area: [i32; 2],
    pub size: [i32; 2],
}

impl Particle {
    fn spawn(motion: u8, p: [f64; 3], x: i32, y: i32, area: [i32; 2], rnd: &mut dyn FnMut() -> f64) -> Self {
        let mut q = Particle { motion, p, x, y, base: [x, y], scale: 1.0, ..Default::default() };
        match motion {
            1 => {
                q.omega = rnd() * 0.02 + 0.02;
                if q.p[0] <= 0.0 {
                    q.p[0] = 0.1;
                }
                if q.p[1] < q.p[2] {
                    q.amp = rnd() * (q.p[2] - q.p[1]);
                }
            }
            2 => {
                q.angle = rnd() * PI * 2.0;
                q.dist = q.p[0] + 0.1;
                q.x = q.base[0] + (q.angle.cos() * q.dist).round() as i32;
                q.y = q.base[1] + (q.angle.sin() * q.dist).round() as i32;
                let fx = if f64::from(q.base[0]) >= f64::from(area[0]) / 2.0 { 0.0 } else { f64::from(area[0]) };
                let fy = if f64::from(q.base[1]) >= f64::from(area[1]) / 2.0 { 0.0 } else { f64::from(area[1]) };
                q.limit = (fx - f64::from(q.base[0])).abs().hypot((fy - f64::from(q.base[1])).abs());
                q.p[2] = rnd() * (q.p[2] * 0.3) + q.p[2] * 0.7;
            }
            3 => {
                q.p[1] += rnd() * (q.p[2] - q.p[1]);
                q.acc400 = f64::from(x);
            }
            4 => {
                q.acc410 = f64::from(y);
                q.amp = rnd() * (q.p[1] / 2.0 * 0.05) + q.p[1] / 2.0 * 0.95;
                q.dist = rnd() * (q.p[2] * 0.5) + q.p[2] * 0.5;
            }
            _ => q.dead = true,
        }
        q
    }

    fn step(&mut self, dt: i64, area: [i32; 2], size: [i32; 2]) {
        self.age_ms += dt * TICK_MS;
        let d = dt as f64;
        let [w, h] = size;
        match self.motion {
            1 => {
                self.angle += d * self.omega;
                self.x = self.base[0] + (self.angle.sin() * (self.p[1] + self.amp)).round() as i32;
                self.acc410 += d * self.p[0];
                if self.acc410 >= 1.0 {
                    let n = self.acc410.trunc();
                    self.y += n as i32;
                    self.acc410 -= n;
                }
                self.dead |= area[1] <= self.y - h / 2;
            }
            2 => {
                if dt > 1 {
                    self.dist *= self.p[1].powf(d - 1.0);
                }
                if !(-2147483647.0..=2147483647.0).contains(&self.dist) {
                    self.dead = true;
                    return;
                }
                self.x = self.base[0] + (self.angle.cos() * self.dist).round() as i32;
                self.y = self.base[1] + (self.angle.sin() * self.dist).round() as i32;
                self.dist *= self.p[1];
                self.dead |= self.limit <= self.dist;
                self.angle += self.p[2];
            }
            3 => {
                self.acc400 += d * self.p[1];
                self.x = self.acc400.trunc() as i32;
                self.acc410 += d;
                self.y = self.base[1] - (self.p[0] * self.acc410 * self.acc410).trunc() as i32;
                let (left, top) = (self.x - w / 2, self.y - h / 2);
                self.dead |= if self.p[1] >= 0.0 { area[0] <= left || top + h < 0 } else { left + w < 0 || top + h < 0 };
            }
            4 => {
                self.angle += d * self.dist;
                if self.angle > TAU {
                    self.angle -= TAU;
                }
                let s = (self.angle / 2.0).cos().abs() * 0.5 + 0.5;
                self.scale = s;
                self.x = self.base[0] + (self.angle.sin() * self.amp * s).trunc() as i32;
                self.acc410 -= self.p[0];
                self.y = self.acc410.trunc() as i32;
                self.z = ((s - 0.5) / 0.5 * 2000.0 - 1000.0).round() as i32;
                self.dead |= self.y - h / 2 + h < 0;
            }
            _ => self.dead = true,
        }
    }
}

impl Emitter {
    /// Advance by `dt_ms`; `spawn` evaluates APPEARX/APPEARY/DELAY.
    pub fn update(&mut self, dt_ms: u64, c: &Config, spawn: &mut dyn FnMut() -> Spawn, rnd: &mut dyn FnMut() -> f64) {
        match self.state {
            0 => {
                self.state = 1;
                self.countdown = 0;
                self.remaining = c.duration_ms;
                let ticks = c.preroll_ms.max(0) / TICK_MS;
                self.acc = c.preroll_ms.max(0) % TICK_MS;
                self.run(ticks, true, c, spawn, rnd);
            }
            1 => {
                self.acc += dt_ms as i64;
                let ticks = self.acc / TICK_MS;
                self.acc %= TICK_MS;
                self.run(ticks, true, c, spawn, rnd);
                if self.remaining > 0 {
                    self.remaining -= dt_ms as i64;
                    if self.remaining <= 0 {
                        self.state = 2;
                    }
                }
            }
            _ => {
                if !self.particles.is_empty() {
                    self.acc += dt_ms as i64;
                    let ticks = self.acc / TICK_MS;
                    self.acc %= TICK_MS;
                    self.run(ticks, false, c, spawn, rnd);
                }
            }
        }
    }

    /// Restart (PARTMOTION changed, 0x133878).
    pub fn reset(&mut self) {
        self.state = 0;
    }

    fn run(&mut self, ticks: i64, emit: bool, c: &Config, spawn: &mut dyn FnMut() -> Spawn, rnd: &mut dyn FnMut() -> f64) {
        if emit {
            self.countdown -= ticks * TICK_MS;
        }
        let mut left = ticks * TICK_MS;
        if ticks > 0 {
            for q in &mut self.particles {
                q.step(ticks, c.area, c.size);
            }
        }
        if emit && c.motion != 0 {
            let mut guard = 0;
            while self.countdown <= 0 && guard < 4096 {
                guard += 1;
                let s = spawn();
                let interval = s.interval_ms.map_or(TICK_MS, |v| i64::from(v.max(2)));
                self.countdown += interval;
                left -= interval;
                let mut q = Particle::spawn(c.motion, c.params, s.x, s.y, c.area, rnd);
                if left > 0 {
                    q.step(left / TICK_MS, c.area, c.size);
                }
                if self.particles.len() < 4096 {
                    self.particles.push(q);
                }
            }
        }
        self.particles.retain(|q| !q.dead);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_per_interval_and_retires_particles() {
        let c = Config { motion: 1, params: [2.0, 10.0, 20.0], preroll_ms: 0, duration_ms: 100, area: [200, 100], size: [8, 8] };
        let mut e = Emitter::default();
        let mut n = 0;
        let mut spawn = || {
            n += 1;
            Spawn { x: 100, y: 0, interval_ms: Some(32) }
        };
        let mut r = || 0.5;
        e.update(0, &c, &mut spawn, &mut r);
        assert_eq!(e.particles.len(), 1);
        for _ in 0..6 {
            e.update(16, &c, &mut spawn, &mut r);
        }
        assert!(e.particles.len() >= 3);
        // Duration over: no new particles; falling ones leave the area.
        for _ in 0..200 {
            e.update(16, &c, &mut spawn, &mut r);
        }
        assert!(e.particles.is_empty());
        assert_eq!(e.state, 2);
    }

    #[test]
    fn burst_and_rise_motions() {
        let mut r = || 0.0;
        let mut q = Particle::spawn(2, [1.0, 1.5, 0.0], 50, 50, [100, 100], &mut r);
        assert_eq!((q.x, q.y), (51, 50));
        q.step(1, [100, 100], [4, 4]);
        assert_eq!(q.x, 51);
        q.step(1, [100, 100], [4, 4]);
        assert!(q.x > 51);
        let mut up = Particle::spawn(4, [3.0, 10.0, 0.1], 50, 50, [100, 100], &mut r);
        up.step(1, [100, 100], [4, 4]);
        assert_eq!(up.y, 47);
        assert!(up.scale > 0.99 && up.z == 999);
    }
}
