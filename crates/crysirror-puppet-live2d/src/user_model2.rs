// SPDX-License-Identifier: MPL-2.0
//! A Cubism 2 model as its `model.json` describes it (Visual Novel Maker's
//! `settings.json` is the same document): the moc, textures, motion groups
//! (with fade times), expressions, physics, pose, initial parameters and
//! part visibility; and a [`PuppetSource`] over it, updated in the order of
//! the 2.x sample app (motions on the saved parameters, eye blink when no
//! motion updated, expressions, breath, physics, pose).
use crate::cubism2::Model2;
use crate::frame;
use crate::framework2::{EyeBlink2, Motion2, MotionKind, Physics2, Pose2, Queue2, add_param, part_index, set_param};
use crate::moc2::Moc2;
use anyhow::{Context, Result, bail, ensure};
use crysirror_puppet::{MotionInfo, ParameterInfo, PlayOptions, PuppetFrame, PuppetSource};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The clock starts away from 0, which the original treats as "unset".
const EPOCH_MS: f64 = 1_000_000.;

pub struct UserModel2 {
    pub model: Model2,
    pub textures: Vec<String>,
    /// Motions by `<group>_<index>`, then expressions by `expression:<name>`.
    pub motions: BTreeMap<String, Motion2>,
    pub motion_order: Vec<String>,
    pub queue: Queue2,
    pub expression_queue: Queue2,
    pub physics: Option<Physics2>,
    pub pose: Option<Pose2>,
    pub eye_blink: EyeBlink2,
    pub now_ms: f64,
    handles: Vec<String>,
}

