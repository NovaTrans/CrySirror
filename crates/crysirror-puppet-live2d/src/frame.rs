// SPDX-License-Identifier: MPL-2.0
//! An updated Cubism 4 model as an engine [`PuppetFrame`], drawn as the
//! shipped framework's WebGL renderer draws it:
//! - drawables in render order, only those visible (valid, opacity ≠ 0);
//! - texture coordinates as stored (the renderer's `1 − v` undoes its
//!   unflipped texture upload);
//! - blend normal, additive or multiplicative; premultiplied blending in
//!   stored (gamma) channels with continuous mask coverage;
//! - masks drawn from their drawables' geometry and texture alpha at full
//!   opacity with normal blending, whenever the mask drawable is valid, and
//!   inverted when the drawable's inverted-mask bit is set; a drawable whose
//!   masks are all invalid has an empty mask (hidden, or unmasked when
//!   inverted);
//! - 4.02+ multiply colours scale the texture colour (vertex colours);
//!   screen colours are not drawn (see the crate's SATD);
//! - single-sided drawables lose the triangles GL would cull: the renderer
//!   enables culling with counter-clockwise front faces and the context's
//!   cull face (back by default), decided on the model-space triangle by
//!   the caller, who knows the transform to the window.
use crate::cubism4::Model;
use crysirror_puppet::{FramePart, PartBlend, PuppetFrame};

/// Which faces a culled (single-sided) drawable drops, for a model-space
/// triangle: true keeps it.
pub type Keep<'a> = dyn Fn([[f32; 2]; 3]) -> bool + 'a;

/// Counter-clockwise in the model's y-up space.
pub fn counter_clockwise(t: [[f32; 2]; 3]) -> bool {
    (t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]) > 0.
}

/// The model on its own canvas (pixels, y down), back faces culled as with
/// an unmirrored transform.
pub fn frame(model: &Model, textures: &[String]) -> PuppetFrame {
    let c = model.moc().canvas.clone();
    let to_pixels = |x: f32, y: f32| -> [f32; 2] {
        let py = if c.reverse_y { c.origin[1] + y * c.pixels_per_unit } else { c.origin[1] - y * c.pixels_per_unit };
        [x * c.pixels_per_unit + c.origin[0], py]
    };
    // With the canvas reversed the core reports y down: mirror the test.
    let keep = |t: [[f32; 2]; 3]| counter_clockwise(t) != c.reverse_y;
    frame_mapped(model, textures, c.size, &to_pixels, &keep, &keep)
}

/// The model in a frame of `size`, its model-space positions (as the core
/// reports them) mapped by `map`; `keep` and `keep_mask` filter the
/// single-sided triangles of drawn meshes and of masks (the renderer draws
/// masks through their own matrix).
pub fn frame_mapped(model: &Model, textures: &[String], size: [f32; 2], map: &dyn Fn(f32, f32) -> [f32; 2], keep: &Keep, keep_mask: &Keep) -> PuppetFrame {
    let moc = model.moc();
    let a = &moc.meshes;
    let part = |i: usize, mask: bool| -> FramePart {
        let d = &model.drawables[i];
        let n = a.vertex_count[i] as usize;
        let uv0 = a.uv_begin[i] as usize;
        let ib = a.index_begin[i] as usize;
        let pos: Vec<[f32; 2]> = d.positions.chunks_exact(2).map(|p| [p[0], p[1]]).collect();
        let cull = a.flags[i] & 4 == 0;
        let mut indices = Vec::with_capacity(a.index_count[i] as usize);
        for t in moc.position_indices[ib..ib + a.index_count[i] as usize].chunks_exact(3) {
            let t = [t[0] as u16 as u32, t[1] as u16 as u32, t[2] as u16 as u32];
            let filter: &Keep = if mask { keep_mask } else { keep };
            if cull && !filter([pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]]) {
                continue;
            }
            indices.extend(t);
        }
        let opacity = if mask { 1. } else { d.opacity };
        let [r, g, b] = if mask { [1.; 3] } else { d.multiply_color };
        FramePart {
            id: if mask { format!("{}#mask", a.ids[i]) } else { a.ids[i].clone() },
            texture: a.texture[i],
            positions: pos.iter().map(|p| map(p[0], p[1])).collect(),
            uvs: (0..n).map(|k| [moc.uvs[uv0 + k * 2], moc.uvs[uv0 + k * 2 + 1]]).collect(),
            indices,
            colors: vec![[r, g, b, opacity]; n],
            blend: if mask {
                PartBlend::Normal
            } else {
                match a.flags[i] & 3 {
                    1 => PartBlend::Add,
                    2 => PartBlend::Multiply,
                    _ => PartBlend::Normal,
                }
            },
            masks: Vec::new(),
            invert_mask: false,
            visible: !mask,
        }
    };
    let mut order: Vec<usize> = (0..model.drawables.len()).filter(|&i| model.drawables[i].visible()).collect();
    order.sort_by_key(|&i| model.drawables[i].render_order);
    let mut parts: Vec<FramePart> = Vec::new();
    let mut mask_part = std::collections::HashMap::new();
    for i in order {
        let begin = a.mask_begin[i] as usize;
        let mut masks = Vec::new();
        for &m in &moc.drawable_masks[begin..begin + a.mask_count[i] as usize] {
            let m = m as usize;
            if !model.drawables[m].valid {
                continue;
            }
            let at = *mask_part.entry(m).or_insert_with(|| {
                parts.push(part(m, true));
                parts.len() - 1
            });
            masks.push(at);
        }
        let inverted = a.flags[i] & 8 != 0;
        if a.mask_count[i] > 0 && masks.is_empty() && !inverted {
            continue;
        }
        let mut p = part(i, false);
        if p.indices.is_empty() {
            continue;
        }
        p.invert_mask = inverted && !masks.is_empty();
        p.masks = masks;
        parts.push(p);
    }
    // A mask whose triangles were all culled draws nothing; frames require
    // triangles, so it keeps a degenerate one.
    for p in &mut parts {
        if p.indices.is_empty() {
            p.indices = vec![0, 0, 0];
        }
    }
    PuppetFrame { stored_rgb: true, coverage_masks: true, size, parts, textures: textures.to_vec() }
}

