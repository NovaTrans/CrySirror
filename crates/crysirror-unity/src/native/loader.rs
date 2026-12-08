// SPDX-License-Identifier: MPL-2.0
//! Serialized objects to native objects with managed wrappers. Loading a
//! pointer registers its target immediately; script field restores are
//! queued and drained by the outermost load so reference chains never
//! recurse through the native stack.
use super::{
    Engine, R, anyhow_err, assets::Source, classes, host,
    serial::{self, Context},
    world::{self, Component, GameObject, Kind, RectData, Script, Transform},
};
use crate::{PPtr, managed::{self, Fields}};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, value::ObjectData};
use glam::{Quat, Vec2, Vec3};
use std::collections::HashMap;

/// Scene handle of objects that belong to an asset (prefab) rather than a scene.
pub(crate) const ASSET_SCENE: i32 = 0;

pub(crate) struct Pending {
    pub restores: Vec<(i32, Source, Fields)>,
    pub draining: bool,
}

fn tag_name(engine: &Engine, tag: i64) -> String {
    match tag {
        0 => "Untagged".into(),
        1 => "Respawn".into(),
        2 => "Finish".into(),
        3 => "EditorOnly".into(),
        5 => "MainCamera".into(),
        6 => "Player".into(),
        7 => "GameController".into(),
        t if t >= 20000 => engine.tags.get((t - 20000) as usize).cloned().unwrap_or_default(),
        _ => "Untagged".into(),
    }
}

pub(crate) fn tag_index(engine: &Engine, tag: &str) -> Option<i64> {
    Some(match tag {
        "Untagged" => 0,
        "Respawn" => 1,
        "Finish" => 2,
        "EditorOnly" => 3,
        "MainCamera" => 5,
        "Player" => 6,
        "GameController" => 7,
        other => 20000 + engine.tags.iter().position(|t| t == other)? as i64,
    })
}

fn vec3(f: &Fields, name: &str, default: Vec3) -> Vec3 {
    f.components(name).filter(|v| v.len() >= 3).map_or(default, |v| Vec3::new(v[0], v[1], v[2]))
}
fn vec2(f: &Fields, name: &str, default: Vec2) -> Vec2 {
    f.components(name).filter(|v| v.len() >= 2).map_or(default, |v| Vec2::new(v[0], v[1]))
}

/// The managed script class of a MonoBehaviour's `m_Script`.
fn script_type(engine: &Engine, vm: &mut Runtime, file: usize, script: PPtr) -> R<Option<TypeHandle>> {
    if script.is_null() {
        return Ok(None);
    }
    let fields = {
        let mut files = engine.files()?;
        let Some(target) = files.resolve(file, script.file_id).map_err(anyhow_err)? else {
            return Ok(None);
        };
        files.decode(Source { file: target, path_id: script.path_id }).map_err(anyhow_err)?
    };
    let class = fields.string("m_ClassName").unwrap_or_default();
    let ns = fields.string("m_Namespace").unwrap_or_default();
    let assembly = fields.string("m_AssemblyName").unwrap_or_default();
    let full = if ns.is_empty() { class.to_owned() } else { format!("{ns}.{class}") };
    let asm = assembly.strip_suffix(".dll").unwrap_or(assembly);
    let mut found = vm
        .assemblies()
        .filter(|(_, a)| a.name.eq_ignore_ascii_case(asm))
        .find_map(|(id, _)| vm.find_type(id, &full).ok());
    // Built-in resources name the monolithic UnityEngine.dll; module players
    // (2017.2+) keep its types in UnityEngine.*Module assemblies.
    if found.is_none() && asm.eq_ignore_ascii_case("UnityEngine") {
        found = vm
            .assemblies()
            .filter(|(_, a)| a.name.starts_with("UnityEngine.") && a.name.ends_with("Module"))
            .find_map(|(id, _)| vm.find_type(id, &full).ok());
    }
    if let Some(ty) = &found {
        super::lifecycle::register_script_order(engine, vm, ty, fields.int("m_ExecutionOrder").unwrap_or_default() as i32)?;
    } else {
        engine.warn(format!("MonoScript {assembly}!{full} has no loaded type"));
    }
    Ok(found)
}

