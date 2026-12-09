// SPDX-License-Identifier: MPL-2.0
//! The draw traversal (`DrawHandle`, `InstanceContainer::Draw`, `Instance::Draw`
//! and each node kind's `BeginRendering`/`Rendering`): per-instance renderer
//! parameters, before vertex generation.
use crate::manager::{Handle, Manager, State};
use crate::math::Mat43;
use crate::node::Kind;
use crate::render_common::Rect;
use crate::value::Color;
use glam::Vec2;

/// Common per-instance renderer inputs.
#[derive(Clone, Copy, Debug, Default)]
pub struct Common {
    pub matrix: Mat43,
    pub uv: [Rect; 6],
    pub flipbook: f32,
    pub alpha_threshold: f32,
    pub view_offset: f32,
    pub custom: [[f32; 4]; 2],
}
#[derive(Clone, Copy, Debug)]
pub enum InstanceParams {
    Sprite { c: Common, colors: [Color; 4], positions: [Vec2; 4] },
    Ring { c: Common, outer: Vec2, inner: Vec2, angle_start: f32, angle_end: f32, center_ratio: f32, colors: [Color; 3] },
    Model { c: Common, color: Color, time: i32 },
    /// One point of a ribbon; `count`/`index` within its group.
    Ribbon { c: Common, count: i32, index: i32, colors: [Color; 4], positions: [f32; 2] },
    /// One point of a track; colours left, centre, right, then middles.
    Track { c: Common, count: i32, index: i32, colors: [Color; 6], sizes: [f32; 3] },
}
impl InstanceParams {
    pub fn common(&self) -> &Common {
        match self {
            InstanceParams::Sprite { c, .. }
            | InstanceParams::Ring { c, .. }
            | InstanceParams::Model { c, .. }
            | InstanceParams::Ribbon { c, .. }
            | InstanceParams::Track { c, .. } => c,
        }
    }
}
/// One node's instances in drawing order, split into groups (ribbons and
/// tracks connect the instances of a group).
#[derive(Clone, Debug)]
pub struct NodeDraw {
    pub global: usize,
    pub node: usize,
    /// Updated frame of the effect / 60 (`LocalTime`).
    pub local_time: f32,
    pub groups: Vec<Vec<InstanceParams>>,
}

