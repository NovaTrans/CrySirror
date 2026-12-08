// SPDX-License-Identifier: MPL-2.0
//! Vertex generation of EffekseerRendererCommon (SpriteRendererBase,
//! RingRendererBase, RibbonRendererBase, TrackRendererBase,
//! ModelRendererBase and CommonUtils): world-space triangles with colour and
//! the colour-texture UV, in drawing order, plus the lighting frame of lit
//! batches (`DynamicVertex` normal/tangent, model normals). Other shading
//! inputs are reported per batch instead of approximated.
use crate::draw::{Common, InstanceParams, NodeDraw};
use crate::manager::{Handle, Manager};
use crate::math::Mat43;
use crate::node::{Depth, Kind, Node, TextureUvType};
use crate::render_common::{AlphaBlend, Material, Rect};
use crate::value::Color;
use crate::material::MaterialFile;
use glam::{Mat4, Vec3};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub position: Vec3,
    pub color: [u8; 4],
    pub uv: [f32; 2],
    /// World normal, tangent and binormal as the lit vertex shaders pass
    /// them on (zero outside lit batches): sprites, rings, ribbons and tracks
    /// carry `PackVector3DF` bytes unpacked as `(b / 255 - 0.5) · 2` with
    /// binormal = normal × tangent; models their normalized rotated vectors.
    pub normal: Vec3,
    pub tangent: Vec3,
    pub binormal: Vec3,
    /// Material batches: the second UV set (`DynamicVertex::UV2`; models
    /// use the first) and the instance's custom data.
    pub uv2: [f32; 2],
    pub custom: [[f32; 4]; 2],
    /// Material model vertices: the lengths of the model matrix axes
    /// (`objectScale`).
    pub object_scale: Vec3,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cull {
    Front,
    Back,
    Double,
}
/// Shading inputs a batch uses that texture × colour does not cover.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unsupported {
    pub distortion: bool,
    /// A material file that did not load. As in the original (a null
    /// material), the node draws with the unlit shader over the white proxy
    /// texture.
    pub material_file: bool,
    /// Material code offsetting vertex positions (`worldPositionOffset`),
    /// which hosts apply with `shaders::apply_world_position_offset`.
    pub world_position_offset: bool,
    pub advanced_textures: bool,
    pub flipbook_interpolation: bool,
    pub alpha_cutoff: bool,
    pub falloff: bool,
    pub soft_particle: bool,
    pub procedural_model: bool,
    pub missing_model: bool,
}
impl Unsupported {
    pub fn any(&self) -> bool {
        *self != Unsupported::default()
    }
}
#[derive(Clone, Debug)]
pub struct Batch {
    pub handle: Handle,
    pub node: usize,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// Colour texture path from the effect (relative to the effect file).
    pub texture: Option<String>,
    pub blend: AlphaBlend,
    pub linear: bool,
    pub clamp: bool,
    pub z_test: bool,
    pub z_write: bool,
    pub cull: Cull,
    /// RGB multiplier of the unlit shader (`EmissiveScaling`).
    pub emissive: f32,
    /// The `Lighting` material: vertices carry their lighting frame.
    pub lighting: bool,
    /// Normal map path (`Lighting`), relative to the effect file; None
    /// binds the original's flat normal proxy texture (127, 127, 255, 255).
    pub normal_texture: Option<String>,
    pub normal_linear: bool,
    pub normal_clamp: bool,
    /// A material file node (`RendererMaterialType::File`).
    pub material: Option<MaterialDraw>,
    pub unsupported: Unsupported,
}
impl Batch {
    /// Vertices carry `DynamicVertex` data (lighting frame, UV2, custom data).
    pub fn dynamic(&self) -> bool {
        self.lighting || self.material.is_some()
    }
}
/// The material file and node parameters of a material batch.
#[derive(Clone, Debug)]
pub struct MaterialDraw {
    pub file: Arc<MaterialFile>,
    /// Per declared sampler (material textures up to the slot limit): the
    /// image path relative to the effect file, None for a null texture, and
    /// repeat addressing of its texture unit.
    pub textures: Vec<(Option<String>, bool)>,
    pub uniforms: Vec<[f32; 4]>,
    /// Drawn by the model renderer (UV2 = UV1).
    pub model: bool,
}

/// Camera values the renderer derives (`SetCameraMatrix`).
#[derive(Clone, Copy, Debug)]
struct Cam {
    front: Vec3,
    position: Vec3,
    /// Rows of the inverse camera matrix.
    inverse: [[f32; 4]; 4],
    /// The left-handed system (`!IsRightHand`).
    lh: bool,
}
impl Cam {
    /// The depth-sort direction: the camera front, negated left-handed.
    fn sort_front(&self) -> Vec3 {
        if self.lh { -self.front } else { self.front }
    }
    /// The sign of the lighting-frame normal (`!IsRightHand` negates it).
    fn normal_sign(&self) -> f32 {
        if self.lh { -1. } else { 1. }
    }
}
fn camera(view: &[[f32; 4]; 4]) -> Cam {
    let v = view;
    let f = Vec3::new(v[0][2], v[1][2], v[2][2]);
    let r = Vec3::new(v[0][0], v[1][0], v[2][0]);
    let u = Vec3::new(v[0][1], v[1][1], v[2][1]);
    let local = Vec3::new(-v[3][0], -v[3][1], -v[3][2]);
    let position = r * local.x + u * local.y + f * local.z;
    let len = f.length();
    let front = if len > 0.0001 { f / len } else { Vec3::Z };
    let m = Mat4::from_cols_array_2d(v).inverse();
    let inverse = [m.x_axis.to_array(), m.y_axis.to_array(), m.z_axis.to_array(), m.w_axis.to_array()];
    Cam { front, position, inverse, lh: false }
}

