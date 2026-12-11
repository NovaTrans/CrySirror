// SPDX-License-Identifier: MPL-2.0
//! Evaluation of a moc3 model, reversed from `csmUpdateModel` of Cubism
//! Core 4.0.0 (the wasm2js build Visual Novel Maker ships as
//! `data/lib/live2dcubismcore.min.js`), with the 4.02/5.00 keyform colours
//! and blend shapes reversed from Cubism Core 5.1.0 (the wasm2js
//! `live2dcubismcore.min.js` of the Cubism SDK for Web). Arithmetic is f32
//! in the core's operation order; trigonometry uses the host's f32
//! functions (the core links musl's `sinf`/`cosf`/`atan2f`, inferred equal
//! within an ulp).
//!
//! One update:
//! 1. parameter values are clamped to their range (written back) or, for
//!    repeating parameters, wrapped into it;
//! 2. each parameter binding finds its key segment: keys match within
//!    `eps = 0.1^decimal_places`, segments shorter than `1.5·eps` take the
//!    lower key, and a value outside `[first − eps, last + eps]` marks the
//!    binding out of range;
//! 3. each keyform binding blends the 2^n keyform combinations of its
//!    bindings with non-zero fractions (indices with strides of the key
//!    counts, weights `t`/`1−t`); any out-of-range binding invalidates it;
//! 4. parts, deformers and art meshes are valid when enabled, their parent
//!    part and parent deformer are valid and their keyform binding is in
//!    range; valid objects blend their keyforms (draw orders become
//!    integers as `trunc(Σ + 0.001)`; rotation reflections come from the
//!    first combination);
//! 5. part opacities multiply down the part tree; deformers, in order,
//!    move their own geometry through their parent deformer (a rotation
//!    deformer's origin is transformed and its angle turned by the parent's
//!    transformed "up" direction); art meshes multiply their part and
//!    deformer opacities and transform through their deformer;
//! 6. glue pulls paired vertices together; positions are flipped to y-up
//!    unless the canvas reverses y; draw order groups give render orders.
//!
//! 4.02 and later:
//! - warps, rotations and art meshes blend multiply and screen colours
//!   from their keyforms (keyform `k` of an object uses colour
//!   `colour_begin + k`); a deformer's colours combine with its parent's
//!   (multiply × multiply, screen `a + b − a·b`) and an art mesh's with its
//!   deformer's, clamped to 0..=1;
//! - blend shape parameters skip the normal bindings. Each of their
//!   bindings finds its key segment without epsilon (clamped to the end
//!   keys); a blend shape keyform binding then weights the keyforms of the
//!   segment's keys other than the base key (one keyform per key) and its
//!   constraint weight, the minimum of its constraints' piecewise-linear
//!   (key, weight) curves over their parameters;
//! - after the normal keyforms, the weighted keyforms are added: warp and
//!   art mesh positions (4.02); with 5.00 also part, warp, rotation and art
//!   mesh values (opacities clamped to 0..=1, draw orders as
//!   `trunc(clamp(order + Σ + 0.001, 0, 1000))`, rotation angles to
//!   ±3600, scales to 1e-4..=100), glue intensities and colours (each
//!   keyform's own colour index).
use crate::moc3::{self, Moc3};
use anyhow::Result;
use std::sync::Arc;

/// Out-of-range or degenerate state of one parameter binding.
#[derive(Clone, Copy, Debug, Default)]
struct Binding {
    index: i32,
    t: f32,
    out_of_range: bool,
}

/// Key segment of a blend shape parameter binding.
#[derive(Clone, Copy, Debug, Default)]
struct BlendKey {
    index: i32,
    t: f32,
}

/// Weights of one blend shape keyform binding: up to two keyform slots
/// (relative to its keyform begin) and the constraint weight.
#[derive(Clone, Copy, Debug, Default)]
struct ShapeWeight {
    count: u8,
    slot: [i32; 2],
    weight: [f32; 2],
    constraint: f32,
}

/// Blend of one keyform binding: (keyform combination index, weight).
#[derive(Clone, Debug, Default)]
struct Blend {
    combos: Vec<(i32, f32)>,
    invalid: bool,
}

#[derive(Clone, Debug, Default)]
struct WarpState {
    opacity: f32,
    /// Grid points (x, y pairs), in root space after the hierarchy update.
    points: Vec<f32>,
    multiply: [f32; 3],
    screen: [f32; 3],
}

#[derive(Clone, Copy, Debug, Default)]
struct RotationState {
    base_angle: f32,
    opacity: f32,
    scale: f32,
    origin: [f32; 2],
    angle: f32,
    reflect_x: bool,
    reflect_y: bool,
    multiply: [f32; 3],
    screen: [f32; 3],
}

/// One art mesh after an update.
#[derive(Clone, Debug, Default)]
pub struct Drawable {
    /// Valid (enabled, parents valid, keyforms in range).
    pub valid: bool,
    pub opacity: f32,
    pub draw_order: i32,
    pub render_order: i32,
    /// Vertex positions (x, y pairs) in model units, y up (as the core
    /// reports them, unless the canvas reverses y).
    pub positions: Vec<f32>,
    /// 4.02+ colours (multiply 1 and screen 0 before).
    pub multiply_color: [f32; 3],
    pub screen_color: [f32; 3],
    /// Packed blend mode as the core reports it: colour blend in bits 0..8,
    /// alpha blend in bits 8..16 (see [`BlendMode`]).
    pub blend: u32,
}

/// One 5.3 offscreen after an update.
#[derive(Clone, Debug, Default)]
pub struct Offscreen {
    pub opacity: f32,
    pub multiply_color: [f32; 3],
    pub screen_color: [f32; 3],
    /// Its place among drawables and offscreens: drawn before its subtree,
    /// which follows it.
    pub render_order: i32,
}

/// Colour blends of the packed blend mode (`ColorBlendType_*` of Core 6).
pub const COLOR_NORMAL: u32 = 0;
pub const COLOR_ADD_COMPATIBLE: u32 = 1;
pub const COLOR_MULTIPLY_COMPATIBLE: u32 = 2;
pub const COLOR_COLOR: u32 = 17;
/// Alpha blends (`AlphaBlendType_*`).
pub const ALPHA_DISJOINT_OVER: u32 = 4;

/// A packed blend mode split into its colour and alpha blends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlendMode {
    pub color: u32,
    pub alpha: u32,
}
impl BlendMode {
    pub fn unpack(v: u32) -> Self {
        Self { color: v & 0xff, alpha: (v >> 8) & 0xff }
    }
}
impl Drawable {
    pub fn visible(&self) -> bool {
        self.valid && self.opacity != 0.
    }
}

