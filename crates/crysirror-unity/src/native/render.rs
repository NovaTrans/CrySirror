// SPDX-License-Identifier: MPL-2.0
//! Presentation of the engine state: camera clears and the UI canvases as
//! ordered ProjectedMesh layers. Canvas renderers are drawn in hierarchy
//! order per sorting group (root canvases and nested canvases that override
//! sorting), with CanvasGroup alpha, RectMask2D clip rects and stencil
//! `Mask` regions applied on the CPU, then the last IMGUI Repaint on top.
//! Textures are referenced by instance id;
//! the player uploads changed pixels before submitting the batch.
pub(crate) mod static_world;
pub(crate) mod skybox;

use super::{
    Engine, R,
    bind::{
        camera, material, props,
        ui::{CLASS_CANVAS, CLASS_CANVAS_GROUP, CLASS_CANVAS_RENDERER, component},
    },
    world::{Kind, World},
};
use crysirror_dotnet::clr::Runtime;
use crysirror_scene::projected_mesh::{Part, Vertex};
use glam::{Mat4, Vec2, Vec3, Vec4};

/// One textured part; `texture` is an instance id (None draws white).
pub(crate) struct DrawPart {
    pub texture: Option<i32>,
    pub part: Part,
    /// Diagnostic label (GameObject path) when draw reports are enabled.
    pub label: Option<String>,
}

/// `CRYSIRROR_UNITY_DRAW_REPORT=<file>`: each presented frame's parts.
pub(crate) fn draw_report() -> Option<&'static std::path::Path> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| std::env::var_os("CRYSIRROR_UNITY_DRAW_REPORT").map(Into::into)).as_deref()
}

/// A sorting group: drawn in `key` order.
pub(crate) struct Group {
    pub key: (i32, i32, i32, usize),
    pub parts: Vec<DrawPart>,
}

pub(crate) struct Frame {
    pub size: Vec2,
    /// Solid clears, bottom first: rect (top-left origin) and RGBA.
    pub clears: Vec<(usize, [f32; 4], [u8; 4])>,
    pub groups: Vec<Group>,
    pub skyboxes: Vec<skybox::Submission>,
}

fn canvas_num(e: &Engine, c: i32, field: &str, default: f64) -> f64 {
    props::get_num(e, c, field, default).unwrap_or(default)
}

/// A screen-space clip rect (x0, y0, x1, y1 in bottom-left pixels).
pub(crate) type Clip = [f32; 4];

fn intersect(a: Option<Clip>, b: Clip) -> Clip {
    match a {
        None => b,
        Some(a) => [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])],
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Corner {
    pub p: Vec2,
    pub uv: Vec2,
    pub color: Vec4,
}

fn lerp(a: &Corner, b: &Corner, t: f32) -> Corner {
    Corner { p: a.p.lerp(b.p, t), uv: a.uv.lerp(b.uv, t), color: a.color.lerp(b.color, t) }
}

/// Clip a convex polygon to an axis-aligned rect.
pub(crate) fn clip_polygon(poly: Vec<Corner>, clip: Clip) -> Vec<Corner> {
    let mut poly = poly;
    for edge in 0..4 {
        if poly.is_empty() {
            break;
        }
        let inside = |c: &Corner| match edge {
            0 => c.p.x - clip[0],
            1 => clip[2] - c.p.x,
            2 => c.p.y - clip[1],
            _ => clip[3] - c.p.y,
        };
        let mut out = Vec::with_capacity(poly.len() + 2);
        for i in 0..poly.len() {
            let a = &poly[i];
            let b = &poly[(i + 1) % poly.len()];
            let (da, db) = (inside(a), inside(b));
            if da >= 0.0 {
                out.push(Corner { p: a.p, uv: a.uv, color: a.color });
            }
            if (da >= 0.0) != (db >= 0.0) {
                out.push(lerp(a, b, da / (da - db)));
            }
        }
        poly = out;
    }
    poly
}

