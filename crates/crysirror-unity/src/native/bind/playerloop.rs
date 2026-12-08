// SPDX-License-Identifier: MPL-2.0
//! `PlayerLoop` (2018.1+ `Experimental.LowLevel`, 2019.3+ `LowLevel`). The
//! default loop lists the phase structs of `UnityEngine.PlayerLoop` and their
//! nested system types in declaration order. Once the game sets a loop, each
//! frame walks it: engine systems run their native step where they appear
//! and managed `updateDelegate`s run in place.
use super::on;
use crate::native::{Engine, R, Shared, host, lifecycle};
use crysirror_dotnet::clr::{MethodHandle, Runtime, TypeHandle, Value, heap::RootedObject, value::StructValue};

pub(crate) const PHASES: [&str; 7] = ["Initialization", "EarlyUpdate", "FixedUpdate", "PreUpdate", "Update", "PreLateUpdate", "PostLateUpdate"];

#[derive(Clone)]
pub(crate) struct Entry {
    /// Simple name of the system type (`ScriptRunBehaviourUpdate`), empty for
    /// the root and for systems without a type.
    pub name: String,
    pub ty: Option<TypeHandle>,
    pub delegate: Option<std::sync::Arc<RootedObject>>,
    pub update_fn: isize,
    pub condition_fn: isize,
    /// Descendant count (the flattened subtree size), as Unity stores it.
    pub children: i32,
}

#[derive(Default)]
pub(crate) struct Loop {
    pub custom: Option<Vec<Entry>>,
}

impl Engine {
    pub(crate) fn player_loop(&self) -> R<std::sync::MutexGuard<'_, Loop>> {
        self.player_loop.try_lock().map_err(|_| host("reentrant player loop lock"))
    }
}

fn namespace(e: &Engine, vm: &Runtime) -> &'static str {
    let _ = vm;
    if e.unity_version.starts_with("2018") || e.unity_version.starts_with("2019.1") || e.unity_version.starts_with("2019.2") {
        "UnityEngine.Experimental.PlayerLoop"
    } else {
        "UnityEngine.PlayerLoop"
    }
}

fn internal_type(e: &Engine) -> &'static str {
    if e.unity_version.starts_with("2018") || e.unity_version.starts_with("2019.1") || e.unity_version.starts_with("2019.2") {
        "UnityEngine.Experimental.LowLevel.PlayerLoopSystemInternal"
    } else {
        "UnityEngine.LowLevel.PlayerLoopSystemInternal"
    }
}

fn simple(name: &str) -> String {
    name.rsplit(['/', '+', '.']).next().unwrap_or(name).to_owned()
}

/// The default loop, preorder-flattened.
fn default_loop(e: &Engine, vm: &mut Runtime) -> R<Vec<Entry>> {
    let ns = namespace(e, vm);
    let mut phases = Vec::new();
    for phase in PHASES {
        let Ok(ty) = e.managed_type(vm, &format!("{ns}.{phase}")) else { continue };
        let asm = vm.assembly(ty.assembly)?;
        let mut nested: Vec<u32> = asm.nested_types.iter().filter(|(_, outer)| *outer == ty.token).map(|(n, _)| *n).collect();
        nested.sort_unstable();
        let mut subs = Vec::new();
        for t in nested {
            let name = asm.type_name(t)?;
            subs.push(Entry { name: simple(&name), ty: Some(TypeHandle::new(ty.assembly, t)), delegate: None, update_fn: 1, condition_fn: 0, children: 0 });
        }
        phases.push((Entry { name: phase.to_owned(), ty: Some(ty), delegate: None, update_fn: 0, condition_fn: 0, children: subs.len() as i32 }, subs));
    }
    if phases.len() != PHASES.len() {
        e.warn(format!("player loop: {} of {} phase types found under {ns}", phases.len(), PHASES.len()));
    }
    let total: usize = phases.iter().map(|(_, subs)| 1 + subs.len()).sum();
    let mut out = vec![Entry { name: String::new(), ty: None, delegate: None, update_fn: 0, condition_fn: 0, children: total as i32 }];
    for (p, subs) in phases {
        out.push(p);
        out.extend(subs);
    }
    Ok(out)
}

