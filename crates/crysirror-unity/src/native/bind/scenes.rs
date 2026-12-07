// SPDX-License-Identifier: MPL-2.0
//! SceneManager, Scene and AsyncOperation. Loads requested during a frame
//! complete at the start of the next frame, as in the player; Single loads
//! destroy every non-persistent scene first.
mod source;
use source::SceneSource;
use super::on;
use crate::native::{
    Engine, R, Shared, anyhow_err,
    bind::core::scene_value,
    host, lifecycle, loader,
    math::{bool_arg, boolean, put},
    text,
};
use crysirror_dotnet::clr::{ObjectRef, Runtime, Value, heap::RootedObject};

#[derive(Default)]
pub(crate) struct Operation {
    pub done: bool,
    pub progress: f32,
    pub allow_activation: bool,
    pub priority: i32,
    pub result: Option<RootedObject>,
    pub results: Vec<RootedObject>,
    pub wrapper: Option<RootedObject>,
    /// Completes at the start of the next frame.
    pub deferred: bool,
}

enum SceneAction {
    Load { source: SceneSource, additive: bool, handle: i32 },
    Unload(i32),
}
pub(crate) struct SceneRequest {
    action: SceneAction,
    must_complete_next_frame: bool,
    op: isize,
}

impl Engine {
    pub(crate) fn new_operation(&self, vm: &mut Runtime, managed: &str, op: Operation) -> R<(ObjectRef, isize)> {
        let ty = self.managed_type(vm, managed)?;
        let obj = vm.new_object(&ty)?;
        let rooted = vm.root(obj)?;
        let mut t = self.ops.lock().map_err(|_| host("operation lock"))?;
        t.1 += 1;
        let id = t.1;
        t.0.insert(id, Operation { wrapper: Some(rooted), allow_activation: true, ..op });
        drop(t);
        vm.set_field(obj, "m_Ptr", Value::NativeInt(id))?;
        Ok((obj, id))
    }
    pub(crate) fn with_op<T>(&self, id: isize, f: impl FnOnce(&mut Operation) -> T) -> R<T> {
        let mut t = self.ops.lock().map_err(|_| host("operation lock"))?;
        let op = t.0.get_mut(&id).ok_or_else(|| host("released AsyncOperation"))?;
        Ok(f(op))
    }
    /// Complete an operation on the next frame, as the player completes
    /// asynchronous loads (results are already available to `asset`).
    pub(crate) fn defer_op(&self, id: isize) -> R<()> {
        self.with_op(id, |o| {
            o.deferred = true;
            o.progress = 0.9;
        })
    }
    /// Complete the operations deferred during the previous frame.
    pub(crate) fn complete_deferred(&self, vm: &mut Runtime) -> R<()> {
        let ids: Vec<isize> = {
            let t = self.ops.lock().map_err(|_| host("operation lock"))?;
            let mut ids: Vec<isize> = t.0.iter().filter(|(_, o)| o.deferred && !o.done).map(|(&id, _)| id).collect();
            ids.sort_unstable();
            ids
        };
        for id in ids {
            self.with_op(id, |o| o.deferred = false)?;
            self.complete_op(vm, id)?;
        }
        Ok(())
    }
    /// Mark an operation complete and raise its `completed` event.
    pub(crate) fn complete_op(&self, vm: &mut Runtime, id: isize) -> R<()> {
        let wrapper = self.with_op(id, |o| {
            o.done = true;
            o.progress = 1.0;
            o.wrapper.as_ref().map(|w| w.object())
        })?;
        if let Some(w) = wrapper {
            let ty = vm.runtime_type(&Value::Object(w))?;
            if let Some(m) = crate::player_scene::message(vm, &ty, "InvokeCompletionEvent").map_err(anyhow_err)? {
                lifecycle::guarded(self, vm, "AsyncOperation.completed", |vm| vm.invoke(m, &[Value::Object(w)]))?;
            }
        }
        Ok(())
    }
}

fn op_id(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) => Ok(p),
        other => Err(host(format!("AsyncOperation m_Ptr {}", other.kind()))),
    }
}