fn fast_scale(m: &mut Mat43, s: f32) {
    for r in 0..3 {
        for c in 0..3 {
            m.m[r][c] *= s;
        }
    }
}
/// `ApplyDepthParameters` on a matrix.
fn depth_matrix(m: &mut Mat43, cam: &Cam, d: &Depth) {
    if d.offset != 0. {
        let mut offset = d.offset;
        if d.scaled_with_particle_scale {
            let s = m.scale_part();
            offset *= (s.x + s.y + s.z) / 3.;
        }
        if d.scaled_with_camera {
            let cl = (m.row(3) - cam.position).length();
            if cl != 0. {
                fast_scale(m, (cl - offset) / cl);
            }
        }
        let dir = (cam.position - m.row(3)).normalize_or_zero();
        m.set_row(3, m.row(3) + dir * offset);
    }
    if d.suppression_of_scaling_by_depth < 1. {
        let cl = (m.row(3) - cam.position).length();
        if cl != 0. {
            fast_scale(m, cl / 32. * (1. - d.suppression_of_scaling_by_depth) + d.suppression_of_scaling_by_depth);
        }
    }
}
/// `ApplyDepthParameters` with separate scale values (billboards).
fn depth_matrix_scaled(m: &mut Mat43, s: Vec3, cam: &Cam, d: &Depth) {
    if d.offset != 0. {
        let mut offset = d.offset;
        if d.scaled_with_particle_scale {
            offset *= (s.x + s.y + s.z) / 3.;
        }
        if d.scaled_with_camera {
            let cl = (m.row(3) - cam.position).length();
            if cl != 0. {
                fast_scale(m, (cl - offset) / cl);
            }
        }
        let dir = (cam.position - m.row(3)).normalize_or_zero();
        m.set_row(3, m.row(3) + dir * offset);
    }
    if d.suppression_of_scaling_by_depth < 1. {
        let cl = (m.row(3) - cam.position).length();
        if cl != 0. {
            fast_scale(m, cl / 32. * (1. - d.suppression_of_scaling_by_depth) + d.suppression_of_scaling_by_depth);
        }
    }
}
/// `ApplyDepthParameters` on translation and scale values (ribbons, tracks).
fn depth_values(t: &mut Vec3, s: &mut Vec3, cam: &Cam, d: &Depth) {
    if d.offset != 0. {
        let mut offset = d.offset;
        if d.scaled_with_particle_scale {
            offset *= (s.x + s.y + s.z) / 3.;
        }
        if d.scaled_with_camera {
            let cl = (*t - cam.position).length();
            if cl != 0. {
                *s *= (cl - offset) / cl;
            }
        }
        let dir = (cam.position - *t).normalize_or_zero();
        *t += dir * offset;
    }
    if d.suppression_of_scaling_by_depth < 1. {
        let cl = (*t - cam.position).length();
        if cl != 0. {
            let scale = cl / 32. * (1. - d.suppression_of_scaling_by_depth) + d.suppression_of_scaling_by_depth;
            // The original multiplies nine times in a nested loop.
            for _ in 0..9 {
                *s *= scale;
            }
        }
    }
}
fn view_offset(m: &mut Mat43, cam: &Cam, distance: f32) {
    let row = |i: usize| Vec3::new(cam.inverse[i][0], cam.inverse[i][1], cam.inverse[i][2]);
    let mut v = row(3) + -row(2) * distance;
    let l = m.row(3);
    v += row(0) * l.x + row(1) * l.y + -row(2) * l.z;
    m.set_row(3, v);
}
/// `CalcBillboard`: the rotation frame (rows R, U, F, translation) and scale.
fn calc_billboard(kind: i32, src: &Mat43, front: Vec3) -> (Mat43, Vec3, Vec3, Vec3) {
    let (s, r, t) = src.srt();
    let (mut rr, mut u, mut f);
    match kind {
        3 => {
            f = front;
            rr = Vec3::Y.cross(f).normalize();
            u = f.cross(rr).normalize();
            let ry = Vec3::new(r.m[0][1], r.m[1][1], r.m[2][1]);
            let c_zx = (ry.dot(ry) - ry.z * ry.z).max(0.).sqrt();
            let (s_z, c_z) = if c_zx.abs() > 0.001 { (ry.x / c_zx, ry.y / c_zx) } else { (0., 1.) };
            let (rt, ut) = (rr, u);
            rr = rt * c_z + ut * s_z;
            u = ut * c_z - rt * s_z;
        }
        1 => {
            u = r.row(1);
            f = front;
            rr = u.cross(f).normalize();
            f = rr.cross(u).normalize();
        }
        _ => {
            f = front;
            rr = Vec3::Y.cross(f).normalize();
            u = f.cross(rr).normalize();
        }
    }
    let mut m = Mat43::IDENTITY;
    m.set_row(0, rr);
    m.set_row(1, u);
    m.set_row(2, f);
    m.set_row(3, t);
    (m, s, rr, f)
}
fn transform(m: &Mat43, p: Vec3) -> Vec3 {
    // TransformVertexes: translation + x·row0 + y·row1 + z·row2.
    m.row(3) + m.row(0) * p.x + m.row(1) * p.y + m.row(2) * p.z
}
fn safe_normalize(v: Vec3) -> Vec3 {
    let l = v.length_squared();
    if l < 0.0001 * 0.0001 { v } else { v * (1. / l.sqrt()) }
}
/// `Vec3f::Normalize` (no zero guard).
fn normalize(v: Vec3) -> Vec3 {
    v / v.length()
}
/// `PackVector3DF` bytes as the lit vertex shader unpacks them. A NaN
/// component packs to 0.
fn packed(v: Vec3) -> Vec3 {
    let q = |x: f32| (((x + 1.) / 2. + 0.5 / 255.) * 255.).clamp(0., 255.) as u8;
    let u = |b: u8| (f32::from(b) / 255. - 0.5) * 2.;
    Vec3::new(u(q(v.x)), u(q(v.y)), u(q(v.z)))
}
/// A `DynamicVertex` lighting frame from its packed normal and tangent.
fn lit(v: &mut Vertex, normal: Vec3, tangent: Vec3) {
    v.normal = packed(normal);
    v.tangent = packed(tangent);
    v.binormal = v.normal.cross(v.tangent);
}
/// `Vec3f::Transform` by the rotation rows of a matrix.
fn rotate(m: &Mat43, v: Vec3) -> Vec3 {
    m.row(0) * v.x + m.row(1) * v.y + m.row(2) * v.z
}

