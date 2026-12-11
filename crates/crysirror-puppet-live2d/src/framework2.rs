// SPDX-License-Identifier: MPL-2.0
//! The Cubism 2 runtime around a model, after the 2.1 core
//! (`ALive2DModel` parameter writes, `AMotion`, `MotionQueueManager`,
//! `Live2DMotion`, `PhysicsHair`) and the 2.1 sample framework
//! (`Live2DFramework_21.js`: `L2DExpressionMotion`, `L2DEyeBlink`,
//! `L2DPose`, `L2DPhysics`) that Visual Novel Maker ships. Time is the
//! caller's millisecond clock (`UtSystem.getUserTimeMSec`, the page's
//! `Date.now()`); arithmetic is in doubles over the model's f32 parameters.
use crate::cubism2::Model2;
use anyhow::{Context, Result, ensure};
use serde_json::Value;

/// `ALive2DModel.setParamFloat`: blend with the current value by `weight`.
pub fn set_param(m: &mut Model2, id: &str, v: f64, weight: f64) {
    let i = m.param_index(id);
    let cur = m.param(i);
    m.set_param(i, cur * (1. - weight) + v * weight);
}
/// `addToParamFloat`.
pub fn add_param(m: &mut Model2, id: &str, v: f64, weight: f64) {
    let i = m.param_index(id);
    let cur = m.param(i);
    m.set_param(i, cur + v * weight);
}
/// `multParamFloat`.
pub fn mult_param(m: &mut Model2, id: &str, v: f64, weight: f64) {
    let i = m.param_index(id);
    let cur = m.param(i);
    m.set_param(i, cur * (1. + (v - 1.) * weight));
}
/// `getPartsDataIndex`: the last part with this id.
pub fn part_index(m: &Model2, id: &str) -> Option<usize> {
    m.moc().parts.iter().rposition(|p| p.id == id)
}

