// SPDX-License-Identifier: MPL-2.0
//! Evaluation of a Cubism 2 model, reversed from the Cubism 2.1 core
//! (`live2d.min.js` 2.1.00_1; model context `update`, pivot managers and
//! the `aG` interpolation helpers, warp `transformPoints_sdk2`, rotation
//! `_$nb`/`_$Jr`, mesh `_$Nr`/`_$2b`/`draw`). The core computes in doubles
//! and stores parameters, pivot fractions, combination indices and point
//! buffers in typed arrays (f32/i16); this module rounds at the same places.
//!
//! One update: deformers in parent-first order (the core's stable passes
//! over the parts' deformer lists), each blending its pivots then moving
//! its geometry through its parent; then meshes, blending draw order,
//! opacity and points, transformed through their deformer; draw order
//! buckets keep list order within an order value.
//!
//! Kept from the original: pivots match within 0.0001; a value outside a
//! parameter's pivots flags the object (a deformer stays usable, a mesh is
//! not drawn); with five or more moving parameters, point blending stores
//! arrays into a Float32Array and yields NaN (such a mesh draws nothing);
//! rotation probing negates the fallback direction's x twice (no change);
//! a rotation's total scale is its scale X; meshes draw only above
//! opacity 0.01.
use crate::moc2::{Affine, DeformerKind, Moc2, PivotManager};
use std::collections::HashMap;
use std::sync::Arc;

const PIVOT_EPSILON: f64 = 0.0001;
const ROOT: &str = "DST_BASE";