/// `SplineGenerator`.
#[derive(Default)]
pub(crate) struct Spline {
    a: Vec<Vec3>,
    b: Vec<Vec3>,
    c: Vec<Vec3>,
    d: Vec<Vec3>,
    same: Vec<bool>,
}
impl Spline {
    pub(crate) fn add(&mut self, v: Vec3) {
        self.a.push(v);
        if self.a.len() >= 2 {
            let n = self.a.len();
            self.same.push(self.a[n - 1] == self.a[n - 2]);
        }
    }
    pub(crate) fn calculate(&mut self) {
        let n = self.a.len();
        let a = &self.a;
        self.b = vec![Vec3::ZERO; n];
        self.c = vec![Vec3::ZERO; n];
        self.d = vec![Vec3::ZERO; n];
        let mut w = vec![Vec3::ZERO; n];
        let c = &mut self.c;
        for i in 1..n.saturating_sub(1) {
            c[i] = (a[i - 1] + a[i] * -2. + a[i + 1]) * 3.;
        }
        for i in 1..n.saturating_sub(1) {
            let tmp = Vec3::splat(4.) - w[i - 1];
            c[i] = (c[i] - c[i - 1]) / tmp;
            w[i] = Vec3::ONE / tmp;
        }
        let mut i = n.saturating_sub(2);
        while i > 0 {
            c[i] = c[i] - c[i + 1] * w[i];
            i -= 1;
        }
        for i in 0..n.saturating_sub(1) {
            self.d[i] = (c[i + 1] - c[i]) / 3.;
            self.b[i] = a[i + 1] - a[i] - c[i] - self.d[i];
        }
    }
    pub(crate) fn value(&self, t: f32) -> Vec3 {
        let mut j = t.floor() as i32;
        if j < 0 {
            j = 0;
        }
        if j as usize >= self.a.len() {
            j = self.a.len() as i32 - 1;
        }
        let j = j as usize;
        let dt = t - j as f32;
        if j < self.same.len() && self.same[j] {
            return self.a[j];
        }
        self.a[j] + (self.b[j] + (self.c[j] + self.d[j] * dt) * dt) * dt
    }
}

/// Quad indices of the original index buffer: (3,1,0), (3,0,2).
fn push_quads(indices: &mut Vec<u32>, base: u32, quads: u32) {
    for q in 0..quads {
        let o = base + q * 4;
        indices.extend_from_slice(&[o + 3, o + 1, o, o + 3, o, o + 2]);
    }
}
fn lerp_u8(a: u8, b: u8, l: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * l).clamp(0., 255.) as u8
}

impl Manager {
    /// Row-major `SetCameraMatrix`/`SetProjectionMatrix` values.
    pub fn set_camera(&mut self, view: [[f32; 4]; 4], projection: [[f32; 4]; 4]) {
        self.camera.view = Mat4::from_cols_array_2d(&view);
        self.camera.projection = Mat4::from_cols_array_2d(&projection);
    }
    /// `LayerParameter::ViewerPosition` (LODs, rotate-to-viewpoint). The
    /// core does not derive it from the camera; it stays at the origin
    /// unless set.
    pub fn set_viewer_position(&mut self, p: Vec3) {
        self.viewer_position = p;
    }
    fn view_rows(&self) -> [[f32; 4]; 4] {
        self.camera.view.to_cols_array_2d()
    }
    /// The material program inputs at renderer `time` (seconds): the
    /// renderer's camera position and the world-to-clip transform.
    pub fn shading_frame(&self, time: f32) -> crate::shaders::Frame {
        let cam = camera(&self.view_rows());
        crate::shaders::Frame { time, camera_position: cam.position, clip: self.camera.projection * self.camera.view }
    }
    /// The batches of a handle in drawing order (`DrawHandle`).
    pub fn render(&mut self, handle: Handle) -> Vec<Batch> {
        let mut cam = camera(&self.view_rows());
        cam.lh = self.coordinate_system == crate::coordinate::CoordinateSystem::Lh;
        let nodes = self.collect_draw(handle);
        let mut out = Vec::new();
        for nd in nodes {
            let effect = self.global_effects[nd.global].clone().unwrap();
            let n = &effect.effect.nodes[nd.node];
            let rc = &n.renderer;
            let mut un = Unsupported {
                distortion: rc.material == Material::BackDistortion || rc.distortion,
                advanced_textures: rc.textures[2..].iter().any(|&t| t >= 0),
                flipbook_interpolation: matches!(rc.uvs[0], crate::render_common::Uv::Animation { interpolate: true, .. }),
                alpha_cutoff: rc.cutoff.as_ref().is_some_and(|c| !matches!(c.kind, crate::render_common::AlphaCutoff::None)),
                falloff: rc.falloff.is_some(),
                soft_particle: n.depth.soft_particle != 0.,
                ..Default::default()
            };
            let images = if un.distortion { &effect.effect.paths.distortion_images } else { &effect.effect.paths.images };
            let texture = usize::try_from(rc.textures[0]).ok().filter(|_| rc.material != Material::File).and_then(|i| images.get(i)).cloned();
            let lighting = rc.material == Material::Lighting;
            let mut material = None;
            if rc.material == Material::File {
                match effect.material(rc.material_index) {
                    None => un.material_file = true,
                    // `StandardRenderer`: a node whose uniform or texture
                    // count (at most 16) differs from the material's draws
                    // nothing. MZ's loader counts at most the declared
                    // texture slots of a material (its 7-texture test
                    // material draws).
                    Some(file)
                        if rc.material_uniforms.len().min(16) == file.uniforms.len()
                            && rc.material_textures.len().min(16) == file.textures.len().min(crate::shaders::MATERIAL_TEXTURE_SLOTS) =>
                    {
                        un.world_position_offset = file.offsets_positions();
                        let paths = &effect.effect.paths;
                        let textures = file.textures[..file.textures.len().min(crate::shaders::MATERIAL_TEXTURE_SLOTS)]
                            .iter()
                            .map(|t| {
                                let unit = usize::try_from(t.index).ok();
                                let image = unit.and_then(|u| rc.material_textures.get(u)).and_then(|&(kind, i)| {
                                    let list = if kind == 1 { &paths.normal_images } else { &paths.images };
                                    usize::try_from(i).ok().and_then(|i| list.get(i)).cloned()
                                });
                                (image, unit.and_then(|u| file.textures.get(u)).is_none_or(|t| t.repeat))
                            })
                            .collect();
                        material = Some(MaterialDraw {
                            file: file.clone(),
                            textures,
                            uniforms: rc.material_uniforms.clone(),
                            model: matches!(n.kind, Kind::Model { .. }),
                        });
                    }
                    Some(_) => continue,
                }
            }
            let normal_texture = usize::try_from(rc.textures[1]).ok().filter(|_| lighting).and_then(|i| effect.effect.paths.normal_images.get(i)).cloned();
            let mut batch = Batch {
                handle,
                node: nd.node,
                vertices: Vec::new(),
                indices: Vec::new(),
                texture,
                blend: rc.blend,
                linear: rc.linear[0],
                clamp: rc.clamp[0],
                z_test: rc.z_test,
                z_write: rc.z_write,
                cull: Cull::Double,
                // 1.52 shaders have no emissive scaling.
                emissive: if self.runtime != crate::manager::Runtime::V152 && matches!(rc.material, Material::Default | Material::Lighting) { rc.emissive_scaling } else { 1. },
                lighting,
                normal_texture,
                normal_linear: rc.linear[1],
                normal_clamp: rc.clamp[1],
                material,
                unsupported: Unsupported::default(),
            };
            match &n.kind {
                Kind::Sprite { billboard, .. } => sprites(&mut batch, &nd, n, *billboard, &cam),
                Kind::Ring { billboard, vertex_count, fades, .. } => rings(&mut batch, &nd, n, *billboard, *vertex_count, *fades, &cam),
                Kind::Ribbon { uv, viewpoint_dependent, spline_division, .. } => {
                    for g in &nd.groups {
                        ribbon(&mut batch, g, n, uv, *viewpoint_dependent, (*spline_division).max(1), &cam);
                    }
                }
                Kind::Track { uv, spline_division, smoothing, .. } => {
                    for g in &nd.groups {
                        track(&mut batch, g, n, uv, (*spline_division).max(1), *smoothing == 1, &cam);
                    }
                }
                Kind::Model { procedural, index, billboard, culling, .. } => {
                    batch.cull = match culling {
                        0 => Cull::Front,
                        1 => Cull::Back,
                        _ => Cull::Double,
                    };
                    match effect.model(*procedural, *index) {
                        Some(model) => models(&mut batch, &nd, n, &model, *billboard, effect.effect.magnification, &cam),
                        None => {
                            if *procedural {
                                un.procedural_model = true;
                            } else {
                                un.missing_model = true;
                            }
                        }
                    }
                }
                Kind::Root | Kind::None => {}
            }
            batch.unsupported = un;
            if !batch.indices.is_empty() || un.any() {
                out.push(batch);
            }
        }
        out
    }
}