fn to_array(e: &Engine, vm: &mut Runtime, entries: &[Entry]) -> R<Value> {
    let layout = e.layouts.get(vm, internal_type(e))?;
    let names: Vec<String> = layout.fields.iter().map(|f| vm.assembly(f.assembly).and_then(|a| a.field(f.token)).map(|d| d.name.clone()).unwrap_or_default()).collect();
    let mut values = Vec::with_capacity(entries.len());
    for en in entries {
        let mut s = match vm.default_value(&layout.ty)? {
            Value::Struct(s) => *s,
            _ => StructValue::new(layout.ty.clone()),
        };
        let ty = match &en.ty {
            Some(t) => Value::Object(vm.type_object(t)?),
            None => Value::Null,
        };
        for (f, n) in layout.fields.iter().zip(&names) {
            let v = match n.as_str() {
                "type" => ty.clone(),
                "updateDelegate" => en.delegate.as_ref().map_or(Value::Null, |d| Value::Object(d.object())),
                "updateFunction" => Value::NativeInt(en.update_fn),
                "loopConditionFunction" => Value::NativeInt(en.condition_fn),
                "numSubSystems" => Value::I32(en.children),
                _ => continue,
            };
            s.fields.insert(f.clone(), v);
        }
        values.push(Value::Struct(Box::new(s)));
    }
    Ok(Value::Object(vm.new_array(layout.ty, values)?))
}

fn from_array(e: &Engine, vm: &mut Runtime, array: &Value) -> R<Vec<Entry>> {
    let layout = e.layouts.get(vm, internal_type(e))?;
    let names: Vec<String> = layout.fields.iter().map(|f| vm.assembly(f.assembly).and_then(|a| a.field(f.token)).map(|d| d.name.clone()).unwrap_or_default()).collect();
    let mut out = Vec::new();
    for v in vm.array_values(array)? {
        let Value::Struct(s) = v else { return Err(host("PlayerLoopSystemInternal element")) };
        let mut en = Entry { name: String::new(), ty: None, delegate: None, update_fn: 0, condition_fn: 0, children: 0 };
        for (f, n) in layout.fields.iter().zip(&names) {
            let Some(v) = s.fields.get(f) else { continue };
            match n.as_str() {
                "type" => {
                    en.ty = vm.type_of_object(v)?;
                    if let Some(t) = &en.ty {
                        en.name = simple(&vm.type_name(t)?);
                    }
                }
                "updateDelegate" => {
                    if let Value::Object(o) = v {
                        en.delegate = Some(std::sync::Arc::new(vm.root(*o)?));
                    }
                }
                "updateFunction" => en.update_fn = match v { Value::NativeInt(p) => *p, _ => 0 },
                "loopConditionFunction" => en.condition_fn = match v { Value::NativeInt(p) => *p, _ => 0 },
                "numSubSystems" => en.children = v.as_i32()?,
                _ => {}
            }
        }
        out.push(en);
    }
    Ok(out)
}

fn invoke_delegate(e: &Engine, vm: &mut Runtime, d: &Value) -> R<()> {
    let ty = vm.runtime_type(d)?;
    let method = {
        let asm = vm.assembly(ty.assembly)?;
        let def = asm.type_def(ty.token)?;
        def.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m| m.name == "Invoke"))
    };
    let Some(t) = method else { return Err(host("player loop delegate without Invoke")) };
    lifecycle::guarded(e, vm, "PlayerLoop update delegate", |vm| vm.invoke(MethodHandle::new(ty.assembly, t), std::slice::from_ref(d)))?;
    Ok(())
}