struct Walk<'a> {
    e: &'a Engine,
    vm: &'a mut Runtime,
    screen: Vec2,
    groups: Vec<Group>,
    seq: usize,
}

impl Walk<'_> {
    fn emit(&mut self, group: usize, renderer: i32, matrix: Mat4, alpha: f32, clip: Option<Clip>) -> R<Option<Clip>> {
        let state = self.e.gfx()?.renderers.get(&renderer).cloned();
        let Some(state) = state else { return Ok(None) };
        let Some(mesh) = &state.mesh else { return Ok(None) };
        if state.cull || mesh.positions.is_empty() {
            return Ok(None);
        }
        let mat = match state.materials.first().copied().flatten() {
            Some(m) => Some(material::material(self.e, self.vm, m)?),
            None => None,
        };
        let float = |name: &str| mat.as_ref().and_then(|m| m.floats.get(name).copied());
        // A stencil-writing mask defines a region for its subtree.
        let writes_stencil = float("_StencilOp") == Some(2.0);
        let hidden = float("_ColorMask") == Some(0.0);
        let mut clip = clip;
        if let Some(rect) = state.clip {
            let a = matrix_root(self, renderer, rect)?;
            clip = Some(intersect(clip, a));
        }
        let tint = mat.as_ref().and_then(|m| m.colors.get("_Color").copied()).unwrap_or(Vec4::ONE);
        let base = Vec4::from_array(state.color) * Vec4::new(1.0, 1.0, 1.0, state.alpha * alpha) * tint;
        let texture = state.texture.or_else(|| mat.as_ref().and_then(|m| m.textures.get("_MainTex").and_then(|t| t.texture)));
        // World positions are pixels with a bottom-left origin.
        let corners: Vec<Corner> = mesh
            .positions
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let w = matrix.transform_point3(*p);
                let c = mesh.colors.get(i).copied().map_or(Vec4::ONE, Vec4::from_array);
                let uv = mesh.uv[0].get(i).map_or(Vec2::ZERO, |u| Vec2::new(u.x, u.y));
                Corner { p: Vec2::new(w.x, w.y), uv, color: c * base }
            })
            .collect();
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for c in &corners {
            bounds = [bounds[0].min(c.p.x), bounds[1].min(c.p.y), bounds[2].max(c.p.x), bounds[3].max(c.p.y)];
        }
        let region = writes_stencil.then_some(bounds);
        if hidden || base.w <= 0.0 && !writes_stencil {
            return Ok(region);
        }
        let mut part = Part { vertices: Vec::new(), indices: Vec::new(), texture: None, blend: None, add: [0.0; 3], linear: true };
        let h = self.screen.y;
        let mut push = |poly: Vec<Corner>, part: &mut Part| {
            if poly.len() < 3 {
                return;
            }
            let start = part.vertices.len() as u32;
            for c in &poly {
                part.vertices.push(Vertex { position: [c.p.x, h - c.p.y, 0.5, 1.0], uv: [c.uv.x, 1.0 - c.uv.y], color: c.color.to_array() });
            }
            for k in 1..poly.len() as u32 - 1 {
                part.indices.extend([start, start + k, start + k + 1]);
            }
        };
        for sub in &mesh.submeshes {
            for tri in sub.indices.chunks_exact(3) {
                let idx = [tri[0], tri[1], tri[2]].map(|i| (i + sub.base_vertex) as usize);
                if idx.iter().any(|&i| i >= corners.len()) {
                    continue;
                }
                let poly: Vec<Corner> = idx.iter().map(|&i| Corner { p: corners[i].p, uv: corners[i].uv, color: corners[i].color }).collect();
                let poly = match clip {
                    Some(c) => clip_polygon(poly, c),
                    None => poly,
                };
                push(poly, &mut part);
            }
        }
        if !part.indices.is_empty() {
            let label = draw_report().is_some().then(|| {
                let w = self.e.world().ok()?;
                let go = w.owner(renderer).ok()?;
                let tex = texture.and_then(|t| w.obj(t).ok().map(|o| o.name.clone())).unwrap_or_default();
                let rt = w.transform_of(go).ok().and_then(|t| w.tr(t).ok()).map(|t| format!("{:?} pos={:?} scale={:?}", t.rect, t.position, t.scale)).unwrap_or_default();
                Some(format!("{} tex={tex} color={:?} bounds={:?} rt={rt}", w.path(go), base.to_array(), bounds))
            }).flatten();
            self.groups[group].parts.push(DrawPart { texture, part, label });
        }
        Ok(region)
    }

    /// Preorder walk of a canvas subtree; nested canvases that override
    /// sorting start their own group.
    fn walk(&mut self, group: usize, go: i32, alpha: f32, clip: Option<Clip>) -> R<()> {
        let (renderer, tr, children, group_alpha) = {
            let w = self.e.world()?;
            if !w.go(go).is_ok_and(|g| g.active_self) {
                return Ok(());
            }
            let tr = w.transform_of(go)?;
            let children: Vec<i32> = w.tr(tr)?.children.iter().filter_map(|&c| w.tr(c).ok().map(|t| t.go)).collect();
            let renderer = component(&w, go, CLASS_CANVAS_RENDERER);
            let group = component(&w, go, CLASS_CANVAS_GROUP);
            (renderer, tr, children, group)
        };
        let mut alpha = alpha;
        if let Some(g) = group_alpha {
            let a = canvas_num(self.e, g, "m_Alpha", 1.0) as f32;
            alpha = if canvas_num(self.e, g, "m_IgnoreParentGroups", 0.0) != 0.0 { a } else { alpha * a };
        }
        let mut clip = clip;
        if let Some(r) = renderer {
            let matrix = self.e.world()?.world_matrix(tr)?;
            if let Some(region) = self.emit(group, r, matrix, alpha, clip)? {
                clip = Some(intersect(clip, region));
            }
        }
        for child in children {
            let nested = {
                let w = self.e.world()?;
                component(&w, child, CLASS_CANVAS)
            };
            if let Some(c) = nested
                && canvas_num(self.e, c, "m_OverrideSorting", 0.0) != 0.0
            {
                let key = self.sort_key(c)?;
                self.groups.push(Group { key, parts: Vec::new() });
                let g = self.groups.len() - 1;
                self.walk(g, child, alpha, clip)?;
            } else {
                self.walk(group, child, alpha, clip)?;
            }
        }
        Ok(())
    }

    fn sort_key(&mut self, canvas: i32) -> R<(i32, i32, i32, usize)> {
        let mode = canvas_num(self.e, canvas, "m_RenderMode", 0.0) as i32;
        // Overlay canvases draw after every camera.
        let overlay = i32::from(mode == 0);
        let layer = canvas_num(self.e, canvas, "m_SortingLayerID", 0.0) as i32;
        let order = canvas_num(self.e, canvas, "m_SortingOrder", 0.0) as i32;
        self.seq += 1;
        Ok((overlay, layer, order, self.seq))
    }
}