/// `A._$r2`: clamped sine easing.
fn ease(v: f64) -> f64 {
    if v < 0. {
        0.
    } else if v > 1. {
        1.
    } else {
        0.5 - 0.5 * (v * std::f64::consts::PI).cos()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Track {
    Param,
    Visible,
    Layout,
}

#[derive(Clone, Debug)]
pub enum MotionKind {
    /// `Live2DMotion` (`.mtn`).
    Mtn { tracks: Vec<(String, Track, Vec<f32>)>, fps: f64, frames: usize },
    /// `L2DExpressionMotion` (`.exp.json`): (id, 0 set / 1 add / 2 mult, value).
    Expression(Vec<(String, u8, f64)>),
}

/// A motion and its `AMotion` settings (shared by every queue entry, as the
/// original's motion object is).
#[derive(Clone, Debug)]
pub struct Motion2 {
    pub kind: MotionKind,
    pub fade_in_ms: f64,
    pub fade_out_ms: f64,
    pub weight: f64,
    /// `_$E`: loop (duration −1).
    pub looping: bool,
    pub loop_fade_in: bool,
}

/// `G._$LS`: the core's decimal reader (digits accumulated in doubles).
fn number(b: &[u8], mut at: usize) -> (f64, usize) {
    let mut neg = false;
    if b.get(at) == Some(&b'-') {
        neg = true;
        at += 1;
    }
    let mut v = 0f64;
    let mut fraction = false;
    while at < b.len() {
        match b[at] {
            c @ b'0'..=b'9' => v = v * 10. + f64::from(c - b'0'),
            b'.' => {
                fraction = true;
                at += 1;
                break;
            }
            _ => break,
        }
        at += 1;
    }
    if fraction {
        let mut scale = 0.1;
        while at < b.len() {
            match b[at] {
                c @ b'0'..=b'9' => v += scale * f64::from(c - b'0'),
                _ => break,
            }
            scale *= 0.1;
            at += 1;
        }
    }
    (if neg { -v } else { v }, at)
}

impl Motion2 {
    /// `Live2DMotion.loadMotion`.
    pub fn mtn(b: &[u8]) -> Result<Self> {
        let mut tracks = Vec::new();
        let (mut fps, mut frames) = (30f64, 0usize);
        let mut i = 0;
        let n = b.len();
        let line_end = |mut i: usize| {
            while i < n && b[i] != b'\n' && b[i] != b'\r' {
                i += 1;
            }
            i
        };
        while i < n {
            let c = b[i];
            if c == b'\n' || c == b'\r' {
                i += 1;
                continue;
            }
            if c == b'#' {
                i = line_end(i);
                continue;
            }
            let numbers = |mut j: usize, out: &mut Vec<f32>| -> usize {
                while j < n && b[j] != b'\r' && b[j] != b'\n' {
                    if matches!(b[j], b',' | b' ' | b'\t') {
                        j += 1;
                        continue;
                    }
                    let (v, end) = number(b, j);
                    if end <= j {
                        // The core reads 0 here without advancing and never
                        // returns; the line ends instead.
                        log::warn!("mtn: unreadable value character {:?}", b[j] as char);
                        return line_end(j);
                    }
                    out.push(v as f32);
                    j = end;
                }
                j
            };
            if c == b'$' {
                // As the core reads `$name=values`: after each number the
                // next character is skipped, so a newline right after a
                // number is skipped too and the following lines are read as
                // more values, up to a newline met on its own (an empty
                // line); fps only takes 5 < v < 121.
                let start = i;
                let eq = (i..line_end(i)).find(|&k| b[k] == b'=');
                if let Some(eq) = eq {
                    let is_fps = eq == start + 4 && &b[start + 1..start + 4] == b"fps";
                    let mut j = eq + 1;
                    while j < n {
                        if b[j] == b'\r' || b[j] == b'\n' {
                            break;
                        }
                        if matches!(b[j], b',' | b' ' | b'\t') {
                            j += 1;
                            continue;
                        }
                        let (v, end) = number(b, j);
                        if is_fps && 5. < v && v < 121. {
                            fps = v;
                        }
                        j = end + 1;
                    }
                    i = j;
                }
                i = line_end(i);
                continue;
            }
            if c.is_ascii_alphabetic() || c == b'_' {
                let start = i;
                let end = line_end(i);
                if let Some(eq) = (i..end).find(|&k| b[k] == b'=') {
                    let name = String::from_utf8_lossy(&b[start..eq]).into_owned();
                    let (id, track) = if let Some(rest) = name.strip_prefix("LAYOUT:") {
                        (rest.to_owned(), Track::Layout)
                    } else if name.starts_with("VISIBLE:") {
                        (name.clone(), Track::Visible)
                    } else {
                        (name.clone(), Track::Param)
                    };
                    let mut v = Vec::new();
                    numbers(eq + 1, &mut v);
                    ensure!(v.len() <= 1 << 22, "mtn track length");
                    frames = frames.max(v.len());
                    tracks.push((id, track, v));
                }
                i = end;
                continue;
            }
            i += 1;
        }
        Ok(Self { kind: MotionKind::Mtn { tracks, fps, frames }, fade_in_ms: 1000., fade_out_ms: 1000., weight: 1., looping: false, loop_fade_in: true })
    }

    /// `L2DExpressionMotion.loadJson`.
    pub fn expression(json: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json)).context("Live2D 2 expression json")?;
        let int = |k: &str| v.get(k).and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse::<f64>().ok()))).map(f64::trunc);
        let fade = |k: &str| int(k).filter(|x| *x > 0.).unwrap_or(1000.);
        let num = |x: Option<&Value>| x.and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok())));
        let mut params = Vec::new();
        for p in v.get("params").and_then(Value::as_array).into_iter().flatten() {
            let id = p.get("id").map(|x| x.as_str().map(str::to_owned).unwrap_or_else(|| x.to_string())).unwrap_or_default();
            let mut value = num(p.get("val")).unwrap_or(f64::NAN);
            let calc = p.get("calc").and_then(Value::as_str).unwrap_or("add");
            let kind = match calc {
                "mult" => 2,
                "set" => 0,
                _ => 1,
            };
            if kind == 1 {
                value -= num(p.get("def")).unwrap_or(0.);
            } else if kind == 2 {
                let mut d = num(p.get("def")).unwrap_or(1.);
                if d == 0. {
                    d = 1.;
                }
                value /= d;
            }
            params.push((id, kind, value));
        }
        Ok(Self { kind: MotionKind::Expression(params), fade_in_ms: fade("fade_in"), fade_out_ms: fade("fade_out"), weight: 1., looping: false, loop_fade_in: true })
    }

    /// `getDurationMSec`.
    fn duration_ms(&self) -> f64 {
        match &self.kind {
            MotionKind::Mtn { fps, frames, .. } if !self.looping => f64::from(js_i32(1000. * *frames as f64 / fps)),
            _ => -1.,
        }
    }
}