/// Load (or return) the object a pointer in `file` designates.
pub(crate) fn load_pptr(engine: &Engine, vm: &mut Runtime, file: usize, p: PPtr) -> R<Value> {
    if p.is_null() {
        return Ok(Value::Null);
    }
    let target = engine.files()?.resolve(file, p.file_id).map_err(anyhow_err)?;
    let Some(target) = target else { return Ok(Value::Null) };
    let id = load(engine, vm, Source { file: target, path_id: p.path_id })?;
    Ok(engine.world()?.wrapper_opt(id))
}

/// Load an object and drain the queued script restores.
pub(crate) fn load(engine: &Engine, vm: &mut Runtime, src: Source) -> R<Option<i32>> {
    let id = load_one(engine, vm, src)?;
    drain(engine, vm)?;
    Ok(id)
}

pub(crate) fn drain(engine: &Engine, vm: &mut Runtime) -> R<()> {
    let _scope = engine.scope();
    {
        let mut s = engine.schedule()?;
        if s.pending.draining {
            return Ok(());
        }
        s.pending.draining = true;
    }
    let result = (|| -> R<()> {
        loop {
            let next = engine.schedule()?.pending.restores.pop();
            let Some((id, src, fields)) = next else { return Ok(()) };
            let (wrapper, ty) = {
                let w = engine.world()?;
                let Ok(o) = w.obj(id) else { continue };
                (o.wrapper.object(), o.ty.clone())
            };
            if let Some(ctor) = engine.message(vm, &ty, ".ctor")? {
                vm.invoke(ctor, &[Value::Object(wrapper)])?;
            }
            serial::restore(engine, vm, wrapper, &ty, &fields, Context::File(src.file), 0)
                .map_err(|e| host(format!("{}: {e}", vm.type_name(&ty).unwrap_or_default())))?;
            serial::after_deserialize(engine, vm, wrapper, &ty)?;
            // ScriptableObject assets receive Awake/OnEnable when loaded.
            let is_asset = matches!(&engine.world()?.obj(id)?.kind, Kind::Script(s) if s.go.is_none());
            if is_asset {
                super::lifecycle::scriptable_loaded(engine, vm, id)?;
            }
        }
    })();
    engine.schedule()?.pending.draining = false;
    result
}