pub(crate) fn can_stream(e: &Engine, vm: &Runtime, identifier: &Value) -> R<bool> {
    match identifier {
        Value::I32(i) => Ok(SceneSource::index(e, *i).is_some()),
        Value::Null => Ok(false),
        other => Ok(SceneSource::named(e, &text(vm, other)?)?.is_some()),
    }
}

fn handle_arg(e: &Engine, vm: &mut Runtime, v: &Value) -> R<i32> {
    let c = e.layouts.read(vm, "UnityEngine.SceneManagement.Scene", v)?;
    Ok(c.first().copied().unwrap_or(0.0) as i32)
}

fn invoke_scene_event(e: &Engine, vm: &mut Runtime, name: &str, args: Vec<Value>) -> R<()> {
    let ty = e.managed_type(vm, "UnityEngine.SceneManagement.SceneManager")?;
    let asm = vm.assembly(ty.assembly)?;
    let def = asm.type_def(ty.token)?.clone();
    for &t in &def.methods {
        let m = asm.method(t)?;
        if m.name == name && !m.signature.has_this && m.signature.params.len() == args.len() {
            let h = crysirror_dotnet::clr::MethodHandle::new(ty.assembly, t);
            lifecycle::guarded(e, vm, name, |vm| vm.invoke(h, &args))?;
            return Ok(());
        }
    }
    Ok(())
}

/// Load a resolved scene into a new handle. The build index of a streamed
/// level is -1; its object file is the level CAB, independent of its path.
fn load_requested(e: &Engine, vm: &mut Runtime, source: SceneSource, additive: bool, handle: i32) -> R<i32> {
    let (_, _, file) = source.file(e)?;
    let previous = e.world()?.active_scene;
    if !additive { unload_all(e, vm)?; }
    let file = source::instance_file(e, file)?;
    if !additive || e.world()?.scene(previous).is_none_or(|s| !s.loaded) {
        e.world()?.active_scene = handle;
    }
    if let Err(err) = load_file_into(e, vm, file, handle, additive) {
        // Leave no publicly loaded empty scene when a file cannot be decoded.
        let mut w = e.world()?;
        w.scenes.retain(|s| s.handle != handle);
        if w.active_scene == handle {
            w.active_scene = w.scenes.iter().find(|s| s.loaded).map_or(0, |s| s.handle);
        }
        return Err(err);
    }
    if previous != e.world()?.active_scene {
        let old = scene_value(e, vm, previous)?;
        let new = scene_value(e, vm, handle)?;
        invoke_scene_event(e, vm, "Internal_ActiveSceneChanged", vec![old, new])?;
    }
    Ok(handle)
}

/// Bootstrap the first player scene into the handle created by Session.
pub(crate) fn load_into(e: &Engine, vm: &mut Runtime, index: i32, handle: i32) -> R<()> {
    let (_, _, file) = SceneSource::Build(index).file(e)?;
    load_file_into(e, vm, file, handle, false)
}

fn load_file_into(e: &Engine, vm: &mut Runtime, file: usize, handle: i32, additive: bool) -> R<()> {
    super::auto::scene_changed(e);
    if let Some(s) = e.world()?.scene_mut(handle) { s.source_file = Some(file); }
    let gos = loader::load_scene(e, vm, file, handle)?;
    if let Some(s) = e.world()?.scene_mut(handle) {
        s.loaded = true;
    }
    {
        let mut clock = e.clock.lock().map_err(|_| host("clock"))?;
        clock.level_load_time = clock.time;
    }
    let scripts = lifecycle::scripts_of(e, &gos)?;
    lifecycle::activate(e, vm, &scripts)?;
    let scene = scene_value(e, vm, handle)?;
    invoke_scene_event(e, vm, "Internal_SceneLoaded", vec![scene, Value::I32(i32::from(additive))])?;
    Ok(())
}