pub struct Model {
    moc: Arc<Moc3>,
    /// Parameter values; `update` clamps non-repeating ones in place.
    pub parameters: Vec<f32>,
    /// Part opacities set by the application (pose); clamped to 0..=1.
    pub part_opacities: Vec<f32>,
    eps: Vec<f32>,
    /// Parameter values as evaluated (clamped, or wrapped when repeating).
    effective: Vec<f32>,
    bindings: Vec<Binding>,
    blends: Vec<Blend>,
    blend_keys: Vec<BlendKey>,
    shape_weights: Vec<ShapeWeight>,
    pub part_valid: Vec<bool>,
    pub part_draw_order: Vec<i32>,
    /// Part opacities multiplied down the part tree (from 5.3, from the
    /// nearest offscreen down).
    pub part_computed_opacity: Vec<f32>,
    deformer_valid: Vec<bool>,
    deformer_opacity: Vec<f32>,
    deformer_scale: Vec<f32>,
    deformer_multiply: Vec<[f32; 3]>,
    deformer_screen: Vec<[f32; 3]>,
    warps: Vec<WarpState>,
    rotations: Vec<RotationState>,
    pub drawables: Vec<Drawable>,
    /// 5.3 offscreens (empty before).
    pub offscreens: Vec<Offscreen>,
    glue_intensity: Vec<f32>,
}

impl Model {
    pub fn new(moc: Arc<Moc3>) -> Result<Self> {
        let p = &moc.parameters;
        let eps = p.decimal_places.iter().map(|&d| 0.1f32.powf(d as f32)).collect();
        let warps = (0..moc.warps.rows.len())
            .map(|i| WarpState { opacity: 1., points: vec![0.; moc.warps.vertex_count[i] as usize * 2], multiply: [1.; 3], screen: [0.; 3] })
            .collect();
        let rotations = moc.rotations.base_angle.iter().map(|&a| RotationState { base_angle: a, scale: 1., opacity: 1., multiply: [1.; 3], ..Default::default() }).collect();
        let drawables = moc.meshes.vertex_count.iter().map(|&n| Drawable { positions: vec![0.; n as usize * 2], multiply_color: [1.; 3], ..Default::default() }).collect();
        let e = &moc.extensions;
        let mut drawables: Vec<Drawable> = drawables;
        for (i, d) in drawables.iter_mut().enumerate() {
            // Before 5.3 the core derives the blend from the constant flags.
            d.blend = if moc.version >= moc3::V5_03 {
                e.offscreens.mesh_blend[i]
            } else {
                let f = moc.meshes.flags[i];
                if f & 1 != 0 { COLOR_ADD_COMPATIBLE } else { u32::from(f & 2) }
            };
        }
        let offscreens = vec![Offscreen { opacity: 1., multiply_color: [1.; 3], ..Default::default() }; e.offscreens.owner.len()];
        Ok(Self {
            parameters: p.default.clone(),
            part_opacities: moc.parts.visible.iter().map(|&v| if v { 1. } else { 0. }).collect(),
            eps,
            effective: p.default.clone(),
            bindings: vec![Binding::default(); moc.parameter_binding_keys_begin.len()],
            blends: vec![Blend::default(); moc.keyform_binding_begin.len()],
            blend_keys: vec![BlendKey::default(); e.blend_keys_begin.len()],
            shape_weights: vec![ShapeWeight::default(); e.blend_parameter_binding.len()],
            part_valid: vec![false; moc.parts.ids.len()],
            part_draw_order: vec![0; moc.parts.ids.len()],
            part_computed_opacity: vec![0.; moc.parts.ids.len()],
            deformer_valid: vec![false; moc.deformers.ids.len()],
            deformer_opacity: vec![1.; moc.deformers.ids.len()],
            deformer_scale: vec![1.; moc.deformers.ids.len()],
            deformer_multiply: vec![[1.; 3]; moc.deformers.ids.len()],
            deformer_screen: vec![[0.; 3]; moc.deformers.ids.len()],
            warps,
            rotations,
            drawables,
            offscreens,
            glue_intensity: vec![0.; moc.glue.ids.len()],
            moc,
        })
    }
    pub fn moc(&self) -> &Arc<Moc3> {
        &self.moc
    }

    pub fn update(&mut self) {
        self.update_parameters();
        self.update_blends();
        self.update_shape_weights();
        self.update_parts();
        self.update_deformer_keyforms();
        self.update_mesh_keyforms();
        self.update_glue_keyforms();
        self.update_offscreen_keyforms();
        self.apply_blend_shapes();
        self.update_part_opacity();
        for i in 0..self.deformer_valid.len() {
            if self.deformer_valid[i] {
                self.update_deformer_hierarchy(i);
            }
        }
        self.transform_meshes();
        self.apply_glue();
        if !self.moc.canvas.reverse_y {
            for d in self.drawables.iter_mut().filter(|d| d.valid) {
                for y in d.positions.iter_mut().skip(1).step_by(2) {
                    *y = -*y;
                }
            }
        }
        self.update_render_orders();
    }

    fn update_parameters(&mut self) {
        let m = &*self.moc;
        let p = &m.parameters;
        for i in 0..p.ids.len() {
            let (min, max) = (p.min[i], p.max[i]);
            let v = self.parameters[i];
            let value = if p.repeat[i] {
                let range = max - min;
                let n = (v - min) / range;
                let f = n.floor();
                let whole = if f.abs() < 2147483648. { f as i32 } else { i32::MIN };
                min + range * (n - whole as f32)
            } else {
                let clamped = if v < min { min } else if max < v { max } else { v };
                self.parameters[i] = clamped;
                clamped
            };
            self.effective[i] = value;
            let e = &m.extensions;
            if e.parameter_type.get(i).is_some_and(|&t| t != 0) {
                // Blend shape parameter: its blend shape bindings only.
                if e.parameter_type[i] == 1 {
                    let begin = e.parameter_blend_begin[i].max(0) as usize;
                    for b in begin..begin + e.parameter_blend_count[i].max(0) as usize {
                        let kb = e.blend_keys_begin[b].max(0) as usize;
                        self.blend_keys[b] = locate_blend(&m.keys[kb..kb + e.blend_keys_count[b].max(0) as usize], value);
                    }
                }
                continue;
            }
            let (eps, gap) = (self.eps[i], self.eps[i] * 1.5);
            let begin = p.binding_begin[i].max(0) as usize;
            for b in begin..begin + p.binding_count[i].max(0) as usize {
                let kb = m.parameter_binding_keys_begin[b].max(0) as usize;
                let keys = &m.keys[kb..kb + m.parameter_binding_keys_count[b].max(0) as usize];
                self.bindings[b] = locate(keys, value, eps, gap);
            }
        }
    }

