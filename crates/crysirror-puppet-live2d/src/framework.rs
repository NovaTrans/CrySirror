// SPDX-License-Identifier: MPL-2.0
//! The model as the Cubism 4 framework drives it (`CubismModel` of the
//! Cubism Web Framework build Visual Novel Maker ships in
//! `data/lib/live2dframework.js`): every parameter write is clamped to the
//! parameter's range (repeating parameters too) and, with a weight below 1,
//! blended with the current value; writes to ids the model lacks are kept
//! aside; parameters can be saved and restored. The framework computes in
//! doubles; values are stored as f32, as in the core's parameter array.
use crate::cubism4::Model;
use std::collections::HashMap;

pub struct FrameworkModel {
    pub core: Model,
    missing_parameters: HashMap<String, f64>,
    missing_parts: HashMap<String, f64>,
    saved: Vec<f32>,
    index: HashMap<String, usize>,
    part_index: HashMap<String, usize>,
}

impl FrameworkModel {
    pub fn new(core: Model) -> Self {
        let moc = core.moc().clone();
        let index = moc.parameters.ids.iter().enumerate().map(|(i, id)| (id.clone(), i)).collect();
        let part_index = moc.parts.ids.iter().enumerate().map(|(i, id)| (id.clone(), i)).collect();
        Self { core, missing_parameters: HashMap::new(), missing_parts: HashMap::new(), saved: Vec::new(), index, part_index }
    }
    pub fn parameter_index(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }
    pub fn part_index(&self, id: &str) -> Option<usize> {
        self.part_index.get(id).copied()
    }
    pub fn parameter_count(&self) -> usize {
        self.core.parameters.len()
    }
    pub fn get(&self, index: usize) -> f64 {
        f64::from(self.core.parameters[index])
    }
    pub fn get_id(&self, id: &str) -> f64 {
        match self.parameter_index(id) {
            Some(i) => self.get(i),
            None => self.missing_parameters.get(id).copied().unwrap_or(0.),
        }
    }
    pub fn set(&mut self, index: usize, value: f64, weight: f64) {
        let p = &self.core.moc().parameters;
        let (min, max) = (f64::from(p.min[index]), f64::from(p.max[index]));
        let mut value = value;
        if max < value {
            value = max;
        }
        if min > value {
            value = min;
        }
        let stored = if weight == 1. { value } else { self.get(index) * (1. - weight) + value * weight };
        self.core.parameters[index] = stored as f32;
    }
    pub fn set_id(&mut self, id: &str, value: f64, weight: f64) {
        match self.parameter_index(id) {
            Some(i) => self.set(i, value, weight),
            None => {
                let current = self.missing_parameters.get(id).copied().unwrap_or(0.);
                self.missing_parameters.insert(id.to_owned(), if weight == 1. { value } else { current * (1. - weight) + value * weight });
            }
        }
    }
    pub fn add_id(&mut self, id: &str, value: f64, weight: f64) {
        let v = self.get_id(id) + value * weight;
        self.set_id(id, v, 1.);
    }
    pub fn multiply_id(&mut self, id: &str, value: f64, weight: f64) {
        let v = self.get_id(id) * (1. + (value - 1.) * weight);
        self.set_id(id, v, 1.);
    }
    pub fn part_opacity(&self, index: usize) -> f64 {
        f64::from(self.core.part_opacities[index])
    }
    pub fn part_opacity_id(&self, id: &str) -> f64 {
        match self.part_index(id) {
            Some(i) => self.part_opacity(i),
            None => self.missing_parts.get(id).copied().unwrap_or(0.),
        }
    }
    pub fn set_part_opacity(&mut self, index: usize, opacity: f64) {
        self.core.part_opacities[index] = opacity as f32;
    }
    pub fn set_part_opacity_id(&mut self, id: &str, opacity: f64) {
        match self.part_index(id) {
            Some(i) => self.set_part_opacity(i, opacity),
            None => {
                self.missing_parts.insert(id.to_owned(), opacity);
            }
        }
    }
    pub fn save_parameters(&mut self) {
        self.saved = self.core.parameters.clone();
    }
    pub fn load_parameters(&mut self) {
        let n = self.saved.len().min(self.core.parameters.len());
        self.core.parameters[..n].copy_from_slice(&self.saved[..n]);
    }
    pub fn update(&mut self) {
        self.core.update();
    }
}

/// `CubismMath.getEasingSine`.
pub fn easing_sine(v: f64) -> f64 {
    if v < 0. {
        0.
    } else if v > 1. {
        1.
    } else {
        0.5 - 0.5 * (v * std::f64::consts::PI).cos()
    }
}
