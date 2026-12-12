// SPDX-License-Identifier: MPL-2.0
//! Camera-projected 2D presentation for `SpriteRenderer` (class 212) and
//! `TextMesh` (class 102) components.
//!
//! Items are culled by each screen camera's layer mask and near/far planes,
//! sorted in Unity 2D order (sorting layer, sorting order, camera depth
//! back-to-front, instance id), and projected into `ProjectedMesh` quads.
use super::{Clip, Corner, DrawPart, Group, canvas_geometry, draw_report};
use crate::managed;
use crate::native::{
    Engine, R,
    bind::{camera, material, misc_core, props, renderer, text},
    loader::ASSET_SCENE,
    world::Kind,
};
use crysirror_dotnet::clr::Runtime;
use crysirror_scene::projected_mesh::Part;
use glam::{Vec2, Vec3, Vec4};

const CLASS_MESH_RENDERER: i32 = 23;
const CLASS_TEXT_MESH: i32 = 102;
const CLASS_SPRITE_RENDERER: i32 = 212;

fn rgba_color(f: &managed::Fields, key: &str, default: [f32; 4]) -> Vec4 {
    if let Some(v) = props::floats(props::field(f, key), 4) {
        return Vec4::new(v[0], v[1], v[2], v[3]);
    }
    if let Some(managed::Value::Struct(s)) = props::field(f, key)
        && let Some(rgba) = s.int("rgba")
    {
        let u = rgba as u32;
        return Vec4::new(
            (u & 0xff) as f32 / 255.0,
            ((u >> 8) & 0xff) as f32 / 255.0,
            ((u >> 16) & 0xff) as f32 / 255.0,
            ((u >> 24) & 0xff) as f32 / 255.0,
        );
    }
    Vec4::from_array(default)
}

fn sorting_info(e: &Engine, renderer_id: i32) -> (i32, i32) {
    let layer_id = props::get_num(e, renderer_id, "m_SortingLayerID", 0.0).unwrap_or(0.0) as i32;
    let layer_val = misc_core::layer_value_from_id(e, layer_id);
    let order = props::get_num(e, renderer_id, "m_SortingOrder", 0.0).unwrap_or(0.0) as i32;
    (layer_val, order)
}

enum ItemKind {
    Sprite {
        renderer: i32,
        go: i32,
        tr: i32,
    },
    TextMesh {
        text_mesh: i32,
        mesh_renderer: Option<i32>,
        go: i32,
        tr: i32,
    },
}

struct SortedItem {
    sorting_layer: i32,
    sorting_order: i32,
    depth: f32,
    id: i32,
    kind: ItemKind,
}

fn new_part() -> Part {
    Part {
        program: None,
        depth_test: false,
        depth_write: false,
        vertices: Vec::new(),
        indices: Vec::new(),
        texture: None,
        blend: None,
        add: [0.0; 3],
        linear: true,
    }
}

