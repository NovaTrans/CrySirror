// SPDX-License-Identifier: MPL-2.0
//! Object, GameObject, Component, Behaviour, MonoBehaviour, ScriptableObject,
//! Transform and RectTransform.
mod primitive;
mod remaining;
use super::on;
use crate::native::{
    Engine, R, Shared, classes, host, lifecycle, loader,
    math::{bool_arg, boolean, f32_arg},
    text,
    world::{self, Component, GameObject, Kind, RectData, Script, Transform},
};
use crysirror_dotnet::clr::{ObjectRef, Runtime, TypeHandle, Value};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::collections::HashMap;
use std::sync::OnceLock;

fn class_by_managed(name: &str) -> Option<i32> {
    static MAP: OnceLock<HashMap<String, i32>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = HashMap::new();
        for id in 0..2000 {
            if let Some(n) = classes::managed(id) {
                m.entry(n).or_insert(id);
            }
        }
        m
    })
    .get(name)
    .copied()
}

fn id(e: &Engine, v: &Value) -> R<i32> {
    e.world()?.id(v)
}

fn type_arg(vm: &Runtime, v: &Value) -> R<TypeHandle> {
    vm.type_of_object(v)?.ok_or_else(|| host("expected a System.Type"))
}

/// Create a GameObject with its Transform in the active scene.
pub(crate) fn create_game_object(
    e: &Engine,
    vm: &mut Runtime,
    wrapper: Option<ObjectRef>,
    name: &str,
    rect: bool,
) -> R<i32> {
    let go_ty = e.managed_type(vm, "UnityEngine.GameObject")?;
    let go_obj = match wrapper {
        Some(w) => w,
        None => vm.new_object(&go_ty)?,
    };
    let _root = vm.root(go_obj)?;
    let tr_name = if rect { "UnityEngine.RectTransform" } else { "UnityEngine.Transform" };
    let tr_ty = e.managed_type(vm, tr_name)?;
    let tr_obj = vm.new_object(&tr_ty)?;
    let mut w = e.world()?;
    let scene = w.active_scene;
    let go = w.allocate_id(false);
    w.insert(
        vm,
        go,
        go_obj,
        world::CLASS_GAME_OBJECT,
        go_ty,
        name.to_owned(),
        Kind::GameObject(GameObject { components: Vec::new(), layer: 0, tag: "Untagged".into(), active_self: true, scene }),
    )?;
    let tr = w.allocate_id(false);
    w.insert(
        vm,
        tr,
        tr_obj,
        if rect { world::CLASS_RECT_TRANSFORM } else { world::CLASS_TRANSFORM },
        tr_ty,
        name.to_owned(),
        Kind::Transform(Transform {
            go,
            parent: None,
            children: Vec::new(),
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            rect: rect.then(RectData::default),
            has_changed: true,
        }),
    )?;
    w.go_mut(go)?.components.push(tr);
    if let Some(r) = w.roots_mut(scene) {
        r.push(go);
    }
    Ok(go)
}

/// `[RequireComponent]` types of a script class and its bases.
fn required_components(e: &Engine, vm: &mut Runtime, ty: &TypeHandle) -> R<Vec<TypeHandle>> {
    let mut out = Vec::new();
    let mut current = ty.clone();
    for _ in 0..32 {
        if current.is_builtin() {
            break;
        }
        let assembly = vm.assembly(current.assembly)?;
        let mut names = Vec::new();
        for attr in assembly.custom_attributes_for(current.token) {
            if assembly.custom_attribute_type_name(attr).ok().as_deref() != Some("UnityEngine.RequireComponent") {
                continue;
            }
            // Prolog, then one SerString per Type argument.
            let b = &attr.value;
            let mut at = 2usize;
            for _ in 0..3 {
                let Some(&first) = b.get(at) else { break };
                if first == 0xff {
                    at += 1;
                    continue;
                }
                let (len, n) = if first & 0x80 == 0 {
                    (usize::from(first), 1)
                } else if first & 0xc0 == 0x80 {
                    (((usize::from(first) & 0x3f) << 8) | usize::from(*b.get(at + 1).unwrap_or(&0)), 2)
                } else {
                    break;
                };
                let Some(s) = b.get(at + n..at + n + len) else { break };
                let Ok(s) = std::str::from_utf8(s) else { break };
                // Stop at the named-argument count (two bytes, no string).
                if b.len() < at + n + len + 2 {
                    break;
                }
                names.push(s.split(',').next().unwrap_or(s).trim().to_owned());
                at += n + len;
                if b.len() == at + 2 {
                    break;
                }
            }
        }
        let def = assembly.type_def(current.token)?.clone();
        for n in names {
            if let Ok(t) = e.managed_type(vm, &n) {
                out.push(t);
            }
        }
        let Some(base) = def.extends else { break };
        current = vm.resolve_type(current.assembly, base, &current.generic_args, &[])?;
    }
    Ok(out)
}