/// A RectMask2D clip rect (root canvas space) in screen pixels.
fn matrix_root(walk: &mut Walk, renderer: i32, rect: [f32; 4]) -> R<Clip> {
    let w = walk.e.world()?;
    let go = w.owner(renderer)?;
    let root = root_canvas_go(&w, go).unwrap_or(go);
    let m = w.world_matrix(w.transform_of(root)?)?;
    let a = m.transform_point3(Vec3::new(rect[0], rect[1], 0.0));
    let b = m.transform_point3(Vec3::new(rect[2], rect[3], 0.0));
    Ok([a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)])
}

fn root_canvas_go(w: &World, go: i32) -> Option<i32> {
    let mut found = None;
    let mut g = Some(go);
    while let Some(x) = g {
        if component(w, x, CLASS_CANVAS).is_some() {
            found = Some(x);
        }
        g = w.transform_of(x).ok().and_then(|t| w.tr(t).ok()?.parent).and_then(|p| w.tr(p).ok().map(|t| t.go));
    }
    found
}

fn screen_camera(fields: &crate::managed::Fields) -> bool {
    fields.int("m_TargetDisplay").unwrap_or(0) == 0
        && fields.pptr("m_TargetTexture").is_none_or(|p| p.is_null())
}

pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<Frame> {
    let screen = super::bind::core::screen_size(e);

    let mut clears = Vec::new();
    let mut skyboxes = Vec::new();
    for (order, cam) in camera::cameras(e)?.into_iter().enumerate() {
        let (fields, _) = props::component_fields(e, cam)?;
        if !screen_camera(&fields) {
            if fields.pptr("m_TargetTexture").is_some_and(|p| !p.is_null()) {
                camera::render_target(e, vm, cam)?;
            }
            continue;
        }
        let flags = canvas_num(e, cam, "m_ClearFlags", 1.0) as i32;
        if !matches!(flags, 1 | 2) {
            continue;
        }
        let rect = props::get_floats(e, cam, "m_NormalizedViewPortRect", &[0.0, 0.0, 1.0, 1.0])?;
        let color = props::get_floats(e, cam, "m_BackGroundColor", &[0.19, 0.3, 0.47, 0.0])?;
        let mut rgba = [0u8; 4];
        for (i, v) in color.iter().take(3).enumerate() {
            rgba[i] = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        rgba[3] = 255;
        let (x0, x1) = (rect[0].clamp(0.0, 1.0) * screen.x, (rect[0] + rect[2]).clamp(0.0, 1.0) * screen.x);
        let (y0, y1) = ((1.0 - (rect[1] + rect[3])).clamp(0.0, 1.0) * screen.y, (1.0 - rect[1]).clamp(0.0, 1.0) * screen.y);
        if x1 > x0 && y1 > y0 {
            clears.push((order, [x0, y0, x1 - x0, y1 - y0], rgba));
            if flags == 1 && let Some(sky) = skybox::prepare(e, vm, cam)? {
                skyboxes.push(sky);
            }
        }
    }
    let roots: Vec<(i32, i32)> = {
        let w = e.world()?;
        w.order
            .iter()
            .copied()
            .filter_map(|id| {
                let o = w.objects.get(&id)?;
                let Kind::Component(c) = &o.kind else { return None };
                if o.class != CLASS_CANVAS || !c.enabled || !w.active_in_hierarchy(c.go) {
                    return None;
                }
                (root_canvas_go(&w, c.go) == Some(c.go)).then_some((id, c.go))
            })
            .collect()
    };
    let mut walk = Walk { e, vm, screen, groups: Vec::new(), seq: 0 };
    for (canvas, go) in roots {
        // World-space canvases need the camera projection; not presented yet.
        if canvas_num(e, canvas, "m_RenderMode", 0.0) as i32 == 2 {
            continue;
        }
        let key = walk.sort_key(canvas)?;
        walk.groups.push(Group { key, parts: Vec::new() });
        let g = walk.groups.len() - 1;
        walk.walk(g, go, 1.0, None)?;
    }
    let mut groups = walk.groups;
    groups.retain(|g| !g.parts.is_empty());
    groups.sort_by_key(|g| g.key);
    // The last IMGUI Repaint draws above every canvas.
    let gui = super::bind::imgui::presented(e, screen)?;
    if !gui.is_empty() {
        groups.push(Group { key: (2, 0, 0, usize::MAX), parts: gui });
    }
    // Immediate submissions last one frame.
    {
        let mut g = e.gfx()?;
        g.draw_queue.clear();
        g.gl.primitives.clear();
    }
    Ok(Frame { size: screen, clears, groups, skyboxes })
}