    /// Blend shape keyform bindings: keyform slots of the key segment (the
    /// base key has no weight) and the constraint weight.
    fn update_shape_weights(&mut self) {
        let m = &*self.moc;
        let e = &m.extensions;
        for k in 0..self.shape_weights.len() {
            let pb = e.blend_parameter_binding[k] as usize;
            let BlendKey { index, t } = self.blend_keys[pb];
            let base = e.blend_base_key[pb];
            let mut w = ShapeWeight { slot: [index, index + 1], ..Default::default() };
            if t != 0. {
                if index == base {
                    let rest = 1. - t;
                    w.count = 1;
                    w.slot = [index + 1, index + 2];
                    w.weight = [1. - rest, rest];
                } else {
                    w.count = if index + 1 == base { 1 } else { 2 };
                    w.weight = [1. - t, t];
                }
            } else {
                w.count = u8::from(index != base);
                w.weight = [1., 0.];
            }
            let mut constraint = 1f32;
            let begin = e.blend_constraint_begin[k].max(0) as usize;
            for &c in &e.constraint_indices[begin..begin + e.blend_constraint_count[k].max(0) as usize] {
                let c = c as usize;
                let n = e.constraint_value_count[c].max(0) as usize;
                let vb = e.constraint_value_begin[c].max(0) as usize;
                let (keys, weights) = (&e.constraint_keys[vb..vb + n], &e.constraint_weights[vb..vb + n]);
                let v = self.effective[e.constraint_parameter[c] as usize];
                let weight = if n < 1 {
                    1.
                } else if n == 1 || v <= keys[0] {
                    weights[0]
                } else {
                    match (1..n).find(|&j| v < keys[j]) {
                        None => weights[n - 1],
                        Some(j) => {
                            let f = (v - keys[j - 1]) / (keys[j] - keys[j - 1]);
                            f * weights[j] + weights[j - 1] * (1. - f)
                        }
                    }
                };
                constraint = if constraint < weight { constraint } else { weight };
            }
            w.constraint = constraint;
            self.shape_weights[k] = w;
        }
    }

    /// Σ of a target's weighted blend shape keyforms, `value(keyform)` from
    /// the target kind's keyform arrays (`f(cw, Σ w·v)` gives the term).
    fn shape_sum(&self, shapes: &moc3::BlendShapes, i: usize, base: f32, value: &dyn Fn(usize) -> f32) -> f32 {
        let e = &self.moc.extensions;
        let mut sum = base;
        let begin = shapes.binding_begin[i].max(0) as usize;
        for k in begin..begin + shapes.binding_count[i].max(0) as usize {
            let w = self.shape_weights[k];
            let at = e.blend_keyform_begin[k];
            let v0 = value((at + w.slot[0]) as usize) * w.weight[0];
            match w.count {
                1 => sum += w.constraint * v0,
                2 => sum += w.constraint * (v0 + value((at + w.slot[1]) as usize) * w.weight[1]),
                _ => {}
            }
        }
        sum
    }
    /// The same for keyform positions (warp grid points, mesh vertices).
    fn shape_points(&self, shapes: &moc3::BlendShapes, i: usize, position_begin: &[i32], out: &mut [f32]) {
        let m = &*self.moc;
        let e = &m.extensions;
        let begin = shapes.binding_begin[i].max(0) as usize;
        for k in begin..begin + shapes.binding_count[i].max(0) as usize {
            let w = self.shape_weights[k];
            let at = e.blend_keyform_begin[k];
            let len = out.len();
            let p0 = position_begin[(at + w.slot[0]) as usize] as usize;
            match w.count {
                1 => {
                    for (o, p) in out.iter_mut().zip(&m.positions[p0..p0 + len]) {
                        *o += w.constraint * (p * w.weight[0]);
                    }
                }
                2 => {
                    let p1 = position_begin[(at + w.slot[1]) as usize] as usize;
                    for ((o, a), b) in out.iter_mut().zip(&m.positions[p0..p0 + len]).zip(&m.positions[p1..p1 + len]) {
                        *o += w.constraint * (a * w.weight[0] + b * w.weight[1]);
                    }
                }
                _ => {}
            }
        }
    }
    /// The same for keyform colours (5.00: each keyform's colour index),
    /// clamped to 0..=1.
    fn shape_colors(&self, shapes: &moc3::BlendShapes, i: usize, index: &[i32], colors: &moc3::Colors, out: &mut [f32; 3]) {
        let e = &self.moc.extensions;
        let begin = shapes.binding_begin[i].max(0) as usize;
        let channels = [&colors.r, &colors.g, &colors.b];
        for k in begin..begin + shapes.binding_count[i].max(0) as usize {
            let w = self.shape_weights[k];
            let at = e.blend_keyform_begin[k];
            let c0 = index[(at + w.slot[0]) as usize] as usize;
            for (o, ch) in out.iter_mut().zip(channels) {
                match w.count {
                    1 => *o += w.constraint * (ch[c0] * w.weight[0]),
                    2 => *o += w.constraint * (ch[c0] * w.weight[0] + ch[index[(at + w.slot[1]) as usize] as usize] * w.weight[1]),
                    _ => {}
                }
            }
        }
        for o in out {
            *o = clamp01(*o);
        }
    }