fn load_one(engine: &Engine, vm: &mut Runtime, src: Source) -> R<Option<i32>> {
    if let Some(&id) = engine.loaded.lock().map_err(|_| host("loaded lock"))?.get(&src)
        && engine.world()?.objects.contains_key(&id)
    {
        return Ok(Some(id));
    }
    let (info, fields) = {
        let files = engine.files()?;
        let info = files.info(src).map_err(anyhow_err)?;
        let fields = files.decode(src).map_err(anyhow_err)?;
        (info, fields)
    };
    let class = info.class_id;
    let name = if class == super::bind::material::CLASS_SHADER {
        super::bind::material::shader_field_name(&fields)
    } else {
        fields.string("m_Name").unwrap_or_default().to_owned()
    };
    // Wrapper type.
    let ty = if class == world::CLASS_MONO_BEHAVIOUR {
        match script_type(engine, vm, src.file, fields.pptr("m_Script").unwrap_or_default())? {
            Some(t) => t,
            None => return Ok(None),
        }
    } else {
        let Some(managed) = classes::managed(class) else {
            engine.warn(format!("Unity class {class} has no scripting type"));
            return Ok(None);
        };
        match engine.managed_type(vm, &managed) {
            Ok(t) => t,
            Err(_) => {
                engine.warn(format!("Unity class {managed} is not in the loaded assemblies"));
                return Ok(None);
            }
        }
    };
    let wrapper = engine.new_wrapper(vm, &ty)?;
    let root = vm.root(wrapper)?;
    let kind = match class {
        world::CLASS_GAME_OBJECT => Kind::GameObject(GameObject {
            components: Vec::new(),
            layer: fields.int("m_Layer").unwrap_or(0) as i32,
            tag: tag_name(engine, fields.int("m_Tag").unwrap_or(0)),
            active_self: fields.bool("m_IsActive").unwrap_or(true),
            scene: ASSET_SCENE,
        }),
        world::CLASS_TRANSFORM | world::CLASS_RECT_TRANSFORM => Kind::Transform(Transform {
            go: 0,
            parent: None,
            children: Vec::new(),
            position: vec3(&fields, "m_LocalPosition", Vec3::ZERO),
            rotation: fields
                .components("m_LocalRotation")
                .filter(|q| q.len() >= 4)
                .map_or(Quat::IDENTITY, |q| Quat::from_xyzw(q[0], q[1], q[2], q[3])),
            scale: vec3(&fields, "m_LocalScale", Vec3::ONE),
            rect: (class == world::CLASS_RECT_TRANSFORM).then(|| RectData {
                anchor_min: vec2(&fields, "m_AnchorMin", Vec2::splat(0.5)),
                anchor_max: vec2(&fields, "m_AnchorMax", Vec2::splat(0.5)),
                anchored_position: vec2(&fields, "m_AnchoredPosition", Vec2::ZERO),
                size_delta: vec2(&fields, "m_SizeDelta", Vec2::splat(100.0)),
                pivot: vec2(&fields, "m_Pivot", Vec2::splat(0.5)),
            }),
            has_changed: true,
        }),
        world::CLASS_MONO_BEHAVIOUR => {
            let go = fields.pptr("m_GameObject").filter(|p| !p.is_null());
            Kind::Script(Script {
                go: go.map(|_| 0),
                enabled: fields.bool("m_Enabled").unwrap_or(true),
                ..Script::default()
            })
        }
        c if classes::is_component(c) => Kind::Component(Component {
            go: 0,
            enabled: fields.bool("m_Enabled").unwrap_or(true),
            fields: Fields::default(),
            file: Some(src.file),
        }),
        _ => Kind::Asset(world::Asset { source: Some(src), fields: None }),
    };
    let id = {
        let mut w = engine.world()?;
        let id = w.allocate_id(true);
        w.insert(vm, id, wrapper, class, ty.clone(), name, kind)?;
        id
    };
    engine.loaded.lock().map_err(|_| host("loaded lock"))?.insert(src, id);
    drop(root);
    // Links to other objects.
    let file = src.file;
    let link = |vm: &mut Runtime, p: Option<PPtr>| -> R<Option<i32>> {
        let Some(p) = p.filter(|p| !p.is_null()) else { return Ok(None) };
        let Some(target) = engine.files()?.resolve(file, p.file_id).map_err(anyhow_err)? else {
            return Ok(None);
        };
        load_one(engine, vm, Source { file: target, path_id: p.path_id })
    };
    match class {
        world::CLASS_GAME_OBJECT => {
            let mut components = Vec::new();
            for entry in fields.array("m_Component").unwrap_or(&[]) {
                let p = match entry {
                    crate::managed::Value::Struct(s) => {
                        s.pptr("component").or_else(|| s.pptr("second"))
                    }
                    crate::managed::Value::PPtr(p) => Some(*p),
                    _ => None,
                };
                if let Some(c) = link(vm, p)? {
                    components.push(c);
                }
            }
            let mut w = engine.world()?;
            for &c in &components {
                match &mut w.obj_mut(c)?.kind {
                    Kind::Transform(t) => t.go = id,
                    Kind::Component(k) => k.go = id,
                    Kind::Script(s) => s.go = Some(id),
                    _ => {}
                }
            }
            w.membership += 1;
            // The transform is always the first component.
            if let Some(pos) = components
                .iter()
                .position(|&c| matches!(w.objects.get(&c).map(|o| &o.kind), Some(Kind::Transform(_))))
            {
                let t = components.remove(pos);
                components.insert(0, t);
            }
            w.go_mut(id)?.components = components;
        }
        world::CLASS_TRANSFORM | world::CLASS_RECT_TRANSFORM => {
            let parent = link(vm, fields.pptr("m_Father"))?;
            let mut children = Vec::new();
            for c in fields.array("m_Children").unwrap_or(&[]) {
                if let crate::managed::Value::PPtr(p) = c
                    && let Some(c) = link(vm, Some(*p))?
                {
                    children.push(c);
                }
            }
            let go = link(vm, fields.pptr("m_GameObject"))?;
            let mut w = engine.world()?;
            let t = w.tr_mut(id)?;
            t.parent = parent;
            t.children = children;
            if let Some(go) = go {
                t.go = go;
            }
        }
        world::CLASS_MONO_BEHAVIOUR => {
            let go = link(vm, fields.pptr("m_GameObject"))?;
            {
                let mut w = engine.world()?;
                if let Kind::Script(s) = &mut w.obj_mut(id)?.kind {
                    s.go = go;
                }
                w.membership += 1;
            }
            engine.schedule()?.pending.restores.push((id, src, fields));
        }
        c if classes::is_component(c) => {
            let go = link(vm, fields.pptr("m_GameObject"))?;
            let mut w = engine.world()?;
            if let Kind::Component(k) = &mut w.obj_mut(id)?.kind {
                if let Some(go) = go {
                    k.go = go;
                }
                k.fields = fields;
            }
        }
        _ => {
            if let Kind::Asset(a) = &mut engine.world()?.obj_mut(id)?.kind {
                a.fields = Some(fields);
            }
        }
    }
    if class == super::bind::audio::CLASS_AUDIO_CLIP {
        super::bind::audio::loading::preload(engine, id)?;
    }
    Ok(Some(id))
}