fn js_i32(v: f64) -> i32 {
    if v.is_finite() { (v.trunc() as i64) as i32 } else { 0 }
}

/// `MotionQueueEnt`.
#[derive(Clone, Debug)]
pub struct Entry2 {
    pub motion: u32,
    pub finished: bool,
    start: f64,
    fade_in_start: f64,
    end: f64,
}

/// `MotionQueueManager` over motions held by the caller (by handle).
#[derive(Clone, Debug, Default)]
pub struct Queue2 {
    pub entries: Vec<Entry2>,
}

impl Queue2 {
    /// `startMotion`: every entry fades out over its motion's fade-out.
    pub fn start(&mut self, motion: u32, now: f64, lookup: &dyn Fn(u32) -> Option<f64>) {
        for e in &mut self.entries {
            let fade = lookup(e.motion).unwrap_or(0.);
            let end = now + fade;
            if e.end < 0. || end < e.end {
                e.end = end;
            }
        }
        self.entries.push(Entry2 { motion, finished: false, start: -1., fade_in_start: -1., end: -1. });
    }
    pub fn stop_all(&mut self) {
        self.entries.clear();
    }
    pub fn finished(&self) -> bool {
        self.entries.iter().all(|e| e.finished)
    }
    /// `updateParam`: each entry in order; finished ones are removed.
    pub fn update(&mut self, model: &mut Model2, now: f64, motions: &dyn Fn(u32) -> Option<Motion2>) -> bool {
        let mut updated = false;
        self.entries.retain_mut(|e| {
            let Some(m) = motions(e.motion) else { return false };
            update_entry(&m, e, model, now);
            updated = true;
            !e.finished
        });
        updated
    }
}

/// `AMotion.updateParam` and the subclass `updateParamExe`.
fn update_entry(m: &Motion2, e: &mut Entry2, model: &mut Model2, now: f64) {
    if e.finished {
        return;
    }
    if e.start < 0. {
        e.start = now;
        e.fade_in_start = now;
        let d = m.duration_ms();
        if e.end < 0. {
            e.end = if d <= 0. { -1. } else { e.start + d };
        }
    }
    let fin = if m.fade_in_ms == 0. { 1. } else { ease((now - e.fade_in_start) / m.fade_in_ms) };
    let fout = if m.fade_out_ms == 0. || e.end < 0. { 1. } else { ease((e.end - now) / m.fade_out_ms) };
    let w = m.weight * fin * fout;
    match &m.kind {
        MotionKind::Mtn { tracks, fps, frames } => {
            let t = (now - e.start) * fps / 1000.;
            let k = js_i32(t);
            let frac = t - f64::from(k);
            let ku = k.max(0) as usize;
            for (id, track, v) in tracks {
                let len = v.len();
                if len == 0 {
                    continue;
                }
                let at = |i: usize| f64::from(v[if i >= len { len - 1 } else { i }]);
                match track {
                    Track::Visible => set_param(model, id, at(ku), 1.),
                    Track::Layout => {}
                    Track::Param => {
                        let i = model.param_index(id);
                        let moc_range = 0.4 * (f64::from(model_max(model, i)) - f64::from(model_min(model, i)));
                        let cur = model.param(i);
                        let (a, b) = (at(ku), at(ku + 1));
                        let v = if (a < b && b - a > moc_range) || (a > b && a - b > moc_range) { a } else { a + (b - a) * frac };
                        set_param(model, id, cur + (v - cur) * w, 1.);
                    }
                }
            }
            if ku >= *frames {
                if m.looping {
                    e.start = now;
                    if m.loop_fade_in {
                        e.fade_in_start = now;
                    }
                } else {
                    e.finished = true;
                }
            }
        }
        MotionKind::Expression(params) => {
            for (id, kind, value) in params.iter().rev() {
                match kind {
                    1 => add_param(model, id, *value, w),
                    2 => mult_param(model, id, *value, w),
                    _ => set_param(model, id, *value, w),
                }
            }
        }
    }
    if e.end > 0. && e.end < now {
        e.finished = true;
    }
}