    fn apply_blend_shapes(&mut self) {
        let m = self.moc.clone();
        if m.version < moc3::V4_02 {
            return;
        }
        let e = &m.extensions;
        let v5 = m.version >= moc3::V5_00;
        if v5 {
            let s = &e.part_blend_shapes;
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let order = self.shape_sum(s, i, self.part_draw_order[t] as f32, &|k| m.part_draw_order[k]);
                self.part_draw_order[t] = shape_order(order);
            }
        }
        let s = &e.warp_blend_shapes;
        for i in 0..s.target.len() {
            let t = s.target[i] as usize;
            let mut points = std::mem::take(&mut self.warps[t].points);
            self.shape_points(s, i, &m.warp_position_begin, &mut points);
            self.warps[t].points = points;
            if v5 {
                self.warps[t].opacity = clamp01(self.shape_sum(s, i, self.warps[t].opacity, &|k| m.warp_opacity[k]));
            }
        }
        if v5 {
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let mut c = self.warps[t].multiply;
                self.shape_colors(s, i, &e.warp_keyform_multiply, &e.multiply, &mut c);
                self.warps[t].multiply = c;
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let mut c = self.warps[t].screen;
                self.shape_colors(s, i, &e.warp_keyform_screen, &e.screen, &mut c);
                self.warps[t].screen = c;
            }
            let s = &e.rotation_blend_shapes;
            let k = &m.rotation_keyforms;
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                self.rotations[t].origin[0] = self.shape_sum(s, i, self.rotations[t].origin[0], &|f| k.origin_x[f]);
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                self.rotations[t].origin[1] = self.shape_sum(s, i, self.rotations[t].origin[1], &|f| k.origin_y[f]);
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                self.rotations[t].opacity = clamp01(self.shape_sum(s, i, self.rotations[t].opacity, &|f| k.opacity[f]));
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let mut c = self.rotations[t].multiply;
                self.shape_colors(s, i, &e.rotation_keyform_multiply, &e.multiply, &mut c);
                self.rotations[t].multiply = c;
                let mut c = self.rotations[t].screen;
                self.shape_colors(s, i, &e.rotation_keyform_screen, &e.screen, &mut c);
                self.rotations[t].screen = c;
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let a = self.shape_sum(s, i, self.rotations[t].angle, &|f| k.angle[f]);
                self.rotations[t].angle = if a < -3600. { -3600. } else { a.min(3600.) };
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let v = self.shape_sum(s, i, self.rotations[t].scale, &|f| k.scale[f]);
                self.rotations[t].scale = if v < 1e-4 { 1e-4 } else { v.min(100.) };
            }
        }
        let s = &e.mesh_blend_shapes;
        for i in 0..s.target.len() {
            let t = s.target[i] as usize;
            let mut positions = std::mem::take(&mut self.drawables[t].positions);
            self.shape_points(s, i, &m.mesh_position_begin, &mut positions);
            self.drawables[t].positions = positions;
        }
        if v5 {
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let order = self.shape_sum(s, i, self.drawables[t].draw_order as f32, &|k| m.mesh_draw_order[k]);
                self.drawables[t].draw_order = shape_order(order);
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                self.drawables[t].opacity = clamp01(self.shape_sum(s, i, self.drawables[t].opacity, &|k| m.mesh_opacity[k]));
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let mut c = self.drawables[t].multiply_color;
                self.shape_colors(s, i, &e.mesh_keyform_multiply, &e.multiply, &mut c);
                self.drawables[t].multiply_color = c;
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let mut c = self.drawables[t].screen_color;
                self.shape_colors(s, i, &e.mesh_keyform_screen, &e.screen, &mut c);
                self.drawables[t].screen_color = c;
            }
            let s = &e.glue_blend_shapes;
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                self.glue_intensity[t] = clamp01(self.shape_sum(s, i, self.glue_intensity[t], &|k| m.glue_intensity[k]));
            }
        }
        if m.version >= moc3::V5_03 {
            let o = &e.offscreens;
            let s = &o.blend_shapes;
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                self.offscreens[t].opacity = clamp01(self.shape_sum(s, i, self.offscreens[t].opacity, &|k| o.keyform_opacity[k]));
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let mut c = self.offscreens[t].multiply_color;
                self.shape_colors(s, i, &o.keyform_multiply, &e.multiply, &mut c);
                self.offscreens[t].multiply_color = c;
            }
            for i in 0..s.target.len() {
                let t = s.target[i] as usize;
                let mut c = self.offscreens[t].screen_color;
                self.shape_colors(s, i, &o.keyform_screen, &e.screen, &mut c);
                self.offscreens[t].screen_color = c;
            }
        }
    }

    /// An object's keyform colours (4.02+): `colour_begin + k` for its
    /// keyform `k`, blended as its other values.
    fn keyform_colors(&self, kb: i32, begin: i32, color_begin: i32) -> ([f32; 3], [f32; 3]) {
        let e = &self.moc.extensions;
        let at = |k: usize| (color_begin + (k as i32 - begin)) as usize;
        let mul = [&e.multiply.r, &e.multiply.g, &e.multiply.b].map(|c| self.blend(kb, begin, |k| c[at(k)]));
        let scr = [&e.screen.r, &e.screen.g, &e.screen.b].map(|c| self.blend(kb, begin, |k| c[at(k)]));
        (mul, scr)
    }

    fn update_blends(&mut self) {
        let m = &*self.moc;
        for k in 0..self.blends.len() {
            let begin = m.keyform_binding_begin[k].max(0) as usize;
            let list = &m.parameter_binding_indices[begin..begin + m.keyform_binding_count[k].max(0) as usize];
            let blend = &mut self.blends[k];
            blend.combos.clear();
            if list.iter().any(|&b| self.bindings[b as usize].out_of_range) {
                blend.invalid = true;
                continue;
            }
            blend.invalid = false;
            let moving = list.iter().filter(|&&b| self.bindings[b as usize].t != 0.).count();
            if moving >= 31 {
                blend.invalid = true;
                continue;
            }
            let n = 1usize << moving;
            let mut index = vec![0i32; n];
            let mut weight = vec![1f32; n];
            let (mut stride, mut bit) = (1i32, 1usize);
            for &b in list {
                let binding = self.bindings[b as usize];
                let low = binding.index.wrapping_mul(stride);
                if binding.t == 0. {
                    for i in &mut index {
                        *i = i.wrapping_add(low);
                    }
                } else {
                    let high = (binding.index + 1).wrapping_mul(stride);
                    for c in 0..n {
                        let set = c & bit != 0;
                        index[c] = index[c].wrapping_add(if set { high } else { low });
                        weight[c] *= if set { binding.t } else { 1. - binding.t };
                    }
                    bit <<= 1;
                }
                stride = stride.wrapping_mul(m.parameter_binding_keys_count[b as usize]);
            }
            blend.combos.extend(index.into_iter().zip(weight));
        }
    }

    /// The keyform binding's validity (an index of -1 is always valid).
    fn binding_valid(&self, kb: i32) -> bool {
        kb < 0 || !self.blends[kb as usize].invalid
    }
    /// Σ over the binding's combinations of `value(keyform)·weight`, in order.
    fn blend(&self, kb: i32, begin: i32, value: impl Fn(usize) -> f32) -> f32 {
        let mut sum = 0f32;
        if kb >= 0 {
            for &(c, w) in &self.blends[kb as usize].combos {
                sum += value((begin + c) as usize) * w;
            }
        } else {
            sum = value(begin as usize);
        }
        sum
    }
    fn blend_points(&self, kb: i32, begin: i32, position_begin: &[i32], out: &mut [f32]) {
        let m = &*self.moc;
        out.fill(0.);
        let combos: &[(i32, f32)] = if kb >= 0 { &self.blends[kb as usize].combos } else { &[(0, 1.)] };
        for &(c, w) in combos {
            let at = position_begin[(begin + c) as usize] as usize;
            let len = out.len();
            for (o, p) in out.iter_mut().zip(&m.positions[at..at + len]) {
                *o += p * w;
            }
        }
    }

    fn update_parts(&mut self) {
        let m = self.moc.clone();
        let parts = &m.parts;
        for i in 0..parts.ids.len() {
            let parent = parts.parent[i];
            self.part_opacities[i] = self.part_opacities[i].clamp(0., 1.);
            let kb = parts.keyed.keyform_binding[i];
            self.part_valid[i] = parts.enabled[i] && (parent == -1 || self.part_valid[parent as usize]) && self.binding_valid(kb);
        }
        for i in 0..parts.ids.len() {
            if self.part_valid[i] {
                let order = self.blend(parts.keyed.keyform_binding[i], parts.keyed.keyform_begin[i], |k| m.part_draw_order[k]) + 0.001;
                self.part_draw_order[i] = trunc(order);
            }
        }
    }

    fn update_deformer_keyforms(&mut self) {
        let m = self.moc.clone();
        let d = &m.deformers;
        for i in 0..d.ids.len() {
            let (pp, pd) = (d.parent_part[i], d.parent_deformer[i]);
            self.deformer_valid[i] = d.enabled[i]
                && (pp == -1 || self.part_valid[pp as usize])
                && (pd == -1 || self.deformer_valid[pd as usize])
                && self.binding_valid(d.keyform_binding[i]);
        }
        let w = &m.warps;
        for (i, &deformer) in d.specific.iter().enumerate() {
            if !self.deformer_valid[i] {
                continue;
            }
            let s = deformer as usize;
            if d.kind[i] == moc3::DEFORMER_WARP {
                let (kb, begin) = (w.keyed.keyform_binding[s], w.keyed.keyform_begin[s]);
                let opacity = self.blend(kb, begin, |k| m.warp_opacity[k]);
                let mut points = std::mem::take(&mut self.warps[s].points);
                self.blend_points(kb, begin, &m.warp_position_begin, &mut points);
                let (multiply, screen) = if m.version >= moc3::V4_02 { self.keyform_colors(kb, begin, m.extensions.warp_color_begin[s]) } else { ([1.; 3], [0.; 3]) };
                self.warps[s] = WarpState { opacity, points, multiply, screen };
            } else {
                let r = &m.rotations.keyed;
                let (kb, begin) = (r.keyform_binding[s], r.keyform_begin[s]);
                let k = &m.rotation_keyforms;
                let first = (begin + if kb >= 0 { self.blends[kb as usize].combos.first().map_or(0, |c| c.0) } else { 0 }) as usize;
                let state = &mut self.rotations[s];
                let base_angle = state.base_angle;
                *state = RotationState {
                    base_angle,
                    opacity: 0.,
                    scale: 0.,
                    origin: [0.; 2],
                    angle: 0.,
                    reflect_x: k.reflect_x[first],
                    reflect_y: k.reflect_y[first],
                    multiply: [1.; 3],
                    screen: [0.; 3],
                };
                let opacity = self.blend(kb, begin, |f| k.opacity[f]);
                let angle = self.blend(kb, begin, |f| k.angle[f]);
                let ox = self.blend(kb, begin, |f| k.origin_x[f]);
                let oy = self.blend(kb, begin, |f| k.origin_y[f]);
                let scale = self.blend(kb, begin, |f| k.scale[f]);
                let state = &mut self.rotations[s];
                state.opacity = opacity;
                state.angle = angle;
                state.origin = [ox, oy];
                state.scale = scale;
                if m.version >= moc3::V4_02 {
                    let (multiply, screen) = self.keyform_colors(kb, begin, m.extensions.rotation_color_begin[s]);
                    let state = &mut self.rotations[s];
                    (state.multiply, state.screen) = (multiply, screen);
                }
            }
        }
    }

    fn update_mesh_keyforms(&mut self) {
        let m = self.moc.clone();
        let a = &m.meshes;
        for i in 0..a.ids.len() {
            let (pp, pd) = (a.parent_part[i], a.parent_deformer[i]);
            let valid = a.enabled[i]
                && (pp == -1 || self.part_valid[pp as usize])
                && (pd == -1 || self.deformer_valid[pd as usize])
                && self.binding_valid(a.keyed.keyform_binding[i]);
            self.drawables[i].valid = valid;
            if !valid {
                continue;
            }
            let (kb, begin) = (a.keyed.keyform_binding[i], a.keyed.keyform_begin[i]);
            let opacity = self.blend(kb, begin, |k| m.mesh_opacity[k]);
            let order = self.blend(kb, begin, |k| m.mesh_draw_order[k]) + 0.001;
            let mut positions = std::mem::take(&mut self.drawables[i].positions);
            self.blend_points(kb, begin, &m.mesh_position_begin, &mut positions);
            let colors = if m.version >= moc3::V4_02 { self.keyform_colors(kb, begin, m.extensions.mesh_color_begin[i]) } else { ([1.; 3], [0.; 3]) };
            let d = &mut self.drawables[i];
            d.opacity = opacity;
            d.draw_order = trunc(order);
            d.positions = positions;
            (d.multiply_color, d.screen_color) = colors;
        }
    }

    /// 5.3: an offscreen's opacity and colours blend over its owner part's
    /// keyforms.
    fn update_offscreen_keyforms(&mut self) {
        let m = self.moc.clone();
        let o = &m.extensions.offscreens;
        let k = &m.parts.keyed;
        let e = &m.extensions;
        for i in 0..o.owner.len() {
            let p = o.owner[i] as usize;
            if !self.part_valid[p] {
                continue;
            }
            let (kb, begin) = (k.keyform_binding[p], k.keyform_begin[p]);
            let at = |f: usize| o.part_keyform[f] as usize;
            let opacity = self.blend(kb, begin, |f| o.keyform_opacity[at(f)]);
            let multiply = [&e.multiply.r, &e.multiply.g, &e.multiply.b].map(|c| self.blend(kb, begin, |f| c[o.keyform_multiply[at(f)] as usize]));
            let screen = [&e.screen.r, &e.screen.g, &e.screen.b].map(|c| self.blend(kb, begin, |f| c[o.keyform_screen[at(f)] as usize]));
            self.offscreens[i] = Offscreen { opacity, multiply_color: multiply, screen_color: screen, render_order: self.offscreens[i].render_order };
        }
    }

    fn update_glue_keyforms(&mut self) {
        let m = self.moc.clone();
        let g = &m.glue.keyed;
        for i in 0..self.glue_intensity.len() {
            self.glue_intensity[i] = self.blend(g.keyform_binding[i], g.keyform_begin[i], |k| m.glue_intensity[k]);
        }
    }

    /// Part opacities multiply down the tree. From 5.3 the chain stops at a
    /// part with an offscreen: the offscreen composites with it, and the
    /// part's subtree restarts at 1.
    fn update_part_opacity(&mut self) {
        let m = self.moc.clone();
        let parents = &m.parts.parent;
        let part_offscreen = &m.extensions.offscreens.part_offscreen;
        for i in 0..parents.len() {
            if self.part_valid[i] {
                let mut o = self.part_opacities[i];
                if parents[i] != -1 {
                    o *= self.part_computed_opacity[parents[i] as usize];
                }
                if let Some(&s) = part_offscreen.get(i).filter(|&&s| s >= 0) {
                    self.offscreens[s as usize].opacity *= o;
                    o = 1.;
                }
                self.part_computed_opacity[i] = o;
            }
        }
    }

    /// Transform points (x, y pairs) from deformer `d`'s space to the root.
    fn transform(&self, d: usize, input: &[f32], out: &mut [f32]) {
        let m = &*self.moc;
        let s = m.deformers.specific[d] as usize;
        if m.deformers.kind[d] == moc3::DEFORMER_WARP {
            let w = &m.warps;
            warp_transform(w.rows[s] as i32, w.columns[s] as i32, w.quad_source[s], &self.warps[s].points, input, out);
        } else {
            rotation_transform(&self.rotations[s], input, out);
        }
    }

    fn update_deformer_hierarchy(&mut self, i: usize) {
        let m = self.moc.clone();
        let d = &m.deformers;
        let s = d.specific[i] as usize;
        let parent = d.parent_deformer[i];
        let (own_multiply, own_screen) = if d.kind[i] == moc3::DEFORMER_WARP {
            (self.warps[s].multiply, self.warps[s].screen)
        } else {
            (self.rotations[s].multiply, self.rotations[s].screen)
        };
        if parent == -1 {
            (self.deformer_multiply[i], self.deformer_screen[i]) = (own_multiply, own_screen);
        } else {
            let p = parent as usize;
            let (pm, ps) = (self.deformer_multiply[p], self.deformer_screen[p]);
            self.deformer_multiply[i] = [0, 1, 2].map(|c| own_multiply[c] * pm[c]);
            self.deformer_screen[i] = [0, 1, 2].map(|c| (own_screen[c] + ps[c]) - own_screen[c] * ps[c]);
        }
        if d.kind[i] == moc3::DEFORMER_WARP {
            if parent == -1 {
                self.deformer_opacity[i] = self.warps[s].opacity;
                self.deformer_scale[i] = 1.;
                return;
            }
            let p = parent as usize;
            let points = std::mem::take(&mut self.warps[s].points);
            let mut out = vec![0.; points.len()];
            self.transform(p, &points, &mut out);
            self.warps[s].points = out;
            self.deformer_opacity[i] = self.warps[s].opacity * self.deformer_opacity[p];
            self.deformer_scale[i] = self.deformer_scale[p];
            return;
        }
        if parent == -1 {
            self.deformer_opacity[i] = self.rotations[s].opacity;
            self.deformer_scale[i] = self.rotations[s].scale;
            return;
        }
        let p = parent as usize;
        let origin = self.rotations[s].origin;
        let probe = if d.kind[p] == moc3::DEFORMER_ROTATION { -10f32 } else { -0.1f32 };
        let mut transformed_origin = [0f32; 2];
        self.transform(p, &origin, &mut transformed_origin);
        let mut direction = None;
        let mut step = 1f32;
        for _ in 0..10 {
            let dx = step * 0.;
            let dy = probe * step;
            let mut t = [0f32; 2];
            self.transform(p, &[dx + origin[0], dy + origin[1]], &mut t);
            let (vx, vy) = (t[0] - transformed_origin[0], t[1] - transformed_origin[1]);
            if vy != 0. || vx != 0. {
                direction = Some([vx, vy]);
                break;
            }
            self.transform(p, &[origin[0] - dx, origin[1] - dy], &mut t);
            let (vx, vy) = (t[0] - transformed_origin[0], t[1] - transformed_origin[1]);
            if vy != 0. || vx != 0. {
                direction = Some([-vx, -vy]);
                break;
            }
            step *= 0.1;
        }
        let direction = direction.unwrap_or_else(|| {
            log::warn!("RotationDeformer {}: no transformed direction found", d.ids[i]);
            [0., probe]
        });
        // atan2 of the base direction (0, probe) minus that of the found one.
        let mut turn = probe.atan2(0.) - direction[1].atan2(direction[0]);
        while turn < -std::f32::consts::PI {
            turn += 6.283_185_5;
        }
        while turn > std::f32::consts::PI {
            turn -= 6.283_185_5;
        }
        let r = &mut self.rotations[s];
        r.origin = transformed_origin;
        r.angle += (turn * -180.) / std::f32::consts::PI;
        self.deformer_opacity[i] = r.opacity * self.deformer_opacity[p];
        let scale = r.scale * self.deformer_scale[p];
        self.deformer_scale[i] = scale;
        r.scale = scale;
    }

    fn transform_meshes(&mut self) {
        let m = self.moc.clone();
        let a = &m.meshes;
        for i in 0..a.ids.len() {
            if !self.drawables[i].valid {
                continue;
            }
            let pp = a.parent_part[i];
            if pp != -1 {
                self.drawables[i].opacity *= self.part_computed_opacity[pp as usize];
            }
            let pd = a.parent_deformer[i];
            if pd != -1 {
                self.drawables[i].opacity *= self.deformer_opacity[pd as usize];
                let input = std::mem::take(&mut self.drawables[i].positions);
                let mut out = vec![0.; input.len()];
                self.transform(pd as usize, &input, &mut out);
                self.drawables[i].positions = out;
                if m.version >= moc3::V4_02 {
                    let (dm, ds) = (self.deformer_multiply[pd as usize], self.deformer_screen[pd as usize]);
                    let d = &mut self.drawables[i];
                    d.multiply_color = [0, 1, 2].map(|c| clamp01(d.multiply_color[c] * dm[c]));
                    d.screen_color = [0, 1, 2].map(|c| clamp01((d.screen_color[c] + ds[c]) - d.screen_color[c] * ds[c]));
                }
            }
        }
    }

    fn apply_glue(&mut self) {
        let m = self.moc.clone();
        let g = &m.glue;
        for i in 0..g.ids.len() {
            let (a, b) = (g.mesh_a[i] as usize, g.mesh_b[i] as usize);
            let intensity = self.glue_intensity[i];
            let begin = g.info_begin[i] as usize;
            let mut k = 0;
            while k + 1 < g.info_count[i] as usize {
                let (wa, wb) = (m.glue_weight[begin + k], m.glue_weight[begin + k + 1]);
                let ia = (m.glue_position_index[begin + k] as u16 as usize) * 2;
                let ib = (m.glue_position_index[begin + k + 1] as u16 as usize) * 2;
                let pa = [self.drawables[a].positions[ia], self.drawables[a].positions[ia + 1]];
                let pb = [self.drawables[b].positions[ib], self.drawables[b].positions[ib + 1]];
                for c in 0..2 {
                    self.drawables[a].positions[ia + c] = pa[c] + intensity * (wa * (pb[c] - pa[c]));
                    self.drawables[b].positions[ib + c] = pb[c] + intensity * (wb * (pa[c] - pb[c]));
                }
                k += 2;
            }
        }
    }

    fn update_render_orders(&mut self) {
        let m = self.moc.clone();
        let groups = &m.draw_order_groups;
        let objects = &m.draw_order_objects;
        let count = groups.object_begin.len();
        let mut start = vec![0i32; count];
        // 5.3: each offscreen takes a slot ahead of its part's subtree (the
        // group totals count it).
        let part_offscreen = &m.extensions.offscreens.part_offscreen;
        let offscreen = |part: usize| part_offscreen.get(part).copied().unwrap_or(-1);
        for gi in 0..count {
            let (min, max) = (groups.min_order[gi] as i32, groups.max_order[gi] as i32);
            let range = (max - min + 1).max(0) as usize;
            let begin = groups.object_begin[gi] as usize;
            let n = groups.object_count[gi] as usize;
            // Stable buckets by draw order; invalid objects take the minimum.
            let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); range];
            for o in begin..begin + n {
                let index = objects.index[o] as usize;
                let order = if objects.kind[o] == moc3::ORDER_OBJECT_PART {
                    if self.part_valid[index] { self.part_draw_order[index] } else { min }
                } else if self.drawables[index].valid {
                    self.drawables[index].draw_order
                } else {
                    min
                };
                let bucket = (order - min).clamp(0, range as i32 - 1) as usize;
                buckets[bucket].push(o);
            }
            let mut at = start[gi];
            for o in buckets.into_iter().flatten() {
                if objects.kind[o] == moc3::ORDER_OBJECT_PART {
                    let s = offscreen(objects.index[o] as usize);
                    if s >= 0 {
                        self.offscreens[s as usize].render_order = at;
                        at += 1;
                    }
                    let child = objects.self_index[o];
                    if child >= 0 {
                        start[child as usize] = at;
                        at += groups.object_total[child as usize];
                    }
                } else {
                    self.drawables[objects.index[o] as usize].render_order = at;
                    at += 1;
                }
            }
        }
    }
}