fn instances<'a>(nd: &'a NodeDraw) -> impl Iterator<Item = &'a InstanceParams> {
    nd.groups.iter().flatten()
}
/// Instances sorted by depth when the node asks for it (`EndRendering_`).
fn sorted<'a>(nd: &'a NodeDraw, z_sort: i32, front: Vec3) -> Vec<&'a InstanceParams> {
    let mut list: Vec<&InstanceParams> = instances(nd).collect();
    if z_sort != 0 {
        let key = |p: &&InstanceParams| p.common().matrix.row(3).dot(front);
        if z_sort == 1 {
            list.sort_by(|a, b| key(a).total_cmp(&key(b)));
        } else {
            list.sort_by(|a, b| key(b).total_cmp(&key(a)));
        }
    }
    list
}

fn sprites(batch: &mut Batch, nd: &NodeDraw, n: &Node, billboard: i32, cam: &Cam) {
    let view_offset_enabled = matches!(n.translation, crate::transform::Translation::ViewOffset { .. });
    for p in sorted(nd, n.depth.z_sort, cam.sort_front()) {
        let InstanceParams::Sprite { c, colors, positions } = p else { continue };
        let uv = c.uv[0];
        let uvs = [[uv.x, uv.y + uv.h], [uv.x + uv.w, uv.y + uv.h], [uv.x, uv.y], [uv.x + uv.w, uv.y]];
        let mut pos: [Vec3; 4] = std::array::from_fn(|i| Vec3::new(positions[i].x, positions[i].y, 0.));
        // Lighting frame (normal, tangent): the billboard F and R, or a fixed
        // sprite's normalized Z and X matrix rows.
        let frame: (Vec3, Vec3);
        if matches!(billboard, 0 | 1 | 3) {
            let mut inst = c.matrix;
            if view_offset_enabled {
                view_offset(&mut inst, cam, c.view_offset);
            }
            let (mut rot, s, r, f) = calc_billboard(billboard, &inst, cam.front);
            for v in &mut pos {
                v.x *= s.x;
                v.y *= s.y;
            }
            depth_matrix_scaled(&mut rot, s, cam, &n.depth);
            for v in &mut pos {
                *v = transform(&rot, *v);
            }
            frame = (f * cam.normal_sign(), r);
        } else {
            let mut m = c.matrix;
            if view_offset_enabled {
                view_offset(&mut m, cam, c.view_offset);
            }
            depth_matrix(&mut m, cam, &n.depth);
            for v in &mut pos {
                *v = m.transform_point(*v);
            }
            frame = (normalize(m.row(2)) * cam.normal_sign(), normalize(m.row(0)));
        }
        let base = batch.vertices.len() as u32;
        for i in 0..4 {
            let mut v = Vertex { position: pos[i], color: colors[i].0, uv: uvs[i], ..Default::default() };
            if batch.dynamic() {
                lit(&mut v, frame.0, frame.1);
                v.uv2 = [[0., 1.], [1., 1.], [0., 0.], [1., 0.]][i];
                v.custom = c.custom;
            }
            batch.vertices.push(v);
        }
        push_quads(&mut batch.indices, base, 1);
    }
}