fn unload_scene(e: &Engine, vm: &mut Runtime, handle: i32) -> R<()> {
    let roots = e.world()?.roots(handle);
    for r in roots {
        lifecycle::destroy_now(e, vm, r)?;
    }
    // Event handlers can still inspect the just-unloaded scene's name and
    // path. Its roots have been removed and isLoaded already reports false.
    if let Some(s) = e.world()?.scene_mut(handle) { s.loaded = false; }
    let scene = scene_value(e, vm, handle)?;
    let notified = invoke_scene_event(e, vm, "Internal_SceneUnloaded", vec![scene]);
    e.world()?.scenes.retain(|s| s.handle != handle);
    notified
}

fn unload_all(e: &Engine, vm: &mut Runtime) -> R<()> {
    let handles: Vec<i32> = e.world()?.scenes.iter().filter(|s| s.loaded).map(|s| s.handle).collect();
    for h in handles {
        unload_scene(e, vm, h)?;
    }
    Ok(())
}

fn unload_selected(e: &Engine, vm: &mut Runtime, handle: i32) -> R<()> {
    let replacement = {
        let w = e.world()?;
        if !w.scene(handle).is_some_and(|s| s.loaded) { return Ok(()); }
        let Some(other) = w.scenes.iter().find(|s| s.loaded && s.handle != handle) else { return Ok(()); };
        (w.active_scene == handle).then_some(other.handle)
    };
    unload_scene(e, vm, handle)?;
    if let Some(next) = replacement {
        e.world()?.active_scene = next;
        super::auto::scene_changed(e);
        let old = scene_value(e, vm, handle)?;
        let active = scene_value(e, vm, next)?;
        invoke_scene_event(e, vm, "Internal_ActiveSceneChanged", vec![old, active])?;
    }
    Ok(())
}

fn request_unload(e: &Engine, vm: &mut Runtime, h: i32, immediately: bool) -> R<Option<Value>> {
    {
        let w = e.world()?;
        let queue = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
        let unloading = |id| queue.iter().any(|r| matches!(r.action, SceneAction::Unload(handle) if handle == id));
        if !w.scene(h).is_some_and(|s| s.loaded) || unloading(h)
            || !w.scenes.iter().any(|s| s.loaded && s.handle != h && !unloading(s.handle)) {
            return Ok(Some(Value::Null));
        }
    }
    let (obj, op) = e.new_operation(vm, "UnityEngine.AsyncOperation", Operation::default())?;
    if immediately {
        unload_selected(e, vm, h)?;
        e.complete_op(vm, op)?;
    } else {
        e.scene_requests.lock().map_err(|_| host("scene requests"))?.push(SceneRequest {
            action: SceneAction::Unload(h), must_complete_next_frame: false, op,
        });
    }
    Ok(Some(Value::Object(obj)))
}

/// Scene loads requested in the previous frame.
pub(crate) fn process_requests(e: &Engine, vm: &mut Runtime) -> R<()> {
    let requests: Vec<SceneRequest> = std::mem::take(&mut *e.scene_requests.lock().map_err(|_| host("scene requests"))?);
    let forced = requests.iter().rposition(|r| r.must_complete_next_frame);
    let mut remaining = requests.into_iter().enumerate();
    while let Some((i, request)) = remaining.next() {
        if matches!(&request.action, SceneAction::Load { .. }) && forced.is_none_or(|until| i > until)
            && !e.with_op(request.op, |o| o.allow_activation)? {
            // Unity holds subsequent scene operations behind the activation
            // gate. Calls made from earlier callbacks stay after the batch.
            let mut waiting = vec![request];
            waiting.extend(remaining.map(|(_, r)| r));
            let mut next = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
            waiting.append(&mut next);
            *next = waiting;
            break;
        }
        match request.action {
            SceneAction::Load { source, additive, handle } => {
                if let Err(err) = load_requested(e, vm, source, additive, handle) {
                    e.world()?.scenes.retain(|s| s.handle != handle);
                    return Err(err);
                }
            }
            SceneAction::Unload(handle) => { unload_selected(e, vm, handle)?; }
        }
        e.complete_op(vm, request.op)?;
    }
    Ok(())
}