#[derive(Clone, Copy, Debug, Default)]
struct AffineD {
    origin_x: f64,
    origin_y: f64,
    scale_x: f64,
    scale_y: f64,
    rotation_deg: f64,
    reflect_x: bool,
    reflect_y: bool,
}
impl From<&Affine> for AffineD {
    fn from(a: &Affine) -> Self {
        Self {
            origin_x: f64::from(a.origin_x),
            origin_y: f64::from(a.origin_y),
            scale_x: f64::from(a.scale_x),
            scale_y: f64::from(a.scale_y),
            rotation_deg: f64::from(a.rotation_deg),
            reflect_x: a.reflect_x,
            reflect_y: a.reflect_y,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct DeformerState {
    /// Interpolated points (warp), `_$Cr`.
    points: Vec<f32>,
    /// Points moved through the parent, `_$hr` (deformers with a parent).
    transformed: Option<Vec<f32>>,
    /// Interpolated affine `_$Yr` and the one in root space `_$Wr`.
    yr: AffineD,
    wr: Option<AffineD>,
    out_of_range: bool,
    available: bool,
    interpolated_opacity: f64,
    total_opacity: f64,
    total_scale: f64,
    parent: Option<Option<usize>>,
}

/// One mesh after an update.
#[derive(Clone, Debug, Default)]
pub struct MeshState {
    pub points: Vec<f32>,
    pub transformed: Option<Vec<f32>>,
    /// A draw order or opacity pivot out of range: not drawn.
    pub out_of_range: bool,
    pub available: bool,
    pub draw_order: i32,
    pub opacity: f64,
    pub base_opacity: f64,
    parent: Option<Option<usize>>,
}
impl MeshState {
    /// Canvas-pixel points (`getTransformedPoints`).
    pub fn positions(&self) -> &[f32] {
        self.transformed.as_deref().unwrap_or(&self.points)
    }
}

pub struct Model2 {
    moc: Arc<Moc2>,
    pub param_ids: Vec<String>,
    /// Parameter values (`_$_2`, f32), clamped by `set_param`.
    pub values: Vec<f32>,
    mins: Vec<f32>,
    maxs: Vec<f32>,
    saved: Vec<f32>,
    index: HashMap<String, usize>,
    /// Deformers in update order: (part, index in the part).
    order: Vec<(usize, usize)>,
    deformer_ids: Vec<String>,
    deformers: Vec<DeformerState>,
    /// Meshes in model order: (part, index in the part).
    pub mesh_refs: Vec<(usize, usize)>,
    pub meshes: Vec<MeshState>,
    /// Part opacities (`setPartsOpacity`), 1 for visible parts at load.
    pub part_opacity: Vec<f64>,
    /// Mesh indices in draw order after an update.
    pub draw_list: Vec<usize>,
}

impl Model2 {
    pub fn new(moc: Arc<Moc2>) -> Self {
        let mut m = Self {
            param_ids: Vec::new(),
            values: Vec::new(),
            mins: Vec::new(),
            maxs: Vec::new(),
            // The context's saved array starts as 32 zeros: a load before
            // the first save zeroes the first 32 parameters.
            saved: vec![0.; 32],
            index: HashMap::new(),
            order: Vec::new(),
            deformer_ids: Vec::new(),
            deformers: Vec::new(),
            mesh_refs: Vec::new(),
            meshes: Vec::new(),
            part_opacity: moc.parts.iter().map(|p| if p.visible { 1. } else { 0. }).collect(),
            draw_list: Vec::new(),
            moc: moc.clone(),
        };
        // Deformers whose parent is the root or already placed, repeatedly.
        let mut pending: Vec<(usize, usize)> = moc.parts.iter().enumerate().flat_map(|(p, part)| (0..part.deformers.len()).map(move |d| (p, d))).collect();
        loop {
            let mut placed = false;
            for slot in pending.iter_mut() {
                let (p, d) = *slot;
                if p == usize::MAX {
                    continue;
                }
                let def = &moc.parts[p].deformers[d];
                let ready = match &def.target {
                    None => true,
                    Some(t) => t == ROOT || m.deformer_ids.iter().any(|x| x == t),
                };
                if ready {
                    m.order.push((p, d));
                    m.deformer_ids.push(def.id.clone());
                    m.deformers.push(DeformerState { available: true, interpolated_opacity: 1., total_opacity: 1., total_scale: 1., ..Default::default() });
                    *slot = (usize::MAX, 0);
                    placed = true;
                }
            }
            if !placed {
                break;
            }
        }
        for (p, part) in moc.parts.iter().enumerate() {
            for (i, mesh) in part.meshes.iter().enumerate() {
                m.mesh_refs.push((p, i));
                m.meshes.push(MeshState { points: vec![0.; mesh.point_count as usize * 2], available: true, base_opacity: 1., ..Default::default() });
            }
        }
        for def in &moc.params {
            m.add_param(&def.id, def.default, def.min, def.max);
        }
        m
    }
    pub fn moc(&self) -> &Arc<Moc2> {
        &self.moc
    }
    fn add_param(&mut self, id: &str, default: f32, min: f32, max: f32) -> usize {
        self.param_ids.push(id.to_owned());
        self.values.push(default);
        self.mins.push(min);
        self.maxs.push(max);
        self.index.insert(id.to_owned(), self.values.len() - 1);
        self.values.len() - 1
    }
    /// `getParamIndex`: an unknown id becomes a parameter (default 0,
    /// range ±1e6).
    pub fn param_index(&mut self, id: &str) -> usize {
        match self.index.get(id) {
            Some(&i) => i,
            None => self.add_param(id, 0., -1_000_000., 1_000_000.),
        }
    }
    pub fn find_param(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }
    /// `setParamFloat` of the context: clamped, stored as f32.
    pub fn set_param(&mut self, i: usize, v: f64) {
        let mut v = v;
        if v < f64::from(self.mins[i]) {
            v = f64::from(self.mins[i]);
        }
        if v > f64::from(self.maxs[i]) {
            v = f64::from(self.maxs[i]);
        }
        self.values[i] = v as f32;
    }
    pub fn param(&self, i: usize) -> f64 {
        f64::from(self.values[i])
    }
    /// (min, max) of parameter `i`.
    pub fn param_range(&self, i: usize) -> (f32, f32) {
        (self.mins[i], self.maxs[i])
    }
    pub fn save_params(&mut self) {
        if self.saved.len() < self.values.len() {
            self.saved.resize(self.values.len(), 0.);
        }
        self.saved[..self.values.len()].copy_from_slice(&self.values);
    }
    pub fn load_params(&mut self) {
        let n = self.saved.len().min(self.values.len());
        self.values[..n].copy_from_slice(&self.saved[..n]);
    }
    /// The capacity the context's parameter array has (`_$_2.length`):
    /// 32, doubled whenever full.
    pub fn param_capacity(&self) -> usize {
        let mut c = 32;
        while c < self.values.len() {
            c *= 2;
        }
        c
    }

    /// `_$Q2` + `_$zr`: combination indices (i16) and moving fractions
    /// (f32), plus the out-of-range flag.
    fn pivots(&mut self, pm: &PivotManager, out: &mut bool) -> (Vec<i32>, Vec<f32>) {
        let mut states = Vec::with_capacity(pm.params.len());
        let mut moving = 0;
        for p in &pm.params {
            let i = self.param_index(&p.param);
            let v = self.param(i);
            let keys = &p.values;
            let (mut index, mut t) = (-1i32, 0f64);
            let n = keys.len();
            if n == 1 {
                let s = f64::from(keys[0]);
                index = 0;
                if !(s - PIVOT_EPSILON < v && v < s + PIVOT_EPSILON) {
                    *out = true;
                }
            } else if n > 1 {
                let mut s = f64::from(keys[0]);
                if v < s - PIVOT_EPSILON {
                    index = 0;
                    *out = true;
                } else if v < s + PIVOT_EPSILON {
                    index = 0;
                } else {
                    let mut found = false;
                    for k in 1..n {
                        let r = f64::from(keys[k]);
                        if v < r + PIVOT_EPSILON {
                            if r - PIVOT_EPSILON < v {
                                index = k as i32;
                            } else {
                                index = k as i32 - 1;
                                t = (v - s) / (r - s);
                                moving += 1;
                            }
                            found = true;
                            break;
                        }
                        s = r;
                    }
                    if !found {
                        index = n as i32 - 1;
                        t = 0.;
                        *out = true;
                    }
                }
            }
            states.push((index, t, n as i32));
        }
        let combos = 1usize << moving.min(15);
        let mut indices = vec![0i32; combos];
        let mut ts = Vec::new();
        let (mut stride, mut half) = (1i32, 1usize);
        for &(index, t, n) in &states {
            if t == 0. {
                let o = index.wrapping_mul(stride);
                for v in &mut indices {
                    *v = v.wrapping_add(o);
                }
            } else {
                let lo = stride.wrapping_mul(index);
                let hi = stride.wrapping_mul(index + 1);
                for (q, v) in indices.iter_mut().enumerate() {
                    *v = v.wrapping_add(if (q / half) % 2 == 0 { lo } else { hi });
                }
                ts.push(t as f32);
                half *= 2;
            }
            stride = stride.wrapping_mul(n);
        }
        (indices.into_iter().map(|v| i32::from(v as i16)).collect(), ts)
    }

    /// `aG._$br`: a float blend.
    fn blend_f(&mut self, pm: &PivotManager, out: &mut bool, values: &[f32]) -> f64 {
        let (c, t) = self.pivots(pm, out);
        let g = |i: usize| -> f64 { values.get(c[i] as usize).map_or(f64::NAN, |v| f64::from(*v)) };
        let t: Vec<f64> = t.iter().map(|v| f64::from(*v)).collect();
        match t.len() {
            0 => g(0),
            1 => g(0) + (g(1) - g(0)) * t[0],
            2 => (1. - t[1]) * (g(0) + (g(1) - g(0)) * t[0]) + t[1] * (g(2) + (g(3) - g(2)) * t[0]),
            3 => {
                let l = |a: usize| g(a) + (g(a + 1) - g(a)) * t[0];
                (1. - t[2]) * ((1. - t[1]) * l(0) + t[1] * l(2)) + t[2] * ((1. - t[1]) * l(4) + t[1] * l(6))
            }
            4 => {
                let l = |a: usize| g(a) + (g(a + 1) - g(a)) * t[0];
                let m = |a: usize| (1. - t[1]) * l(a) + t[1] * l(a + 2);
                (1. - t[3]) * ((1. - t[2]) * m(0) + t[2] * m(4)) + t[3] * ((1. - t[2]) * m(8) + t[2] * m(12))
            }
            n => {
                let mut sum = 0.;
                for q in 0..1usize << n {
                    sum += f64::from(weight(q, &t)) * f64::from(g(q) as f32);
                }
                sum
            }
        }
    }

    /// `aG._$Z2`: an integer blend (draw orders), truncated at each stage.
    fn blend_i(&mut self, pm: &PivotManager, out: &mut bool, values: &[i32]) -> i32 {
        let (c, t) = self.pivots(pm, out);
        let g = |i: usize| -> f64 { values.get(c[i] as usize).map_or(0., |v| f64::from(*v)) };
        let t: Vec<f64> = t.iter().map(|v| f64::from(*v)).collect();
        let lerp = |a: f64, b: f64, t: f64| -> f64 { f64::from(js_i32(a + (b - a) * t)) };
        match t.len() {
            0 => g(0) as i32,
            1 => lerp(g(0), g(1), t[0]) as i32,
            2 => lerp(lerp(g(0), g(1), t[0]), lerp(g(2), g(3), t[0]), t[1]) as i32,
            3 => {
                let l = |a: usize| lerp(g(a), g(a + 1), t[0]);
                lerp(lerp(l(0), l(2), t[1]), lerp(l(4), l(6), t[1]), t[2]) as i32
            }
            4 => {
                let l = |a: usize| lerp(g(a), g(a + 1), t[0]);
                let m = |a: usize| lerp(l(a), l(a + 2), t[1]);
                lerp(lerp(m(0), m(4), t[2]), lerp(m(8), m(12), t[2]), t[3]) as i32
            }
            n => {
                let mut sum = 0.;
                for q in 0..1usize << n {
                    sum += f64::from(weight(q, &t)) * f64::from(g(q) as f32);
                }
                js_i32(sum + 0.5)
            }
        }
    }

    /// `aG._$Vr`: a point set blend into f32 storage.
    fn blend_points(&mut self, pm: &PivotManager, out: &mut bool, sets: &[Arc<[f32]>], dst: &mut [f32]) {
        let (c, t) = self.pivots(pm, out);
        let s = |i: usize| -> Option<&Arc<[f32]>> { sets.get(c[i] as usize) };
        let t: Vec<f64> = t.iter().map(|v| f64::from(*v)).collect();
        let n = dst.len();
        let Some(first) = s(0) else {
            dst.fill(f32::NAN);
            return;
        };
        match t.len() {
            0 => dst.copy_from_slice(&first[..n]),
            1 => {
                let (a, b) = (first, s(1).unwrap_or(first));
                let (w1, w0) = (t[0], 1. - t[0]);
                for k in 0..n {
                    dst[k] = (f64::from(a[k]) * w0 + f64::from(b[k]) * w1) as f32;
                }
            }
            2 | 3 | 4 => {
                let m = t.len();
                let count = 1 << m;
                let w: Vec<f64> = (0..count)
                    .map(|q| {
                        // The core's explicit products, outermost fraction first.
                        let mut w = 1.;
                        for j in (0..m).rev() {
                            w *= if q >> j & 1 == 1 { t[j] } else { 1. - t[j] };
                        }
                        w
                    })
                    .collect();
                let sets: Vec<&Arc<[f32]>> = (0..count).map(|q| s(q).unwrap_or(first)).collect();
                for k in 0..n {
                    let mut v = w[0] * f64::from(sets[0][k]);
                    for q in 1..count {
                        v += w[q] * f64::from(sets[q][k]);
                    }
                    dst[k] = v as f32;
                }
            }
            // Arrays stored into a Float32Array element: NaN in the original.
            _ => dst.fill(f32::NAN),
        }
    }

    pub fn update(&mut self) {
        let moc = self.moc.clone();
        for k in 0..self.order.len() {
            let (p, d) = self.order[k];
            let def = moc.parts[p].deformers[d].clone();
            let mut out = false;
            match &def.kind {
                DeformerKind::Warp { points, .. } => {
                    let mut dst = std::mem::take(&mut self.deformers[k].points);
                    dst.resize(points[0].len(), 0.);
                    self.blend_points(&def.pivots, &mut out, points, &mut dst);
                    self.deformers[k].points = dst;
                }
                DeformerKind::Rotation { affines } => {
                    let yr = self.blend_affine(&def.pivots, &mut out, affines);
                    self.deformers[k].yr = yr;
                }
            }
            let state = &mut self.deformers[k];
            state.out_of_range = out;
            // `interpolateOpacity` shares the flag (already set above).
            let mut flag = out;
            let opacity = match &def.opacities {
                Some(o) => self.blend_f(&def.pivots, &mut flag, o),
                None => 1.,
            };
            self.deformers[k].interpolated_opacity = opacity;
            self.deformer_hierarchy(k);
        }
        for i in 0..self.meshes.len() {
            let (p, j) = self.mesh_refs[i];
            let mesh = moc.parts[p].meshes[j].clone();
            let mut out = false;
            let order = self.blend_i(&mesh.pivots, &mut out, &mesh.draw_orders);
            self.meshes[i].draw_order = order;
            self.meshes[i].out_of_range = out;
            if out {
                continue;
            }
            let opacity = self.blend_f(&mesh.pivots, &mut out, &mesh.opacities);
            self.meshes[i].opacity = opacity;
            let mut flag = false;
            let mut dst = std::mem::take(&mut self.meshes[i].points);
            self.blend_points(&mesh.pivots, &mut flag, &mesh.points, &mut dst);
            self.meshes[i].points = dst;
            // `_$2b`: through the parent deformer unless it is out of range.
            if let Some(target) = mesh.target.as_deref().filter(|t| *t != ROOT) {
                let parent = *self.meshes[i].parent.get_or_insert_with(|| self.deformer_ids.iter().rposition(|x| x == target));
                if let Some(pk) = parent {
                    let pstate = &self.deformers[pk];
                    if !pstate.out_of_range {
                        let input = self.meshes[i].points.clone();
                        let mut dst = self.meshes[i].transformed.take().unwrap_or_default();
                        dst.resize(input.len(), 0.);
                        self.transform(pk, &input, &mut dst);
                        self.meshes[i].transformed = Some(dst);
                        self.meshes[i].available = true;
                    } else {
                        self.meshes[i].available = false;
                    }
                    self.meshes[i].base_opacity = self.deformers[pk].total_opacity;
                }
            }
        }
        // Draw order buckets, list order within a value.
        let mut list: Vec<usize> = (0..self.meshes.len()).filter(|&i| !self.meshes[i].out_of_range).collect();
        list.sort_by_key(|&i| self.meshes[i].draw_order);
        self.draw_list = list;
    }

    fn blend_affine(&mut self, pm: &PivotManager, out: &mut bool, affines: &[Affine]) -> AffineD {
        let (c, t) = self.pivots(pm, out);
        let a = |i: usize| -> AffineD { affines.get(c[i] as usize).map(AffineD::from).unwrap_or_default() };
        let t: Vec<f64> = t.iter().map(|v| f64::from(*v)).collect();
        let field = |f: &dyn Fn(&AffineD) -> f64| -> f64 {
            let g = |i: usize| f(&a(i));
            match t.len() {
                0 => g(0),
                1 => g(0) + (g(1) - g(0)) * t[0],
                2 => {
                    let (b, c2) = (g(0) + (g(1) - g(0)) * t[0], g(2) + (g(3) - g(2)) * t[0]);
                    b + (c2 - b) * t[1]
                }
                3 => {
                    let l = |a: usize| g(a) + (g(a + 1) - g(a)) * t[0];
                    (1. - t[2]) * (l(0) + (l(2) - l(0)) * t[1]) + t[2] * (l(4) + (l(6) - l(4)) * t[1])
                }
                4 => {
                    let l = |a: usize| g(a) + (g(a + 1) - g(a)) * t[0];
                    let m = |a: usize| l(a) + (l(a + 2) - l(a)) * t[1];
                    (1. - t[3]) * ((1. - t[2]) * m(0) + t[2] * m(4)) + t[3] * ((1. - t[2]) * m(8) + t[2] * m(12))
                }
                n => {
                    let mut sum = 0.;
                    for q in 0..1usize << n {
                        sum += f64::from(weight(q, &t)) * g(q);
                    }
                    sum
                }
            }
        };
        let first = a(0);
        AffineD {
            origin_x: field(&|a| a.origin_x),
            origin_y: field(&|a| a.origin_y),
            scale_x: field(&|a| a.scale_x),
            scale_y: field(&|a| a.scale_y),
            rotation_deg: field(&|a| a.rotation_deg),
            reflect_x: first.reflect_x,
            reflect_y: first.reflect_y,
        }
    }

    /// `_$2b` of deformer `k` (in update order).
    fn deformer_hierarchy(&mut self, k: usize) {
        let moc = self.moc.clone();
        let (p, d) = self.order[k];
        let def = &moc.parts[p].deformers[d];
        let parent_id = def.target.as_deref().filter(|t| *t != ROOT);
        self.deformers[k].available = true;
        let Some(parent_id) = parent_id else {
            let s = &mut self.deformers[k];
            if let DeformerKind::Rotation { .. } = def.kind {
                s.total_scale = s.yr.scale_x;
            }
            s.total_opacity = s.interpolated_opacity;
            return;
        };
        let parent = *self.deformers[k].parent.get_or_insert_with(|| self.deformer_ids.iter().rposition(|x| x == parent_id));
        let Some(pk) = parent else {
            log::warn!("Live2D 2 deformer {}: parent {parent_id} not found", def.id);
            self.deformers[k].available = false;
            return;
        };
        let parent_usable = self.deformers[pk].available && !self.deformers[pk].out_of_range;
        match &def.kind {
            DeformerKind::Warp { .. } => {
                if !parent_usable {
                    self.deformers[k].available = false;
                    return;
                }
                let (scale, opacity) = (self.deformers[pk].total_scale, self.deformers[pk].total_opacity);
                let input = self.deformers[k].points.clone();
                let mut dst = self.deformers[k].transformed.take().unwrap_or_default();
                dst.resize(input.len(), 0.);
                self.transform(pk, &input, &mut dst);
                let s = &mut self.deformers[k];
                s.transformed = Some(dst);
                s.total_scale = scale;
                s.total_opacity = opacity * s.interpolated_opacity;
            }
            DeformerKind::Rotation { .. } => {
                let yr = self.deformers[k].yr;
                let mut origin = [yr.origin_x as f32, yr.origin_y as f32];
                let parent_is_rotation = matches!(moc.parts[self.order[pk].0].deformers[self.order[pk].1].kind, DeformerKind::Rotation { .. });
                let probe = [0f32, if parent_is_rotation { -10. } else { -0.1 }];
                let direction = self.find_direction(pk, origin, probe);
                let turn = angle_between(probe, direction);
                let input = origin;
                self.transform(pk, &input, &mut origin);
                let (pscale, popacity, pavail) = (self.deformers[pk].total_scale, self.deformers[pk].total_opacity, parent_usable);
                let s = &mut self.deformers[k];
                let wr = AffineD {
                    origin_x: f64::from(origin[0]),
                    origin_y: f64::from(origin[1]),
                    scale_x: yr.scale_x,
                    scale_y: yr.scale_y,
                    rotation_deg: yr.rotation_deg - turn * (180. / std::f64::consts::PI),
                    reflect_x: yr.reflect_x,
                    reflect_y: yr.reflect_y,
                };
                s.wr = Some(wr);
                s.total_scale = pscale * wr.scale_x;
                s.total_opacity = popacity * s.interpolated_opacity;
                s.available = pavail;
            }
        }
    }

    /// `_$Jr`: the parent's image of the "up" probe at the origin, as f32.
    fn find_direction(&self, pk: usize, origin: [f32; 2], probe: [f32; 2]) -> [f32; 2] {
        let mut base = [0f32; 2];
        self.transform(pk, &origin, &mut base);
        let mut scale = 1f64;
        for _ in 0..10 {
            let p = [(f64::from(origin[0]) + scale * f64::from(probe[0])) as f32, (f64::from(origin[1]) + scale * f64::from(probe[1])) as f32];
            let mut t = [0f32; 2];
            self.transform(pk, &p, &mut t);
            t[0] = (f64::from(t[0]) - f64::from(base[0])) as f32;
            t[1] = (f64::from(t[1]) - f64::from(base[1])) as f32;
            if t[0] != 0. || t[1] != 0. {
                return t;
            }
            let p = [(f64::from(origin[0]) - scale * f64::from(probe[0])) as f32, (f64::from(origin[1]) - scale * f64::from(probe[1])) as f32];
            self.transform(pk, &p, &mut t);
            t[0] = (f64::from(t[0]) - f64::from(base[0])) as f32;
            t[1] = (f64::from(t[1]) - f64::from(base[1])) as f32;
            if t[0] != 0. || t[1] != 0. {
                // The original negates x twice: the direction is kept.
                return t;
            }
            scale *= 0.1;
        }
        log::warn!("Live2D 2 rotation deformer: no transformed direction found");
        // The output array keeps its previous content in the original.
        [0., 0.]
    }

    /// `_$nb` of deformer `k`: points into root space (f32 stores).
    fn transform(&self, k: usize, input: &[f32], out: &mut [f32]) {
        let (p, d) = self.order[k];
        let def = &self.moc.parts[p].deformers[d];
        let s = &self.deformers[k];
        match &def.kind {
            DeformerKind::Warp { rows, cols, .. } => {
                let grid = s.transformed.as_deref().unwrap_or(&s.points);
                warp_sdk2(input, out, grid, *cols, *rows);
            }
            DeformerKind::Rotation { .. } => {
                let a = s.wr.unwrap_or(s.yr);
                let r = std::f64::consts::PI / 180. * a.rotation_deg;
                let (sin, cos) = (r.sin(), r.cos());
                let scale = s.total_scale;
                let rx = if a.reflect_x { -1. } else { 1. };
                let ry = if a.reflect_y { -1. } else { 1. };
                let (m00, m01, m10, m11) = (cos * scale * rx, -sin * scale * ry, sin * scale * rx, cos * scale * ry);
                for (src, dst) in input.chunks_exact(2).zip(out.chunks_exact_mut(2)) {
                    let (x, y) = (f64::from(src[0]), f64::from(src[1]));
                    dst[0] = (m00 * x + m01 * y + a.origin_x) as f32;
                    dst[1] = (m10 * x + m11 * y + a.origin_y) as f32;
                }
            }
        }
    }

    pub fn param_count(&self) -> usize {
        self.values.len()
    }
}

/// `x | 0` of a finite double.
fn js_i32(v: f64) -> i32 {
    if v.is_finite() { (v.trunc() as i64) as i32 } else { 0 }
}

/// The product weight of combination `q` over `t` as the core's generic
/// branch computes it (stored in a Float32Array).
fn weight(q: usize, t: &[f64]) -> f32 {
    let mut w = 1.;
    let mut i = q as f64;
    for v in t {
        w *= if i % 2. == 0. { 1. - v } else { *v };
        i /= 2.;
    }
    w as f32
}

/// `aC._$92`: the angle from `b` to `a` in (−π, π].
fn angle_between(a: [f32; 2], b: [f32; 2]) -> f64 {
    let mut r = f64::from(a[1]).atan2(f64::from(a[0])) - f64::from(b[1]).atan2(f64::from(b[0]));
    while r < -std::f64::consts::PI {
        r += 2. * std::f64::consts::PI;
    }
    while r > std::f64::consts::PI {
        r -= 2. * std::f64::consts::PI;
    }
    r
}

/// `transformPoints_sdk2`: points in the grid's 0..1 space to the grid's
/// space (`q` columns, `u` rows), extrapolated around it.
fn warp_sdk2(input: &[f32], out: &mut [f32], g: &[f32], q: i32, u: i32) {
    let a1 = (q + 1) as usize;
    let r = |x: usize, y: usize, c: usize| -> f64 { f64::from(g[(x + y * a1) * 2 + c]) };
    let (qq, uu) = (q as usize, u as usize);
    let mut frame: Option<(f64, f64, f64, f64, f64, f64)> = None;
    for (src, dst) in input.chunks_exact(2).zip(out.chunks_exact_mut(2)) {
        let (a4, ax) = (f64::from(src[0]), f64::from(src[1]));
        let bd = a4 * f64::from(q);
        let a7 = ax * f64::from(u);
        let (x, y);
        if bd < 0. || a7 < 0. || f64::from(q) <= bd || f64::from(u) <= a7 {
            let (at, as_, bl, bk, bf, be) = *frame.get_or_insert_with(|| {
                let mut at = 0.25 * (r(0, 0, 0) + r(qq, 0, 0) + r(0, uu, 0) + r(qq, uu, 0));
                let mut as_ = 0.25 * (r(0, 0, 1) + r(qq, 0, 1) + r(0, uu, 1) + r(qq, uu, 1));
                let am = r(qq, uu, 0) - r(0, 0, 0);
                let al = r(qq, uu, 1) - r(0, 0, 1);
                let bh = r(qq, 0, 0) - r(0, uu, 0);
                let bg = r(qq, 0, 1) - r(0, uu, 1);
                let bl = (am + bh) * 0.5;
                let bk = (al + bg) * 0.5;
                let bf = (am - bh) * 0.5;
                let be = (al - bg) * 0.5;
                at -= 0.5 * (bl + bf);
                as_ -= 0.5 * (bk + be);
                (at, as_, bl, bk, bf, be)
            });
            if -2. < a4 && a4 < 3. && -2. < ax && ax < 3. {
                // (aO, aN) at (0,0), (aK, aJ) at (1,0), (a8, a6) at (0,1),
                // (a3, a2) at (1,1) of the band cell, with bj/bi across it.
                let (ao, an, ak, aj, a8, a6, a3, a2, bj, bi);
                if a4 <= 0. {
                    bj = 0.5 * (a4 - -2.);
                    if ax <= 0. {
                        (a3, a2) = (r(0, 0, 0), r(0, 0, 1));
                        (a8, a6) = (at - 2. * bl, as_ - 2. * bk);
                        (ak, aj) = (at - 2. * bf, as_ - 2. * be);
                        (ao, an) = (at - 2. * bl - 2. * bf, as_ - 2. * bk - 2. * be);
                        bi = 0.5 * (ax - -2.);
                    } else if ax >= 1. {
                        (ak, aj) = (r(0, uu, 0), r(0, uu, 1));
                        (ao, an) = (at - 2. * bl + 1. * bf, as_ - 2. * bk + 1. * be);
                        (a3, a2) = (at + 3. * bf, as_ + 3. * be);
                        (a8, a6) = (at - 2. * bl + 3. * bf, as_ - 2. * bk + 3. * be);
                        bi = 0.5 * (ax - 1.);
                    } else {
                        let mut ah = js_i32(a7) as usize;
                        if ah == uu {
                            ah = uu - 1;
                        }
                        bi = a7 - ah as f64;
                        let bb = ah as f64 / f64::from(u);
                        let a9 = (ah + 1) as f64 / f64::from(u);
                        (ak, aj) = (r(0, ah, 0), r(0, ah, 1));
                        (a3, a2) = (r(0, ah + 1, 0), r(0, ah + 1, 1));
                        (ao, an) = (at - 2. * bl + bb * bf, as_ - 2. * bk + bb * be);
                        (a8, a6) = (at - 2. * bl + a9 * bf, as_ - 2. * bk + a9 * be);
                    }
                } else if 1. <= a4 {
                    bj = 0.5 * (a4 - 1.);
                    if ax <= 0. {
                        (a8, a6) = (r(qq, 0, 0), r(qq, 0, 1));
                        (a3, a2) = (at + 3. * bl, as_ + 3. * bk);
                        (ao, an) = (at + 1. * bl - 2. * bf, as_ + 1. * bk - 2. * be);
                        (ak, aj) = (at + 3. * bl - 2. * bf, as_ + 3. * bk - 2. * be);
                        bi = 0.5 * (ax - -2.);
                    } else if ax >= 1. {
                        (ao, an) = (r(qq, uu, 0), r(qq, uu, 1));
                        (ak, aj) = (at + 3. * bl + 1. * bf, as_ + 3. * bk + 1. * be);
                        (a8, a6) = (at + 1. * bl + 3. * bf, as_ + 1. * bk + 3. * be);
                        (a3, a2) = (at + 3. * bl + 3. * bf, as_ + 3. * bk + 3. * be);
                        bi = 0.5 * (ax - 1.);
                    } else {
                        let mut ah = js_i32(a7) as usize;
                        if ah == uu {
                            ah = uu - 1;
                        }
                        bi = a7 - ah as f64;
                        let bb = ah as f64 / f64::from(u);
                        let a9 = (ah + 1) as f64 / f64::from(u);
                        (ao, an) = (r(qq, ah, 0), r(qq, ah, 1));
                        (a8, a6) = (r(qq, ah + 1, 0), r(qq, ah + 1, 1));
                        (ak, aj) = (at + 3. * bl + bb * bf, as_ + 3. * bk + bb * be);
                        (a3, a2) = (at + 3. * bl + a9 * bf, as_ + 3. * bk + a9 * be);
                    }
                } else if ax <= 0. {
                    let mut ay = js_i32(bd) as usize;
                    if ay == qq {
                        ay = qq - 1;
                    }
                    bj = bd - ay as f64;
                    bi = 0.5 * (ax - -2.);
                    let bp = ay as f64 / f64::from(q);
                    let bo = (ay + 1) as f64 / f64::from(q);
                    (a8, a6) = (r(ay, 0, 0), r(ay, 0, 1));
                    (a3, a2) = (r(ay + 1, 0, 0), r(ay + 1, 0, 1));
                    (ao, an) = (at + bp * bl - 2. * bf, as_ + bp * bk - 2. * be);
                    (ak, aj) = (at + bo * bl - 2. * bf, as_ + bo * bk - 2. * be);
                } else if ax >= 1. {
                    let mut ay = js_i32(bd) as usize;
                    if ay == qq {
                        ay = qq - 1;
                    }
                    bj = bd - ay as f64;
                    bi = 0.5 * (ax - 1.);
                    let bp = ay as f64 / f64::from(q);
                    let bo = (ay + 1) as f64 / f64::from(q);
                    (ao, an) = (r(ay, uu, 0), r(ay, uu, 1));
                    (ak, aj) = (r(ay + 1, uu, 0), r(ay + 1, uu, 1));
                    (a8, a6) = (at + bp * bl + 3. * bf, as_ + bp * bk + 3. * be);
                    (a3, a2) = (at + bo * bl + 3. * bf, as_ + bo * bk + 3. * be);
                } else {
                    // Unreachable for points outside the grid; the original logs.
                    log::warn!("Live2D 2 warp: band point inside the grid ({a4}, {ax})");
                    continue;
                }
                if bj + bi <= 1. {
                    x = ao + (ak - ao) * bj + (a8 - ao) * bi;
                    y = an + (aj - an) * bj + (a6 - an) * bi;
                } else {
                    x = a3 + (a8 - a3) * (1. - bj) + (ak - a3) * (1. - bi);
                    y = a2 + (a6 - a2) * (1. - bj) + (aj - a2) * (1. - bi);
                }
            } else {
                x = at + a4 * bl + ax * bf;
                y = as_ + a4 * bk + ax * be;
            }
        } else {
            let bn = bd - f64::from(js_i32(bd));
            let bm = a7 - f64::from(js_i32(a7));
            let av = 2 * (js_i32(bd) + js_i32(a7) * (q + 1)) as usize;
            let row = 2 * a1;
            let gv = |i: usize| f64::from(g[i]);
            if bn + bm < 1. {
                x = gv(av) * (1. - bn - bm) + gv(av + 2) * bn + gv(av + row) * bm;
                y = gv(av + 1) * (1. - bn - bm) + gv(av + 3) * bn + gv(av + row + 1) * bm;
            } else {
                x = gv(av + row + 2) * (bn - 1. + bm) + gv(av + row) * (1. - bn) + gv(av + 2) * (1. - bm);
                y = gv(av + row + 3) * (bn - 1. + bm) + gv(av + row + 1) * (1. - bn) + gv(av + 3) * (1. - bm);
            }
        }
        dst[0] = x as f32;
        dst[1] = y as f32;
    }
}