#[allow(clippy::too_many_arguments)]
fn rings(batch: &mut Batch, nd: &NodeDraw, n: &Node, billboard: i32, vertex_count: i32, fades: [f32; 2], cam: &Cam) {
    let view_offset_enabled = matches!(n.translation, crate::transform::Translation::ViewOffset { .. });
    let vc = vertex_count.max(1);
    for p in sorted(nd, 0, cam.front) {
        let InstanceParams::Ring { c, outer, inner, angle_start, angle_end, center_ratio, colors } = p else { continue };
        let mat = if matches!(billboard, 0 | 1 | 3) {
            let mut inst = c.matrix;
            if view_offset_enabled {
                view_offset(&mut inst, cam, c.view_offset);
            }
            let (mut m, s, _, _) = calc_billboard(billboard, &inst, cam.front);
            depth_matrix_scaled(&mut m, s, cam, &n.depth);
            Mat43::scaling(s).mul(&m)
        } else {
            let mut m = c.matrix;
            if view_offset_enabled {
                view_offset(&mut m, cam, c.view_offset);
            }
            depth_matrix(&mut m, cam, &n.depth);
            m
        };
        let circle = angle_end - angle_start;
        let step_degree = circle / vc as f32;
        let step = step_degree / 180. * 3.141592;
        let begin = (angle_start + 90.) / 180. * 3.141592;
        let (outer_r, inner_r) = (outer.x, inner.x);
        let center_r = inner_r + (outer_r - inner_r) * center_ratio;
        let (outer_h, inner_h) = (outer.y, inner.y);
        let center_h = inner_h + (outer_h - inner_h) * center_ratio;
        let [oc, cc, ic] = *colors;
        let (mut outer_color, mut center_color, mut inner_color) = (oc, cc, ic);
        if fades[0] > 0. {
            outer_color.0[3] = 0;
            inner_color.0[3] = 0;
            center_color.0[3] = 0;
        }
        let (step_c, step_s) = (step.cos(), step.sin());
        let (mut cos_, mut sin_) = (begin.cos(), begin.sin());
        let uv = c.uv[0];
        let mut uv_cur = uv.x;
        let uv_step = uv.w / vc as f32;
        let (v1, v2, v3) = (uv.y, uv.y + uv.h * 0.5, uv.y + uv.h);
        // ZFixedTransformBlock: (translation + row2·z) + row0·x + row1·y.
        let zt = |z: f32, x: f32, y: f32| mat.row(3) + mat.row(2) * z + mat.row(0) * x + mat.row(1) * y;
        let mut outer_cur = zt(outer_h, cos_ * outer_r, sin_ * outer_r);
        let mut inner_cur = zt(inner_h, cos_ * inner_r, sin_ * inner_r);
        let mut center_cur = zt(center_h, cos_ * center_r, sin_ * center_r);
        let mut degree = 0f32;
        let local = |c: f32, s: f32, r: f32, h: f32| Vec3::new(c * r, s * r, h);
        let (mut uv2_cur, uv2_step) = (0f32, 1. / vc as f32);
        for _ in 0..vc {
            let (old_c, old_s) = (cos_, sin_);
            let t = cos_ * step_c - sin_ * step_s;
            sin_ = sin_ * step_c + cos_ * step_s;
            cos_ = t;
            let outer_next = zt(outer_h, cos_ * outer_r, sin_ * outer_r);
            let inner_next = zt(inner_h, cos_ * inner_r, sin_ * inner_r);
            let center_next = zt(center_h, cos_ * center_r, sin_ * center_r);
            degree = (degree + step_degree).min(circle);
            let mut alpha = 1.;
            if degree < fades[0] {
                alpha = degree / fades[0];
            } else if degree > circle - fades[1] {
                alpha = 1. - (degree - (circle - fades[1])) / fades[1];
            }
            let (mut on, mut inn, mut cn) = (oc, ic, cc);
            if alpha != 1. {
                on.0[3] = (f32::from(on.0[3]) * alpha) as u8;
                inn.0[3] = (f32::from(inn.0[3]) * alpha) as u8;
                cn.0[3] = (f32::from(cn.0[3]) * alpha) as u8;
            }
            let uv_next = uv_cur + uv_step;
            let base = batch.vertices.len() as u32;
            let vx = |p: Vec3, c: Color, u: f32, v: f32| Vertex { position: p, color: c.0, uv: [u, v], ..Default::default() };
            let mut quad = [
                vx(outer_cur, outer_color, uv_cur, v1),
                vx(center_cur, center_color, uv_cur, v2),
                vx(outer_next, on, uv_next, v1),
                vx(center_next, cn, uv_next, v2),
                vx(center_cur, center_color, uv_cur, v2),
                vx(inner_cur, inner_color, uv_cur, v3),
                vx(center_next, cn, uv_next, v2),
                vx(inner_next, inn, uv_next, v3),
            ];
            if batch.dynamic() {
                // Local outer tangents around the current and next points,
                // binormals inner - outer, then the matrix rotation.
                let back_c = old_c * step_c - old_s * -step_s;
                let back_s = old_s * step_c + old_c * -step_s;
                let (nn_c, nn_s) = (cos_ * step_c - sin_ * step_s, sin_ * step_c + cos_ * step_s);
                let outer_before = local(back_c, back_s, outer_r, outer_h);
                let outer_l = local(old_c, old_s, outer_r, outer_h);
                let outer_next_l = local(cos_, sin_, outer_r, outer_h);
                let outer_nn = local(nn_c, nn_s, outer_r, outer_h);
                let t0 = normalize(outer_l - outer_before);
                let t1 = normalize(outer_next_l - outer_l);
                let t2 = normalize(outer_nn - outer_next_l);
                let (tc, tn) = ((t0 + t1) / 2., (t1 + t2) / 2.);
                let bc = local(old_c, old_s, inner_r, inner_h) - outer_l;
                let bn = local(cos_, sin_, inner_r, inner_h) - outer_next_l;
                let nc = normalize(rotate(&mat, tc.cross(bc) * cam.normal_sign()));
                let nn = normalize(rotate(&mat, tn.cross(bn) * cam.normal_sign()));
                let (tc, tn) = (normalize(rotate(&mat, tc)), normalize(rotate(&mat, tn)));
                // UV2: the unit grid of the ring.
                let (u0, u1) = (uv2_cur, uv2_cur + uv2_step);
                let uv2 = [[u0, 0.], [u0, 0.5], [u1, 0.], [u1, 0.5], [u0, 0.5], [u0, 1.], [u1, 0.5], [u1, 1.]];
                for (k, v) in quad.iter_mut().enumerate() {
                    if matches!(k, 0 | 1 | 4 | 5) {
                        lit(v, nc, tc);
                    } else {
                        lit(v, nn, tn);
                    }
                    v.uv2 = uv2[k];
                    v.custom = c.custom;
                }
            }
            batch.vertices.extend_from_slice(&quad);
            push_quads(&mut batch.indices, base, 2);
            outer_cur = outer_next;
            inner_cur = inner_next;
            center_cur = center_next;
            uv_cur = uv_next;
            uv2_cur += uv2_step;
            outer_color = on;
            inner_color = inn;
            center_color = cn;
        }
    }
}