/// Load every GameObject of a scene file into `scene`. Returns the roots in
/// file order and all GameObjects.
pub(crate) fn load_scene(
    engine: &Engine,
    vm: &mut Runtime,
    file: usize,
    scene: i32,
) -> R<Vec<i32>> {
    let objects: Vec<i64> = engine.files()?.files[file]
        .file
        .objects
        .iter()
        .filter(|o| o.class_id == world::CLASS_GAME_OBJECT)
        .map(|o| o.path_id)
        .collect();
    let mut gos = Vec::new();
    for path_id in objects {
        if let Some(id) = load_one(engine, vm, Source { file, path_id })? {
            gos.push(id);
        }
    }
    drain(engine, vm)?;
    let mut w = engine.world()?;
    let mut roots = Vec::new();
    for &g in &gos {
        w.go_mut(g)?.scene = scene;
        let tr = w.transform_of(g)?;
        if w.tr(tr)?.parent.is_none() {
            roots.push(g);
        }
    }
    if let Some(r) = w.roots_mut(scene) {
        r.extend(roots.iter().copied());
    }
    Ok(gos)
}

fn remap_skin_pointers(fields: &mut Fields, remap: impl Fn(PPtr) -> R<PPtr>) -> R<()> {
    for (name, field) in &mut fields.0 {
        match (name.as_str(), field) {
            ("m_Bones", managed::Value::Array(bones)) => {
                for bone in bones {
                    if let managed::Value::PPtr(p) = bone { *p = remap(*p)?; }
                }
            }
            ("m_RootBone", managed::Value::PPtr(p)) => *p = remap(*p)?,
            _ => {}
        }
    }
    Ok(())
}