fn model_max(m: &Model2, i: usize) -> f32 {
    m.param_range(i).1
}
fn model_min(m: &Model2, i: usize) -> f32 {
    m.param_range(i).0
}

/// `L2DEyeBlink` on the millisecond clock (`PARAM_EYE_L_OPEN`/`_R_OPEN`).
#[derive(Clone, Debug)]
pub struct EyeBlink2 {
    state: u8,
    next: f64,
    state_start: f64,
    pub interval_ms: f64,
    pub closing_ms: f64,
    pub closed_ms: f64,
    pub opening_ms: f64,
    rng: u64,
}
impl EyeBlink2 {
    pub fn new(seed: u64) -> Self {
        Self { state: 0, next: 0., state_start: 0., interval_ms: 4000., closing_ms: 100., closed_ms: 50., opening_ms: 150., rng: seed | 1 }
    }
    fn random(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn update(&mut self, model: &mut Model2, now: f64) {
        let value = match self.state {
            2 => {
                let mut t = (now - self.state_start) / self.closing_ms;
                if t >= 1. {
                    t = 1.;
                    self.state = 3;
                    self.state_start = now;
                }
                1. - t
            }
            3 => {
                if (now - self.state_start) / self.closed_ms >= 1. {
                    self.state = 4;
                    self.state_start = now;
                }
                0.
            }
            4 => {
                let mut t = (now - self.state_start) / self.opening_ms;
                if t >= 1. {
                    t = 1.;
                    self.state = 1;
                    let r = self.random();
                    self.next = now + r * (2. * self.interval_ms - 1.);
                }
                t
            }
            1 => {
                if self.next < now {
                    self.state = 2;
                    self.state_start = now;
                }
                1.
            }
            _ => {
                self.state = 1;
                let r = self.random();
                self.next = now + r * (2. * self.interval_ms - 1.);
                1.
            }
        };
        set_param(model, "PARAM_EYE_L_OPEN", value, 1.);
        set_param(model, "PARAM_EYE_R_OPEN", value, 1.);
    }
}

/// `L2DPartsParam`.
#[derive(Clone, Debug)]
pub struct PartsParam {
    pub id: String,
    pub param_index: i64,
    pub parts_index: i64,
    pub links: Vec<PartsParam>,
}
impl PartsParam {
    fn init(&mut self, m: &mut Model2) {
        self.param_index = m.param_index(&format!("VISIBLE:{}", self.id)) as i64;
        self.parts_index = part_index(m, &self.id).map_or(-1, |i| i as i64);
        m.set_param(self.param_index as usize, 1.);
    }
}

/// `L2DPose` (`parts_visible` groups).
#[derive(Clone, Debug, Default)]
pub struct Pose2 {
    pub groups: Vec<Vec<PartsParam>>,
    pub initialized: bool,
    last_time: f64,
}
impl Pose2 {
    pub fn parse(json: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json)).context("Live2D 2 pose json")?;
        let param = |id: &Value| PartsParam { id: id.as_str().unwrap_or("").to_owned(), param_index: -1, parts_index: -1, links: Vec::new() };
        let groups = v
            .get("parts_visible")
            .and_then(Value::as_array)
            .context("pose parts_visible")?
            .iter()
            .map(|g| {
                g.get("group")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .map(|p| {
                                let mut pp = param(p.get("id").unwrap_or(&Value::Null));
                                pp.links = p.get("link").and_then(Value::as_array).map(|l| l.iter().map(param).collect()).unwrap_or_default();
                                pp
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .collect();
        Ok(Self { groups, initialized: false, last_time: 0. })
    }
    /// `initParam`.
    pub fn init(&mut self, m: &mut Model2) {
        for group in &mut self.groups {
            for p in group.iter_mut() {
                p.init(m);
                if p.parts_index < 0 {
                    continue;
                }
                let on = m.param(p.param_index as usize) != 0.;
                m.part_opacity[p.parts_index as usize] = if on { 1. } else { 0. };
                m.set_param(p.param_index as usize, if on { 1. } else { 0. });
                for l in &mut p.links {
                    l.init(m);
                }
            }
        }
        self.initialized = true;
    }
    /// `updateParam` at the millisecond clock `now`.
    pub fn update(&mut self, m: &mut Model2, now: f64) {
        if !self.initialized {
            self.init(m);
        }
        let mut dt = if self.last_time == 0. { 0. } else { (now - self.last_time) / 1000. };
        self.last_time = now;
        if dt < 0. {
            dt = 0.;
        }
        for group in &self.groups {
            let mut visible = None;
            let mut opacity = 1.;
            for (i, p) in group.iter().enumerate() {
                if p.parts_index < 0 {
                    continue;
                }
                if m.param(p.param_index as usize) != 0. {
                    if visible.is_some() {
                        break;
                    }
                    visible = Some(i);
                    opacity = (m.part_opacity[p.parts_index as usize] + dt / 0.5).min(1.);
                }
            }
            let visible = visible.unwrap_or_else(|| {
                opacity = 1.;
                0
            });
            let (phi, max_back) = (0.5, 0.15);
            for (i, p) in group.iter().enumerate() {
                if p.parts_index < 0 {
                    continue;
                }
                let k = p.parts_index as usize;
                if i == visible {
                    m.part_opacity[k] = opacity;
                    continue;
                }
                let mut o = m.part_opacity[k];
                let mut a1 = if opacity < phi { opacity * (phi - 1.) / phi + 1. } else { (1. - opacity) * phi / (1. - phi) };
                if (1. - a1) * (1. - opacity) > max_back {
                    a1 = 1. - max_back / (1. - opacity);
                }
                if o > a1 {
                    o = a1;
                }
                m.part_opacity[k] = o;
            }
            for p in group {
                if p.parts_index < 0 {
                    continue;
                }
                let o = m.part_opacity[p.parts_index as usize];
                for l in &p.links {
                    if l.parts_index >= 0 {
                        m.part_opacity[l.parts_index as usize] = o;
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Point {
    mass: f64,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    ax: f64,
    ay: f64,
    fx: f64,
    fy: f64,
    last_x: f64,
    last_y: f64,
    last_vx: f64,
    last_vy: f64,
}
impl Point {
    fn remember(&mut self) {
        (self.last_x, self.last_y, self.last_vx, self.last_vy) = (self.x, self.y, self.vx, self.vy);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Src {
    X,
    Y,
    Angle,
}

/// `PhysicsHair`: a two-point pendulum.
#[derive(Clone, Debug)]
struct Hair {
    p1: Point,
    p2: Point,
    length: f64,
    angle_g: f64,
    resist: f64,
    angle: f64,
    last_angle: f64,
    angle_v: f64,
    init_time: f64,
    last_time: f64,
    srcs: Vec<(Src, String, f64, f64)>,
    targets: Vec<(bool, String, f64, f64)>,
}
impl Hair {
    fn new(length: f64, resist: f64, mass: f64) -> Self {
        let mut h = Self {
            p1: Point { mass: 1., ..Default::default() },
            p2: Point { mass: 1., ..Default::default() },
            length: 0.,
            angle_g: 0.,
            resist: 0.,
            angle: 0.,
            last_angle: 0.,
            angle_v: 0.,
            init_time: 0.,
            last_time: 0.,
            srcs: Vec::new(),
            targets: Vec::new(),
        };
        // The constructor's setup(0.3, 0.5, 0.1), then the file's values.
        for (l, r, m) in [(0.3, 0.5, 0.1), (length, resist, mass)] {
            h.last_angle = h.direction();
            h.p2.remember();
            h.length = l;
            h.resist = r;
            h.p1.mass = m;
            h.p2.mass = m;
            h.p2.y = l;
            h.last_angle = h.direction();
            h.p2.remember();
        }
        h
    }
    fn direction(&self) -> f64 {
        -180. * (self.p1.x - self.p2.x).atan2(-(self.p1.y - self.p2.y)) / std::f64::consts::PI
    }
    fn update(&mut self, m: &mut Model2, time: f64) {
        if self.init_time == 0. {
            self.init_time = time;
            self.last_time = time;
            self.length = ((self.p1.x - self.p2.x) * (self.p1.x - self.p2.x) + (self.p1.y - self.p2.y) * (self.p1.y - self.p2.y)).sqrt();
            return;
        }
        let dt = (time - self.last_time) / 1000.;
        if dt != 0. {
            for (src, id, scale, weight) in self.srcs.iter().rev() {
                let i = m.param_index(id);
                let v = scale * m.param(i);
                match src {
                    Src::X => self.p1.x += (v - self.p1.x) * weight,
                    Src::Y => self.p1.y += (v - self.p1.y) * weight,
                    Src::Angle => self.angle_g += (v - self.angle_g) * weight,
                }
            }
            self.simulate(dt);
            self.angle = self.direction();
            self.angle_v = (self.angle - self.last_angle) / dt;
            self.last_angle = self.angle;
        }
        for (velocity, id, scale, weight) in self.targets.iter().rev() {
            let v = if *velocity { self.angle_v } else { self.angle };
            set_param(m, id, scale * v, *weight);
        }
        self.last_time = time;
    }
    /// `_$oo`.
    fn simulate(&mut self, dt: f64) {
        let dt = if dt < 0.033 { 0.033 } else { dt };
        let inv = 1. / dt;
        let p1 = &mut self.p1;
        p1.vx = (p1.x - p1.last_x) * inv;
        p1.vy = (p1.y - p1.last_y) * inv;
        p1.ax = (p1.vx - p1.last_vx) * inv;
        p1.ay = (p1.vy - p1.last_vy) * inv;
        p1.fx = p1.ax * p1.mass;
        p1.fy = p1.ay * p1.mass;
        p1.remember();
        let a = -(self.p1.y - self.p2.y).atan2(self.p1.x - self.p2.x);
        let (cos, sin) = (a.cos(), a.sin());
        let g = 9.8 * self.p2.mass;
        let ga = self.angle_g * (std::f64::consts::PI / 180.);
        let f = g * (a - ga).cos();
        let (fl, fv) = (f * sin, f * cos);
        let ak = -self.p1.fx * sin * sin;
        let at = -self.p1.fy * sin * cos;
        let aj = -self.p2.vx * self.resist;
        let as_ = -self.p2.vy * self.resist;
        let p2 = &mut self.p2;
        p2.fx = fl + ak + aj;
        p2.fy = fv + at + as_;
        p2.ax = p2.fx / p2.mass;
        p2.ay = p2.fy / p2.mass;
        p2.vx += p2.ax * dt;
        p2.vy += p2.ay * dt;
        p2.x += p2.vx * dt;
        p2.y += p2.vy * dt;
        let d = ((self.p1.x - self.p2.x) * (self.p1.x - self.p2.x) + (self.p1.y - self.p2.y) * (self.p1.y - self.p2.y)).sqrt();
        let p2 = &mut self.p2;
        p2.x = self.p1.x + self.length * (p2.x - self.p1.x) / d;
        p2.y = self.p1.y + self.length * (p2.y - self.p1.y) / d;
        p2.vx = (p2.x - p2.last_x) * inv;
        p2.vy = (p2.y - p2.last_y) * inv;
        p2.remember();
    }
}

/// `L2DPhysics` (`physics_hair`), timed from its creation.
#[derive(Clone, Debug)]
pub struct Physics2 {
    hairs: Vec<Hair>,
    start: f64,
}
impl Physics2 {
    pub fn parse(json: &[u8], now: f64) -> Result<Self> {
        let v: Value = serde_json::from_slice(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json)).context("Live2D 2 physics json")?;
        let num = |x: Option<&Value>| x.and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))).unwrap_or(f64::NAN);
        let mut hairs = Vec::new();
        for p in v.get("physics_hair").and_then(Value::as_array).context("physics_hair")? {
            let s = p.get("setup");
            let mut h = Hair::new(num(s.and_then(|s| s.get("length"))), num(s.and_then(|s| s.get("regist"))), num(s.and_then(|s| s.get("mass"))));
            for src in p.get("src").and_then(Value::as_array).into_iter().flatten() {
                let kind = match src.get("ptype").and_then(Value::as_str) {
                    Some("y") => Src::Y,
                    Some("angle") => Src::Angle,
                    Some("x") => Src::X,
                    t => {
                        log::warn!("Live2D 2 physics: invalid source type {t:?}");
                        Src::X
                    }
                };
                h.srcs.push((kind, src.get("id").and_then(Value::as_str).unwrap_or("").to_owned(), num(src.get("scale")), num(src.get("weight"))));
            }
            for t in p.get("targets").and_then(Value::as_array).into_iter().flatten() {
                let velocity = match t.get("ptype").and_then(Value::as_str) {
                    Some("angle_v") => true,
                    Some("angle") => false,
                    k => {
                        log::warn!("Live2D 2 physics: invalid target type {k:?}");
                        false
                    }
                };
                h.targets.push((velocity, t.get("id").and_then(Value::as_str).unwrap_or("").to_owned(), num(t.get("scale")), num(t.get("weight"))));
            }
            hairs.push(h);
        }
        Ok(Self { hairs, start: now })
    }
    pub fn update(&mut self, m: &mut Model2, now: f64) {
        let t = now - self.start;
        for h in &mut self.hairs {
            h.update(m, t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mtn_reader_keeps_the_core_number_and_fps_rules() {
        assert_eq!(number(b"-12.50,", 0), (-12.5, 6));
        assert_eq!(number(b"3.", 0).0, 3.);
        // The lines after `$fps=` up to an empty line are read as more fps
        // values (the core skips the newline after a number); 90 there
        // becomes the fps.
        let m = Motion2::mtn(b"# x\n$fps=30\nPARAM_A=90,1\n\nPARAM_B=0,0.5,1\n").unwrap();
        let MotionKind::Mtn { tracks, fps, frames } = m.kind else { panic!() };
        assert_eq!(fps, 90.);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].0, "PARAM_B");
        assert_eq!(frames, 3);
        let v = Motion2::mtn(b"$fps=24\n\nVISIBLE:PARTS_01=1\nLAYOUT:X=0\n").unwrap();
        let MotionKind::Mtn { tracks, fps, .. } = v.kind else { panic!() };
        assert_eq!(fps, 24.);
        assert_eq!((tracks[0].1, tracks[1].1), (Track::Visible, Track::Layout));
    }
    #[test]
    fn expressions_rebase_add_and_mult_values() {
        let e = Motion2::expression(br#"{"fade_in":"500","params":[{"id":"A","val":0.8,"def":0.5},{"id":"B","calc":"mult","val":2,"def":0},{"id":"C","calc":"set","val":3}]}"#).unwrap();
        assert_eq!((e.fade_in_ms, e.fade_out_ms), (500., 1000.));
        let MotionKind::Expression(p) = e.kind else { panic!() };
        assert!((p[0].2 - 0.3).abs() < 1e-12 && p[0].1 == 1);
        assert_eq!((p[1].1, p[1].2), (2, 2.));
        assert_eq!((p[2].1, p[2].2), (0, 3.));
    }
}
