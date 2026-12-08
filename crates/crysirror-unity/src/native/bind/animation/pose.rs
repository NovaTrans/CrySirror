// SPDX-License-Identifier: MPL-2.0
//! Resolve clip-relative binding paths in the live hierarchy and apply
//! sampled properties before LateUpdate and the canvas rebuild.
use crate::animator::{Binding, UiProperty, crc32};
use crate::managed;
use crate::native::{
    Engine, R,
    bind::props,
    lifecycle,
    world::{Kind, World},
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::{HashMap, HashSet};

pub(super) fn targets(w: &World, root: i32) -> R<HashMap<u32, i32>> {
    let mut out = HashMap::new();
    let mut stack = vec![(root, String::new())];
    let mut seen = HashSet::new();
    while let Some((go, path)) = stack.pop() {
        if !seen.insert(go) {
            continue;
        }
        out.entry(crc32(&path)).or_insert(go);
        let tr = w.tr(w.transform_of(go)?)?;
        for &child in tr.children.iter().rev() {
            let go = w.tr(child)?.go;
            let name = &w.obj(go)?.name;
            let path = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}/{name}")
            };
            stack.push((go, path));
        }
    }
    Ok(out)
}

fn script(
    e: &Engine,
    vm: &mut Runtime,
    go: i32,
    name: &str,
) -> R<Option<(i32, crysirror_dotnet::clr::ObjectRef)>> {
    let w = e.world()?;
    for &id in &w.go(go)?.components {
        let obj = w.obj(id)?;
        if matches!(obj.kind, Kind::Script(_)) && e.derives(vm, &obj.ty, name)? {
            return Ok(Some((id, obj.wrapper.object())));
        }
    }
    Ok(None)
}

/// Read the live rest pose before a Timeline graph writes an animated channel.
pub(super) fn rest(
    e: &Engine,
    vm: &mut Runtime,
    root: i32,
    types: &[String],
    bindings: &[(Binding, usize)],
) -> R<Vec<Option<f32>>> {
    let paths = targets(&*e.world()?, root)?;
    let mut values = Vec::with_capacity(bindings.len());
    for (b, k) in bindings {
        let Some(&go) = paths.get(&b.path) else {
            values.push(None);
            continue;
        };
        let w = e.world()?;
        let tr = w.transform_of(go)?;
        let value = match (b.class_id, b.attribute, b.ugui(*k)) {
            (4, 1, _) => Some(w.local_position(tr)?[*k]),
            (4, 2, _) => Some(w.tr(tr)?.rotation.to_array()[*k]),
            (4, 3, _) => Some(w.tr(tr)?.scale[*k]),
            (_, _, Some(UiProperty::AnchoredPosition(i))) => {
                w.tr(tr)?.rect.as_ref().map(|r| r.anchored_position[i])
            }
            (_, _, Some(UiProperty::SizeDelta(i))) => {
                w.tr(tr)?.rect.as_ref().map(|r| r.size_delta[i])
            }
            (_, _, Some(UiProperty::Active)) => Some(if w.go(go)?.active_self { 1. } else { 0. }),
            (_, _, Some(UiProperty::GroupAlpha)) => w.go(go)?.components.iter().find_map(|id| {
                let obj = w.obj(*id).ok()?;
                let Kind::Component(c) = &obj.kind else {
                    return None;
                };
                (obj.class == 225).then(|| c.fields.float("m_Alpha").unwrap_or(1.) as f32)
            }),
            (
                _,
                _,
                Some(prop @ (UiProperty::Color(_) | UiProperty::Fill | UiProperty::RaycastTarget)),
            ) => {
                drop(w);
                let Some(name) = b
                    .script
                    .path_id
                    .checked_sub(1)
                    .and_then(|i| types.get(i as usize))
                else {
                    values.push(None);
                    continue;
                };
                let Some((_, obj)) = script(e, vm, go, name)? else {
                    values.push(None);
                    continue;
                };
                match prop {
                    UiProperty::Color(i) => {
                        let field = color_field(b, i);
                        let v = vm.get_field(obj, field)?;
                        Some(e.layouts.color(vm, &v)?[i])
                    }
                    UiProperty::RaycastTarget => {
                        Some(vm.get_field(obj, "m_RaycastTarget")?.as_i32()? as f32)
                    }
                    UiProperty::Fill => match vm.get_field(obj, "m_FillAmount")? {
                        Value::F32(v) => Some(v),
                        _ => None,
                    },
                    _ => unreachable!(),
                }
            }
            _ => None,
        };
        values.push(value);
    }
    Ok(values)
}

fn color_field(b: &Binding, i: usize) -> &'static str {
    let component = ["r", "g", "b", "a"][i];
    if b.attribute == crc32(&format!("m_fontColor.{component}")) {
        "m_fontColor"
    } else {
        "m_Color"
    }
}