fn trunc(v: f32) -> i32 {
    if v.abs() < 2147483648. { v as i32 } else { i32::MIN }
}

fn clamp01(v: f32) -> f32 {
    if v < 0. { 0. } else { v.min(1.) }
}

/// A draw order after its blend shapes: `trunc(clamp(Σ + 0.001, 0, 1000))`.
fn shape_order(v: f32) -> i32 {
    let v = v + 0.001;
    trunc(if v < 0. { 0. } else { v.min(1000.) })
}

/// The key segment of a blend shape parameter: no epsilon, clamped to the
/// end keys.
fn locate_blend(keys: &[f32], value: f32) -> BlendKey {
    let n = keys.len();
    if n < 2 || value <= keys[0] {
        return BlendKey::default();
    }
    match (1..n).find(|&j| value < keys[j]) {
        None => BlendKey { index: n as i32 - 1, t: 0. },
        Some(j) => BlendKey { index: j as i32 - 1, t: (value - keys[j - 1]) / (keys[j] - keys[j - 1]) },
    }
}

/// The key segment of `value` in `keys` (see the module notes).
fn locate(keys: &[f32], value: f32, eps: f32, gap: f32) -> Binding {
    let n = keys.len();
    if n == 0 {
        return Binding::default();
    }
    let k0 = keys[0];
    if n == 1 {
        return Binding { index: 0, t: 0., out_of_range: !(value < eps + k0) || !(k0 - eps < value) };
    }
    if value < k0 - eps {
        return Binding { index: 0, t: 0., out_of_range: true };
    }
    if value < eps + k0 {
        return Binding { index: 0, t: 0., out_of_range: false };
    }
    let mut i = 1;
    let mut previous = k0;
    let mut key = keys[1];
    if !(value < eps + key) {
        loop {
            i += 1;
            if i == n {
                return Binding { index: n as i32 - 1, t: 0., out_of_range: true };
            }
            previous = key;
            key = keys[i];
            if value < eps + key {
                break;
            }
        }
    }
    if key - eps < value {
        return Binding { index: i as i32, t: 0., out_of_range: false };
    }
    let span = key - previous;
    let t = if span < gap { 0. } else { (value - previous) / span };
    Binding { index: i as i32 - 1, t, out_of_range: false }
}