fn request(e: &Engine, vm: &mut Runtime, name: &Value, index: i32, additive: bool, must_complete_next_frame: bool) -> R<Option<Value>> {
    let source = if name.is_null() {
        SceneSource::index(e, index)
    } else {
        SceneSource::named(e, &text(vm, name)?)?
    };
    let Some(source) = source else {
        let requested = if name.is_null() { index.to_string() } else { text(vm, name)? };
        e.warn(format!("Scene '{requested}' is unavailable in build settings and loaded AssetBundles"));
        return Ok(Some(Value::Null));
    };
    let (obj, op) = e.new_operation(vm, "UnityEngine.AsyncOperation", Operation::default())?;
    // The public Scene is a value type holding a stable handle. Scripts
    // can cache it immediately after LoadScene and wait on that same
    // handle, before the hierarchy becomes reachable on the next frame.
    let (path, index) = match &source {
        SceneSource::Build(i) => (e.build_scenes[*i as usize].as_str(), *i),
        SceneSource::Bundle { path, .. } => (path.as_str(), -1),
    };
    let stem = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".unity");
    let mut world = e.world()?;
    let mut queue = e.scene_requests.lock().map_err(|_| host("scene requests"))?;
    let handle = world.new_scene(stem, path, index);
    queue.push(SceneRequest {
        action: SceneAction::Load { source, additive, handle }, must_complete_next_frame, op,
    });
    Ok(Some(Value::Object(obj)))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const SM: &str = "UnityEngine.SceneManagement.SceneManager";
    on(vm, e, SM, &["LoadSceneAsyncNameIndexInternal"], 4, true, |e, vm, a| {
        // 2017.4: (name, index, isAdditive, mustCompleteNextFrame); 2018+: (name, index, LoadSceneParameters, mustCompleteNextFrame)
        let additive = match &a[2] {
            Value::I32(v) => *v != 0,
            other => e.layouts.read(vm, "UnityEngine.SceneManagement.LoadSceneParameters", other).map(|c| c.first().copied().unwrap_or(0.0) != 0.0)?,
        };
        request(e, vm, &a[0], a[1].as_i32()?, additive, bool_arg(&a[3])?)
    });
    on(vm, e, SM, &["LoadSceneAsyncNameIndexInternal_Injected"], 4, true, |e, vm, a| {
        let additive = e.layouts.read(vm, "UnityEngine.SceneManagement.LoadSceneParameters", &a[2])?.first().copied().unwrap_or(0.0) != 0.0;
        request(e, vm, &a[0], a[1].as_i32()?, additive, bool_arg(&a[3])?)
    });
    on(vm, e, SM, &["get_sceneCount"], 0, true, |e, _, _| Ok(Some(Value::I32(e.world()?.scenes.len() as i32))));
    on(vm, e, SM, &["get_loadedSceneCount"], 0, true, |e, _, _| Ok(Some(Value::I32(e.world()?.scenes.iter().filter(|s| s.loaded).count() as i32))));
    on(vm, e, SM, &["get_sceneCountInBuildSettings"], 0, true, |e, _, _| Ok(Some(Value::I32(e.build_scenes.len() as i32))));
    on(vm, e, SM, &["GetActiveScene_Injected", "INTERNAL_CALL_GetActiveScene"], 1, true, |e, vm, a| {
        let h = e.world()?.active_scene;
        let v = scene_value(e, vm, h)?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    on(vm, e, SM, &["GetActiveScene"], 0, true, |e, vm, _| {
        let h = e.world()?.active_scene;
        Ok(Some(scene_value(e, vm, h)?))
    });
    on(vm, e, SM, &["SetActiveScene_Injected", "INTERNAL_CALL_SetActiveScene"], 1, true, |e, vm, a| {
        let h = handle_arg(e, vm, &a[0])?;
        let ok = e.world()?.scene(h).is_some_and(|s| s.loaded);
        if ok && e.world()?.active_scene != h {
            let old = e.world()?.active_scene;
            super::auto::scene_changed(e);
            e.world()?.active_scene = h;
            let (o, n) = (scene_value(e, vm, old)?, scene_value(e, vm, h)?);
            invoke_scene_event(e, vm, "Internal_ActiveSceneChanged", vec![o, n])?;
        }
        Ok(boolean(ok))
    });
    on(vm, e, SM, &["GetSceneAt_Injected", "INTERNAL_CALL_GetSceneAt"], 2, true, |e, vm, a| {
        let i = a[0].as_i32()?;
        let h = e.world()?.scenes.get(i.max(0) as usize).map_or(0, |s| s.handle);
        let v = scene_value(e, vm, h)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, SM, &["GetSceneByName_Injected", "INTERNAL_CALL_GetSceneByName", "GetSceneByPath_Injected", "INTERNAL_CALL_GetSceneByPath"], 2, true, |e, vm, a| {
        let n = text(vm, &a[0])?.to_ascii_lowercase();
        let h = e.world()?.scenes.iter().find(|s| s.name.to_ascii_lowercase() == n || s.path.to_ascii_lowercase() == n).map_or(0, |s| s.handle);
        let v = scene_value(e, vm, h)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, SM, &["GetSceneByBuildIndex_Injected", "INTERNAL_CALL_GetSceneByBuildIndex"], 2, true, |e, vm, a| {
        let i = a[0].as_i32()?;
        let h = e.world()?.scenes.iter().find(|s| i >= 0 && s.build_index == i).map_or(0, |s| s.handle);
        let v = scene_value(e, vm, h)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, SM, &["MoveGameObjectToScene_Injected", "INTERNAL_CALL_MoveGameObjectToScene"], 2, true, |e, vm, a| {
        let h = handle_arg(e, vm, &a[1])?;
        let mut w = e.world()?;
        let go = w.id(&a[0])?;
        let old = w.go(go)?.scene;
        if let Some(r) = w.roots_mut(old) {
            r.retain(|&g| g != go);
        }
        if let Some(r) = w.roots_mut(h) {
            r.push(go);
        }
        w.set_scene_recursive(go, h)?;
        Ok(None)
    });
    on(vm, e, SM, &["UnloadSceneAsyncInternal_Injected", "INTERNAL_CALL_UnloadSceneAsyncInternal"], 1, true, move |e, vm, a| {
        let h = handle_arg(e, vm, &a[0])?;
        request_unload(e, vm, h, false)
    });
    on(vm, e, SM, &["UnloadSceneAsyncInternal_Injected"], 2, true, move |e, vm, a| {
        let h = handle_arg(e, vm, &a[0])?;
        request_unload(e, vm, h, false)
    });
    // 2018.x (name, index, immediately, out success); 2019.x adds
    // UnloadSceneOptions before the out parameter.
    for arity in [4usize, 5] {
    on(vm, e, SM, &["UnloadSceneNameIndexInternal"], arity, true, move |e, vm, a| {
        let h = if a[0].is_null() {
            let i = a[1].as_i32()?;
            e.world()?.scenes.iter().find(|s| i >= 0 && s.build_index == i).map(|s| s.handle)
        } else {
            let n = text(vm, &a[0])?.to_ascii_lowercase();
            e.world()?.scenes.iter().find(|s| s.name.to_ascii_lowercase() == n || s.path.to_ascii_lowercase() == n).map(|s| s.handle)
        };
        let result = match h {
            Some(h) => request_unload(e, vm, h, bool_arg(&a[2])?)?,
            None => Some(Value::Null),
        };
        if let Value::ByRef(_) = &a[arity - 1] {
            put(vm, &a[arity - 1], Value::I32(i32::from(result.as_ref().is_some_and(|v| !v.is_null()))))?;
        }
        Ok(result)
    });
    }

    // CreateScene: an empty loaded scene with no path or build index.
    for (name, arity) in [("CreateScene_Injected", 2usize), ("INTERNAL_CALL_CreateScene", 2), ("CreateScene_Injected", 3)] {
        on(vm, e, SM, &[name], arity, true, move |e, vm, a| {
            let scene_name = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
            if scene_name.is_empty() {
                return Err(crysirror_dotnet::clr::Error::Managed { type_name: "System.ArgumentException".into(), message: "sceneName is null or empty".into(), stack_trace: Vec::new() });
            }
            let handle = {
                let mut w = e.world()?;
                if w.scenes.iter().any(|s| s.loaded && s.name == scene_name) {
                    return Err(crysirror_dotnet::clr::Error::Managed {
                        type_name: "System.ArgumentException".into(),
                        message: format!("A scene with the name {scene_name} already exists"),
                        stack_trace: Vec::new(),
                    });
                }
                let h = w.new_scene(&scene_name, "", -1);
                if let Some(s) = w.scene_mut(h) {
                    s.loaded = true;
                }
                h
            };
            let v = scene_value(e, vm, handle)?;
            put(vm, &a[arity - 1], v)?;
            Ok(None)
        });
    }
    // MergeScenes moves the source roots into the destination and removes
    // the source scene; the destination becomes active if the source was.
    on(vm, e, SM, &["MergeScenes_Injected", "INTERNAL_CALL_MergeScenes"], 2, true, |e, vm, a| {
        let (src, dst) = (handle_arg(e, vm, &a[0])?, handle_arg(e, vm, &a[1])?);
        let mut w = e.world()?;
        let valid = |w: &crate::native::world::World, h: i32| w.scene(h).is_some_and(|s| s.loaded);
        if src == dst || !valid(&w, src) || !valid(&w, dst) {
            return Err(crysirror_dotnet::clr::Error::Managed { type_name: "System.ArgumentException".into(), message: "MergeScenes requires two different loaded scenes".into(), stack_trace: Vec::new() });
        }
        let roots = w.roots(src);
        for go in roots {
            if let Some(r) = w.roots_mut(dst) {
                r.push(go);
            }
            w.set_scene_recursive(go, dst)?;
        }
        w.scenes.retain(|s| s.handle != src);
        if w.active_scene == src {
            w.active_scene = dst;
        }
        drop(w);
        super::auto::scene_changed(e);
        Ok(None)
    });
    // Obsolete synchronous UnloadScene.
    for (name, arity) in [("UnloadSceneInternal_Injected", 1usize), ("UnloadSceneInternal_Injected", 2), ("INTERNAL_CALL_UnloadSceneInternal", 1)] {
        on(vm, e, SM, &[name], arity, true, |e, vm, a| {
            let h = handle_arg(e, vm, &a[0])?;
            let r = request_unload(e, vm, h, true)?;
            Ok(boolean(r.is_some_and(|v| !v.is_null())))
        });
    }

    const SC: &str = "UnityEngine.SceneManagement.Scene";
    on(vm, e, SC, &["GetLoadingStateInternal"], 1, true, |e, _, a| {
        let h = a[0].as_i32()?;
        let loading = e.scene_requests.lock().map_err(|_| host("scene requests"))?.iter().any(|r| matches!(r.action, SceneAction::Load { handle, .. } if handle == h));
        let unloading = e.scene_requests.lock().map_err(|_| host("scene requests"))?.iter().any(|r| matches!(r.action, SceneAction::Unload(x) if x == h));
        let loaded = e.world()?.scene(h).is_some_and(|s| s.loaded);
        Ok(Some(Value::I32(if unloading { 3 } else if loaded { 2 } else if loading { 1 } else { 0 })))
    });
    on(vm, e, SC, &["SetNameInternal"], 2, true, |e, vm, a| {
        let name = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        if let Some(s) = e.world()?.scene_mut(a[0].as_i32()?) {
            s.name = name;
        }
        Ok(None)
    });
    // Sub-scene marks (an editor workflow flag) are kept per handle.
    static SUBSCENES: std::sync::Mutex<std::collections::BTreeSet<i32>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    on(vm, e, SC, &["IsSubScene"], 1, true, |_, _, a| Ok(boolean(SUBSCENES.lock().map_err(|_| host("subscene lock"))?.contains(&a[0].as_i32()?))));
    on(vm, e, SC, &["SetIsSubScene"], 2, true, |_, _, a| {
        let h = a[0].as_i32()?;
        let mut set = SUBSCENES.lock().map_err(|_| host("subscene lock"))?;
        if bool_arg(&a[1])? { set.insert(h); } else { set.remove(&h); }
        Ok(None)
    });
    on(vm, e, SC, &["IsValidInternal"], 1, true, |e, _, a| Ok(boolean(e.world()?.scene(a[0].as_i32()?).is_some())));
    on(vm, e, SC, &["GetIsLoadedInternal"], 1, true, |e, _, a| Ok(boolean(e.world()?.scene(a[0].as_i32()?).is_some_and(|s| s.loaded))));
    on(vm, e, SC, &["GetNameInternal"], 1, true, |e, vm, a| {
        let n = e.world()?.scene(a[0].as_i32()?).map(|s| s.name.clone());
        match n {
            Some(n) => e.string(vm, &n),
            None => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, SC, &["GetPathInternal"], 1, true, |e, vm, a| {
        let n = e.world()?.scene(a[0].as_i32()?).map(|s| s.path.clone()).unwrap_or_default();
        e.string(vm, &n)
    });
    on(vm, e, SC, &["GetBuildIndexInternal"], 1, true, |e, _, a| Ok(Some(Value::I32(e.world()?.scene(a[0].as_i32()?).map_or(-1, |s| s.build_index)))));
    on(vm, e, SC, &["GetRootCountInternal"], 1, true, |e, _, a| Ok(Some(Value::I32(e.world()?.roots(a[0].as_i32()?).len() as i32))));
    on(vm, e, SC, &["GetIsDirtyInternal"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, SC, &["GetDirtyID"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, SC, &["GetRootGameObjectsInternal"], 2, true, |e, vm, a| {
        let values: Vec<Value> = {
            let w = e.world()?;
            w.roots(a[0].as_i32()?).into_iter().filter_map(|g| w.wrapper(g).ok()).collect()
        };
        vm.list_assign(a[1].as_object()?, values)?;
        Ok(None)
    });

    const AO: &str = "UnityEngine.AsyncOperation";
    on(vm, e, AO, &["get_isDone"], 0, false, |e, vm, a| {
        let id = op_id(vm, &a[0])?;
        Ok(boolean(e.with_op(id, |o| o.done)?))
    });
    on(vm, e, AO, &["get_progress"], 0, false, |e, vm, a| {
        let id = op_id(vm, &a[0])?;
        // Scene loads waiting for activation report 0.9, as Unity does.
        Ok(Some(Value::F32(e.with_op(id, |o| if o.done { 1.0 } else if !o.allow_activation { 0.9 } else { o.progress })?)))
    });
    on(vm, e, AO, &["get_allowSceneActivation"], 0, false, |e, vm, a| {
        let id = op_id(vm, &a[0])?;
        Ok(boolean(e.with_op(id, |o| o.allow_activation)?))
    });
    on(vm, e, AO, &["set_allowSceneActivation"], 1, false, |e, vm, a| {
        let id = op_id(vm, &a[0])?;
        let v = bool_arg(&a[1])?;
        e.with_op(id, |o| o.allow_activation = v)?;
        Ok(None)
    });
    on(vm, e, AO, &["get_priority"], 0, false, |e, vm, a| {
        let id = op_id(vm, &a[0])?;
        Ok(Some(Value::I32(e.with_op(id, |o| o.priority)?)))
    });
    on(vm, e, AO, &["set_priority"], 1, false, |e, vm, a| {
        let id = op_id(vm, &a[0])?;
        let v = a[1].as_i32()?;
        e.with_op(id, |o| o.priority = v)?;
        Ok(None)
    });
    on(vm, e, AO, &["InternalDestroy"], 1, true, |e, _, a| {
        if let Value::NativeInt(p) = a[0]
            && let Ok(mut t) = e.ops.lock()
        {
            t.0.remove(&p);
        }
        Ok(None)
    });
}
