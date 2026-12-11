// SPDX-License-Identifier: MPL-2.0
//! Cubism 4 pose (`pose3.json`), eye blink and breath after `CubismPose`,
//! `CubismEyeBlink` and `CubismBreath` of the shipped Cubism Web Framework
//! build. A pose group shows the first part whose same-named parameter is
//! above 0.001 (fading it in over `FadeInTime`, default 0.5 s) and fades the
//! others with the framework's two-segment curve, then copies opacities to
//! linked parts. Eye blink runs closing 0.1 s → closed 0.05 s → opening
//! 0.15 s, then waits a random interval (`r·(2·interval − 1)`, interval 4 s).
use crate::framework::FrameworkModel;
use anyhow::{Context, Result};
use serde_json::Value;

#[derive(Clone, Debug)]
struct PartData {
    id: String,
    links: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Pose {
    fade_seconds: f64,
    groups: Vec<Vec<PartData>>,
    initialized: bool,
}

impl Pose {
    pub fn parse(json: &[u8]) -> Result<Self> {
        let root: Value = serde_json::from_slice(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json)).context("pose3.json")?;
        let mut fade_seconds = 0.5;
        if let Some(v) = root.get("FadeInTime").and_then(Value::as_f64) {
            fade_seconds = if v <= 0. { 0.5 } else { v };
        }
        let groups = root
            .get("Groups")
            .and_then(Value::as_array)
            .context("pose3 Groups")?
            .iter()
            .map(|g| {
                g.as_array()
                    .map(|parts| {
                        parts
                            .iter()
                            .map(|p| PartData {
                                id: p.get("Id").and_then(Value::as_str).unwrap_or("").to_owned(),
                                links: p.get("Link").and_then(Value::as_array).map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .collect();
        Ok(Self { fade_seconds, groups, initialized: false })
    }

    /// `reset`: the first part of each group shown, the others hidden.
    fn reset(&self, model: &mut FrameworkModel) {
        for group in &self.groups {
            for (j, part) in group.iter().enumerate() {
                model.set_id(&part.id, 1., 1.);
                let Some(index) = model.part_index(&part.id) else { continue };
                let v = if j == 0 { 1. } else { 0. };
                model.set_part_opacity(index, v);
                model.set_id(&part.id, v, 1.);
                for link in &part.links {
                    model.set_id(link, 1., 1.);
                }
            }
        }
    }

    pub fn update(&mut self, model: &mut FrameworkModel, dt: f64) {
        if !self.initialized {
            self.reset(model);
            self.initialized = true;
        }
        let dt = dt.max(0.);
        for group in &self.groups {
            self.fade(model, dt, group);
        }
        for part in self.groups.iter().flatten() {
            if part.links.is_empty() {
                continue;
            }
            let opacity = model.part_index(&part.id).map_or(0., |i| model.part_opacity(i));
            for link in &part.links {
                if let Some(i) = model.part_index(link) {
                    model.set_part_opacity(i, opacity);
                }
            }
        }
    }

    fn fade(&self, model: &mut FrameworkModel, dt: f64, group: &[PartData]) {
        let mut visible = None;
        let mut new_opacity = 1.;
        for (i, part) in group.iter().enumerate() {
            if model.get_id(&part.id) > 0.001 {
                if visible.is_some() {
                    break;
                }
                visible = Some(i);
                new_opacity = model.part_index(&part.id).map_or(0., |p| model.part_opacity(p)) + dt / self.fade_seconds;
                if new_opacity > 1. {
                    new_opacity = 1.;
                }
            }
        }
        let visible = visible.unwrap_or_else(|| {
            new_opacity = 1.;
            0
        });
        let (phi, threshold) = (0.5, 0.15);
        for (i, part) in group.iter().enumerate() {
            let Some(index) = model.part_index(&part.id) else { continue };
            if i == visible {
                model.set_part_opacity(index, new_opacity);
                continue;
            }
            let mut opacity = model.part_opacity(index);
            let mut a1 = if new_opacity < phi { new_opacity * (phi - 1.) / phi + 1. } else { (1. - new_opacity) * phi / (1. - phi) };
            let back = (1. - a1) * (1. - new_opacity);
            if back > threshold {
                a1 = 1. - threshold / (1. - new_opacity);
            }
            if opacity > a1 {
                opacity = a1;
            }
            model.set_part_opacity(index, opacity);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EyeState {
    First,
    Interval,
    Closing,
    Closed,
    Opening,
}

#[derive(Clone, Debug)]
pub struct EyeBlink {
    state: EyeState,
    next: f64,
    state_start: f64,
    pub interval: f64,
    pub closing: f64,
    pub closed: f64,
    pub opening: f64,
    time: f64,
    pub ids: Vec<String>,
    pub enabled: bool,
    rng: u64,
}

impl EyeBlink {
    pub fn new(ids: Vec<String>, seed: u64) -> Self {
        Self { state: EyeState::First, next: 0., state_start: 0., interval: 4., closing: 0.1, closed: 0.05, opening: 0.15, time: 0., ids, enabled: true, rng: seed | 1 }
    }
    /// `Math.random` stand-in (xorshift; the original's sequence is the
    /// browser's and not reproducible).
    fn random(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }
    fn next_blink(&mut self) -> f64 {
        let r = self.random();
        self.time + r * (2. * self.interval - 1.)
    }
    pub fn update(&mut self, model: &mut FrameworkModel, dt: f64) {
        self.time += dt;
        let value = match self.state {
            EyeState::Closing => {
                let mut t = (self.time - self.state_start) / self.closing;
                if t >= 1. {
                    t = 1.;
                    self.state = EyeState::Closed;
                    self.state_start = self.time;
                }
                1. - t
            }
            EyeState::Closed => {
                if (self.time - self.state_start) / self.closed >= 1. {
                    self.state = EyeState::Opening;
                    self.state_start = self.time;
                }
                0.
            }
            EyeState::Opening => {
                let mut t = (self.time - self.state_start) / self.opening;
                if t >= 1. {
                    t = 1.;
                    self.state = EyeState::Interval;
                    self.next = self.next_blink();
                }
                t
            }
            EyeState::Interval => {
                if self.next < self.time {
                    self.state = EyeState::Closing;
                    self.state_start = self.time;
                }
                1.
            }
            EyeState::First => {
                self.state = EyeState::Interval;
                self.next = self.next_blink();
                1.
            }
        };
        for id in &self.ids {
            model.set_id(id, value, 1.);
        }
    }
}

#[derive(Clone, Debug)]
pub struct BreathParameter {
    pub id: String,
    pub offset: f64,
    pub peak: f64,
    pub cycle: f64,
    pub weight: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Breath {
    pub parameters: Vec<BreathParameter>,
    time: f64,
}

impl Breath {
    pub fn new(parameters: Vec<BreathParameter>) -> Self {
        Self { parameters, time: 0. }
    }
    pub fn update(&mut self, model: &mut FrameworkModel, dt: f64) {
        self.time += dt;
        let t = self.time * 2. * 3.14159;
        for p in &self.parameters {
            model.add_id(&p.id, p.offset + p.peak * (t / p.cycle).sin(), p.weight);
        }
    }
}

/// `CubismTargetPoint`: a face/drag target followed with bounded speed and
/// acceleration (30 frames per second of reference, 0.01 dead zone).
#[derive(Clone, Copy, Debug, Default)]
pub struct TargetPoint {
    pub target: [f64; 2],
    pub face: [f64; 2],
    velocity: [f64; 2],
    last: f64,
    time: f64,
}

impl TargetPoint {
    pub fn update(&mut self, dt: f64) {
        const FRAME_RATE: f64 = 30.;
        const EPSILON: f64 = 0.01;
        self.time += dt;
        let max_v = (40. / 10.) * 1. / FRAME_RATE;
        if self.last == 0. {
            self.last = self.time;
            return;
        }
        let weight = (self.time - self.last) * FRAME_RATE;
        self.last = self.time;
        let max_a = weight * max_v / (0.15 * FRAME_RATE);
        let (dx, dy) = (self.target[0] - self.face[0], self.target[1] - self.face[1]);
        if dx.abs() <= EPSILON && dy.abs() <= EPSILON {
            return;
        }
        let d = (dx * dx + dy * dy).sqrt();
        let (vx, vy) = (max_v * dx / d, max_v * dy / d);
        let (mut ax, mut ay) = (vx - self.velocity[0], vy - self.velocity[1]);
        let a = (ax * ax + ay * ay).sqrt();
        if a < -max_a || a > max_a {
            ax *= max_a / a;
            ay *= max_a / a;
        }
        self.velocity[0] += ax;
        self.velocity[1] += ay;
        let limit = 0.5 * ((max_a * max_a + 16. * max_a * d - 8. * max_a * d).sqrt() - max_a);
        let cur = (self.velocity[0] * self.velocity[0] + self.velocity[1] * self.velocity[1]).sqrt();
        if cur > limit {
            self.velocity[0] *= limit / cur;
            self.velocity[1] *= limit / cur;
        }
        self.face[0] += self.velocity[0];
        self.face[1] += self.velocity[1];
    }
}
