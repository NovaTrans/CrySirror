// SPDX-License-Identifier: MPL-2.0
//! A Cubism 4 model as a [`PuppetSource`]: parameters are the model's,
//! motions are its motion3 files (`<group>_<index>`) and expressions
//! (`expression:<name>`); `advance` runs [`UserModel::update`] with the
//! source's parameter overrides (tweened over their duration and held until
//! released) applied before physics.
use crate::frame;
use crate::motion::Kind;
use crate::user_model::UserModel;
use anyhow::{Context, Result, bail, ensure};
use crysirror_puppet::{MotionInfo, ParameterInfo, PlayOptions, PuppetFrame, PuppetSource};
use std::collections::BTreeMap;
use std::sync::Arc;

struct Override {
    from: f64,
    to: f64,
    elapsed_ms: f32,
    duration_ms: f32,
}

pub struct Live2dPuppet {
    pub user: UserModel,
    overrides: BTreeMap<String, Override>,
}

impl Live2dPuppet {
    pub fn new(mut user: UserModel) -> Self {
        user.model.update();
        Self { user, overrides: BTreeMap::new() }
    }
}

impl PuppetSource for Live2dPuppet {
    fn size(&self) -> [f32; 2] {
        self.user.model.core.moc().canvas.size
    }
    fn parameters(&self) -> Vec<ParameterInfo> {
        let moc = self.user.model.core.moc().clone();
        let p = &moc.parameters;
        (0..p.ids.len())
            .map(|i| {
                let begin = p.binding_begin[i].max(0) as usize;
                let mut keys: Vec<f32> = (begin..begin + p.binding_count[i].max(0) as usize)
                    .flat_map(|b| {
                        let k = moc.parameter_binding_keys_begin[b] as usize;
                        moc.keys[k..k + moc.parameter_binding_keys_count[b] as usize].to_vec()
                    })
                    .collect();
                keys.sort_by(f32::total_cmp);
                keys.dedup();
                ParameterInfo { id: p.ids[i].clone(), min: p.min[i], max: p.max[i], default: p.default[i], keys }
            })
            .collect()
    }
    fn motions(&self) -> Vec<MotionInfo> {
        let mut out: Vec<MotionInfo> = self
            .user
            .motion_order
            .iter()
            .map(|id| {
                let m = &self.user.motions[id];
                let (duration, looping) = match &m.kind {
                    Kind::Curves(c) => (Some((c.duration * 1000.) as f32), c.is_loop),
                    Kind::Expression(_) => (None, false),
                };
                MotionInfo { id: id.clone(), duration_ms: duration, looping }
            })
            .collect();
        out.extend(self.user.expressions.keys().map(|k| MotionInfo { id: format!("expression:{k}"), duration_ms: None, looping: false }));
        out
    }
    fn parameter_value(&self, id: &str) -> Option<f32> {
        self.user.model.parameter_index(id).map(|i| self.user.model.core.parameters[i])
    }
    fn set_parameter(&mut self, id: &str, value: f32, duration_ms: f32) -> Result<()> {
        let index = self.user.model.parameter_index(id).with_context(|| format!("Live2D parameter {id} not in the model"))?;
        ensure!(value.is_finite() && duration_ms.is_finite() && duration_ms >= 0., "Live2D parameter value");
        let from = self.user.model.get(index);
        self.overrides.insert(id.to_owned(), Override { from, to: f64::from(value), elapsed_ms: 0., duration_ms });
        Ok(())
    }
    fn release_parameter(&mut self, id: &str) -> Result<()> {
        self.overrides.remove(id).with_context(|| format!("Live2D parameter {id} is not set"))?;
        Ok(())
    }
    fn play(&mut self, motion: &str, options: PlayOptions) -> Result<()> {
        if let Some(name) = motion.strip_prefix("expression:") {
            let e = self.user.expressions.get(name).with_context(|| format!("Live2D expression {name} not in the model"))?.clone();
            self.user.expression_manager.start_priority(e, 3);
            return Ok(());
        }
        let m = self.user.motions.get(motion).with_context(|| format!("Live2D motion {motion} not in the model"))?;
        let mut m = (**m).clone();
        m.weight = f64::from(options.weight);
        if let (Some(looping), Kind::Curves(c)) = (options.looping, &mut m.kind) {
            c.is_loop = looping;
        }
        self.user.motion_manager.start_priority(Arc::new(m), 2);
        Ok(())
    }
    fn stop(&mut self, motion: &str) -> Result<()> {
        if motion.is_empty() {
            self.user.motion_manager.stop_all();
            self.user.expression_manager.stop_all();
            return Ok(());
        }
        bail!("Live2D motions stop only together (the framework queue has no per-motion stop)")
    }
    fn advance(&mut self, dt_ms: f32) -> Result<()> {
        ensure!(dt_ms.is_finite() && dt_ms >= 0., "Live2D time step");
        let overrides = &mut self.overrides;
        self.user.update_with(f64::from(dt_ms) / 1000., |model| {
            for (id, o) in overrides.iter_mut() {
                o.elapsed_ms = (o.elapsed_ms + dt_ms).min(o.duration_ms);
                let t = if o.duration_ms > 0. { f64::from(o.elapsed_ms / o.duration_ms) } else { 1. };
                model.set_id(id, o.from + (o.to - o.from) * t, 1.);
            }
        });
        Ok(())
    }
    fn frame(&self) -> Result<PuppetFrame> {
        Ok(frame::frame(&self.user.model.core, &self.user.textures))
    }
    fn texture_names(&self) -> Vec<String> {
        self.user.textures.clone()
    }
}