fn find_component(e: &Engine, vm: &mut Runtime, go: i32, ty: &TypeHandle) -> R<Option<i32>> {
    let comps = e.world()?.go(go)?.components.clone();
    for c in comps {
        let cty = e.world()?.obj(c)?.ty.clone();
        if vm.type_assignable(&cty, ty)? {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

/// Add a component of managed type `ty`; returns the new id. Scripts receive
/// Awake/OnEnable here when the GameObject is active.
pub(crate) fn add_component(e: &Engine, vm: &mut Runtime, go: i32, ty: &TypeHandle) -> R<i32> {
    for req in required_components(e, vm, ty)? {
        if &req != ty && find_component(e, vm, go, &req)?.is_none() {
            add_component(e, vm, go, &req)?;
        }
    }
    let name = vm.type_name(ty)?;
    let is_script = e.derives(vm, ty, "UnityEngine.MonoBehaviour")?;
    if !is_script && (name == "UnityEngine.Transform" || name == "UnityEngine.RectTransform") {
        // Replacing Transform with RectTransform keeps the hierarchy.
        let tr = e.world()?.transform_of(go)?;
        if name == "UnityEngine.RectTransform" && e.world()?.tr(tr)?.rect.is_none() {
            let wrapper = vm.new_object(ty)?;
            let mut w = e.world()?;
            let old = w.obj(tr)?.wrapper.object();
            w.by_wrapper.remove(&old);
            let _ = vm.set_field(old, "m_CachedPtr", Value::NativeInt(0));
            vm.set_field(wrapper, "m_CachedPtr", Value::NativeInt(tr as isize))?;
            let rooted = vm.root(wrapper)?;
            w.by_wrapper.insert(wrapper, tr);
            let o = w.obj_mut(tr)?;
            o.wrapper = rooted;
            o.ty = ty.clone();
            o.class = world::CLASS_RECT_TRANSFORM;
            if let Kind::Transform(t) = &mut o.kind {
                t.rect = Some(RectData::default());
            }
        }
        return Ok(tr);
    }
    let class = if is_script {
        lifecycle::register_script_order(e, vm, ty, 0)?;
        world::CLASS_MONO_BEHAVIOUR
    } else {
        class_by_managed(&name).ok_or_else(|| host(format!("AddComponent: {name} is not a component class")))?
    };
    let wrapper = vm.new_object(ty)?;
    let _root = vm.root(wrapper)?;
    let gname = e.world()?.obj(go)?.name.clone();
    let id = {
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        let kind = if is_script {
            Kind::Script(Script { go: Some(go), enabled: true, ..Script::default() })
        } else {
            Kind::Component(Component { go, enabled: true, fields: Default::default(), file: None })
        };
        w.insert(vm, id, wrapper, class, ty.clone(), gname, kind)?;
        w.go_mut(go)?.components.push(id);
        id
    };
    if is_script {
        if let Some(ctor) = e.message(vm, ty, ".ctor")? {
            vm.invoke(ctor, &[Value::Object(wrapper)])?;
        }
        lifecycle::activate(e, vm, &[id])?;
    } else if class == 212 {
        super::renderer::init_sprite_renderer_material(e, vm, id)?;
    } else if class == 61 {
        let sr = {
            let w = e.world()?;
            w.go(go)
                .ok()
                .and_then(|g| g.components.iter().copied().find(|&c| w.objects.get(&c).is_some_and(|o| o.class == 212)))
        };
        if let Some(sr) = sr
            && let Some((center, extent)) = super::renderer::sprite_renderer_local_bounds(e, vm, sr)?
        {
            super::props::update_fields(e, id, |f| {
                super::props::set_field(f, "m_Size", crate::managed::Value::Floats(vec![extent.x * 2.0, extent.y * 2.0]));
                super::props::set_field(f, "m_Offset", crate::managed::Value::Floats(vec![center.x, center.y]));
            })?;
        }
    }
    Ok(id)
}

fn components_matching(
    e: &Engine,
    vm: &mut Runtime,
    go: i32,
    ty: &TypeHandle,
    recursive: bool,
    include_inactive: bool,
) -> R<Vec<i32>> {
    let gos = if recursive { e.world()?.hierarchy(go) } else { vec![go] };
    let mut out = Vec::new();
    for g in gos {
        if recursive && g != go && !include_inactive && !e.world()?.active_in_hierarchy(g) {
            continue;
        }
        let comps = e.world()?.go(g)?.components.clone();
        for c in comps {
            let cty = e.world()?.obj(c)?.ty.clone();
            if vm.type_assignable(&cty, ty)? {
                out.push(c);
            }
        }
    }
    Ok(out)
}

fn component_array(e: &Engine, vm: &mut Runtime, ids: &[i32], element: TypeHandle) -> R<Value> {
    let w = e.world()?;
    let values: Vec<Value> = ids.iter().filter_map(|&i| w.wrapper(i).ok()).collect();
    drop(w);
    Ok(Value::Object(vm.new_array(element, values)?))
}

pub(super) fn set_active(e: &Engine, vm: &mut Runtime, go: i32, active: bool) -> R<()> {
    if e.world()?.go(go)?.active_self == active {
        return Ok(());
    }
    e.world()?.go_mut(go)?.active_self = active;
    let gos = e.world()?.hierarchy(go);
    let scripts = lifecycle::scripts_of(e, &gos)?;
    if e.world()?.go(go)?.scene != loader::ASSET_SCENE {
        lifecycle::refresh(e, vm, &scripts)?;
    }
    Ok(())
}

/// Clone for `Instantiate`: GameObjects/components clone their hierarchy,
/// ScriptableObjects copy serialized fields, other assets share the source.
pub(crate) fn clone_object(e: &Engine, vm: &mut Runtime, original: &Value, parent: Option<i32>) -> R<Value> {
    let oid = id(e, original)?;
    let (class, is_go_part) = {
        let w = e.world()?;
        let o = w.obj(oid)?;
        (o.class, !matches!(o.kind, Kind::Asset(_)) && !matches!(&o.kind, Kind::Script(s) if s.go.is_none()))
    };
    let scene = e.world()?.active_scene;
    if is_go_part {
        let go = e.world()?.owner(oid)?;
        let (new_root, map) = loader::instantiate(e, vm, go, parent, scene)?;
        let gos = e.world()?.hierarchy(new_root);
        let scripts = lifecycle::scripts_of(e, &gos)?;
        lifecycle::activate(e, vm, &scripts)?;
        let w = e.world()?;
        return w.wrapper(*map.get(&oid).unwrap_or(&new_root));
    }
    let (ty, name) = {
        let w = e.world()?;
        let o = w.obj(oid)?;
        (o.ty.clone(), o.name.clone())
    };
    let wrapper = vm.new_object(&ty)?;
    let _root = vm.root(wrapper)?;
    let kind = match &e.world()?.obj(oid)?.kind {
        Kind::Asset(a) => Kind::Asset(world::Asset { source: a.source, fields: a.fields.clone() }),
        Kind::Script(_) => Kind::Script(Script { go: None, enabled: true, ..Script::default() }),
        _ => return Err(host("unsupported Instantiate source")),
    };
    let new_id = {
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(vm, id, wrapper, class, ty.clone(), format!("{name}(Clone)"), kind)?;
        id
    };
    if class == world::CLASS_MONO_BEHAVIOUR {
        let src = e.world()?.obj(oid)?.wrapper.object();
        if let Some(ctor) = e.message(vm, &ty, ".ctor")? {
            vm.invoke(ctor, &[Value::Object(wrapper)])?;
        }
        let fields = crysirror_dotnet::clr::unity::serialized_field_handles(vm, &ty)?;
        for f in fields {
            use crysirror_dotnet::clr::value::ManagedByRef;
            let v = vm.read_byref(&ManagedByRef::Field { object: src, field: f.clone() })?;
            vm.write_byref(&ManagedByRef::Field { object: wrapper, field: f }, v)?;
        }
        lifecycle::scriptable_loaded(e, vm, new_id)?;
    }
    e.world()?.wrapper(new_id)
}

fn place(e: &Engine, vm: &mut Runtime, clone: &Value, pos: &Value, rot: &Value) -> R<()> {
    let p = e.layouts.vec3(vm, pos)?;
    let q = e.layouts.quat(vm, rot)?;
    let mut w = e.world()?;
    let cid = w.id(clone)?;
    let go = w.owner(cid)?;
    let tr = w.transform_of(go)?;
    w.set_world_position(tr, p)?;
    w.set_world_rotation(tr, q)?;
    Ok(())
}

fn send_message(e: &Engine, vm: &mut Runtime, go: i32, method: &str, arg: &Value, broadcast: bool, require: bool) -> R<()> {
    let gos = if broadcast { e.world()?.hierarchy(go) } else { vec![go] };
    let mut delivered = false;
    for g in gos {
        let scripts = lifecycle::scripts_of(e, &[g])?;
        for s in scripts {
            let (wrapper, ty, active) = {
                let w = e.world()?;
                let o = w.obj(s)?;
                let active = matches!(&o.kind, Kind::Script(x) if x.enabled) && w.active_in_hierarchy(g);
                (o.wrapper.object(), o.ty.clone(), active)
            };
            if !active {
                continue;
            }
            // Prefer a one-parameter overload when an argument is supplied.
            let mut current = ty.clone();
            let mut found = None;
            for _ in 0..32 {
                if current.is_builtin() {
                    break;
                }
                let assembly = vm.assembly(current.assembly)?;
                let def = assembly.type_def(current.token)?.clone();
                for &t in &def.methods {
                    let m = assembly.method(t)?;
                    if m.name == method && m.signature.has_this && m.signature.generic_arity == 0 && m.signature.params.len() <= 1 {
                        let mut h = crysirror_dotnet::clr::MethodHandle::new(current.assembly, t);
                        h.type_args = (current.generic_args.clone()).into();
                        let n = m.signature.params.len();
                        if found.as_ref().is_none_or(|(_, k)| n == usize::from(!arg.is_null()) && *k != n) {
                            found = Some((h, n));
                        }
                    }
                }
                if found.is_some() {
                    break;
                }
                let Some(base) = def.extends else { break };
                current = vm.resolve_type(current.assembly, base, &current.generic_args, &[])?;
            }
            if let Some((h, n)) = found {
                delivered = true;
                let args = if n == 1 { vec![Value::Object(wrapper), arg.clone()] } else { vec![Value::Object(wrapper)] };
                lifecycle::guarded(e, vm, method, |vm| vm.invoke(h, &args))?;
            }
        }
    }
    if require && !delivered {
        e.warn(format!("SendMessage {method} has no receiver"));
    }
    Ok(())
}

pub(crate) fn screen_size(e: &Engine) -> Vec2 {
    let s = e.screen.lock().map(|s| *s).unwrap_or([1280, 720]);
    Vec2::new(s[0] as f32, s[1] as f32)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    primitive::install(vm,e);
    remaining::install(vm, e);
    // 2019+ reads the id from the native object at m_CachedPtr; the cached
    // pointer is the instance id here.
    vm.bind(
        crysirror_dotnet::clr::runtime::MethodKey::new("UnityEngine.Object", "GetInstanceID", &[], false),
        |vm, a| match vm.get_field(a[0].as_object()?, "m_CachedPtr")? {
            Value::NativeInt(p) => Ok(Some(Value::I32(p as i32))),
            _ => Ok(Some(Value::I32(0))),
        },
    );
    const O: &str = "UnityEngine.Object";
    fn name_target(w: &crate::native::world::World, id: i32) -> i32 {
        w.owner(id)
            .ok()
            .filter(|g| w.objects.contains_key(g))
            .unwrap_or(id)
    }
    fn object_name(w: &crate::native::world::World, id: i32) -> R<String> {
        Ok(w.obj(name_target(w, id))?.name.clone())
    }
    fn set_object_name(w: &mut crate::native::world::World, id: i32, name: String) -> R<Option<Value>> {
        let target = name_target(w, id);
        w.obj_mut(target)?.name = name;
        Ok(None)
    }
    on(vm, e, O, &["GetInstanceID"], 0, false, |e, _, a| Ok(Some(Value::I32(e.world()?.id(&a[0])?))));
    on(vm, e, O, &["get_name", "GetName"], 0, false, |e, vm, a| {
        let n = {
            let w = e.world()?;
            object_name(&w, w.id(&a[0])?)?
        };
        e.string(vm, &n)
    });
    on(vm, e, O, &["GetName"], 1, true, |e, vm, a| {
        let n = {
            let w = e.world()?;
            object_name(&w, w.id(&a[0])?)?
        };
        e.string(vm, &n)
    });
    on(vm, e, O, &["set_name"], 1, false, |e, vm, a| {
        let n = text(vm, &a[1])?;
        let mut w = e.world()?;
        let i = w.id(&a[0])?;
        set_object_name(&mut w, i, n)
    });
    on(vm, e, O, &["SetName"], 2, true, |e, vm, a| {
        let n = text(vm, &a[1])?;
        let mut w = e.world()?;
        let i = w.id(&a[0])?;
        set_object_name(&mut w, i, n)
    });
    on(vm, e, O, &["get_hideFlags"], 0, false, |e, _, a| Ok(Some(Value::I32(e.at(&a[0])?.obj()?.hide_flags))));
    on(vm, e, O, &["set_hideFlags"], 1, false, |e, _, a| {
        e.at(&a[0])?.obj_mut()?.hide_flags = a[1].as_i32()?;
        Ok(None)
    });
    on(vm, e, O, &["ToString"], 0, false, |e, vm, a| {
        let (n, ty) = {
            let w = e.world()?;
            let i = w.id(&a[0])?;
            (object_name(&w, i)?, w.obj(i)?.ty.clone())
        };
        let t = vm.type_name(&ty)?;
        e.string(vm, &format!("{n} ({t})"))
    });
    on(vm, e, O, &["GetOffsetOfInstanceIDInCPlusPlusObject"], 0, true, |_, _, _| Ok(Some(Value::I32(8))));
    on(vm, e, O, &["EnsureRunningOnMainThread"], 0, false, |_, _, _| Ok(None));
    on(vm, e, O, &["DoesObjectWithInstanceIDExist"], 1, true, |e, _, a| {
        Ok(boolean(e.world()?.objects.contains_key(&a[0].as_i32()?)))
    });
    on(vm, e, O, &["FindObjectFromInstanceID"], 1, true, |e, _, a| {
        Ok(Some(e.world()?.wrapper_opt(Some(a[0].as_i32()?))))
    });
    on(vm, e, O, &["Destroy", "DestroyObject"], 2, true, |e, _, a| {
        if a[0].is_null() {
            return Ok(None);
        }
        let Some(target) = e.world()?.try_id(&a[0]) else { return Ok(None) };
        let at = e.clock()?.time + f64::from(f32_arg(&a[1])?.max(0.0));
        e.schedule()?.destroy.push((target, at));
        Ok(None)
    });
    on(vm, e, O, &["DestroyImmediate"], 2, true, |e, vm, a| {
        let target = e.world()?.try_id(&a[0]);
        if let Some(target) = target {
            lifecycle::destroy_now(e, vm, target)?;
        }
        Ok(None)
    });
    on(vm, e, O, &["DontDestroyOnLoad"], 1, true, |e, _, a| {
        let mut w = e.world()?;
        let oid = w.id(&a[0])?;
        let Ok(go) = w.owner(oid) else { return Ok(None) };
        // The root of the hierarchy moves.
        let mut root = go;
        while let Some(p) = w.tr(w.transform_of(root)?)?.parent {
            root = w.tr(p)?.go;
        }
        let scene = w.go(root)?.scene;
        if scene == world::PERSISTENT_SCENE {
            return Ok(None);
        }
        if let Some(r) = w.roots_mut(scene) {
            r.retain(|&g| g != root);
        }
        w.persistent_roots.push(root);
        w.set_scene_recursive(root, world::PERSISTENT_SCENE)?;
        Ok(None)
    });
    // `FindSceneObjectsOfType` is the obsolete name of the same query.
    on(vm, e, O, &["FindObjectsOfType", "FindSceneObjectsOfType"], 1, true, |e, vm, a| {
        let ty = type_arg(vm, &a[0])?;
        let candidates: Vec<(i32, TypeHandle)> = {
            let w = e.world()?;
            w.order.iter().filter_map(|&i| w.objects.get(&i).map(|o| (i, o.ty.clone()))).collect()
        };
        let mut found = Vec::new();
        for (i, t) in candidates {
            if !vm.type_assignable(&t, &ty)? {
                continue;
            }
            let w = e.world()?;
            let keep = match &w.obj(i)?.kind {
                Kind::Asset(_) => true,
                Kind::Script(s) if s.go.is_none() => true,
                _ => w.owner(i).is_ok_and(|g| w.go(g).is_ok_and(|g| g.scene != loader::ASSET_SCENE) && w.active_in_hierarchy(g)),
            };
            if keep {
                found.push(i);
            }
        }
        component_array(e, vm, &found, ty).map(Some)
    });
    on(vm, e, O, &["Internal_CloneSingle"], 1, true, |e, vm, a| clone_object(e, vm, &a[0], None).map(Some));
    on(vm, e, O, &["Internal_CloneSingleWithParent"], 3, true, |e, vm, a| {
        let parent = e.world()?.id(&a[1])?;
        let c = clone_object(e, vm, &a[0], Some(parent))?;
        if !bool_arg(&a[2])? {
            // Keep the local placement of the original under the new parent.
        }
        Ok(Some(c))
    });
    on(vm, e, O, &["Internal_InstantiateSingle", "INTERNAL_CALL_Internal_InstantiateSingle", "Internal_InstantiateSingle_Injected"], 3, true, |e, vm, a| {
        let c = clone_object(e, vm, &a[0], None)?;
        place(e, vm, &c, &a[1], &a[2])?;
        Ok(Some(c))
    });
    on(vm, e, O, &["Internal_InstantiateSingleWithParent", "INTERNAL_CALL_Internal_InstantiateSingleWithParent", "Internal_InstantiateSingleWithParent_Injected"], 4, true, |e, vm, a| {
        let parent = e.world()?.id(&a[1])?;
        let c = clone_object(e, vm, &a[0], Some(parent))?;
        place(e, vm, &c, &a[2], &a[3])?;
        Ok(Some(c))
    });

    const GO: &str = "UnityEngine.GameObject";
    on(vm, e, GO, &["Internal_CreateGameObject"], 2, true, |e, vm, a| {
        let name = if a[1].is_null() { "New Game Object".to_owned() } else { text(vm, &a[1])? };
        create_game_object(e, vm, Some(a[0].as_object()?), &name, false)?;
        Ok(None)
    });
    on(vm, e, GO, &["get_transform"], 0, false, |e, _, a| {
        let w = e.world()?;
        let go = w.id(&a[0])?;
        w.wrapper(w.transform_of(go)?).map(Some)
    });
    on(vm, e, GO, &["get_layer"], 0, false, |e, _, a| Ok(Some(Value::I32(e.at(&a[0])?.go()?.layer))));
    on(vm, e, GO, &["set_layer"], 1, false, |e, _, a| {
        let l = a[1].as_i32()?;
        e.at(&a[0])?.go_mut()?.layer = l;
        Ok(None)
    });
    on(vm, e, GO, &["get_tag"], 0, false, |e, vm, a| {
        let t = e.at(&a[0])?.go()?.tag.clone();
        e.string(vm, &t)
    });
    on(vm, e, GO, &["set_tag"], 1, false, |e, vm, a| {
        let t = text(vm, &a[1])?;
        e.at(&a[0])?.go_mut()?.tag = t;
        Ok(None)
    });
    on(vm, e, GO, &["CompareTag"], 1, false, |e, vm, a| {
        let t = text(vm, &a[1])?;
        Ok(boolean(e.at(&a[0])?.go()?.tag == t))
    });
    on(vm, e, GO, &["get_activeSelf"], 0, false, |e, _, a| Ok(boolean(e.at(&a[0])?.go()?.active_self)));
    on(vm, e, GO, &["get_activeInHierarchy"], 0, false, |e, _, a| {
        let w = e.world()?;
        Ok(boolean(w.active_in_hierarchy(w.id(&a[0])?)))
    });
    on(vm, e, GO, &["get_isStatic"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, GO, &["set_isStatic"], 1, false, |_, _, _| Ok(None));
    on(vm, e, GO, &["SetActive"], 1, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        set_active(e, vm, go, bool_arg(&a[1])?)?;
        Ok(None)
    });
    on(vm, e, GO, &["get_scene_Injected"], 1, false, |e, vm, a| {
        let scene = e.at(&a[0])?.go()?.scene;
        let v = scene_value(e, vm, scene)?;
        crate::native::math::put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, GO, &["Find"], 1, true, |e, vm, a| {
        let path = text(vm, &a[0])?;
        Ok(Some(find_path(e, &path)?))
    });
    on(vm, e, GO, &["FindGameObjectWithTag", "FindWithTag"], 1, true, |e, vm, a| {
        let tag = text(vm, &a[0])?;
        let w = e.world()?;
        let found = w.order.iter().copied().find(|&i| {
            w.go(i).is_ok_and(|g| g.tag == tag && g.scene != loader::ASSET_SCENE) && w.active_in_hierarchy(i)
        });
        Ok(Some(w.wrapper_opt(found)))
    });
    on(vm, e, GO, &["FindGameObjectsWithTag"], 1, true, |e, vm, a| {
        let tag = text(vm, &a[0])?;
        let found: Vec<i32> = {
            let w = e.world()?;
            w.order.iter().copied().filter(|&i| {
                w.go(i).is_ok_and(|g| g.tag == tag && g.scene != loader::ASSET_SCENE) && w.active_in_hierarchy(i)
            }).collect()
        };
        let ty = e.managed_type(vm, "UnityEngine.GameObject")?;
        component_array(e, vm, &found, ty).map(Some)
    });
    on(vm, e, GO, &["Internal_AddComponentWithType", "AddComponentInternal"], 1, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        let ty = type_arg(vm, &a[1])?;
        let c = add_component(e, vm, go, &ty)?;
        e.world()?.wrapper(c).map(Some)
    });
    on(vm, e, GO, &["GetComponent"], 1, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        let ty = type_arg(vm, &a[1])?;
        let c = find_component(e, vm, go, &ty)?;
        Ok(Some(e.world()?.wrapper_opt(c)))
    });
    on(vm, e, GO, &["GetComponentByName"], 1, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        let name = text(vm, &a[1])?;
        let w = e.world()?;
        let comps = w.go(go)?.components.clone();
        let mut found = None;
        for c in comps {
            let tn = vm.type_name(&w.obj(c)?.ty)?;
            if tn == name || tn.rsplit('.').next() == Some(name.as_str()) {
                found = Some(c);
                break;
            }
        }
        Ok(Some(w.wrapper_opt(found)))
    });
    on(vm, e, GO, &["GetComponentInChildren"], 2, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        let ty = type_arg(vm, &a[1])?;
        let all = components_matching(e, vm, go, &ty, true, bool_arg(&a[2])?)?;
        Ok(Some(e.world()?.wrapper_opt(all.first().copied())))
    });
    on(vm, e, GO, &["GetComponentInParent"], 1, false, |e, vm, a| {
        let mut go = Some(id(e, &a[0])?);
        let ty = type_arg(vm, &a[1])?;
        while let Some(g) = go {
            let active = e.world()?.active_in_hierarchy(g);
            if active
                && let Some(c) = find_component(e, vm, g, &ty)?
            {
                return Ok(Some(e.world()?.wrapper(c)?));
            }
            let w = e.world()?;
            go = w.tr(w.transform_of(g)?)?.parent.and_then(|p| w.tr(p).ok().map(|t| t.go));
        }
        Ok(Some(Value::Null))
    });
    on(vm, e, GO, &["GetComponentsInternal"], 6, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        let ty = type_arg(vm, &a[1])?;
        let as_type = bool_arg(&a[2])?;
        let recursive = bool_arg(&a[3])?;
        let include_inactive = bool_arg(&a[4])?;
        let reverse = bool_arg(&a[5])?;
        let mut found = if reverse {
            // Parents (GetComponentsInParent).
            let mut out = Vec::new();
            let mut g = Some(go);
            while let Some(x) = g {
                if include_inactive || e.world()?.active_in_hierarchy(x) {
                    out.extend(components_matching(e, vm, x, &ty, false, true)?);
                }
                let w = e.world()?;
                g = w.tr(w.transform_of(x)?)?.parent.and_then(|p| w.tr(p).ok().map(|t| t.go));
            }
            out
        } else {
            components_matching(e, vm, go, &ty, recursive, include_inactive)?
        };
        if !a[6].is_null() {
            let values: Vec<Value> = {
                let w = e.world()?;
                found.drain(..).filter_map(|c| w.wrapper(c).ok()).collect()
            };
            vm.list_assign(a[6].as_object()?, values)?;
            return Ok(Some(Value::Null));
        }
        let element = if as_type { ty } else { e.managed_type(vm, "UnityEngine.Component")? };
        component_array(e, vm, &found, element).map(Some)
    });
    on(vm, e, GO, &["SendMessage"], 3, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        let m = text(vm, &a[1])?;
        send_message(e, vm, go, &m, &a[2], false, a[3].as_i32()? == 0)?;
        Ok(None)
    });
    on(vm, e, GO, &["BroadcastMessage"], 3, false, |e, vm, a| {
        let go = id(e, &a[0])?;
        let m = text(vm, &a[1])?;
        send_message(e, vm, go, &m, &a[2], true, a[3].as_i32()? == 0)?;
        Ok(None)
    });
    on(vm, e, GO, &["SendMessageUpwards"], 3, false, |e, vm, a| {
        let mut go = Some(id(e, &a[0])?);
        let m = text(vm, &a[1])?;
        while let Some(g) = go {
            send_message(e, vm, g, &m, &a[2], false, false)?;
            let w = e.world()?;
            go = w.tr(w.transform_of(g)?)?.parent.and_then(|p| w.tr(p).ok().map(|t| t.go));
        }
        Ok(None)
    });

    const C: &str = "UnityEngine.Component";
    on(vm, e, C, &["get_transform"], 0, false, |e, _, a| {
        let w = e.world()?;
        let go = w.owner(w.id(&a[0])?)?;
        w.wrapper(w.transform_of(go)?).map(Some)
    });
    on(vm, e, C, &["get_gameObject"], 0, false, |e, _, a| {
        let w = e.world()?;
        let go = w.owner(w.id(&a[0])?)?;
        w.wrapper(go).map(Some)
    });
    on(vm, e, C, &["GetComponent"], 1, false, |e, vm, a| {
        let go = { let w = e.world()?; w.owner(w.id(&a[0])?)? };
        let name = text(vm, &a[1])?;
        let w = e.world()?;
        let comps = w.go(go)?.components.clone();
        let mut found = None;
        for c in comps {
            let tn = vm.type_name(&w.obj(c)?.ty)?;
            if tn == name || tn.rsplit('.').next() == Some(name.as_str()) {
                found = Some(c);
                break;
            }
        }
        Ok(Some(w.wrapper_opt(found)))
    });
    on(vm, e, C, &["GetComponentsForListInternal"], 2, false, |e, vm, a| {
        let go = { let w = e.world()?; w.owner(w.id(&a[0])?)? };
        let ty = type_arg(vm, &a[1])?;
        let found = components_matching(e, vm, go, &ty, false, true)?;
        let values: Vec<Value> = {
            let w = e.world()?;
            found.iter().filter_map(|&c| w.wrapper(c).ok()).collect()
        };
        vm.list_assign(a[2].as_object()?, values)?;
        Ok(None)
    });
    for (name, broadcast) in [("SendMessage", false), ("BroadcastMessage", true)] {
        on(vm, e, C, &[name], 3, false, move |e, vm, a| {
            let go = { let w = e.world()?; w.owner(w.id(&a[0])?)? };
            let m = text(vm, &a[1])?;
            send_message(e, vm, go, &m, &a[2], broadcast, a[3].as_i32()? == 0)?;
            Ok(None)
        });
    }

    const B: &str = "UnityEngine.Behaviour";
    on(vm, e, B, &["get_enabled"], 0, false, |e, _, a| {
        let w = e.world()?;
        Ok(boolean(match &w.obj(w.id(&a[0])?)?.kind {
            Kind::Script(s) => s.enabled,
            Kind::Component(c) => c.enabled,
            _ => true,
        }))
    });
    on(vm, e, B, &["set_enabled"], 1, false, |e, vm, a| {
        let v = bool_arg(&a[1])?;
        let cid = id(e, &a[0])?;
        let is_script = {
            let mut w = e.world()?;
            match &mut w.obj_mut(cid)?.kind {
                Kind::Script(s) => {
                    s.enabled = v;
                    true
                }
                Kind::Component(c) => {
                    c.enabled = v;
                    false
                }
                _ => false,
            }
        };
        if is_script {
            lifecycle::refresh(e, vm, &[cid])?;
        }
        Ok(None)
    });
    on(vm, e, B, &["get_isActiveAndEnabled"], 0, false, |e, _, a| {
        let w = e.world()?;
        let cid = w.id(&a[0])?;
        let enabled = match &w.obj(cid)?.kind {
            Kind::Script(s) => s.enabled,
            Kind::Component(c) => c.enabled,
            _ => true,
        };
        Ok(boolean(enabled && w.owner(cid).is_ok_and(|g| w.active_in_hierarchy(g))))
    });

    const MB: &str = "UnityEngine.MonoBehaviour";
    let start = start_routine;

    on(vm, e, MB, &["StartCoroutine_Auto_Internal", "StartCoroutine_Auto", "StartCoroutineManaged2"], 1, false, start);
    on(vm, e, MB, &["StartCoroutine", "StartCoroutineManaged"], 2, false, |e, vm, a| {
        let owner = id(e, &a[0])?;
        let name = text(vm, &a[1])?;
        let (wrapper, ty) = {
            let w = e.world()?;
            let o = w.obj(owner)?;
            (o.wrapper.object(), o.ty.clone())
        };
        let mut current = ty;
        let mut method = None;
        for _ in 0..32 {
            if current.is_builtin() {
                break;
            }
            let asm = vm.assembly(current.assembly)?;
            let def = asm.type_def(current.token)?.clone();
            for &t in &def.methods {
                let m = asm.method(t)?;
                if m.name == name && m.signature.has_this && m.signature.params.len() <= 1 {
                    let mut h = crysirror_dotnet::clr::MethodHandle::new(current.assembly, t);
                    h.type_args = (current.generic_args.clone()).into();
                    method = Some((h, m.signature.params.len()));
                    break;
                }
            }
            if method.is_some() {
                break;
            }
            let Some(base) = def.extends else { break };
            current = vm.resolve_type(current.assembly, base, &current.generic_args, &[])?;
        }
        let (h, n) = method.ok_or_else(|| host(format!("StartCoroutine: no method {name}")))?;
        let args = if n == 1 { vec![Value::Object(wrapper), a[2].clone()] } else { vec![Value::Object(wrapper)] };
        let routine = vm.invoke(h, &args)?;
        match routine {
            Some(r @ Value::Object(_)) => start_routine(e, vm, &[a[0].clone(), r]),
            _ => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, MB, &["StopCoroutineViaEnumerator_Auto", "StopCoroutineFromEnumeratorManaged", "StopCoroutine_Auto", "StopCoroutineManaged"], 1, false, |e, _, a| {
        let owner = id(e, &a[0])?;
        if let Value::Object(o) = &a[1] {
            lifecycle::stop_coroutines(e, owner, Some(*o))?;
        }
        Ok(None)
    });
    on(vm, e, MB, &["StopCoroutine"], 1, false, |e, vm, a| {
        let owner = id(e, &a[0])?;
        let _ = text(vm, &a[1]);
        e.warn("StopCoroutine(string) stops all coroutines of the behaviour started by name");
        lifecycle::stop_coroutines(e, owner, None)?;
        Ok(None)
    });
    on(vm, e, MB, &["StopAllCoroutines"], 0, false, |e, _, a| {
        lifecycle::stop_coroutines(e, id(e, &a[0])?, None)?;
        Ok(None)
    });
    on(vm, e, MB, &["Invoke"], 2, false, |e, vm, a| {
        let owner = id(e, &a[0])?;
        let method = text(vm, &a[1])?;
        let at = e.clock()?.time + f64::from(f32_arg(&a[2])?);
        e.schedule()?.invokes.push(lifecycle::Invoke { owner, method, at, repeat: None });
        Ok(None)
    });
    let invoke_delayed = |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Option<Value>> {
        let owner = id(e, &a[0])?;
        let method = text(vm, &a[1])?;
        let at = e.clock()?.time + f64::from(f32_arg(&a[2])?);
        let r = f64::from(f32_arg(&a[3])?);
        e.schedule()?.invokes.push(lifecycle::Invoke { owner, method, at, repeat: (r > 0.0).then_some(r) });
        Ok(None)
    };
    on(vm, e, MB, &["InvokeRepeating", "InvokeDelayed"], 3, false, invoke_delayed);
    // 2018+: static forms taking the behaviour first.
    on(vm, e, MB, &["InvokeDelayed"], 4, true, invoke_delayed);
    on(vm, e, MB, &["GetScriptClassName"], 0, false, |e, vm, a| {
        let ty = vm.runtime_type(&a[0])?;
        let name = vm.type_name(&ty)?;
        let short = name.rsplit(['.', '/']).next().unwrap_or(&name).to_owned();
        e.string(vm, &short)
    });
    on(vm, e, MB, &["CancelInvoke"], 1, false, |e, vm, a| {
        let owner = id(e, &a[0])?;
        let method = if a[1].is_null() { None } else { Some(text(vm, &a[1])?) };
        e.schedule()?.invokes.retain(|i| i.owner != owner || method.as_ref().is_some_and(|m| *m != i.method));
        Ok(None)
    });
    on(vm, e, MB, &["Internal_CancelInvokeAll"], 0, false, |e, _, a| {
        let owner = id(e, &a[0])?;
        e.schedule()?.invokes.retain(|i| i.owner != owner);
        Ok(None)
    });
    on(vm, e, MB, &["IsInvoking"], 1, false, |e, vm, a| {
        let owner = id(e, &a[0])?;
        let method = text(vm, &a[1])?;
        Ok(boolean(e.schedule()?.invokes.iter().any(|i| i.owner == owner && i.method == method)))
    });
    on(vm, e, MB, &["Internal_IsInvokingAll"], 0, false, |e, _, a| {
        let owner = id(e, &a[0])?;
        Ok(boolean(e.schedule()?.invokes.iter().any(|i| i.owner == owner)))
    });
    on(vm, e, MB, &["CancelInvoke"], 2, true, |e, vm, a| {
        let owner = id(e, &a[0])?;
        let method = if a[1].is_null() { None } else { Some(text(vm, &a[1])?) };
        e.schedule()?.invokes.retain(|i| i.owner != owner || method.as_ref().is_some_and(|m| *m != i.method));
        Ok(None)
    });
    on(vm, e, MB, &["Internal_CancelInvokeAll"], 1, true, |e, _, a| {
        let owner = id(e, &a[0])?;
        e.schedule()?.invokes.retain(|i| i.owner != owner);
        Ok(None)
    });
    on(vm, e, MB, &["IsInvoking"], 2, true, |e, vm, a| {
        let owner = id(e, &a[0])?;
        let method = text(vm, &a[1])?;
        Ok(boolean(e.schedule()?.invokes.iter().any(|i| i.owner == owner && i.method == method)))
    });
    on(vm, e, MB, &["Internal_IsInvokingAll"], 1, true, |e, _, a| {
        let owner = id(e, &a[0])?;
        Ok(boolean(e.schedule()?.invokes.iter().any(|i| i.owner == owner)))
    });
    on(vm, e, MB, &["IsObjectMonoBehaviour"], 1, true, |e, vm, a| {
        let ty = vm.runtime_type(&a[0])?;
        Ok(boolean(e.derives(vm, &ty, "UnityEngine.MonoBehaviour")?))
    });
    on(vm, e, MB, &["set_useGUILayout"], 1, false, |_, _, _| Ok(None));
    on(vm, e, MB, &["get_useGUILayout"], 0, false, |_, _, _| Ok(boolean(true)));

    const SO: &str = "UnityEngine.ScriptableObject";
    let create_so = |e: &Engine, vm: &mut Runtime, ty: TypeHandle| -> R<Option<Value>> {
        let obj = vm.new_object(&ty)?;
        let _root = vm.root(obj)?;
        let id = {
            let mut w = e.world()?;
            let id = w.allocate_id(false);
            w.insert(vm, id, obj, world::CLASS_MONO_BEHAVIOUR, ty.clone(), String::new(), Kind::Script(Script { go: None, enabled: true, ..Script::default() }))?;
            id
        };
        if let Some(ctor) = e.message(vm, &ty, ".ctor")? {
            vm.invoke(ctor, &[Value::Object(obj)])?;
        }
        lifecycle::scriptable_loaded(e, vm, id)?;
        Ok(Some(Value::Object(obj)))
    };
    on(vm, e, SO, &["CreateInstanceFromType", "CreateScriptableObjectInstanceFromType"], 1, true, move |e, vm, a| {
        let ty = type_arg(vm, &a[0])?;
        create_so(e, vm, ty)
    });
    on(vm, e, SO, &["CreateScriptableObjectInstanceFromType"], 2, true, move |e, vm, a| {
        let ty = type_arg(vm, &a[0])?;
        create_so(e, vm, ty)
    });
    on(vm, e, SO, &["CreateInstance", "CreateScriptableObjectInstanceFromName"], 1, true, move |e, vm, a| {
        let name = text(vm, &a[0])?;
        let ty = e.managed_type(vm, &name)?;
        create_so(e, vm, ty)
    });
    // `new T()` of a ScriptableObject registers the managed instance.
    on(vm, e, SO, &["Internal_CreateScriptableObject", "CreateScriptableObject"], 1, true, |e, vm, a| {
        let obj = a[0].as_object()?;
        if e.world()?.try_id(&a[0]).is_some() {
            return Ok(None);
        }
        let ty = vm.runtime_type(&a[0])?;
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(vm, id, obj, world::CLASS_MONO_BEHAVIOUR, ty, String::new(), Kind::Script(Script { go: None, enabled: true, awoken: true, enable_called: true, ..Script::default() }))?;
        Ok(None)
    });

    transforms(vm, e);
    generic_components(vm, e);
}

/// `GetComponent<T>()`/`TryGetComponent<T>(out T)` pass the result through an
/// unmanaged `CastHelper<T>` address in 2017.4+; the closed generic methods
/// are bound whole so no raw pointer into a managed local is formed.
fn generic_components(vm: &mut Runtime, e: &Shared) {
    for owner in ["UnityEngine.GameObject", "UnityEngine.Component"] {
        let Ok(ty) = e.managed_type(vm, owner) else { continue };
        let Ok(asm) = vm.assembly(ty.assembly) else { continue };
        let Ok(def) = asm.type_def(ty.token) else { continue };
        let mut found = Vec::new();
        for &t in &def.methods {
            if let Ok(m) = asm.method(t)
                && m.signature.generic_arity == 1
                && m.signature.has_this
                && ((m.name == "GetComponent" && m.signature.params.is_empty())
                    || (m.name == "TryGetComponent" && m.signature.params.len() == 1))
            {
                found.push((t, m.name == "TryGetComponent"));
            }
        }
        for (token, try_get) in found {
            let engine = e.clone();
            let handle = crysirror_dotnet::clr::MethodHandle::new(ty.assembly, token);
            let _ = vm.bind_generic_definition(&handle, move |vm, m, a| {
                let e = &*engine;
                let target = m.method_args.first().cloned().ok_or_else(|| host("GetComponent<T> without T"))?;
                let go = { let w = e.world()?; w.owner(w.id(&a[0])?)? };
                let c = find_component(e, vm, go, &target)?;
                let v = e.world()?.wrapper_opt(c);
                if try_get {
                    crate::native::math::put(vm, &a[1], v.clone())?;
                    return Ok(boolean(c.is_some()));
                }
                Ok(Some(v))
            });
        }
    }
}

fn start_routine(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
        let owner = id(e, &a[0])?;
        if a[1].is_null() {
            return Err(host("StartCoroutine with a null routine"));
        }
        let routine = a[1].as_object()?;
        let ty = e.managed_type(vm, "UnityEngine.Coroutine")?;
        let handle = vm.new_object(&ty)?;
        let rooted = vm.root(handle)?;
        let id = lifecycle::start_coroutine(e, vm, owner, routine)?;
        let mut s = e.schedule()?;
        if let Some(c) = s.coroutines.iter_mut().find(|c| c.id == id) {
            c.handle = Some(rooted);
        }
        Ok(Some(Value::Object(handle)))
}

fn find_path(e: &Engine, path: &str) -> R<Value> {
    let w = e.world()?;
    let rooted = path.starts_with('/');
    let trimmed = path.trim_start_matches('/');
    let (first, rest) = trimmed.split_once('/').unwrap_or((trimmed, ""));
    let mut scenes: Vec<i32> = w.scenes.iter().filter(|s| s.loaded).map(|s| s.handle).collect();
    scenes.push(world::PERSISTENT_SCENE);
    for s in scenes {
        for root in w.roots(s) {
            if !w.active_in_hierarchy(root) {
                continue;
            }
            let candidates: Vec<i32> = if rooted { vec![root] } else { w.hierarchy(root) };
            for g in candidates {
                if w.objects.get(&g).is_none_or(|o| o.name != first) || !w.active_in_hierarchy(g) {
                    continue;
                }
                if rest.is_empty() {
                    return w.wrapper(g);
                }
                let tr = w.transform_of(g)?;
                if let Some(t) = w.find_child(tr, rest)
                    && let Ok(tg) = w.tr(t).map(|t| t.go)
                    && w.active_in_hierarchy(tg)
                {
                    return w.wrapper(tg);
                }
            }
        }
    }
    Ok(Value::Null)
}

/// `UnityEngine.SceneManagement.Scene` for a handle.
pub(crate) fn scene_value(e: &Engine, vm: &mut Runtime, handle: i32) -> R<Value> {
    let layout = e.layouts.get(vm, "UnityEngine.SceneManagement.Scene")?;
    let mut s = crysirror_dotnet::clr::value::StructValue::new(layout.ty.clone());
    if let Some(f) = layout.fields.first() {
        s.fields.insert(f.clone(), Value::I32(handle));
    }
    Ok(Value::Struct(Box::new(s)))
}

fn transforms(vm: &mut Runtime, e: &Shared) {
    const T: &str = "UnityEngine.Transform";
    macro_rules! getter {
        ($names:expr, $f:expr) => {
            on(vm, e, T, $names, 1, false, |e, vm, a| {
                let tr = id(e, &a[0])?;
                let v: Vec3 = {
                    let w = e.world()?;
                    #[allow(clippy::redundant_closure_call)]
                    ($f)(&w, tr)?
                };
                e.layouts.put_vec3(vm, &a[1], v)?;
                Ok(None)
            });
        };
    }
    getter!(&["INTERNAL_get_position", "get_position_Injected"], |w: &world::World, t| w.world_position(t));
    getter!(&["INTERNAL_get_localPosition", "get_localPosition_Injected"], |w: &world::World, t| -> R<Vec3> { w.local_position(t) });
    getter!(&["INTERNAL_get_localScale", "get_localScale_Injected"], |w: &world::World, t| -> R<Vec3> { Ok(w.tr(t)?.scale) });
    getter!(&["INTERNAL_get_lossyScale", "get_lossyScale_Injected"], |w: &world::World, t| w.lossy_scale(t));
    getter!(&["INTERNAL_get_eulerAngles"], |w: &world::World, t| -> R<Vec3> { Ok(euler(w.world_rotation(t)?)) });
    on(vm, e, T, &["INTERNAL_set_position", "set_position_Injected"], 1, false, |e, vm, a| {
        let tr = id(e, &a[0])?;
        let p = e.layouts.vec3(vm, &a[1])?;
        e.world()?.set_world_position(tr, p)?;
        Ok(None)
    });
    on(vm, e, T, &["INTERNAL_set_localPosition", "set_localPosition_Injected"], 1, false, |e, vm, a| {
        let tr = id(e, &a[0])?;
        let p = e.layouts.vec3(vm, &a[1])?;
        e.world()?.set_local_position(tr, p)?;
        Ok(None)
    });
    on(vm, e, T, &["INTERNAL_set_localScale", "set_localScale_Injected"], 1, false, |e, vm, a| {
        let tr = id(e, &a[0])?;
        let s = e.layouts.vec3(vm, &a[1])?;
        let mut w = e.world()?;
        w.tr_mut(tr)?.scale = s;
        w.mark_changed(tr);
        Ok(None)
    });
    for (names, world_space) in [
        (&["INTERNAL_get_rotation", "get_rotation_Injected"][..], true),
        (&["INTERNAL_get_localRotation", "get_localRotation_Injected"][..], false),
    ] {
        on(vm, e, T, names, 1, false, move |e, vm, a| {
            let tr = id(e, &a[0])?;
            let q = {
                let w = e.world()?;
                if world_space { w.world_rotation(tr)? } else { w.tr(tr)?.rotation }
            };
            e.layouts.put_quat(vm, &a[1], q)?;
            Ok(None)
        });
    }
    on(vm, e, T, &["INTERNAL_set_rotation", "set_rotation_Injected"], 1, false, |e, vm, a| {
        let tr = id(e, &a[0])?;
        let q = e.layouts.quat(vm, &a[1])?;
        e.world()?.set_world_rotation(tr, q)?;
        Ok(None)
    });
    on(vm, e, T, &["INTERNAL_set_localRotation", "set_localRotation_Injected"], 1, false, |e, vm, a| {
        let tr = id(e, &a[0])?;
        let q = e.layouts.quat(vm, &a[1])?;
        let mut w = e.world()?;
        w.tr_mut(tr)?.rotation = q.normalize();
        w.mark_changed(tr);
        Ok(None)
    });
    for (names, inverse) in [
        (&["INTERNAL_get_localToWorldMatrix", "get_localToWorldMatrix_Injected"][..], false),
        (&["INTERNAL_get_worldToLocalMatrix", "get_worldToLocalMatrix_Injected"][..], true),
    ] {
        on(vm, e, T, names, 1, false, move |e, vm, a| {
            let tr = id(e, &a[0])?;
            let m = e.world()?.world_matrix(tr)?;
            e.layouts.put_mat4(vm, &a[1], if inverse { m.inverse() } else { m })?;
            Ok(None)
        });
    }
    // Static INTERNAL_CALL_* (2017) take `self` first; instance _Injected forms take it as `this`.
    type Xf = fn(&world::World, i32, Vec3) -> R<Vec3>;
    let xforms: [(&[&str], &[&str], Xf); 6] = [
        (&["INTERNAL_CALL_TransformPoint"], &["TransformPoint_Injected"], |w, tr, v| Ok(w.world_matrix(tr)?.transform_point3(v))),
        (&["INTERNAL_CALL_InverseTransformPoint"], &["InverseTransformPoint_Injected"], |w, tr, v| Ok(w.world_matrix(tr)?.inverse().transform_point3(v))),
        (&["INTERNAL_CALL_TransformVector"], &["TransformVector_Injected"], |w, tr, v| Ok(w.world_matrix(tr)?.transform_vector3(v))),
        (&["INTERNAL_CALL_InverseTransformVector"], &["InverseTransformVector_Injected"], |w, tr, v| Ok(w.world_matrix(tr)?.inverse().transform_vector3(v))),
        (&["INTERNAL_CALL_TransformDirection"], &["TransformDirection_Injected"], |w, tr, v| Ok(w.world_rotation(tr)? * v)),
        (&["INTERNAL_CALL_InverseTransformDirection"], &["InverseTransformDirection_Injected"], |w, tr, v| Ok(w.world_rotation(tr)?.inverse() * v)),
    ];
    for (statics, instances, f) in xforms {
        let run = move |e: &Engine, vm: &mut Runtime, this: &Value, input: &Value, out: &Value| -> R<Option<Value>> {
            let tr = id(e, this)?;
            let v = e.layouts.vec3(vm, input)?;
            let res = {
                let w = e.world()?;
                f(&w, tr, v)?
            };
            e.layouts.put_vec3(vm, out, res)?;
            Ok(None)
        };
        on(vm, e, T, statics, 3, true, move |e, vm, a| run(e, vm, &a[0], &a[1], &a[2]));
        on(vm, e, T, instances, 2, false, move |e, vm, a| run(e, vm, &a[0], &a[1], &a[2]));
    }
    let set_pr = |e: &Engine, vm: &mut Runtime, this: &Value, p: &Value, q: &Value| -> R<Option<Value>> {
        let tr = id(e, this)?;
        let p = e.layouts.vec3(vm, p)?;
        let q = e.layouts.quat(vm, q)?;
        let mut w = e.world()?;
        w.set_world_position(tr, p)?;
        w.set_world_rotation(tr, q)?;
        Ok(None)
    };
    on(vm, e, T, &["INTERNAL_CALL_SetPositionAndRotation"], 3, true, move |e, vm, a| set_pr(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, T, &["SetPositionAndRotation_Injected"], 2, false, move |e, vm, a| set_pr(e, vm, &a[0], &a[1], &a[2]));
    let look = |e: &Engine, vm: &mut Runtime, this: &Value, target: &Value, up: &Value| -> R<Option<Value>> {
        let tr = id(e, this)?;
        let target = e.layouts.vec3(vm, target)?;
        let up = e.layouts.vec3(vm, up)?;
        let mut w = e.world()?;
        let pos = w.world_position(tr)?;
        let dir = target - pos;
        if dir.length_squared() > 1e-12 {
            w.set_world_rotation(tr, look_rotation(dir, up))?;
        }
        Ok(None)
    };
    on(vm, e, T, &["INTERNAL_CALL_LookAt"], 3, true, move |e, vm, a| look(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, T, &["Internal_LookAt_Injected"], 2, false, move |e, vm, a| look(e, vm, &a[0], &a[1], &a[2]));
    let rotate_around = |e: &Engine, vm: &mut Runtime, this: &Value, axis: &Value, angle: &Value, point: Option<&Value>| -> R<Option<Value>> {
        let tr = id(e, this)?;
        let axis = e.layouts.vec3(vm, axis)?.normalize_or_zero();
        let angle = f32_arg(angle)?;
        let point = match point {
            Some(p) => Some(e.layouts.vec3(vm, p)?),
            None => None,
        };
        let mut w = e.world()?;
        let q = Quat::from_axis_angle(axis, angle);
        if let Some(p) = point {
            let pos = w.world_position(tr)?;
            w.set_world_position(tr, p + q * (pos - p))?;
        }
        let r = w.world_rotation(tr)?;
        w.set_world_rotation(tr, q * r)?;
        Ok(None)
    };
    // RotateAroundInternal(axis, radians); RotateAround(point, axis, degrees).
    on(vm, e, T, &["INTERNAL_CALL_RotateAroundInternal"], 3, true, move |e, vm, a| rotate_around(e, vm, &a[0], &a[1], &a[2], None));
    on(vm, e, T, &["RotateAroundInternal_Injected"], 2, false, move |e, vm, a| rotate_around(e, vm, &a[0], &a[1], &a[2], None));
    let rotate_point = move |e: &Engine, vm: &mut Runtime, this: &Value, point: &Value, axis: &Value, deg: &Value| -> R<Option<Value>> {
        let rad = Value::F32(f32_arg(deg)?.to_radians());
        rotate_around(e, vm, this, axis, &rad, Some(point))
    };
    on(vm, e, T, &["INTERNAL_CALL_RotateAround"], 4, true, move |e, vm, a| rotate_point(e, vm, &a[0], &a[1], &a[2], &a[3]));
    on(vm, e, T, &["RotateAround_Injected"], 3, false, move |e, vm, a| rotate_point(e, vm, &a[0], &a[1], &a[2], &a[3]));
    on(vm, e, T, &["get_parentInternal", "GetParent"], 0, false, |e, _, a| {
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(w.tr(w.id(&a[0])?)?.parent)))
    });
    on(vm, e, T, &["set_parentInternal"], 1, false, |e, _, a| {
        let mut w = e.world()?;
        let tr = w.id(&a[0])?;
        let p = if a[1].is_null() { None } else { Some(w.id(&a[1])?) };
        w.set_parent(tr, p, true)?;
        Ok(None)
    });
    on(vm, e, T, &["SetParent"], 2, false, |e, _, a| {
        let mut w = e.world()?;
        let tr = w.id(&a[0])?;
        let p = if a[1].is_null() { None } else { Some(w.id(&a[1])?) };
        w.set_parent(tr, p, bool_arg(&a[2])?)?;
        Ok(None)
    });
    on(vm, e, T, &["get_root", "GetRoot"], 0, false, |e, _, a| {
        let w = e.world()?;
        let mut t = w.id(&a[0])?;
        while let Some(p) = w.tr(t)?.parent {
            t = p;
        }
        w.wrapper(t).map(Some)
    });
    on(vm, e, T, &["get_childCount"], 0, false, |e, _, a| {
        let w = e.world()?;
        Ok(Some(Value::I32(w.tr(w.id(&a[0])?)?.children.len() as i32)))
    });
    on(vm, e, T, &["GetChild"], 1, false, |e, _, a| {
        let w = e.world()?;
        let i = a[1].as_i32()?;
        let children = &w.tr(w.id(&a[0])?)?.children;
        let c = usize::try_from(i).ok().and_then(|i| children.get(i)).copied();
        match c {
            Some(c) => w.wrapper(c).map(Some),
            None => Err(crysirror_dotnet::clr::Error::Managed {
                type_name: "UnityEngine.UnityException".into(),
                message: "Transform child out of bounds".into(),
                stack_trace: Vec::new(),
            }),
        }
    });
    on(vm, e, T, &["DetachChildren"], 0, false, |e, _, a| {
        let mut w = e.world()?;
        let tr = w.id(&a[0])?;
        for c in w.tr(tr)?.children.clone() {
            w.set_parent(c, None, true)?;
        }
        Ok(None)
    });
    on(vm, e, T, &["GetSiblingIndex"], 0, false, |e, _, a| {
        let w = e.world()?;
        let tr = w.id(&a[0])?;
        let index = match w.tr(tr)?.parent {
            Some(p) => w.tr(p)?.children.iter().position(|&c| c == tr),
            None => {
                let go = w.tr(tr)?.go;
                w.roots(w.go(go)?.scene).iter().position(|&g| g == go)
            }
        };
        Ok(Some(Value::I32(index.unwrap_or(0) as i32)))
    });
    let sibling = |w: &mut world::World, tr: i32, index: Option<usize>| -> R<()> {
        let go = w.tr(tr)?.go;
        let list: &mut Vec<i32> = match w.tr(tr)?.parent {
            Some(p) => &mut w.tr_mut(p)?.children,
            None => {
                let scene = w.go(go)?.scene;
                let Some(r) = w.roots_mut(scene) else { return Ok(()) };
                let pos = r.iter().position(|&g| g == go);
                if let Some(pos) = pos {
                    r.remove(pos);
                    let at = index.unwrap_or(r.len()).min(r.len());
                    r.insert(at, go);
                }
                return Ok(());
            }
        };
        if let Some(pos) = list.iter().position(|&c| c == tr) {
            list.remove(pos);
            let at = index.unwrap_or(list.len()).min(list.len());
            list.insert(at, tr);
        }
        Ok(())
    };
    on(vm, e, T, &["SetAsFirstSibling"], 0, false, move |e, _, a| {
        let mut w = e.world()?;
        let tr = w.id(&a[0])?;
        sibling(&mut w, tr, Some(0))?;
        Ok(None)
    });
    on(vm, e, T, &["SetAsLastSibling"], 0, false, move |e, _, a| {
        let mut w = e.world()?;
        let tr = w.id(&a[0])?;
        sibling(&mut w, tr, None)?;
        Ok(None)
    });
    on(vm, e, T, &["SetSiblingIndex"], 1, false, move |e, _, a| {
        let mut w = e.world()?;
        let tr = w.id(&a[0])?;
        let i = a[1].as_i32()?.max(0) as usize;
        sibling(&mut w, tr, Some(i))?;
        Ok(None)
    });
    on(vm, e, T, &["Find"], 1, false, |e, vm, a| {
        let path = text(vm, &a[1])?;
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(w.find_child(w.id(&a[0])?, &path))))
    });
    on(vm, e, T, &["FindRelativeTransformWithPath"], 3, true, |e, vm, a| {
        let path = text(vm, &a[1])?;
        let w = e.world()?;
        let found = w.find_child(w.id(&a[0])?, &path);
        let active_only = bool_arg(&a[2])?;
        let found = found.filter(|&t| !active_only || w.tr(t).is_ok_and(|t| w.active_in_hierarchy(t.go)));
        Ok(Some(w.wrapper_opt(found)))
    });
    on(vm, e, T, &["IsChildOf"], 1, false, |e, _, a| {
        let w = e.world()?;
        let mut t = Some(w.id(&a[0])?);
        let p = w.id(&a[1])?;
        while let Some(x) = t {
            if x == p {
                return Ok(boolean(true));
            }
            t = w.tr(x)?.parent;
        }
        Ok(boolean(false))
    });
    on(vm, e, T, &["get_hasChanged"], 0, false, |e, _, a| {
        let w = e.world()?;
        Ok(boolean(w.tr(w.id(&a[0])?)?.has_changed))
    });
    on(vm, e, T, &["set_hasChanged"], 1, false, |e, _, a| {
        let mut w = e.world()?;
        let tr = w.id(&a[0])?;
        w.tr_mut(tr)?.has_changed = bool_arg(&a[1])?;
        Ok(None)
    });
    on(vm, e, T, &["GetChildCount"], 0, false, |e, _, a| {
        let w = e.world()?;
        Ok(Some(Value::I32(w.tr(w.id(&a[0])?)?.children.len() as i32)))
    });

    const RT: &str = "UnityEngine.RectTransform";
    type Get = fn(&RectData) -> Vec2;
    type Set = fn(&mut RectData, Vec2);
    let fields: [(&str, &str, Get, Set); 5] = [
        ("anchorMin", "INTERNAL_get_anchorMin", |r| r.anchor_min, |r, v| r.anchor_min = v),
        ("anchorMax", "INTERNAL_get_anchorMax", |r| r.anchor_max, |r, v| r.anchor_max = v),
        ("anchoredPosition", "INTERNAL_get_anchoredPosition", |r| r.anchored_position, |r, v| r.anchored_position = v),
        ("sizeDelta", "INTERNAL_get_sizeDelta", |r| r.size_delta, |r, v| r.size_delta = v),
        ("pivot", "INTERNAL_get_pivot", |r| r.pivot, |r, v| r.pivot = v),
    ];
    for (name, legacy, get, set) in fields {
        let getter = [legacy.to_owned(), format!("get_{name}_Injected")];
        let setter = [legacy.replace("_get_", "_set_"), format!("set_{name}_Injected")];
        let getter: Vec<&'static str> = getter.into_iter().map(|s| &*Box::leak(s.into_boxed_str())).collect();
        let setter: Vec<&'static str> = setter.into_iter().map(|s| &*Box::leak(s.into_boxed_str())).collect();
        on(vm, e, RT, &getter, 1, false, move |e, vm, a| {
            let v = {
                let w = e.world()?;
                let t = w.tr(w.id(&a[0])?)?;
                t.rect.as_ref().map_or(Vec2::ZERO, get)
            };
            e.layouts.put_vec2(vm, &a[1], v)?;
            Ok(None)
        });
        on(vm, e, RT, &setter, 1, false, move |e, vm, a| {
            let v = e.layouts.vec2(vm, &a[1])?;
            let mut w = e.world()?;
            let tr = w.id(&a[0])?;
            if w.tr(tr)?.rect.as_ref().is_none_or(|rect| get(rect) == v) { return Ok(None); }
            // Anchored position alone moves the rect in its parent's space.
            let old_rect = (name != "anchoredPosition").then(|| w.rect(tr));
            if let Some(rect) = &mut w.tr_mut(tr)?.rect { set(rect, v); }
            w.mark_changed(tr);
            drop(w);
            if let Some(old) = old_rect { super::ui::rect_changed(e, vm, tr, old)?; }
            Ok(None)
        });
    }
    on(vm, e, RT, &["INTERNAL_get_rect", "get_rect_Injected"], 1, false, |e, vm, a| {
        let r = {
            let w = e.world()?;
            w.rect(w.id(&a[0])?)
        };
        e.layouts.put_rect(vm, &a[1], r)?;
        Ok(None)
    });
    on(vm, e, RT, &["ForceUpdateRectTransforms"], 0, false, |_, _, _| Ok(None));
}

pub(crate) fn look_rotation(forward: Vec3, up: Vec3) -> Quat {
    let f = forward.normalize();
    let r = up.cross(f).normalize_or_zero();
    let r = if r == Vec3::ZERO { f.any_orthonormal_vector() } else { r };
    let u = f.cross(r);
    Quat::from_mat3(&glam::Mat3::from_cols(r, u, f)).normalize()
}

pub(crate) fn euler(q: Quat) -> Vec3 {
    // Unity's ZXY order: rotation = Ry * Rx * Rz.
    let (y, x, z) = q.to_euler(glam::EulerRot::YXZ);
    let wrap = |a: f32| {
        let d = a.to_degrees();
        if d < 0.0 { d + 360.0 } else { d }
    };
    Vec3::new(wrap(x), wrap(y), wrap(z))
}