/// Warp deformer transform (`n[1]` of the core): `rows`×`cols` cells over
/// grid `points` ((cols+1) points per row). Points inside [0,1)² use their
/// cell (bilinear for quad sources, else its two triangles); points within
/// (−2,3)² outside it blend the grid edge with the grid's affine frame;
/// further points use that frame.
fn warp_transform(rows: i32, cols: i32, quad: bool, grid: &[f32], input: &[f32], out: &mut [f32]) {
    let row_points = cols + 1;
    let p = |i: i32| -> [f32; 2] { [grid[i as usize * 2], grid[i as usize * 2 + 1]] };
    let (fr, fc) = (rows as f32, cols as f32);
    let tl = p(0);
    let tr = p(cols);
    let bl = p(rows * row_points);
    let br = p(cols + rows * row_points);
    // Affine frame: origin + x·(rf, pf) + y·(uf, tf).
    let of_ = br[1] - tl[1];
    let pf_ = tr[1] - bl[1];
    let tf = (of_ - pf_) * 0.5;
    let qf_ = br[0] - tl[0];
    let rf_ = tr[0] - bl[0];
    let uf = (qf_ - rf_) * 0.5;
    let pf = (pf_ + of_) * 0.5;
    let rf = (rf_ + qf_) * 0.5;
    let of = (((tl[1] + tr[1]) + bl[1]) + br[1]) * 0.25 - of_ * 0.5;
    let qf = (((tl[0] + tr[0]) + bl[0]) + br[0]) * 0.25 - qf_ * 0.5;
    let affine = |x: f32, y: f32| -> [f32; 2] { [y * uf + (x * rf + qf), y * tf + (x * pf + of)] };
    for (k, point) in input.chunks_exact(2).enumerate() {
        let (x, y) = (point[0], point[1]);
        let result = if !(y < 0.) && !(y >= 1. || x >= 1. || x < 0.) {
            let gy = y * fr;
            let gx = x * fc;
            let row = trunc(gy);
            let ty = gy - row as f32;
            let col = trunc(gx);
            let tx = gx - col as f32;
            let i = col + row * row_points;
            let (p00, p01, p10, p11) = (p(i), p(i + 1), p(i + row_points), p(i + row_points + 1));
            if quad {
                let (a, b) = (1. - ty, 1. - tx);
                [
                    ((a * (b * p00[0]) + a * (tx * p01[0])) + ty * (b * p10[0])) + ty * (tx * p11[0]),
                    ((a * (b * p00[1]) + a * (tx * p01[1])) + ty * (b * p10[1])) + ty * (tx * p11[1]),
                ]
            } else if tx + ty <= 1. {
                let a = (1. - tx) - ty;
                [(a * p00[0] + tx * p01[0]) + ty * p10[0], (a * p00[1] + tx * p01[1]) + ty * p10[1]]
            } else {
                let a = (tx + -1.) + ty;
                let (b, c) = (1. - tx, 1. - ty);
                [(a * p11[0] + b * p10[0]) + c * p01[0], (a * p11[1] + b * p10[1]) + c * p01[1]]
            }
        } else if y < 3. && x > -2. && x < 3. && y > -2. {
            // Corners (x, y) of the band cell, with tx/ty across it.
            let edge_row = |gy: f32| -> (i32, f32) {
                let r = trunc(gy);
                let r = if r == rows { rows - 1 } else { r };
                (r, gy - r as f32)
            };
            let edge_col = |gx: f32| -> (i32, f32) {
                let c = trunc(gx);
                let c = if c == cols { cols - 1 } else { c };
                (c, gx - c as f32)
            };
            let (c00, c10, c01, c11, tx, ty);
            if x <= 0. {
                tx = (x + 2.) * 0.5;
                if y <= 0. {
                    ty = (y + 2.) * 0.5;
                    (c00, c10, c01, c11) = (affine(-2., -2.), affine(0., -2.), affine(-2., 0.), tl);
                } else if y >= 1. {
                    ty = (y + -1.) * 0.5;
                    (c00, c10, c01, c11) = (affine(-2., 1.), bl, affine(-2., 3.), affine(0., 3.));
                } else {
                    let (r, f) = edge_row(y * fr);
                    ty = f;
                    let (r0, r1) = (r as f32 / fr, (r + 1) as f32 / fr);
                    (c00, c10, c01, c11) = (affine(-2., r0), p(r * row_points), affine(-2., r1), p((r + 1) * row_points));
                }
            } else if x >= 1. {
                tx = (x + -1.) * 0.5;
                if y <= 0. {
                    ty = (y + 2.) * 0.5;
                    (c00, c10, c01, c11) = (affine(1., -2.), affine(3., -2.), tr, affine(3., 0.));
                } else if y >= 1. {
                    ty = (y + -1.) * 0.5;
                    (c00, c10, c01, c11) = (br, affine(3., 1.), affine(1., 3.), affine(3., 3.));
                } else {
                    let (r, f) = edge_row(y * fr);
                    ty = f;
                    let (r0, r1) = (r as f32 / fr, (r + 1) as f32 / fr);
                    (c00, c10, c01, c11) = (p(r * row_points + cols), affine(3., r0), p((r + 1) * row_points + cols), affine(3., r1));
                }
            } else if y <= 0. {
                ty = (y + 2.) * 0.5;
                let (c, f) = edge_col(x * fc);
                tx = f;
                let (x0, x1) = (c as f32 / fc, (c + 1) as f32 / fc);
                (c00, c10, c01, c11) = (affine(x0, -2.), affine(x1, -2.), p(c), p(c + 1));
            } else {
                ty = (y + -1.) * 0.5;
                let (c, f) = edge_col(x * fc);
                tx = f;
                let (x0, x1) = (c as f32 / fc, (c + 1) as f32 / fc);
                (c00, c10, c01, c11) = (p(c + rows * row_points), p(c + 1 + rows * row_points), affine(x0, 3.), affine(x1, 3.));
            }
            if tx + ty <= 1. {
                [c00[0] + (c10[0] - c00[0]) * tx + (c01[0] - c00[0]) * ty, c00[1] + (c10[1] - c00[1]) * tx + (c01[1] - c00[1]) * ty]
            } else {
                let (a, b) = (1. - tx, 1. - ty);
                [c11[0] + (c01[0] - c11[0]) * a + (c10[0] - c11[0]) * b, c11[1] + (c01[1] - c11[1]) * a + (c10[1] - c11[1]) * b]
            }
        } else {
            affine(x, y)
        };
        out[k * 2] = result[0];
        out[k * 2 + 1] = result[1];
    }
}

