// SPDX-License-Identifier: MPL-2.0
//! uGUI natives: Canvas, CanvasRenderer, CanvasGroup, RectTransformUtility,
//! UIVertex stream helpers and UISystemProfilerApi. Graphic/layout logic is
//! the shipped UnityEngine.UI IL; this side keeps what it hands to the
//! renderer and drives root canvas rects from the screen.
use super::{
    on,
    props::{self, P, table},
};
use crate::native::{
    Engine, R, Shared,
    bind::{core::screen_size, mesh},
    host,
    math::{bool_arg, boolean, f32_arg},
    world::{Kind, RectData, World},
};
use crysirror_dotnet::clr::{Runtime, Value, value::StructValue};
use glam::{Vec2, Vec3};

pub(crate) const CLASS_CANVAS_RENDERER: i32 = 222;
pub(crate) const CLASS_CANVAS: i32 = 223;
pub(crate) const CLASS_CANVAS_GROUP: i32 = 225;

/// UpdatePosAndRectRecursive in the 2019.4 player (RVA 0x7f9aa0)
/// visits affected RectTransform children before notifying the parent.
pub(crate) fn rect_changed(e: &Engine, vm: &mut Runtime, tr: i32, old_rect: [f32; 4]) -> R<()> {
    let scripts = {
        let w = e.world()?;
        let new_rect = w.rect(tr);
        if new_rect == old_rect { return Ok(()); }
        let old = Vec2::new(old_rect[2], old_rect[3]);
        let new = Vec2::new(new_rect[2], new_rect[3]);
        let mut stack = vec![(tr, old, new, false)];
        let mut scripts = Vec::new();
        while let Some((tr, old_size, new_size, visited)) = stack.pop() {
            let transform = w.tr(tr)?;
            let go = w.go(transform.go)?;
            if go.scene == crate::native::loader::ASSET_SCENE || !w.active_in_hierarchy(transform.go) { continue; }
            if visited {
                scripts.extend(go.components.iter().copied().filter(|&c| {
                    w.obj(c).is_ok_and(|o| matches!(&o.kind, Kind::Script(s) if s.awoken))
                }));
                continue;
            }
            stack.push((tr, old_size, new_size, true));
            for &child in transform.children.iter().rev() {
                let Some(rect) = &w.tr(child)?.rect else { continue };
                let anchors = rect.anchor_max - rect.anchor_min;
                let before = old_size * anchors + rect.size_delta;
                let after = new_size * anchors + rect.size_delta;
                if before != after { stack.push((child, before, after, false)); }
            }
        }
        scripts
    };
    for script in scripts {
        crate::native::lifecycle::send(e, vm, script, "OnRectTransformDimensionsChange")?;
    }
    Ok(())
}

/// The uGUI raycaster resolves overlapping hits using each Graphic's depth.
/// Follow the same parent-before-children and sibling order as canvas paint.
pub(crate) fn refresh_canvas_depths(e: &Engine) -> R<()> {
    let w = e.world()?;
    let mut gfx = e.gfx()?;
    gfx.canvas_depths.clear();
    let mut roots = Vec::new();
    let mut stack = Vec::new();
    for &id in w.component_ids(CLASS_CANVAS) {
        let Some(object) = w.objects.get(&id) else { continue };
        let crate::native::world::Kind::Component(c) = &object.kind else { continue };
        if !c.enabled || w.go(c.go)?.scene == crate::native::loader::ASSET_SCENE
            || !w.active_in_hierarchy(c.go) || canvases_above(&w, c.go).last() != Some(&id) {
            continue;
        }
        let overlay = c.fields.int("m_RenderMode").unwrap_or(0) == 0;
        let layer = c.fields.int("m_SortingLayerID").unwrap_or(0);
        let order = c.fields.int("m_SortingOrder").unwrap_or(0);
        roots.push(((overlay, layer, order), id));
        let mut absolute = 0i32;
        let mut local = std::collections::HashMap::<i32, i32>::new();
        stack.push((c.go, id));
        while let Some((go, inherited)) = stack.pop() {
            if !w.go(go)?.active_self { continue; }
            let canvas = component(&w, go, CLASS_CANVAS).unwrap_or(inherited);
            if let Some(renderer) = component(&w, go, CLASS_CANVAS_RENDERER) {
                let relative = local.entry(canvas).or_default();
                gfx.canvas_depths.insert(renderer, (absolute, *relative));
                absolute += 1;
                *relative += 1;
            }
            let transform = w.tr(w.transform_of(go)?)?;
            for &child in transform.children.iter().rev() {
                stack.push((w.tr(child)?.go, canvas));
            }
        }
    }
    // The same stable overlay/layer/order sort used for drawing also decides
    // between GraphicRaycasters from separate root canvases.
    roots.sort_by_key(|(key, _)| *key);
    gfx.canvas_render_order.clear();
    gfx.canvas_render_order.extend(roots.into_iter().enumerate().map(|(i, (_, id))| (id, i as i32)));
    Ok(())
}