pub(super) fn apply(
    e: &Engine,
    vm: &mut Runtime,
    root: i32,
    script_types: &[String],
    values: &[(Binding, usize, f32)],
) -> R<()> {
    if values.is_empty() {
        return Ok(());
    }
    let paths = targets(&*e.world()?, root)?;
    let mut changed = Vec::new();
    for (b, channel, value) in values {
        let Some(&go) = paths.get(&b.path) else {
            continue;
        };
        if b.pptr {
            e.warn(format!(
                "unsupported animation object reference binding {}",
                b.attribute
            ));
            continue;
        }
        if b.class_id == 4 && matches!(b.attribute, 1..=3) {
            let mut w = e.world()?;
            let id = w.transform_of(go)?;
            match b.attribute {
                1 => {
                    let mut p = w.local_position(id)?;
                    p[*channel] = *value;
                    w.set_local_position(id, p)?;
                }
                2 => {
                    let rotation = &mut w.tr_mut(id)?.rotation;
                    let mut q = rotation.to_array();
                    q[*channel] = *value;
                    *rotation = glam::Quat::from_array(q);
                }
                3 => w.tr_mut(id)?.scale[*channel] = *value,
                _ => unreachable!(),
            }
            w.mark_changed(id);
            continue;
        }
        match b.ugui(*channel) {
            Some(UiProperty::GroupAlpha) => {
                let component = {
                    let w = e.world()?;
                    w.go(go)?
                        .components
                        .iter()
                        .copied()
                        .find(|id| w.obj(*id).is_ok_and(|o| o.class == 225))
                };
                if let Some(id) = component {
                    props::update_fields(e, id, |f| {
                        props::set_field(f, "m_Alpha", managed::Value::Float(f64::from(*value)))
                    })?;
                }
            }
            Some(UiProperty::Active) => {
                super::super::core::set_active(e, vm, go, *value > 0.5)?;
            }
            Some(prop @ (UiProperty::AnchoredPosition(_) | UiProperty::SizeDelta(_))) => {
                let mut w = e.world()?;
                let id = w.transform_of(go)?;
                if let Some(rect) = &mut w.tr_mut(id)?.rect {
                    match prop {
                        UiProperty::AnchoredPosition(i) => rect.anchored_position[i] = *value,
                        UiProperty::SizeDelta(i) => rect.size_delta[i] = *value,
                        _ => unreachable!(),
                    }
                    w.mark_changed(id);
                }
            }
            Some(prop @ (UiProperty::Color(_) | UiProperty::Fill | UiProperty::RaycastTarget)) => {
                let Some(name) = b
                    .script
                    .path_id
                    .checked_sub(1)
                    .and_then(|i| script_types.get(i as usize))
                else {
                    continue;
                };
                let Some((id, object)) = script(e, vm, go, name)? else {
                    continue;
                };
                match prop {
                    UiProperty::Color(i) => {
                        let field = color_field(b, i);
                        let old = vm.get_field(object, field)?;
                        let mut color = e.layouts.color(vm, &old)?;
                        if color[i].to_bits() == value.to_bits() {
                            continue;
                        }
                        color[i] = *value;
                        let value = e.layouts.make(vm, "UnityEngine.Color", &color)?;
                        vm.set_field(object, field, value)?;
                    }
                    UiProperty::RaycastTarget => {
                        let enabled = i32::from(*value != 0.);
                        if vm.get_field(object, "m_RaycastTarget")?.as_i32()? == enabled {
                            continue;
                        }
                        vm.set_field(object, "m_RaycastTarget", Value::I32(enabled))?;
                    }
                    UiProperty::Fill => {
                        let old = vm.get_field(object, "m_FillAmount")?;
                        if matches!(old,Value::F32(v) if v.to_bits()==value.to_bits()) {
                            continue;
                        }
                        vm.set_field(object, "m_FillAmount", Value::F32(*value))?;
                    }
                    _ => unreachable!(),
                }
                if !changed.contains(&id) {
                    changed.push(id)
                }
            }
            _ => {
                e.warn(format!(
                    "unsupported animation binding class {} attribute {} (path {})",
                    b.class_id, b.attribute, b.path
                ));
            }
        }
    }
    for id in changed {
        lifecycle::send(e, vm, id, "OnDidApplyAnimationProperties")?;
    }
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn verify_raycast_target(e: &Engine, vm: &mut Runtime) -> anyhow::Result<()> {
    let image = e.managed_type(vm, "UnityEngine.UI.Image")?;
    let graphic = e.managed_type(vm, "UnityEngine.UI.Graphic")?;
    let go = crate::native::bind::core::create_game_object(e, vm, None, "animated", false)?;
    let id = crate::native::bind::core::add_component(e, vm, go, &image)?;
    let wrapper = e.world()?.wrapper(id)?;
    let getter = vm.find_method(
        graphic.assembly,
        "UnityEngine.UI.Graphic",
        "get_raycastTarget",
        0,
    )?;
    let binding = Binding {
        path: 0,
        attribute: 4228073214,
        class_id: 114,
        script: crate::PPtr {
            file_id: 0,
            path_id: 1,
        },
        pptr: false,
        curves: 1,
    };
    assert_eq!(binding.attribute, crc32("m_RaycastTarget"));
    let types = vec!["UnityEngine.UI.Image".to_owned()];
    let original = rest(e, vm, go, &types, &[(binding.clone(), 0)])?[0].unwrap();
    let read = |vm: &mut Runtime| -> anyhow::Result<i32> {
        Ok(vm
            .invoke(getter.clone(), std::slice::from_ref(&wrapper))?
            .unwrap()
            .as_i32()?)
    };
    for n in [0., 1., 1., original] {
        apply(e, vm, go, &types, &[(binding.clone(), 0, n)])?;
        assert_eq!(read(vm)?, n as i32);
        assert_eq!(rest(e, vm, go, &types, &[(binding.clone(), 0)])?, [Some(n)]);
    }
    let other = vec!["UnityEngine.UI.RawImage".to_string()];
    apply(e, vm, go, &other, &[(binding, 0, 1. - original)])?;
    assert_eq!(read(vm)?, original as i32);
    Ok(())
}