/// Native work of an engine system, by phase and system name.
fn native_step(e: &Engine, vm: &mut Runtime, phase: &str, system: &str) -> R<()> {
    match (phase, system) {
        ("FixedUpdate", "ScriptRunBehaviourFixedUpdate") => {
            lifecycle::run_starts(e, vm)?;
            lifecycle::broadcast(e, vm, "FixedUpdate")
        }
        ("FixedUpdate", "PhysicsFixedUpdate") => super::physics::body::fixed(e, vm).and_then(|_| super::physics2d::fixed(e)),
        ("FixedUpdate", "DirectorFixedUpdate") => super::animation::fixed_frame(e, vm),
        ("FixedUpdate", "ScriptRunDelayedFixedFrameRate") => lifecycle::run_coroutines(e, vm, lifecycle::CoroutinePhase::Fixed),
        ("Update", "ScriptRunBehaviourUpdate") => {
            lifecycle::run_starts(e, vm)?;
            lifecycle::broadcast(e, vm, "Update")
        }
        ("Update", "ScriptRunDelayedDynamicFrameRate") => {
            lifecycle::run_invokes(e, vm)?;
            lifecycle::run_coroutines(e, vm, lifecycle::CoroutinePhase::Update)
        }
        ("PreLateUpdate", "AIUpdatePostScript") => super::nav_settings::agent_frame(e, e.clock()?.delta),
        ("PreLateUpdate", "DirectorUpdateAnimationBegin") => {
            super::playables::frame(e)?;
            super::video::frame(e, vm)?;
            super::culling::frame(e, vm)?;
            super::animation::frame(e, vm)
        }
        ("PreLateUpdate", "ScriptRunBehaviourLateUpdate") => {
            lifecycle::run_starts(e, vm)?;
            lifecycle::broadcast(e, vm, "LateUpdate")
        }
        ("PostLateUpdate", "PlayerUpdateCanvases") => lifecycle::will_render_canvases(e, vm),
        _ => Ok(()),
    }
}

/// One frame over the game's loop. Returns false when no loop was set.
pub(crate) fn run(e: &Engine, vm: &mut Runtime) -> R<bool> {
    let Some(entries) = e.player_loop()?.custom.clone() else { return Ok(false) };
    // Preorder walk with each entry's phase (its depth-1 ancestor).
    fn walk(e: &Engine, vm: &mut Runtime, entries: &[Entry], at: &mut usize, phase: &str, depth: usize) -> R<()> {
        if depth == 1 && entries[*at].name == "FixedUpdate" {
            let start = *at;
            let end = (start + 1 + entries[start].children.max(0) as usize).min(entries.len());
            crate::native::clock::fixed_updates(e, || {
                let mut pos = start + 1;
                if let Some(d) = &entries[start].delegate { invoke_delegate(e, vm, &Value::Object(d.object()))?; }
                while pos < end { walk(e, vm, entries, &mut pos, "FixedUpdate", depth + 1)?; }
                Ok(())
            })?;
            *at = end;
            return Ok(());
        }
        let en = entries[*at].clone();
        *at += 1;
        let phase = if depth == 1 { en.name.clone() } else { phase.to_owned() };
        if let Some(d) = &en.delegate {
            invoke_delegate(e, vm, &Value::Object(d.object()))?;
        } else if depth >= 2 {
            native_step(e, vm, &phase, &en.name)?;
        }
        let end = (*at + en.children.max(0) as usize).min(entries.len());
        while *at < end {
            walk(e, vm, entries, at, &phase, depth + 1)?;
        }
        Ok(())
    }
    let mut at = 0;
    while at < entries.len() {
        walk(e, vm, &entries, &mut at, "", 0)?;
    }
    Ok(true)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    for owner in ["UnityEngine.LowLevel.PlayerLoop", "UnityEngine.Experimental.LowLevel.PlayerLoop"] {
        on(vm, e, owner, &["GetDefaultPlayerLoopInternal"], 0, true, |e, vm, _| {
            let d = default_loop(e, vm)?;
            to_array(e, vm, &d).map(Some)
        });
        on(vm, e, owner, &["GetCurrentPlayerLoopInternal"], 0, true, |e, vm, _| {
            let current = e.player_loop()?.custom.clone();
            let d = match current {
                Some(c) => c,
                None => default_loop(e, vm)?,
            };
            to_array(e, vm, &d).map(Some)
        });
        on(vm, e, owner, &["SetPlayerLoopInternal"], 1, true, |e, vm, a| {
            let entries = if a[0].is_null() { default_loop(e, vm)? } else { from_array(e, vm, &a[0])? };
            e.player_loop()?.custom = Some(entries);
            Ok(None)
        });
    }
}