/// The enabled component of `class` on a GameObject.
pub(crate) fn component(w: &World, go: i32, class: i32) -> Option<i32> {
    w.go(go).ok()?.components.iter().copied().find(|&c| {
        w.objects.get(&c).is_some_and(|o| o.class == class && matches!(&o.kind, Kind::Component(k) if k.enabled))
    })
}

fn parent_go(w: &World, go: i32) -> Option<i32> {
    let tr = w.transform_of(go).ok()?;
    let p = w.tr(tr).ok()?.parent?;
    w.tr(p).ok().map(|t| t.go)
}

/// Canvases from `go` upward (nearest first).
pub(crate) fn canvases_above(w: &World, go: i32) -> Vec<i32> {
    let mut out = Vec::new();
    let mut g = Some(go);
    while let Some(x) = g {
        if let Some(c) = component(w, x, CLASS_CANVAS) {
            out.push(c);
        }
        g = parent_go(w, x);
    }
    out
}

/// Product of CanvasGroup alphas from `go` upward, stopping after a group
/// that ignores its parents.
pub(crate) fn group_alpha(e: &Engine, go: i32) -> R<f32> {
    let groups: Vec<i32> = {
        let w = e.world()?;
        let mut v = Vec::new();
        let mut g = Some(go);
        while let Some(x) = g {
            if let Some(c) = component(&w, x, CLASS_CANVAS_GROUP) {
                v.push(c);
            }
            g = parent_go(&w, x);
        }
        v
    };
    let mut a = 1.0;
    for gid in groups {
        a *= props::get_num(e, gid, "m_Alpha", 1.0)? as f32;
        if props::get_num(e, gid, "m_IgnoreParentGroups", 0.0)? != 0.0 {
            break;
        }
    }
    Ok(a)
}

pub(crate) fn scale_factor(e: &Engine, canvas: i32) -> R<f32> {
    Ok(props::get_num(e, canvas, "crysirror.scaleFactor", 1.0)? as f32)
}

/// Size and position root screen-space canvases from the screen, as the
/// native canvas does before layout.
pub(crate) fn drive_root_canvases(e: &Engine, vm: &mut Runtime) -> R<()> {
    let screen = screen_size(e);
    let roots: Vec<i32> = {
        let w = e.world()?;
        w.component_ids(CLASS_CANVAS)
            .iter()
            .copied()
            .filter(|&id| {
                w.owner(id).is_ok_and(|g| canvases_above(&w, g).len() == 1)
            })
            .collect()
    };
    for c in roots {
        let mode = props::get_num(e, c, "m_RenderMode", 0.0)? as i32;
        if mode == 2 {
            continue;
        }
        let s = scale_factor(e, c)?.max(1e-6);
        let mut w = e.world()?;
        w.screen = screen;
        let go = w.owner(c)?;
        let tr = w.transform_of(go)?;
        let rect = RectData {
            anchor_min: Vec2::ZERO,
            anchor_max: Vec2::ZERO,
            pivot: Vec2::splat(0.5),
            size_delta: screen / s,
            anchored_position: screen * 0.5,
        };
        let position = rect.anchored_position.extend(0.0);
        let scale = Vec3::splat(s);
        let t = w.tr(tr)?;
        if t.position == position && t.rotation == glam::Quat::IDENTITY && t.scale == scale
            && t.rect.as_ref().is_none_or(|r| r == &rect)
        {
            continue;
        }
        let old = w.rect(tr);
        let t = w.tr_mut(tr)?;
        if t.rect.is_some() {
            t.rect = Some(rect);
        }
        t.position = position;
        t.scale = scale;
        t.rotation = glam::Quat::IDENTITY;
        drop(w);
        rect_changed(e, vm, tr, old)?;
    }
    Ok(())
}

fn renderer(e: &Engine, id: i32) -> R<crate::native::gfx::CanvasRendererState> {
    Ok(e.gfx()?.renderers.get(&id).cloned().unwrap_or_default())
}