/// Clone a GameObject hierarchy (`Object.Instantiate`). References inside
/// the hierarchy are remapped to the clones; others are kept.
pub(crate) fn instantiate(
    engine: &Engine,
    vm: &mut Runtime,
    root: i32,
    parent: Option<i32>,
    scene: i32,
) -> R<(i32, HashMap<i32, i32>)> {
    let _scope = engine.scope();
    let (gos, mut map) = {
        let w = engine.world()?;
        (w.hierarchy(root), HashMap::new())
    };
    // Phase 1: allocate wrappers and native copies.
    let mut members = Vec::new();
    for &g in &gos {
        let comps = engine.world()?.go(g)?.components.clone();
        members.push(g);
        members.extend(comps);
    }
    for &old in &members {
        let (ty, class, name) = {
            let w = engine.world()?;
            let o = w.obj(old)?;
            (o.ty.clone(), o.class, o.name.clone())
        };
        let wrapper = engine.new_wrapper(vm, &ty)?;
        let kind = {
            let w = engine.world()?;
            match &w.obj(old)?.kind {
                Kind::GameObject(g) => Kind::GameObject(GameObject {
                    components: Vec::new(),
                    layer: g.layer,
                    tag: g.tag.clone(),
                    active_self: g.active_self,
                    scene,
                }),
                Kind::Transform(t) => Kind::Transform(Transform {
                    go: 0,
                    parent: None,
                    children: Vec::new(),
                    position: t.position,
                    rotation: t.rotation,
                    scale: t.scale,
                    rect: t.rect.clone(),
                    has_changed: true,
                }),
                Kind::Component(c) => Kind::Component(Component {
                    go: 0,
                    enabled: c.enabled,
                    fields: c.fields.clone(),
                    file: c.file,
                }),
                Kind::Script(s) => Kind::Script(Script { go: Some(0), enabled: s.enabled, ..Script::default() }),
                Kind::Asset(_) => return Err(host("cannot instantiate an asset inside a hierarchy")),
            }
        };
        let mut w = engine.world()?;
        let id = w.allocate_id(false);
        let display = if old == root { format!("{name}(Clone)") } else { name };
        w.insert(vm, id, wrapper, class, ty, display, kind)?;
        map.insert(old, id);
    }
    // Phase 2: links.
    {
        let mut w = engine.world()?;
        for &g in &gos {
            let comps: Vec<i32> = w.go(g)?.components.iter().map(|c| map[c]).collect();
            let ng = map[&g];
            for &c in &comps {
                match &mut w.obj_mut(c)?.kind {
                    Kind::Transform(t) => t.go = ng,
                    Kind::Component(k) => k.go = ng,
                    Kind::Script(s) => s.go = Some(ng),
                    _ => {}
                }
                w.membership += 1;
            }
            w.go_mut(ng)?.components = comps;
            let tr = w.transform_of(g)?;
            let children: Vec<i32> = w.tr(tr)?.children.iter().filter_map(|c| map.get(c).copied()).collect();
            let old_parent = w.tr(tr)?.parent;
            let ntr = map[&tr];
            let t = w.tr_mut(ntr)?;
            t.children = children;
            t.parent = if g == root { None } else { old_parent.and_then(|p| map.get(&p).copied()) };
        }
        let nroot = map[&root];
        if let Some(r) = w.roots_mut(scene) {
            r.push(nroot);
        }
        if let Some(p) = parent {
            let ntr = w.transform_of(nroot)?;
            w.set_parent(ntr, Some(p), false)?;
        }
    }
    // A cloned SkinnedMeshRenderer follows the cloned skeleton. Keep
    // external bones when only part of the hierarchy is instantiated.
    for &old in &members {
        let new = map[&old];
        if engine.world()?.obj(new)?.class != super::bind::renderer::CLASS_SKINNED_MESH_RENDERER {
            continue;
        }
        let (mut fields, file) = super::bind::props::component_fields(engine, new)?;
        remap_skin_pointers(&mut fields, |p| {
            if p.is_null() { return Ok(p); }
            let source_id = if p.file_id == super::bind::props::INSTANCE_FILE {
                i32::try_from(p.path_id).ok()
            } else if let Some(file) = file {
                let target = engine.files()?.resolve(file, p.file_id).map_err(anyhow_err)?;
                match target {
                    Some(file) => engine.loaded.lock().map_err(|_| host("loaded objects lock"))?
                        .get(&Source { file, path_id: p.path_id }).copied(),
                    None => None,
                }
            } else {
                None
            };
            Ok(source_id.and_then(|id| map.get(&id)).map_or(p, |&id| PPtr {
                file_id: super::bind::props::INSTANCE_FILE,
                path_id: i64::from(id),
            }))
        })?;
        super::bind::props::update_fields(engine, new, |f| *f = fields)?;
    }
    // Phase 3: script fields (constructor, then a copy of serialized fields).
    for &old in &members {
        let new = map[&old];
        let is_script = matches!(engine.world()?.obj(old)?.kind, Kind::Script(_));
        if !is_script {
            continue;
        }
        let (src, dst, ty) = {
            let w = engine.world()?;
            (w.obj(old)?.wrapper.object(), w.obj(new)?.wrapper.object(), w.obj(old)?.ty.clone())
        };
        if let Some(ctor) = engine.message(vm, &ty, ".ctor")? {
            vm.invoke(ctor, &[Value::Object(dst)])?;
        }
        copy_fields(engine, vm, src, dst, &ty, &map, 0)?;
    }
    Ok((map[&root], map))
}