fn s(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

impl UserModel2 {
    pub fn load(settings: &[u8], read: &mut dyn FnMut(&str) -> Result<Vec<u8>>) -> Result<Self> {
        let root: Value = serde_json::from_slice(settings.strip_prefix(b"\xef\xbb\xbf").unwrap_or(settings)).context("Live2D 2 model.json")?;
        let mut model = Model2::new(Arc::new(Moc2::parse(&read(s(root.get("model")).context("model.json model")?)?)?));
        let textures: Vec<String> = root.get("textures").and_then(Value::as_array).map(|t| t.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        ensure!(textures.len() <= 64, "model.json texture count");
        let mut motions = BTreeMap::new();
        let mut motion_order = Vec::new();
        if let Some(groups) = root.get("motions").and_then(Value::as_object) {
            for (name, list) in groups {
                for (i, m) in list.as_array().into_iter().flatten().enumerate() {
                    let Some(file) = s(m.get("file")) else { continue };
                    let mut motion = Motion2::mtn(&read(file)?)?;
                    if let Some(v) = m.get("fade_in").and_then(Value::as_f64) {
                        motion.fade_in_ms = v;
                    }
                    if let Some(v) = m.get("fade_out").and_then(Value::as_f64) {
                        motion.fade_out_ms = v;
                    }
                    let key = format!("{name}_{i}");
                    motion_order.push(key.clone());
                    motions.insert(key, motion);
                }
            }
        }
        for e in root.get("expressions").and_then(Value::as_array).into_iter().flatten() {
            let (Some(name), Some(file)) = (s(e.get("name")), s(e.get("file"))) else { continue };
            motions.insert(format!("expression:{name}"), Motion2::expression(&read(file)?)?);
        }
        let physics = s(root.get("physics")).map(|f| -> Result<Physics2> { Physics2::parse(&read(f)?, EPOCH_MS) }).transpose()?;
        let pose = s(root.get("pose")).map(|f| -> Result<Pose2> { Pose2::parse(&read(f)?) }).transpose()?;
        for p in root.get("init_param").and_then(Value::as_array).into_iter().flatten() {
            if let (Some(id), Some(v)) = (s(p.get("id")), p.get("val").and_then(Value::as_f64)) {
                set_param(&mut model, id, v, 1.);
            }
        }
        for p in root.get("init_parts_visible").and_then(Value::as_array).into_iter().flatten() {
            if let (Some(id), Some(v)) = (s(p.get("id")), p.get("val").and_then(Value::as_f64))
                && let Some(i) = part_index(&model, id)
            {
                model.part_opacity[i] = v;
            }
        }
        let handles = motions.keys().cloned().collect();
        Ok(Self { model, textures, motions, motion_order, queue: Queue2::default(), expression_queue: Queue2::default(), physics, pose, eye_blink: EyeBlink2::new(0x5eed_2222), now_ms: EPOCH_MS, handles })
    }

    fn handle(&self, key: &str) -> Option<u32> {
        self.handles.iter().position(|k| k == key).map(|i| i as u32)
    }

    pub fn update(&mut self, dt_ms: f64, hook: impl FnOnce(&mut Model2)) {
        self.now_ms += dt_ms;
        let now = self.now_ms;
        let (handles, motions) = (&self.handles, &self.motions);
        let lookup = |h: u32| handles.get(h as usize).and_then(|k| motions.get(k)).cloned();
        self.model.load_params();
        let updated = self.queue.update(&mut self.model, now, &lookup);
        self.model.save_params();
        if !updated {
            self.eye_blink.update(&mut self.model, now);
        }
        if !self.expression_queue.finished() {
            self.expression_queue.update(&mut self.model, now, &lookup);
        }
        // The samples' breath: sine sways added at half weight.
        let t = now / 1000. * 2. * std::f64::consts::PI;
        add_param(&mut self.model, "PARAM_ANGLE_X", 15. * (t / 6.5345).sin(), 0.5);
        add_param(&mut self.model, "PARAM_ANGLE_Y", 8. * (t / 3.5345).sin(), 0.5);
        add_param(&mut self.model, "PARAM_ANGLE_Z", 10. * (t / 5.5345).sin(), 0.5);
        add_param(&mut self.model, "PARAM_BODY_ANGLE_X", 4. * (t / 15.5345).sin(), 0.5);
        set_param(&mut self.model, "PARAM_BREATH", 0.5 + 0.5 * (t / 3.2345).sin(), 1.);
        hook(&mut self.model);
        if let Some(p) = &mut self.physics {
            p.update(&mut self.model, now);
        }
        if let Some(p) = &mut self.pose {
            p.update(&mut self.model, now);
        }
        self.model.update();
    }
}

struct Override {
    from: f64,
    to: f64,
    elapsed_ms: f32,
    duration_ms: f32,
}

/// A Cubism 2 model as a [`PuppetSource`].
pub struct Live2dPuppet2 {
    pub user: UserModel2,
    overrides: BTreeMap<String, Override>,
}

impl Live2dPuppet2 {
    pub fn new(mut user: UserModel2) -> Self {
        user.model.update();
        Self { user, overrides: BTreeMap::new() }
    }
}

impl PuppetSource for Live2dPuppet2 {
    fn size(&self) -> [f32; 2] {
        let m = self.user.model.moc();
        [m.canvas_width as f32, m.canvas_height as f32]
    }
    fn parameters(&self) -> Vec<ParameterInfo> {
        self.user
            .model
            .moc()
            .params
            .iter()
            .map(|p| ParameterInfo { id: p.id.clone(), min: p.min, max: p.max, default: p.default, keys: Vec::new() })
            .collect()
    }
    fn motions(&self) -> Vec<MotionInfo> {
        self.user
            .motions
            .iter()
            .map(|(id, m)| {
                let duration = match &m.kind {
                    MotionKind::Mtn { fps, frames, .. } => Some((1000. * *frames as f64 / fps) as f32),
                    MotionKind::Expression(_) => None,
                };
                MotionInfo { id: id.clone(), duration_ms: duration, looping: m.looping }
            })
            .collect()
    }
    fn parameter_value(&self, id: &str) -> Option<f32> {
        self.user.model.find_param(id).map(|i| self.user.model.values[i])
    }
    fn set_parameter(&mut self, id: &str, value: f32, duration_ms: f32) -> Result<()> {
        let i = self.user.model.find_param(id).with_context(|| format!("Live2D parameter {id} not in the model"))?;
        ensure!(value.is_finite() && duration_ms.is_finite() && duration_ms >= 0., "Live2D parameter value");
        let from = self.user.model.param(i);
        self.overrides.insert(id.to_owned(), Override { from, to: f64::from(value), elapsed_ms: 0., duration_ms });
        Ok(())
    }
    fn release_parameter(&mut self, id: &str) -> Result<()> {
        self.overrides.remove(id).with_context(|| format!("Live2D parameter {id} is not set"))?;
        Ok(())
    }
    fn play(&mut self, motion: &str, options: PlayOptions) -> Result<()> {
        let h = self.user.handle(motion).with_context(|| format!("Live2D motion {motion} not in the model"))?;
        let m = self.user.motions.get_mut(motion).context("Live2D motion")?;
        m.weight = f64::from(options.weight);
        if let Some(l) = options.looping {
            m.looping = l;
        }
        let fade = |q: &mut Queue2, motions: &BTreeMap<String, Motion2>, handles: &[String], now: f64| {
            q.start(h, now, &|e| handles.get(e as usize).and_then(|k| motions.get(k)).map(|m| m.fade_out_ms));
        };
        let now = self.user.now_ms;
        let (handles, motions) = (self.user.handles.clone(), &self.user.motions);
        if motion.starts_with("expression:") {
            fade(&mut self.user.expression_queue, motions, &handles, now);
        } else {
            fade(&mut self.user.queue, motions, &handles, now);
        }
        Ok(())
    }
    fn stop(&mut self, motion: &str) -> Result<()> {
        if motion.is_empty() {
            self.user.queue.stop_all();
            self.user.expression_queue.stop_all();
            return Ok(());
        }
        bail!("Live2D motions stop only together (the queue has no per-motion stop)")
    }
    fn advance(&mut self, dt_ms: f32) -> Result<()> {
        ensure!(dt_ms.is_finite() && dt_ms >= 0., "Live2D time step");
        let overrides = &mut self.overrides;
        self.user.update(f64::from(dt_ms), |m| {
            for (id, o) in overrides.iter_mut() {
                o.elapsed_ms = (o.elapsed_ms + dt_ms).min(o.duration_ms);
                let t = if o.duration_ms > 0. { f64::from(o.elapsed_ms / o.duration_ms) } else { 1. };
                set_param(m, id, o.from + (o.to - o.from) * t, 1.);
            }
        });
        Ok(())
    }
    fn frame(&self) -> Result<PuppetFrame> {
        Ok(frame::frame2(&self.user.model, &self.user.textures))
    }
    fn texture_names(&self) -> Vec<String> {
        self.user.textures.clone()
    }
}