/// `AssignUVs` (colour texture) for a strip of `quads` quads with
/// `x` coordinates per quad corner column.
/// `unit` assigns the second UV set (`AssignUVs<VERTEX, 1>`) over the unit
/// rectangle.
fn strip_uvs(uv_type: &TextureUvType, group: &[&Common], div: i32, count: i32, unit: bool, xs: impl Fn(&Rect) -> Vec<f32>) -> Vec<(Vec<f32>, f32, f32)> {
    let mut out = Vec::new();
    let n = group.len();
    for (lp, c) in group.iter().enumerate().take(n.saturating_sub(1)) {
        let uv = if unit { Rect { x: 0., y: 0., w: 1., h: 1. } } else { c.uv[0] };
        let index = lp as i32;
        let x = xs(&uv);
        for sp in 0..div {
            let (y1, y2) = if !uv_type.tile {
                let p1 = (index * div + sp) as f32 / ((count - 1) * div) as f32;
                let p2 = (index * div + sp + 1) as f32 / ((count - 1) * div) as f32;
                (uv.y + p1 * uv.h, uv.y + p2 * uv.h)
            } else if lp < uv_type.edge_tail.max(0) as usize {
                let (b, e) = (uv.y, uv.y + uv.h * uv_type.loop_begin);
                let p1 = (index * div + sp) as f32 / (uv_type.edge_tail * div) as f32;
                let p2 = (index * div + sp + 1) as f32 / (uv_type.edge_tail * div) as f32;
                (b + (e - b) * p1, b + (e - b) * p2)
            } else if lp as i32 >= count - 1 - uv_type.edge_head {
                let (b, e) = (uv.y + uv.h * uv_type.loop_end, uv.y + uv.h);
                let k = index - (count - 1 - uv_type.edge_head);
                let p1 = (k * div + sp) as f32 / (uv_type.edge_head * div) as f32;
                let p2 = (k * div + sp + 1) as f32 / (uv_type.edge_head * div) as f32;
                (b + (e - b) * p1, b + (e - b) * p2)
            } else {
                let (b, e) = (uv.y + uv.h * uv_type.loop_begin, uv.y + uv.h * uv_type.loop_end);
                let p1 = sp as f32 / div as f32;
                let p2 = (sp + 1) as f32 / div as f32;
                (b + (e - b) * p1, b + (e - b) * p2)
            };
            out.push((x.clone(), y1, y2));
        }
    }
    out
}

fn ribbon(batch: &mut Batch, group: &[InstanceParams], n: &Node, uv_type: &TextureUvType, viewpoint: bool, div: i32, cam: &Cam) {
    let count = group.len() as i32;
    if count < 2 {
        return;
    }
    let view_offset_enabled = matches!(n.translation, crate::transform::Translation::ViewOffset { .. });
    let srt = |c: &Common| -> (Vec3, Mat43, Vec3) {
        let mut m = c.matrix;
        if view_offset_enabled {
            view_offset(&mut m, cam, c.view_offset);
        }
        let (mut s, r, mut t) = m.srt();
        depth_values(&mut t, &mut s, cam, &n.depth);
        (s, r, t)
    };
    let points: Vec<(&Common, [Color; 4], [f32; 2])> = group
        .iter()
        .filter_map(|p| match p {
            InstanceParams::Ribbon { c, colors, positions, .. } => Some((c, *colors, *positions)),
            _ => None,
        })
        .collect();
    let mut left = Spline::default();
    let mut right = Spline::default();
    let rot_frame = |r: &Mat43, t: Vec3, y_bug: bool| -> Mat43 {
        // The spline path takes U = (r.X.y, r.Y.y, r.X.y) as the original.
        let u = if y_bug { Vec3::new(r.m[1][0], r.m[1][1], r.m[1][0]) } else { r.row(1) };
        let mut f = (-cam.front).normalize();
        let rr = u.cross(f).normalize();
        f = rr.cross(u).normalize();
        let mut m = Mat43::IDENTITY;
        m.set_row(0, -rr);
        m.set_row(1, u);
        m.set_row(2, f);
        m.set_row(3, t);
        m
    };
    if div > 1 {
        for (c, _, pos) in &points {
            let (mut pl, mut pr) = (Vec3::new(pos[0], 0., 0.), Vec3::new(pos[1], 0., 0.));
            if viewpoint {
                let (s, r, t) = srt(c);
                pl.x *= s.x;
                pr.x *= s.x;
                let m = rot_frame(&r, t, true);
                pl = m.transform_point(pl);
                pr = m.transform_point(pr);
            } else {
                let mut m = c.matrix;
                if view_offset_enabled {
                    view_offset(&mut m, cam, c.view_offset);
                }
                depth_matrix(&mut m, cam, &n.depth);
                pl = m.transform_point(pl);
                pr = m.transform_point(pr);
            }
            left.add(pl);
            right.add(pr);
        }
        left.calculate();
        right.calculate();
    }
    // Points along the strip: (left, right, colours).
    let mut strip: Vec<(Vertex, Vertex)> = Vec::new();
    for (index, (c, colors, pos)) in points.iter().enumerate() {
        for sp in 0..div {
            let is_last = index as i32 == count - 1;
            let percent = sp as f32 / div as f32;
            let (mut l, mut r, cl, cr);
            if div > 1 {
                l = left.value(index as f32 + sp as f32 / div as f32);
                r = right.value(index as f32 + sp as f32 / div as f32);
                cl = Color::lerp(colors[0], colors[2], percent);
                cr = Color::lerp(colors[1], colors[3], percent);
            } else {
                l = Vec3::new(pos[0], 0., 0.);
                r = Vec3::new(pos[1], 0., 0.);
                cl = colors[0];
                cr = colors[1];
                if viewpoint {
                    let (s, rot, t) = srt(c);
                    l.x *= s.x;
                    r.x *= s.x;
                    let m = rot_frame(&rot, t, false);
                    l = m.transform_point(l);
                    r = m.transform_point(r);
                } else {
                    let mut m = c.matrix;
                    if view_offset_enabled {
                        view_offset(&mut m, cam, c.view_offset);
                    }
                    depth_matrix(&mut m, cam, &n.depth);
                    l = m.transform_point(l);
                    r = m.transform_point(r);
                }
            }
            strip.push((Vertex { position: l, color: cl.0, ..Default::default() }, Vertex { position: r, color: cr.0, ..Default::default() }));
            if is_last {
                break;
            }
        }
    }
    if batch.dynamic() {
        // Per strip point: tangent right - left, axis along the right edge.
        let mut axis_before = Vec3::ZERO;
        let total = strip.len();
        for i in 0..total {
            let axis = if i == 0 {
                axis_before = safe_normalize(strip.get(1).map_or(Vec3::ZERO, |s| s.1.position) - strip[0].1.position);
                axis_before
            } else if i == total - 1 {
                axis_before
            } else {
                let old = axis_before;
                axis_before = safe_normalize(strip[i + 1].1.position - strip[i].1.position);
                safe_normalize((axis_before + old) / 2.)
            };
            let (l, r) = &mut strip[i];
            let tangent = safe_normalize(r.position - l.position);
            let normal = safe_normalize(axis.cross(tangent)) * cam.normal_sign();
            lit(l, normal, tangent);
            lit(r, normal, tangent);
        }
    }
    let commons: Vec<&Common> = points.iter().map(|p| p.0).collect();
    let uvs = strip_uvs(uv_type, &commons, div, count, false, |uv| vec![uv.x, uv.x + uv.w]);
    let uv2s = strip_uvs(uv_type, &commons, div, count, true, |uv| vec![uv.x, uv.x + uv.w]);
    for (q, ((x, y1, y2), (x2, z1, z2))) in uvs.iter().zip(&uv2s).enumerate() {
        if q + 1 >= strip.len() {
            break;
        }
        let (a, b) = (strip[q], strip[q + 1]);
        let base = batch.vertices.len() as u32;
        let mut quad = [
            Vertex { uv: [x[0], *y1], uv2: [x2[0], *z1], ..a.0 },
            Vertex { uv: [x[1], *y1], uv2: [x2[1], *z1], ..a.1 },
            Vertex { uv: [x[0], *y2], uv2: [x2[0], *z2], ..b.0 },
            Vertex { uv: [x[1], *y2], uv2: [x2[1], *z2], ..b.1 },
        ];
        if batch.dynamic() {
            // Each quad carries the custom data of its first instance.
            let custom = commons[q / div as usize].custom;
            for v in &mut quad {
                v.custom = custom;
            }
        }
        batch.vertices.extend_from_slice(&quad);
        push_quads(&mut batch.indices, base, 1);
    }
}