fn copy_fields(
    engine: &Engine,
    vm: &mut Runtime,
    src: crysirror_dotnet::clr::ObjectRef,
    dst: crysirror_dotnet::clr::ObjectRef,
    ty: &TypeHandle,
    map: &HashMap<i32, i32>,
    depth: usize,
) -> R<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    // Instantiate serializes the source and deserializes the copy.
    serial::before_serialize(engine, vm, src, ty)?;
    let fields = crysirror_dotnet::clr::unity::serialized_field_handles(vm, ty)?;
    for f in fields {
        let v = vm.read_byref(&ManagedByRef::Field { object: src, field: f.clone() })?;
        let v = copy_value(engine, vm, v, map, depth + 1)?;
        vm.write_byref(&ManagedByRef::Field { object: dst, field: f }, v)?;
    }
    serial::after_deserialize(engine, vm, dst, ty)
}

fn copy_value(
    engine: &Engine,
    vm: &mut Runtime,
    v: Value,
    map: &HashMap<i32, i32>,
    depth: usize,
) -> R<Value> {
    if depth > 12 {
        return Ok(v);
    }
    match v {
        Value::Object(o) => {
            let known = engine.world()?.by_wrapper.get(&o).copied();
            if let Some(id) = known {
                let w = engine.world()?;
                return Ok(match map.get(&id) {
                    Some(n) => w.wrapper(*n)?,
                    None => Value::Object(o),
                });
            }
            let data = vm.heap.get(o)?.clone();
            match data {
                ObjectData::String(_) => Ok(Value::Object(o)),
                ObjectData::Array { element_type, elements, .. } => {
                    let mut out = Vec::with_capacity(elements.len());
                    for e in elements.iter() {
                        let c = copy_value(engine, vm, e, map, depth + 1)?;
                        engine.keep(vm, &c)?;
                        out.push(c);
                    }
                    Ok(Value::Object(vm.new_array(element_type, out)?))
                }
                ObjectData::Instance { ty, .. } => {
                    let name = vm.type_name(&ty)?;
                    if ty.is_builtin() && name.starts_with("System.Collections.Generic.List") {
                        let items = vm.list_values(o)?;
                        let mut out = Vec::with_capacity(items.len());
                        for e in items {
                            let c = copy_value(engine, vm, e, map, depth + 1)?;
                            engine.keep(vm, &c)?;
                            out.push(c);
                        }
                        return Ok(Value::Object(vm.new_list(&ty, out)?));
                    }
                    if ty.is_builtin() {
                        return Ok(Value::Object(o));
                    }
                    let copy = serial::construct(engine, vm, &ty)?;
                    copy_fields(engine, vm, o, copy, &ty, map, depth + 1)?;
                    Ok(Value::Object(copy))
                }
                _ => Ok(Value::Object(o)),
            }
        }
        Value::Struct(mut s) => {
            let keys: Vec<_> = s.fields.keys().cloned().collect();
            for k in keys {
                if let Some(inner) = s.fields.get(&k).cloned() {
                    let c = copy_value(engine, vm, inner, map, depth + 1)?;
                    s.fields.insert(k, c);
                }
            }
            Ok(Value::Struct(s))
        }
        other => Ok(other),
    }
}

#[cfg(test)]
mod skin_clone_tests {
    use super::*;
    #[test]
    fn skinned_prefab_clones_its_bones_preserving_external_and_asset_references() {
        use managed::Value::{Array, PPtr as Ref};
        let inside = PPtr {file_id: 0, path_id: 4};
        let outside = PPtr {file_id: 1, path_id: 4};
        let instance = PPtr {file_id: super::super::bind::props::INSTANCE_FILE, path_id: 20};
        let mut f = Fields(vec![
            ("m_RootBone".into(), Ref(inside)),
            ("m_Bones".into(), Array(vec![Ref(inside), Ref(outside), Ref(PPtr::default())])),
            ("m_Mesh".into(), Ref(inside)),
        ]);
        remap_skin_pointers(&mut f, |p| Ok(if p == inside { instance } else { p })).unwrap();
        assert_eq!(f.pptr("m_RootBone"), Some(instance));
        assert_eq!(f.array("m_Bones").unwrap(), [Ref(instance), Ref(outside), Ref(PPtr::default())]);
        assert_eq!(f.pptr("m_Mesh"), Some(inside));
    }
}