impl Manager {
    /// `DrawHandle`: the nodes of a handle in drawing order.
    pub fn collect_draw(&mut self, handle: Handle) -> Vec<NodeDraw> {
        let mut out = Vec::new();
        let Some(&shown) = self.rendering.get(&handle) else { return out };
        let Some(ds) = self.draw_sets.get(&handle) else { return out };
        let Some(root) = ds.container else { return out };
        if !shown {
            return out;
        }
        let global = ds.global;
        let rendered = self.globals.get(global).rendered_containers.clone();
        if !rendered.is_empty() {
            for c in rendered.into_iter().flatten() {
                self.draw_container(c, false, &mut out);
            }
        } else {
            self.draw_container(root, true, &mut out);
        }
        out
    }
    fn draw_container(&mut self, c: usize, recursive: bool, out: &mut Vec<NodeDraw>) {
        let (node, global) = {
            let ct = self.containers.get(c);
            (ct.node, ct.global)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        if !matches!(n.kind, Kind::Root | Kind::None) {
            let groups = self.containers.get(c).groups.clone();
            let count: usize = groups.iter().map(|&g| self.groups.get(g).instances.iter().filter(|&&i| self.instances.get(i).state <= State::Removing).count()).sum();
            // 1.52 begins each group of a node with active instances even
            // when the node is not rendered; tracks keep the group's values.
            if count > 0 && self.runtime == crate::manager::Runtime::V152 && matches!(n.kind, Kind::Track { .. }) {
                for &g in &groups {
                    self.begin_track_group_v152(g);
                }
            }
            let lod = self.globals.get(global).lod;
            let draw_non_matching = !matches!(n.lods.1, 0 | 2);
            if (count > 0 && n.rendered && (lod & n.lods.0) > 0) || draw_non_matching {
                let local_time = self.globals.get(global).updated_frame / 60.;
                let mut nd = NodeDraw { global, node, local_time, groups: Vec::new() };
                let reverse = match n.kind {
                    Kind::Sprite { order, .. } | Kind::Ring { order, .. } => order == 1,
                    _ => false,
                };
                for g in groups {
                    let mut list = self.groups.get(g).instances.clone();
                    if reverse {
                        list.reverse();
                    }
                    let group_params = self.group_params(g, n);
                    let mut params = Vec::new();
                    let mut index = 0;
                    for (k, &i) in list.iter().enumerate() {
                        if self.instances.get(i).state > State::Removing {
                            continue;
                        }
                        let next = list.get(k + 1).copied();
                        if let Some(p) = self.draw_instance(i, next, index, n, &group_params, list.len() as i32) {
                            params.push(p);
                        }
                        index += 1;
                    }
                    nd.groups.push(params);
                }
                out.push(nd);
            }
        }
        if recursive {
            for child in self.containers.get(c).children.clone() {
                self.draw_container(child, true, out);
            }
        }
    }
    /// `BeginRenderingGroup` of ribbons and tracks: UV and the other common
    /// values come from the group's first instance.
    fn group_params(&self, g: usize, n: &crate::node::Node) -> Option<Common> {
        let time_type = match n.kind {
            Kind::Ribbon { time_type, .. } => time_type,
            Kind::Track { time_type, .. } => time_type,
            _ => return None,
        };
        let gr = self.groups.get(g);
        let &first = gr.instances.first()?;
        let i = self.instances.get(first);
        let (living, lived) = if time_type == 0 { (i.living as i32 as f32, i.lived as i32 as f32) } else { (gr.time as i32 as f32, 100.) };
        let mut c = self.common_params(first, n);
        c.uv = std::array::from_fn(|k| self.uv(first, k, living, lived));
        Some(c)
    }
    fn common_params(&self, id: usize, n: &crate::node::Node) -> Common {
        let i = self.instances.get(id);
        let gl = self.globals.get(i.global);
        let rc = &n.renderer;
        Common {
            matrix: i.rendered,
            uv: std::array::from_fn(|k| self.uv(id, k, i.living, i.lived)),
            flipbook: self.flipbook(id),
            alpha_threshold: i.alpha_threshold,
            view_offset: i.translation.view_distance,
            custom: [rc.custom1.get(&i.custom[0], gl.inputs, i.living, i.lived), rc.custom2.get(&i.custom[1], gl.inputs, i.living, i.lived)],
        }
    }
    fn draw_instance(&mut self, id: usize, next: Option<usize>, index: i32, n: &crate::node::Node, group: &Option<Common>, group_count: i32) -> Option<InstanceParams> {
        if !n.rendered {
            return None;
        }
        let (global, sequence) = {
            let i = self.instances.get(id);
            (i.global, i.sequence)
        };
        let lod = self.globals.get(global).lod;
        if (lod & n.lods.0) == 0 && matches!(n.lods.1, 0 | 2) {
            return None;
        }
        if sequence != self.sequence {
            self.update_transform(id, 0.);
        }
        let global_color = self.globals.get(global).global_color;
        let gc = |c: Color| global_color.map_or(c, |g| Color::mul(c, g));
        let i = self.instances.get(id);
        let bound = matches!(n.renderer.color_bind, 1 | 2);
        let bind = |c: Color, p: Color| if bound { Color::mul(c, p) } else { c };
        Some(match &n.kind {
            Kind::Sprite { vertex_colors, corners, .. } => {
                let base = bind(i.original[0], i.color_parent);
                let mut colors = [base; 4];
                if let Some(vc) = vertex_colors {
                    for k in 0..4 {
                        colors[k] = Color::mul(colors[k], vc[k]);
                    }
                }
                InstanceParams::Sprite { c: self.common_params(id, n), colors: colors.map(gc), positions: *corners }
            }
            Kind::Ring { .. } => {
                let colors = [0, 1, 2].map(|k| gc(bind(i.original[k], i.color_parent)));
                let r = &i.ring;
                InstanceParams::Ring {
                    c: self.common_params(id, n),
                    outer: r.outer.current,
                    inner: r.inner.current,
                    angle_start: r.start_angle.current,
                    angle_end: r.end_angle.current,
                    center_ratio: r.center_ratio.current,
                    colors,
                }
            }
            Kind::Model { .. } => InstanceParams::Model { c: self.common_params(id, n), color: gc(bind(i.original[0], i.color_parent)), time: i.living as i32 },
            Kind::Ribbon { vertex_colors, width, .. } => {
                let color = bind(i.original[0], i.color_parent);
                let next_color = next.map_or(color, |nx| {
                    let ni = self.instances.get(nx);
                    bind(ni.original[0], ni.color_parent)
                });
                let mut colors = [color, color, next_color, next_color];
                if let Some([l, r]) = vertex_colors {
                    colors = [Color::mul(colors[0], *l), Color::mul(colors[1], *r), Color::mul(colors[2], *l), Color::mul(colors[3], *r)];
                }
                // Only the first two colours take the global colour.
                colors[0] = gc(colors[0]);
                colors[1] = gc(colors[1]);
                let mut c = group.unwrap_or_default();
                c.matrix = i.rendered;
                InstanceParams::Ribbon { c, count: group_count, index, colors, positions: width.unwrap_or([-0.5, 0.5]) }
            }
            Kind::Track { colors: params, .. } => {
                let gr = self.groups.get(i.group);
                let (time, lived) = (i.living as i32 as f32, i.lived as i32 as f32);
                let fade = crate::params::fade_alpha(&n.renderer, i.living, i.lived, i.removing_time, i.state <= State::Removing);
                let colors = std::array::from_fn(|k| {
                    let mut c = bind(params[k].calculate(&gr.track_colors[k], time, lived), i.color_parent);
                    if fade != 1. {
                        c.0[3] = (c.0[3] as f32 * fade) as u8;
                    }
                    gc(c)
                });
                let mut c = group.unwrap_or_default();
                c.matrix = i.rendered;
                InstanceParams::Track { c, count: group_count, index, colors, sizes: gr.track_sizes }
            }
            Kind::Root | Kind::None => return None,
        })
    }

    /// The renderer parameters of a handle as text, in the format of the
    /// local reference harness (diagnostics and parity tests).
    pub fn debug_draw_text(&mut self, handle: Handle) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        let mat = |s: &mut String, m: &Mat43| {
            for row in m.m {
                for v in row {
                    let _ = write!(s, " {}", g6(v));
                }
            }
        };
        let col = |s: &mut String, c: Color| {
            let _ = write!(s, " {},{},{},{}", c.0[0], c.0[1], c.0[2], c.0[3]);
        };
        let rect = |s: &mut String, r: &Rect| {
            let _ = write!(s, " {},{},{},{}", g6(r.x), g6(r.y), g6(r.w), g6(r.h));
        };
        for nd in self.collect_draw(handle) {
            for group in &nd.groups {
                for p in group {
                    match p {
                        InstanceParams::Sprite { c, colors, .. } => {
                            s.push('S');
                            mat(&mut s, &c.matrix);
                            for k in colors {
                                col(&mut s, *k);
                            }
                            rect(&mut s, &c.uv[0]);
                            let _ = writeln!(s, " {} {}", g6(c.flipbook), g6(c.alpha_threshold));
                        }
                        InstanceParams::Ring { c, outer, inner, angle_start, angle_end, center_ratio, colors } => {
                            s.push('R');
                            mat(&mut s, &c.matrix);
                            let _ = write!(s, " {},{} {},{} {} {} {}", g6(outer.x), g6(outer.y), g6(inner.x), g6(inner.y), g6(*angle_start), g6(*angle_end), g6(*center_ratio));
                            for k in colors {
                                col(&mut s, *k);
                            }
                            rect(&mut s, &c.uv[0]);
                            s.push('\n');
                        }
                        InstanceParams::Model { c, color, time } => {
                            s.push('M');
                            mat(&mut s, &c.matrix);
                            col(&mut s, *color);
                            rect(&mut s, &c.uv[0]);
                            let _ = writeln!(s, " {time}");
                        }
                        InstanceParams::Ribbon { c, count, index, colors, positions } => {
                            let _ = write!(s, "B {count} {index}");
                            mat(&mut s, &c.matrix);
                            for k in colors {
                                col(&mut s, *k);
                            }
                            let _ = write!(s, " {} {}", g6(positions[0]), g6(positions[1]));
                            rect(&mut s, &c.uv[0]);
                            s.push('\n');
                        }
                        InstanceParams::Track { c, count, index, colors, sizes } => {
                            let _ = write!(s, "T {count} {index}");
                            mat(&mut s, &c.matrix);
                            for k in colors {
                                col(&mut s, *k);
                            }
                            let _ = write!(s, " {} {} {}", g6(sizes[0]), g6(sizes[1]), g6(sizes[2]));
                            rect(&mut s, &c.uv[0]);
                            s.push('\n');
                        }
                    }
                }
            }
        }
        s
    }
}

/// C's `%.6g`.
pub fn g6(v: f32) -> String {
    let v = f64::from(v);
    if v == 0. {
        return if v.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    if !v.is_finite() {
        return if v.is_nan() { "nan".into() } else if v > 0. { "inf".into() } else { "-inf".into() };
    }
    let exp = v.abs().log10().floor() as i32;
    let s = format!("{:.*e}", 5, v);
    // Re-derive the exponent after rounding to 6 significant digits.
    let (mant, e) = s.split_once('e').unwrap();
    let e: i32 = e.parse().unwrap();
    let _ = exp;
    if (-4..6).contains(&e) {
        let decimals = (5 - e).max(0) as usize;
        let t = format!("{:.*}", decimals, v);
        let t = if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t };
        t
    } else {
        let m = mant.trim_end_matches('0').trim_end_matches('.');
        format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
    }
}