fn update(e: &Engine, id: i32, f: impl FnOnce(&mut crate::native::gfx::CanvasRendererState)) -> R<()> {
    let mut g = e.gfx()?;
    f(g.renderers.entry(id).or_default());
    Ok(())
}

fn default_material(e: &Engine, vm: &mut Runtime) -> R<Value> {
    if let Some(m) = e.gfx()?.default_ui_material {
        return e.world()?.wrapper(m);
    }
    let shader = super::material::find_shader(e, vm, "UI/Default")?;
    let ty = e.managed_type(vm, "UnityEngine.Material")?;
    let obj = vm.new_object(&ty)?;
    let mut w = e.world()?;
    let id = w.allocate_id(false);
    w.insert(vm, id, obj, super::material::CLASS_MATERIAL, ty, "Default UI Material".into(), Kind::Asset(crate::native::world::Asset { source: None, fields: None }))?;
    drop(w);
    let mut g = e.gfx()?;
    g.materials.insert(id, crate::native::gfx::MaterialData { shader, ..Default::default() }.into());
    g.default_ui_material = Some(id);
    Ok(Value::Object(obj))
}

/// `UIVertex` field names in declaration order and their values.
fn uivertex(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec<(String, Value)>> {
    let layout = e.layouts.get(vm, "UnityEngine.UIVertex")?;
    let Value::Struct(s) = v else { return Err(host("expected UIVertex")) };
    let mut out = Vec::new();
    for f in &layout.fields {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        out.push((name, s.fields.get(f).cloned().unwrap_or(Value::Null)));
    }
    Ok(out)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const CV: &str = "UnityEngine.Canvas";
    table(vm, e, CV, &[
        ("renderMode", "m_RenderMode", P::Int(0)),
        ("worldCamera", "m_Camera", P::Object),
        ("planeDistance", "m_PlaneDistance", P::Float(100.0)),
        ("pixelPerfect", "m_PixelPerfect", P::Bool(false)),
        ("overridePixelPerfect", "m_OverridePixelPerfect", P::Bool(false)),
        ("overrideSorting", "m_OverrideSorting", P::Bool(false)),
        ("sortingOrder", "m_SortingOrder", P::Int(0)),
        ("sortingLayerID", "m_SortingLayerID", P::Int(0)),
        ("targetDisplay", "m_TargetDisplay", P::Int(0)),
        ("normalizedSortingGridSize", "m_SortingBucketNormalizedSize", P::Float(0.1)),
        ("sortingGridNormalizedSize", "m_SortingBucketNormalizedSize", P::Float(0.1)),
        ("additionalShaderChannels", "m_AdditionalShaderChannelsFlag", P::Int(0)),
        ("referencePixelsPerUnit", "crysirror.referencePixelsPerUnit", P::Float(100.0)),
        ("scaleFactor", "crysirror.scaleFactor", P::Float(1.0)),
    ]);
    on(vm, e, CV, &["get_isRootCanvas"], 0, false, |e, _, a| {
        let w = e.world()?;
        let id = w.id(&a[0])?;
        let go = w.owner(id)?;
        Ok(boolean(parent_go(&w, go).is_none_or(|p| canvases_above(&w, p).is_empty())))
    });
    on(vm, e, CV, &["get_rootCanvas"], 0, false, |e, _, a| {
        let w = e.world()?;
        let id = w.id(&a[0])?;
        let go = w.owner(id)?;
        let root = canvases_above(&w, go).last().copied().unwrap_or(id);
        w.wrapper(root).map(Some)
    });
    on(vm, e, CV, &["get_renderOrder"], 0, false, |e, _, a| {
        let w = e.world()?;
        let id = w.id(&a[0])?;
        let root = canvases_above(&w, w.owner(id)?).last().copied().unwrap_or(id);
        Ok(Some(Value::I32(e.gfx()?.canvas_render_order.get(&root).copied().unwrap_or(-1))))
    });
    on(vm, e, CV, &["get_cachedSortingLayerValue"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, CV, &["get_sortingLayerName"], 0, false, |e, vm, _| e.string(vm, "Default"));
    on(vm, e, CV, &["set_sortingLayerName"], 1, false, |_, _, _| Ok(None));
    on(vm, e, CV, &["INTERNAL_get_pixelRect", "get_pixelRect_Injected"], 1, false, |e, vm, a| {
        let s = screen_size(e);
        e.layouts.put_rect(vm, &a[1], [0.0, 0.0, s.x, s.y])?;
        Ok(None)
    });
    on(vm, e, CV, &["get_renderingDisplaySize_Injected"], 1, false, |e, vm, a| {
        let s = screen_size(e);
        e.layouts.put_vec2(vm, &a[1], s)?;
        Ok(None)
    });
    on(vm, e, CV, &["GetDefaultCanvasMaterial", "GetDefaultCanvasTextMaterial", "GetETC1SupportedCanvasMaterial"], 0, true, |e, vm, _| default_material(e, vm).map(Some));

    const CR: &str = "UnityEngine.CanvasRenderer";
    on(vm, e, CR, &["SetMesh"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = match e.world()?.try_id(&a[1]) {
            Some(mid) => Some(mesh::mesh(e, mid)?),
            None => None,
        };
        update(e, id, |r| r.mesh = m)?;
        Ok(None)
    });
    on(vm, e, CR, &["SetMaterial"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = e.world()?.try_id(&a[1]);
        let i = a[2].as_i32()?.max(0) as usize;
        update(e, id, |r| {
            if r.materials.len() <= i {
                r.materials.resize(i + 1, None);
            }
            r.materials[i] = m;
        })?;
        Ok(None)
    });
    on(vm, e, CR, &["SetPopMaterial"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = e.world()?.try_id(&a[1]);
        let i = a[2].as_i32()?.max(0) as usize;
        update(e, id, |r| {
            if r.pop_materials.len() <= i {
                r.pop_materials.resize(i + 1, None);
            }
            r.pop_materials[i] = m;
        })?;
        Ok(None)
    });
    on(vm, e, CR, &["GetMaterial"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = renderer(e, id)?.materials.get(a[1].as_i32()?.max(0) as usize).copied().flatten();
        Ok(Some(e.world()?.wrapper_opt(m)))
    });
    on(vm, e, CR, &["GetPopMaterial"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = renderer(e, id)?.pop_materials.get(a[1].as_i32()?.max(0) as usize).copied().flatten();
        Ok(Some(e.world()?.wrapper_opt(m)))
    });
    on(vm, e, CR, &["get_materialCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(renderer(e, id)?.materials.len() as i32)))
    });
    on(vm, e, CR, &["set_materialCount"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let n = a[1].as_i32()?.max(0) as usize;
        update(e, id, |r| r.materials.resize(n, None))?;
        Ok(None)
    });
    on(vm, e, CR, &["get_popMaterialCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(renderer(e, id)?.pop_materials.len() as i32)))
    });
    on(vm, e, CR, &["set_popMaterialCount"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let n = a[1].as_i32()?.max(0) as usize;
        update(e, id, |r| r.pop_materials.resize(n, None))?;
        Ok(None)
    });
    on(vm, e, CR, &["SetTexture"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let t = e.world()?.try_id(&a[1]);
        update(e, id, |r| r.texture = t)?;
        Ok(None)
    });
    on(vm, e, CR, &["SetAlphaTexture"], 1, false, |_, _, _| Ok(None));
    let set_color = |e: &Engine, vm: &mut Runtime, this: &Value, c: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let c = e.layouts.color(vm, c)?;
        update(e, id, |r| r.color = c)?;
        Ok(None)
    };
    on(vm, e, CR, &["SetColor_Injected"], 1, false, move |e, vm, a| set_color(e, vm, &a[0], &a[1]));
    on(vm, e, CR, &["INTERNAL_CALL_SetColor"], 2, true, move |e, vm, a| set_color(e, vm, &a[0], &a[1]));
    let get_color = |e: &Engine, vm: &mut Runtime, this: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let c = renderer(e, id)?.color;
        e.layouts.put_color(vm, out, c)?;
        Ok(None)
    };
    on(vm, e, CR, &["GetColor_Injected"], 1, false, move |e, vm, a| get_color(e, vm, &a[0], &a[1]));
    on(vm, e, CR, &["INTERNAL_CALL_GetColor"], 2, true, move |e, vm, a| get_color(e, vm, &a[0], &a[1]));
    on(vm, e, CR, &["SetAlpha"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let v = f32_arg(&a[1])?;
        update(e, id, |r| r.alpha = v)?;
        Ok(None)
    });
    on(vm, e, CR, &["GetAlpha"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(renderer(e, id)?.alpha)))
    });
    on(vm, e, CR, &["GetInheritedAlpha"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let go = e.world()?.owner(id)?;
        Ok(Some(Value::F32(renderer(e, id)?.alpha * group_alpha(e, go)?)))
    });
    let clip = |e: &Engine, vm: &mut Runtime, this: &Value, rect: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let r = e.layouts.rect(vm, rect)?;
        update(e, id, |s| s.clip = Some(r))?;
        Ok(None)
    };
    on(vm, e, CR, &["EnableRectClipping_Injected"], 1, false, move |e, vm, a| clip(e, vm, &a[0], &a[1]));
    on(vm, e, CR, &["INTERNAL_CALL_EnableRectClipping"], 2, true, move |e, vm, a| clip(e, vm, &a[0], &a[1]));
    on(vm, e, CR, &["DisableRectClipping"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        update(e, id, |r| r.clip = None)?;
        Ok(None)
    });
    on(vm, e, CR, &["get_hasRectClipping"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(renderer(e, id)?.clip.is_some()))
    });
    type Flag = fn(&mut crate::native::gfx::CanvasRendererState) -> &mut bool;
    let flags: [(&str, Flag); 4] = [
        ("cull", |r| &mut r.cull),
        ("isMask", |r| &mut r.is_mask),
        ("hasPopInstruction", |r| &mut r.has_pop),
        ("cullTransparentMesh", |r| &mut r.cull_transparent),
    ];
    for (name, f) in flags {
        let get: &'static str = Box::leak(format!("get_{name}").into_boxed_str());
        let set: &'static str = Box::leak(format!("set_{name}").into_boxed_str());
        on(vm, e, CR, &[get], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let mut r = renderer(e, id)?;
            Ok(boolean(*f(&mut r)))
        });
        on(vm, e, CR, &[set], 1, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let v = bool_arg(&a[1])?;
            update(e, id, |r| *f(r) = v)?;
            Ok(None)
        });
    }
    on(vm, e, CR, &["get_hasMoved"], 0, false, |_, _, _| Ok(boolean(true)));
    for (method, relative) in [("get_absoluteDepth", false), ("get_relativeDepth", true)] {
        on(vm, e, CR, &[method], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let depth = e.gfx()?.canvas_depths.get(&id).map_or(-1, |d| if relative { d.1 } else { d.0 });
            Ok(Some(Value::I32(depth)))
        });
    }
    on(vm, e, CR, &["Clear"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        update(e, id, |r| {
            r.mesh = None;
            r.materials.clear();
            r.texture = None;
        })?;
        Ok(None)
    });
    // 2019.4 CanvasRenderer writes a new 0..vertexCount stream from slot zero,
    // replacing any old indices even when the input has no vertices.
    on(vm, e, CR, &["SplitIndicesStreamsInternal"], 2, true, |_, vm, a| {
        let (_, count) = vm.list_backing(a[0].as_object()?)?;
        let count = i32::try_from(count).map_err(|_| host("UI vertex count exceeds Int32"))?;
        vm.list_assign(a[1].as_object()?, (0..count).map(Value::I32).collect())?;
        Ok(None)
    });
    on(vm, e, CR, &["SplitUIVertexStreamsInternal"], 9, true, |e, vm, a| {
        let verts = vm.list_values(a[0].as_object()?)?;
        let mut lists: [Vec<Value>; 8] = Default::default();
        for v in &verts {
            for (name, val) in uivertex(e, vm, v)? {
                let slot = match name.as_str() {
                    "position" => 0,
                    "color" => 1,
                    "uv0" => 2,
                    "uv1" => 3,
                    "uv2" => 4,
                    "uv3" => 5,
                    "normal" => 6,
                    "tangent" => 7,
                    _ => continue,
                };
                lists[slot].push(val);
            }
        }
        for (i, values) in lists.into_iter().enumerate() {
            if let Value::Object(l) = &a[i + 1] {
                vm.list_assign(*l, values)?;
            }
        }
        Ok(None)
    });
    on(vm, e, CR, &["CreateUIVertexStreamInternal"], 10, true, |e, vm, a| {
        let mut lists: [Vec<Value>; 8] = Default::default();
        for (i, list) in lists.iter_mut().enumerate() {
            if let Value::Object(l) = &a[i + 1] {
                *list = vm.list_values(*l)?;
            }
        }
        let indices: Vec<usize> = match &a[9] {
            Value::Object(l) => vm.list_values(*l)?.iter().map(|v| v.as_i32().unwrap_or(0).max(0) as usize).collect(),
            _ => Vec::new(),
        };
        let layout = e.layouts.get(vm, "UnityEngine.UIVertex")?;
        let template = vm.default_value(&layout.ty)?;
        let names: Vec<String> = layout.fields.iter().map(|f| vm.assembly(f.assembly).and_then(|a| a.field(f.token)).map(|d| d.name.clone()).unwrap_or_default()).collect();
        let mut out = Vec::with_capacity(indices.len());
        for i in indices {
            let mut s = match &template {
                Value::Struct(s) => s.clone(),
                _ => Box::new(StructValue::new(layout.ty.clone())),
            };
            for (f, name) in layout.fields.iter().zip(&names) {
                let slot = match name.as_str() {
                    "position" => 0,
                    "color" => 1,
                    "uv0" => 2,
                    "uv1" => 3,
                    "uv2" => 4,
                    "uv3" => 5,
                    "normal" => 6,
                    "tangent" => 7,
                    _ => continue,
                };
                if let Some(v) = lists[slot].get(i) {
                    s.fields.insert(f.clone(), v.clone());
                }
            }
            out.push(Value::Struct(s));
        }
        vm.list_assign(a[0].as_object()?, out)?;
        Ok(None)
    });

    const CG: &str = "UnityEngine.CanvasGroup";
    table(vm, e, CG, &[
        ("alpha", "m_Alpha", P::Float(1.0)),
        ("interactable", "m_Interactable", P::Bool(true)),
        ("blocksRaycasts", "m_BlocksRaycasts", P::Bool(true)),
        ("ignoreParentGroups", "m_IgnoreParentGroups", P::Bool(false)),
    ]);

    const RU: &str = "UnityEngine.RectTransformUtility";
    let contains = |e: &Engine, vm: &mut Runtime, rect: &Value, point: &Value, cam: &Value| -> R<bool> {
        let p = e.layouts.vec2(vm, point)?;
        let tr = e.world()?.id(rect)?;
        let (m, r) = {
            let w = e.world()?;
            (w.world_matrix(tr)?, w.rect(tr))
        };
        let local = if let Some(c) = e.world()?.try_id(cam) {
            let v = super::camera::view(e, c)?;
            // Intersect the screen ray with the rect's plane.
            let near = v.screen_to_world(Vec3::new(p.x, p.y, 0.0));
            let far = v.screen_to_world(Vec3::new(p.x, p.y, 1.0));
            let inv = m.inverse();
            let (a, b) = (inv.transform_point3(near), inv.transform_point3(far));
            let d = b - a;
            if d.z.abs() < 1e-9 {
                return Ok(false);
            }
            let t = -a.z / d.z;
            a + d * t
        } else {
            m.inverse().transform_point3(Vec3::new(p.x, p.y, 0.0))
        };
        Ok(local.x >= r[0] && local.y >= r[1] && local.x <= r[0] + r[2] && local.y <= r[1] + r[3])
    };
    on(vm, e, RU, &["INTERNAL_CALL_RectangleContainsScreenPoint"], 3, true, move |e, vm, a| Ok(boolean(contains(e, vm, &a[0], &a[1], &a[2])?)));
    on(vm, e, RU, &["PointInRectangle_Injected"], 3, true, move |e, vm, a| Ok(boolean(contains(e, vm, &a[1], &a[0], &a[2])?)));
    let adjust_point = |e: &Engine, vm: &mut Runtime, p: &Value, out: &Value| -> R<Option<Value>> {
        let v = e.layouts.vec2(vm, p)?;
        e.layouts.put_vec2(vm, out, v)?;
        Ok(None)
    };
    on(vm, e, RU, &["PixelAdjustPoint_Injected", "INTERNAL_CALL_PixelAdjustPoint"], 4, true, move |e, vm, a| adjust_point(e, vm, &a[0], &a[3]));
    let adjust_rect = |e: &Engine, vm: &mut Runtime, rt: &Value, out: &Value| -> R<Option<Value>> {
        let r = {
            let w = e.world()?;
            w.rect(w.id(rt)?)
        };
        e.layouts.put_rect(vm, out, r)?;
        Ok(None)
    };
    on(vm, e, RU, &["PixelAdjustRect_Injected", "INTERNAL_CALL_PixelAdjustRect"], 3, true, move |e, vm, a| adjust_rect(e, vm, &a[0], &a[2]));

    const PR: &str = "UnityEngine.UISystemProfilerApi";
    on(vm, e, PR, &["BeginSample", "EndSample"], 1, true, |_, _, _| Ok(None));
    on(vm, e, PR, &["AddMarker"], 2, true, |_, _, _| Ok(None));
}