/// Rotation deformer transform (`n[3]` of the core).
fn rotation_transform(r: &RotationState, input: &[f32], out: &mut [f32]) {
    let radians = ((r.base_angle + r.angle) * std::f32::consts::PI) / 180.;
    let (sin, cos) = (radians.sin(), radians.cos());
    let ry = if r.reflect_y { -1f32 } else { 1. };
    let rx = if r.reflect_x { -1f32 } else { 1. };
    let sc = r.scale * cos;
    let yy = sc * ry;
    let yx = rx * (r.scale * sin);
    let xx = rx * sc;
    let xy = (r.scale * -sin) * ry;
    for (k, p) in input.chunks_exact(2).enumerate() {
        let (x, y) = (p[0], p[1]);
        out[k * 2 + 1] = r.origin[1] + (yx * x + yy * y);
        out[k * 2] = r.origin[0] + (xx * x + xy * y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn key_search_matches_the_core_rules() {
        let keys = [-30., 0., 30.];
        let eps = 0.1f32.powf(3.);
        let gap = eps * 1.5;
        // Below/above the keys (outside the epsilon) is out of range.
        assert!(locate(&keys, -30.01, eps, gap).out_of_range);
        assert!(locate(&keys, 30.01, eps, gap).out_of_range);
        // Within the epsilon of a key snaps to it.
        let b = locate(&keys, -29.9995, eps, gap);
        assert!(!b.out_of_range && b.index == 0 && b.t == 0.);
        let b = locate(&keys, 0.0005, eps, gap);
        assert!(b.index == 1 && b.t == 0.);
        // Between keys: the lower key and the fraction.
        let b = locate(&keys, 15., eps, gap);
        assert_eq!((b.index, b.t), (1, 0.5));
        // A single key is in range only within the epsilon.
        assert!(!locate(&[1.], 1.0005, eps, gap).out_of_range);
        assert!(locate(&[1.], 1.01, eps, gap).out_of_range);
    }
    #[test]
    fn blend_shape_keys_have_no_epsilon_and_clamp_to_the_ends() {
        let keys = [-1., 0., 1.];
        let k = locate_blend(&keys, -2.);
        assert_eq!((k.index, k.t), (0, 0.));
        let k = locate_blend(&keys, -0.25);
        assert_eq!((k.index, k.t), (0, 0.75));
        let k = locate_blend(&keys, 0.0001);
        assert_eq!(k.index, 1);
        assert!(k.t > 0.);
        let k = locate_blend(&keys, 1.);
        assert_eq!((k.index, k.t), (2, 0.));
        assert_eq!(locate_blend(&[0.5], 3.).index, 0);
    }
    #[test]
    fn warp_cells_interpolate_bilinearly_or_by_triangles() {
        // One cell over the unit square scaled by 2.
        let grid = [0., 0., 2., 0., 0., 2., 2., 2.];
        let mut out = [0f32; 2];
        warp_transform(1, 1, true, &grid, &[0.25, 0.5], &mut out);
        assert_eq!(out, [0.5, 1.]);
        warp_transform(1, 1, false, &grid, &[0.75, 0.75], &mut out);
        assert_eq!(out, [1.5, 1.5]);
        // Far outside: the grid's affine frame.
        warp_transform(1, 1, false, &grid, &[4., -3.], &mut out);
        assert_eq!(out, [8., -6.]);
    }
}