fn track(batch: &mut Batch, group: &[InstanceParams], n: &Node, uv_type: &TextureUvType, div: i32, smoothing: bool, cam: &Cam) {
    let count = group.len() as i32;
    if count < 2 {
        return;
    }
    let view_offset_enabled = matches!(n.translation, crate::transform::Translation::ViewOffset { .. });
    let points: Vec<(&Common, [Color; 6], [f32; 3])> = group
        .iter()
        .filter_map(|p| match p {
            InstanceParams::Track { c, colors, sizes, .. } => Some((c, *colors, *sizes)),
            _ => None,
        })
        .collect();
    let mut rotations: Vec<[f32; 4]> = Vec::new();
    if smoothing {
        let mut temp = Vec::with_capacity(points.len());
        for i in 0..points.len() {
            let t = |k: usize| points[k].0.matrix.row(3);
            let axis = if i == 0 {
                t(1) - t(0)
            } else if i == points.len() - 1 {
                t(i) - t(i - 1)
            } else {
                t(i + 1) - t(i - 1)
            };
            let mut u = safe_normalize(axis);
            let f = cam.front;
            let r = safe_normalize(u.cross(f));
            u = f.cross(r);
            // Mat44f with X=R, Y=U, Z=F transposed: rows R, U, F.
            let mut m = Mat43::IDENTITY;
            m.set_row(0, r);
            m.set_row(1, u);
            m.set_row(2, f);
            let mut q = m.quaternion();
            let len = q.iter().map(|v| v * v).sum::<f32>().sqrt() + 0.00001;
            q = q.map(|v| v / len);
            temp.push(q);
        }
        rotations = temp.clone();
        for i in 1..points.len() - 1 {
            let q1 = Mat43::slerp(temp[i - 1], temp[i + 1], 0.5);
            rotations[i] = Mat43::slerp(q1, temp[i], 2. / 3.);
        }
    }
    let mut spline = Spline::default();
    if div > 1 {
        for (c, _, _) in &points {
            let mut m = c.matrix;
            if view_offset_enabled {
                view_offset(&mut m, cam, c.view_offset);
            }
            depth_matrix(&mut m, cam, &n.depth);
            spline.add(m.row(3));
        }
        spline.calculate();
    }
    // Per strip point: half widths × scale, centre, colours.
    let mut strip: Vec<(f32, f32, Vec3, [Color; 3])> = Vec::new();
    for (index, (c, colors, sizes)) in points.iter().enumerate() {
        for sp in 0..div {
            let mut m = c.matrix;
            if view_offset_enabled {
                view_offset(&mut m, cam, c.view_offset);
            }
            let (mut s, _r, mut t) = m.srt();
            depth_values(&mut t, &mut s, cam, &n.depth);
            let index_i = index as i32;
            let is_last = index_i == count - 1;
            let percent = (index_i * div + sp) as f32 / ((count - 1) * div) as f32;
            let [cl, cc, cr, clm, ccm, crm] = *colors;
            let (size, l) = if index_i < count / 2 {
                let l = percent * 2.;
                (sizes[0] + (sizes[1] - sizes[0]) * l, l)
            } else {
                let l = 1. - (percent * 2. - 1.);
                (sizes[2] + (sizes[1] - sizes[2]) * l, l)
            };
            let mix = |a: Color, b: Color| Color(std::array::from_fn(|k| lerp_u8(a.0[k], b.0[k], l)));
            let center = if div > 1 { spline.value(index as f32 + sp as f32 / div as f32) } else { t };
            strip.push(((-size / 2.) * s.x, (size / 2.) * s.x, center, [mix(cl, clm), mix(cc, ccm), mix(cr, crm)]));
            if is_last {
                break;
            }
        }
    }
    // Orientation per strip point.
    let total = strip.len();
    let mut axis_before = Vec3::ZERO;
    let mut placed: Vec<[Vertex; 3]> = Vec::with_capacity(total);
    for i in 0..total {
        let (lx, rx, pos, cols) = strip[i];
        let axis = if i == 0 {
            let a = safe_normalize(strip.get(1).map_or(pos, |s| s.2) - pos);
            axis_before = a;
            a
        } else if i == total - 1 {
            axis_before
        } else {
            let old = axis_before;
            let a = safe_normalize(strip[i + 1].2 - pos);
            axis_before = a;
            (axis_before + old) / 2.
        };
        let (l, r) = if smoothing {
            let q = if i == total - 1 {
                *rotations.last().unwrap()
            } else {
                let (inst, spl) = (i / div as usize, i % div as usize);
                Mat43::slerp(rotations[inst], rotations[inst + 1], spl as f32 / div as f32)
            };
            let rdir = quat_rotate(Vec3::new(-1., 0., 0.), q);
            (rdir * lx + pos, rdir * rx + pos)
        } else {
            let rr = safe_normalize(axis.cross(cam.front));
            (-rr * lx + pos, -rr * rx + pos)
        };
        let v = |p: Vec3, c: Color| Vertex { position: p, color: c.0, ..Default::default() };
        let mut point = [v(l, cols[0]), v(pos, cols[1]), v(r, cols[2])];
        if batch.dynamic() {
            let tangent = safe_normalize(l - r);
            let normal = safe_normalize(tangent.cross(axis)) * cam.normal_sign();
            for v in &mut point {
                lit(v, normal, tangent);
            }
        }
        placed.push(point);
    }
    let commons: Vec<&Common> = points.iter().map(|p| p.0).collect();
    // The tiled middle section's centre column repeats the offset, as the original.
    let uvs = strip_uvs(uv_type, &commons, div, count, false, |uv| vec![uv.x, uv.x + uv.w * 0.5, uv.x + uv.w]);
    let uv2s = strip_uvs(uv_type, &commons, div, count, true, |uv| vec![uv.x, uv.x + uv.w * 0.5, uv.x + uv.w]);
    let mut q = 0;
    for (lp, _) in commons.iter().enumerate().take(commons.len() - 1) {
        for _ in 0..div {
            if q + 1 >= placed.len() || q >= uvs.len() {
                break;
            }
            let (x, y1, y2) = &uvs[q];
            let (w, z1, z2) = &uv2s[q];
            let (mut x2, mut w2) = (x[1], w[1]);
            if uv_type.tile && lp >= uv_type.edge_tail.max(0) as usize && (lp as i32) < count - 1 - uv_type.edge_head {
                let uv = commons[lp].uv[0];
                x2 = uv.x + uv.x + uv.w * 0.5;
                w2 = 0.5;
            }
            let (a, b) = (placed[q], placed[q + 1]);
            let base = batch.vertices.len() as u32;
            let mut quads = [
                Vertex { uv: [x[0], *y1], uv2: [w[0], *z1], ..a[0] },
                Vertex { uv: [x2, *y1], uv2: [w2, *z1], ..a[1] },
                Vertex { uv: [x[0], *y2], uv2: [w[0], *z2], ..b[0] },
                Vertex { uv: [x2, *y2], uv2: [w2, *z2], ..b[1] },
                Vertex { uv: [x2, *y1], uv2: [w2, *z1], ..a[1] },
                Vertex { uv: [x[2], *y1], uv2: [w[2], *z1], ..a[2] },
                Vertex { uv: [x2, *y2], uv2: [w2, *z2], ..b[1] },
                Vertex { uv: [x[2], *y2], uv2: [w[2], *z2], ..b[2] },
            ];
            if batch.dynamic() {
                for v in &mut quads {
                    v.custom = commons[lp].custom;
                }
            }
            batch.vertices.extend_from_slice(&quads);
            push_quads(&mut batch.indices, base, 2);
            q += 1;
        }
    }
}
/// `Quaternionf::Transform`.
fn quat_rotate(v: Vec3, q: [f32; 4]) -> Vec3 {
    let m = Mat43::from_quaternion(q);
    // Mat43 rows are the transposed axes; the quaternion transform is M·v.
    Vec3::new(m.m[0][0] * v.x + m.m[1][0] * v.y + m.m[2][0] * v.z, m.m[0][1] * v.x + m.m[1][1] * v.y + m.m[2][1] * v.z, m.m[0][2] * v.x + m.m[1][2] * v.y + m.m[2][2] * v.z)
}