/// An updated Cubism 2 model as a [`PuppetFrame`], drawn as the 2.1 core's
/// WebGL renderer draws it: meshes in draw order that are available and in
/// range, at their opacity × part opacity × deformer opacity and skipped
/// below 0.01; normal, additive or multiplicative blending; clip masks from
/// the `clip_ids` meshes' texture alpha (drawn while in range, at full
/// opacity); texture coordinates as stored (the core's `1 − v` and the
/// flipped texture upload cancel). Positions are canvas pixels mapped by
/// `map`; `keep` and `keep_mask` filter the triangles of culled meshes
/// (the core draws with clockwise front faces, masks counter-clockwise).
pub fn frame2_mapped(model: &crate::cubism2::Model2, textures: &[String], size: [f32; 2], map: &dyn Fn(f32, f32) -> [f32; 2], keep: &Keep, keep_mask: &Keep) -> PuppetFrame {
    let moc = model.moc().clone();
    let mesh = |i: usize| -> &crate::moc2::Mesh {
        let (p, j) = model.mesh_refs[i];
        &moc.parts[p].meshes[j]
    };
    let part = |i: usize, mask: bool, opacity: f32| -> Option<FramePart> {
        let m = mesh(i);
        let s = &model.meshes[i];
        let pos: Vec<[f32; 2]> = s.positions().chunks_exact(2).map(|p| [p[0], p[1]]).collect();
        if pos.iter().any(|p| !p[0].is_finite() || !p[1].is_finite()) {
            return None;
        }
        let filter: &Keep = if mask { keep_mask } else { keep };
        let mut indices = Vec::with_capacity(m.indices.len());
        for t in m.indices.chunks_exact(3) {
            let t = [t[0] as u32, t[1] as u32, t[2] as u32];
            if m.culling && !filter([pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]]) {
                continue;
            }
            indices.extend(t);
        }
        let n = pos.len();
        Some(FramePart {
            id: if mask { format!("{}#mask", m.id) } else { m.id.clone() },
            texture: m.texture.max(0) as u32,
            positions: pos.iter().map(|p| map(p[0], p[1])).collect(),
            uvs: (0..n).map(|k| [m.uvs[k * 2], m.uvs[k * 2 + 1]]).collect(),
            indices,
            colors: vec![[1., 1., 1., opacity]; n],
            blend: match (mask, m.blend) {
                (false, 1) => PartBlend::Add,
                (false, 2) => PartBlend::Multiply,
                _ => PartBlend::Normal,
            },
            masks: Vec::new(),
            invert_mask: false,
            visible: !mask,
        })
    };
    let ids: std::collections::HashMap<&str, usize> = (0..model.meshes.len()).map(|i| (mesh(i).id.as_str(), i)).collect();
    let mut parts: Vec<FramePart> = Vec::new();
    let mut mask_part = std::collections::HashMap::new();
    for &i in &model.draw_list {
        let s = &model.meshes[i];
        if !s.available || s.out_of_range {
            continue;
        }
        let (p, _) = model.mesh_refs[i];
        let opacity = s.opacity * model.part_opacity[p] * s.base_opacity;
        if !(opacity >= 0.01) {
            continue;
        }
        let mut masks = Vec::new();
        for id in &mesh(i).clip_ids {
            let Some(&m) = ids.get(id.as_str()) else { continue };
            if model.meshes[m].out_of_range {
                continue;
            }
            let at = match mask_part.get(&m) {
                Some(&at) => at,
                None => {
                    let Some(mp) = part(m, true, 1.) else { continue };
                    parts.push(mp);
                    mask_part.insert(m, parts.len() - 1);
                    parts.len() - 1
                }
            };
            masks.push(at);
        }
        let Some(mut fp) = part(i, false, opacity as f32) else { continue };
        if fp.indices.is_empty() {
            continue;
        }
        fp.masks = masks;
        parts.push(fp);
    }
    for p in &mut parts {
        if p.indices.is_empty() {
            p.indices = vec![0, 0, 0];
        }
    }
    PuppetFrame { stored_rgb: true, coverage_masks: true, size, parts, textures: textures.to_vec() }
}

/// A Cubism 2 model on its own canvas (pixels, y down), presented upright:
/// the core's clockwise front faces in window space are counter-clockwise
/// in the canvas's y-down numbers, as are the masks' front faces.
pub fn frame2(model: &crate::cubism2::Model2, textures: &[String]) -> PuppetFrame {
    let size = [model.moc().canvas_width as f32, model.moc().canvas_height as f32];
    let keep = |t: [[f32; 2]; 3]| counter_clockwise(t);
    frame2_mapped(model, textures, size, &|x, y| [x, y], &keep, &keep)
}