pub(crate) fn emit(e: &Engine, vm: &mut Runtime, screen: Vec2, groups: &mut Vec<Group>) -> R<()> {
    let cameras = camera::cameras(e)?;
    for (cam_idx, cam) in cameras.into_iter().enumerate() {
        let (cam_fields, _) = props::component_fields(e, cam)?;
        if cam_fields.int("m_TargetDisplay").unwrap_or(0) != 0
            || cam_fields.pptr("m_TargetTexture").is_some_and(|p| !p.is_null())
        {
            continue;
        }
        let view = camera::view(e, cam)?;
        if view.pixel[2] <= 0.0 || view.pixel[3] <= 0.0 {
            continue;
        }
        let culling_mask = props::get_num(e, cam, "m_CullingMask", -1.0)? as i32 as u32;
        let near = props::get_num(e, cam, "near clip plane", 0.3)? as f32;
        let far = props::get_num(e, cam, "far clip plane", 1000.0)? as f32;
        let clip: Clip = [
            view.pixel[0],
            view.pixel[1],
            view.pixel[0] + view.pixel[2],
            view.pixel[1] + view.pixel[3],
        ];

        let mut items = Vec::new();
        {
            let w = e.world()?;
            for &rid in w.component_ids(CLASS_SPRITE_RENDERER) {
                let Some(o) = w.objects.get(&rid) else { continue };
                let Kind::Component(c) = &o.kind else { continue };
                if !c.enabled || !w.active_in_hierarchy(c.go) {
                    continue;
                }
                let Ok(go) = w.go(c.go) else { continue };
                if go.scene == ASSET_SCENE || (culling_mask & (1u32 << (go.layer & 31))) == 0 {
                    continue;
                }
                let Ok(tr) = w.transform_of(c.go) else { continue };
                let Ok(pos) = w.world_position(tr) else { continue };
                let depth = -(view.world_to_camera * pos.extend(1.0)).z;
                if depth < near - 1e-3 || depth > far + 1e-3 {
                    continue;
                }
                let (sorting_layer, sorting_order) = sorting_info(e, rid);
                items.push(SortedItem {
                    sorting_layer,
                    sorting_order,
                    depth,
                    id: rid,
                    kind: ItemKind::Sprite {
                        renderer: rid,
                        go: c.go,
                        tr,
                    },
                });
            }
            for &tid in w.component_ids(CLASS_TEXT_MESH) {
                let Some(o) = w.objects.get(&tid) else { continue };
                let Kind::Component(c) = &o.kind else { continue };
                if !w.active_in_hierarchy(c.go) {
                    continue;
                }
                let Ok(go) = w.go(c.go) else { continue };
                if go.scene == ASSET_SCENE || (culling_mask & (1u32 << (go.layer & 31))) == 0 {
                    continue;
                }
                let mesh_renderer = go.components.iter().copied().find(|&cid| {
                    w.objects.get(&cid).is_some_and(|co| co.class == CLASS_MESH_RENDERER)
                });
                if let Some(mr) = mesh_renderer
                    && let Some(mo) = w.objects.get(&mr)
                    && let Kind::Component(mc) = &mo.kind
                    && !mc.enabled
                {
                    continue;
                }
                let Ok(tr) = w.transform_of(c.go) else { continue };
                let Ok(pos) = w.world_position(tr) else { continue };
                let depth = -(view.world_to_camera * pos.extend(1.0)).z;
                if depth < near - 1e-3 || depth > far + 1e-3 {
                    continue;
                }
                let (sorting_layer, sorting_order) = mesh_renderer
                    .map(|mr| sorting_info(e, mr))
                    .unwrap_or((0, 0));
                items.push(SortedItem {
                    sorting_layer,
                    sorting_order,
                    depth,
                    id: tid,
                    kind: ItemKind::TextMesh {
                        text_mesh: tid,
                        mesh_renderer,
                        go: c.go,
                        tr,
                    },
                });
            }
        }

        if items.is_empty() {
            continue;
        }
        // Unity 2D sorting: sortingLayer ascending, sortingOrder ascending,
        // farther from camera first (depth descending), then stable id.
        items.sort_by(|a, b| {
            a.sorting_layer
                .cmp(&b.sorting_layer)
                .then(a.sorting_order.cmp(&b.sorting_order))
                .then(b.depth.total_cmp(&a.depth))
                .then(a.id.cmp(&b.id))
        });

        let mut parts = Vec::new();
        for item in items {
            match item.kind {
                ItemKind::Sprite { renderer: rid, go, tr } => {
                    let Some(sid) = props::object_id(e, vm, rid, "m_Sprite")? else { continue };
                    let s = material::sprite(e, vm, sid)?;
                    if s.rect[2] <= 0.0 || s.rect[3] <= 0.0 || s.ppu <= 0.0 {
                        continue;
                    }
                    let (fields, _) = props::component_fields(e, rid)?;
                    let mut color = rgba_color(&fields, "m_Color", [1.0; 4]);
                    if let Some(Some(mat_id)) = renderer::shared_materials(e, vm, rid)?.first().copied() {
                        let mat = material::material(e, vm, mat_id)?;
                        if let Some(tint) = mat.colors.get("_Color").copied() {
                            color *= tint;
                        }
                    }
                    if color.w <= 0.0 {
                        continue;
                    }
                    let mode = props::get_num(e, rid, "m_DrawMode", 0.0)? as i32;
                    let (w_full, h_full) = if mode == 0 {
                        (s.rect[2] / s.ppu, s.rect[3] / s.ppu)
                    } else {
                        let sz = props::get_floats(e, rid, "m_Size", &[s.rect[2] / s.ppu, s.rect[3] / s.ppu])?;
                        (sz[0], sz[1])
                    };
                    let ox = -s.pivot.x * w_full;
                    let oy = -s.pivot.y * h_full;
                    let (x0, y0, x1, y1) = if mode == 0
                        && s.texture_rect[2] > 0.0
                        && s.texture_rect[3] > 0.0
                    {
                        let lx = ox + s.texture_offset.x / s.ppu;
                        let ly = oy + s.texture_offset.y / s.ppu;
                        (lx, ly, lx + s.texture_rect[2] / s.ppu, ly + s.texture_rect[3] / s.ppu)
                    } else {
                        (ox, oy, ox + w_full, oy + h_full)
                    };
                    let uv = material::sprite_uv(e, &s, false)?;
                    let flip_x = props::get_num(e, rid, "m_FlipX", 0.0)? != 0.0;
                    let flip_y = props::get_num(e, rid, "m_FlipY", 0.0)? != 0.0;
                    let (u0, u1) = if flip_x { (uv.z, uv.x) } else { (uv.x, uv.z) };
                    let (v0, v1) = if flip_y { (uv.w, uv.y) } else { (uv.y, uv.w) };
                    let matrix = e.world()?.world_matrix(tr)?;
                    let local = [
                        (Vec3::new(x0, y0, 0.0), Vec2::new(u0, v0)),
                        (Vec3::new(x1, y0, 0.0), Vec2::new(u1, v0)),
                        (Vec3::new(x1, y1, 0.0), Vec2::new(u1, v1)),
                        (Vec3::new(x0, y1, 0.0), Vec2::new(u0, v1)),
                    ];
                    let c: [Corner; 4] = local.map(|(lp, luv)| {
                        let sp = view.world_to_screen(matrix.transform_point3(lp));
                        Corner {
                            p: Vec2::new(sp.x, sp.y),
                            uv: luv,
                            color,
                        }
                    });
                    let mut part = new_part();
                    let mut geom = canvas_geometry::Geometry::new(&mut part, screen.y);
                    geom.triangle([c[0], c[1], c[2]], Some(clip));
                    geom.triangle([c[0], c[2], c[3]], Some(clip));
                    if !part.indices.is_empty() {
                        let label = draw_report().is_some().then(|| {
                            let w = e.world().ok()?;
                            let tex_name = s.texture.and_then(|t| w.obj(t).ok().map(|o| o.name.clone())).unwrap_or_default();
                            Some(format!(
                                "Sprite {} layer={} order={} depth={:.2} tex={tex_name} color={:?}",
                                w.path(go), item.sorting_layer, item.sorting_order, item.depth, color.to_array()
                            ))
                        }).flatten();
                        parts.push(DrawPart {
                            texture: s.texture,
                            part,
                            label,
                        });
                    }
                }
                ItemKind::TextMesh {
                    text_mesh: tid,
                    mesh_renderer,
                    go,
                    tr,
                } => {
                    let (fields, _) = props::component_fields(e, tid)?;
                    let body = fields.string("m_Text").unwrap_or("");
                    if body.is_empty() {
                        continue;
                    }
                    let font_opt = props::object_id(e, vm, tid, "m_Font")?;
                    let font_size = props::get_num(e, tid, "m_FontSize", 0.0)? as i32;
                    let char_size = props::get_num(e, tid, "m_CharacterSize", 1.0)? as f32;
                    let line_spacing = props::get_num(e, tid, "m_LineSpacing", 1.0)? as f32;
                    let anchor = props::get_num(e, tid, "m_Anchor", 0.0)? as i32;
                    let alignment = props::get_num(e, tid, "m_Alignment", 0.0)? as i32;
                    let style = props::get_num(e, tid, "m_FontStyle", 0.0)? as u8;
                    let rich = props::get_num(e, tid, "m_RichText", 1.0)? != 0.0;
                    let offset_z = props::get_num(e, tid, "m_OffsetZ", 0.0)? as f32;
                    let mut color = rgba_color(&fields, "m_Color", [1.0; 4]);
                    if let Some(mr) = mesh_renderer
                        && let Some(Some(mat_id)) = renderer::shared_materials(e, vm, mr)?.first().copied()
                    {
                        let mat = material::material(e, vm, mat_id)?;
                        if let Some(tint) = mat.colors.get("_Color").copied() {
                            color *= tint;
                        }
                    }
                    let color_u8 = color
                        .to_array()
                        .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                    let Some((tex_id, quads)) = text::text_mesh_quads(
                        e,
                        vm,
                        font_opt,
                        body,
                        font_size,
                        char_size,
                        line_spacing,
                        anchor,
                        alignment,
                        style,
                        rich,
                        offset_z,
                        color_u8,
                    )?
                    else {
                        continue;
                    };
                    let matrix = e.world()?.world_matrix(tr)?;
                    let mut part = new_part();
                    let mut geom = canvas_geometry::Geometry::new(&mut part, screen.y);
                    for q in quads {
                        let qc = Vec4::from_array(q.color.map(|b| b as f32 / 255.0));
                        let c: [Corner; 4] = [0, 1, 2, 3].map(|k| {
                            let sp = view.world_to_screen(matrix.transform_point3(q.corners[k]));
                            Corner {
                                p: Vec2::new(sp.x, sp.y),
                                uv: q.uv[k],
                                color: qc,
                            }
                        });
                        geom.triangle([c[0], c[1], c[2]], Some(clip));
                        geom.triangle([c[0], c[2], c[3]], Some(clip));
                    }
                    if !part.indices.is_empty() {
                        let label = draw_report().is_some().then(|| {
                            let w = e.world().ok()?;
                            let preview: String = body.chars().take(24).collect();
                            Some(format!(
                                "TextMesh {} layer={} order={} depth={:.2} text={preview:?}",
                                w.path(go), item.sorting_layer, item.sorting_order, item.depth
                            ))
                        }).flatten();
                        parts.push(DrawPart {
                            texture: Some(tex_id),
                            part,
                            label,
                        });
                    }
                }
            }
        }
        if !parts.is_empty() {
            groups.push(Group {
                key: (-1, cam_idx as i32, 0, cam_idx),
                parts,
            });
        }
    }
    Ok(())
}