fn models(batch: &mut Batch, nd: &NodeDraw, n: &Node, model: &crate::model::Model, billboard: i32, magnification: f32, cam: &Cam) {
    let view_offset_enabled = matches!(n.translation, crate::transform::Translation::ViewOffset { .. });
    if model.frames.is_empty() {
        return;
    }
    for p in sorted(nd, n.depth.z_sort, cam.sort_front()) {
        let InstanceParams::Model { c, color, time } = p else { continue };
        let mut m = if billboard == 2 {
            c.matrix
        } else {
            let (rot, s, _, _) = calc_billboard(billboard, &c.matrix, cam.front);
            Mat43::scaling(s).mul(&rot)
        };
        if magnification != 1. {
            m = Mat43::scaling(Vec3::splat(magnification)).mul(&m);
        }
        if cam.lh {
            m = Mat43::scaling(Vec3::new(1., 1., -1.)).mul(&m);
        }
        if view_offset_enabled {
            view_offset(&mut m, cam, c.view_offset);
        }
        depth_matrix(&mut m, cam, &n.depth);
        let frame = &model.frames[(*time).rem_euclid(model.frames.len() as i32) as usize];
        let uv = c.uv[0];
        let base = batch.vertices.len() as u32;
        for v in &frame.vertices {
            let col = Color::mul(v.color, *color);
            let mut out = Vertex { position: m.transform_point(v.position), color: col.0, uv: [v.uv.x * uv.w + uv.x, v.uv.y * uv.h + uv.y], ..Default::default() };
            if batch.dynamic() {
                out.custom = c.custom;
                out.object_scale = Vec3::new(m.row(0).length(), m.row(1).length(), m.row(2).length());
                out.normal = normalize(rotate(&m, v.normal));
                out.binormal = normalize(rotate(&m, v.binormal));
                out.tangent = normalize(rotate(&m, v.tangent));
            }
            batch.vertices.push(out);
        }
        for f in &frame.faces {
            if f.iter().all(|&i| i >= 0 && (i as usize) < frame.vertices.len()) {
                batch.indices.extend(f.iter().map(|&i| base + i as u32));
            }
        }
    }
}
