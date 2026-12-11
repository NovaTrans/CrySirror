// SPDX-License-Identifier: MPL-2.0
//! Command buffers attached to cameras and lights (per event, executed by
//! the presentation when that camera renders), and the profiling API:
//! samples, markers and recorders are accepted without a profiler attached;
//! memory queries report the managed heap.
use super::on;
use crate::native::{Engine, R, Shared, host, math::bool_arg};
use crysirror_dotnet::clr::{Runtime, Value, heap::RootedObject};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Attachments {
    pub buffers: HashMap<(i32, i32), Vec<RootedObject>>,
}

impl Engine {
    pub(crate) fn attachments(&self) -> R<std::sync::MutexGuard<'_, Attachments>> {
        self.attachments.try_lock().map_err(|_| host("reentrant command buffer attachment lock"))
    }
}

fn add(e: &Engine, vm: &mut Runtime, owner: &Value, event: &Value, buffer: &Value) -> R<Option<Value>> {
    let id = e.world()?.id(owner)?;
    let ev = event.as_i32()?;
    let root = vm.root(buffer.as_object()?)?;
    e.attachments()?.buffers.entry((id, ev)).or_default().push(root);
    Ok(None)
}

fn remove(e: &Engine, owner: &Value, event: Option<i32>, buffer: Option<&Value>) -> R<Option<Value>> {
    let id = e.world()?.id(owner)?;
    let target = buffer.and_then(|b| b.object_ref());
    let mut a = e.attachments()?;
    for ((o, ev), list) in a.buffers.iter_mut() {
        if *o != id || event.is_some_and(|x| x != *ev) {
            continue;
        }
        match target {
            Some(t) => list.retain(|r| r.object() != t),
            None => list.clear(),
        }
    }
    Ok(None)
}

fn get(e: &Engine, vm: &mut Runtime, owner: &Value, event: i32) -> R<Option<Value>> {
    let id = e.world()?.id(owner)?;
    let objects: Vec<Value> = e.attachments()?.buffers.get(&(id, event)).map(|l| l.iter().map(|r| Value::Object(r.object())).collect()).unwrap_or_default();
    let ty = e.managed_type(vm, "UnityEngine.Rendering.CommandBuffer")?;
    Ok(Some(Value::Object(vm.new_array(ty, objects)?)))
}

fn count(e: &Engine, owner: &Value) -> R<Option<Value>> {
    let id = e.world()?.id(owner)?;
    let n: usize = e.attachments()?.buffers.iter().filter(|((o, _), _)| *o == id).map(|(_, l)| l.len()).sum();
    Ok(Some(Value::I32(n as i32)))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    for owner in ["UnityEngine.Camera", "UnityEngine.Light"] {
        on(vm, e, owner, &["AddCommandBufferImpl", "AddCommandBuffer"], 2, false, |e, vm, a| add(e, vm, &a[0], &a[1], &a[2]));
        on(vm, e, owner, &["AddCommandBuffer", "AddCommandBufferAsyncImpl"], 3, false, |e, vm, a| add(e, vm, &a[0], &a[1], &a[2]));
        on(vm, e, owner, &["AddCommandBufferAsync"], 4, false, |e, vm, a| add(e, vm, &a[0], &a[1], &a[2]));
        on(vm, e, owner, &["RemoveCommandBufferImpl", "RemoveCommandBuffer"], 2, false, |e, _, a| remove(e, &a[0], Some(a[1].as_i32()?), Some(&a[2])));
        on(vm, e, owner, &["RemoveCommandBuffers"], 1, false, |e, _, a| remove(e, &a[0], Some(a[1].as_i32()?), None));
        on(vm, e, owner, &["RemoveAllCommandBuffers"], 0, false, |e, _, a| remove(e, &a[0], None, None));
        on(vm, e, owner, &["GetCommandBuffers"], 1, false, |e, vm, a| get(e, vm, &a[0], a[1].as_i32()?));
        on(vm, e, owner, &["get_commandBufferCount"], 0, false, |e, _, a| count(e, &a[0]));
    }

    const P: &str = "UnityEngine.Profiling.Profiler";
    let heap = |vm: &Runtime| -> i64 { (vm.heap.live_object_count() as i64) * 64 };
    for name in ["GetMonoUsedSizeLong", "get_usedHeapSizeLong", "GetTotalAllocatedMemoryLong"] {
        on(vm, e, P, &[name], 0, true, move |_, vm, _| Ok(Some(Value::I64(heap(vm)))));
    }
    for name in ["GetMonoHeapSizeLong", "GetTotalReservedMemoryLong"] {
        on(vm, e, P, &[name], 0, true, move |_, vm, _| Ok(Some(Value::I64(heap(vm) * 2))));
    }
    on(vm, e, P, &["get_usedHeapSize"], 0, true, move |_, vm, _| Ok(Some(Value::I32(heap(vm).min(i64::from(u32::MAX)) as u32 as i32))));
    for name in ["GetTotalUnusedReservedMemoryLong", "GetAllocatedMemoryForGraphicsDriver"] {
        on(vm, e, P, &[name], 0, true, |_, _, _| Ok(Some(Value::I64(0))));
    }
    on(vm, e, P, &["GetRuntimeMemorySizeLong"], 1, true, |_, _, _| Ok(Some(Value::I64(0))));
    for name in ["get_enabled", "get_supported", "get_enableBinaryLog", "get_enableAllocationCallstacks"] {
        on(vm, e, P, &[name], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    }
    on(vm, e, P, &["GetAreaEnabled"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, P, &["SetTempAllocatorRequestedSize"], 1, true, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, P, &["GetTempAllocatorSize"], 0, true, |_, _, _| Ok(Some(Value::I32(256 * 1024))));
    on(vm, e, P, &["get_maxNumberOfSamplesPerFrame", "get_maxUsedMemory"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, P, &["get_logFile"], 0, true, |e, vm, _| e.string(vm, ""));
    for (names, arity) in [
        (&["EndSample", "EndThreadProfiling"][..], 0usize),
        (&["BeginSampleOnly", "set_enabled", "set_logFile", "set_enableBinaryLog", "set_enableAllocationCallstacks", "set_maxNumberOfSamplesPerFrame", "set_maxUsedMemory", "AddFramesFromFile"], 1),
        (&["BeginSample", "BeginSampleImpl", "BeginThreadProfiling", "BeginThreadProfilingInternal", "SetAreaEnabled", "AddFramesFromFile_Internal"], 2),
        (&["Internal_EmitFrameMetaData_Array", "Internal_EmitFrameMetaData_Native"], 5),
    ] {
        on(vm, e, P, names, arity, true, |_, _, _| Ok(None));
    }
    const REC: &str = "UnityEngine.Profiling.Recorder";
    on(vm, e, REC, &["GetInternal"], 1, true, |_, _, _| Ok(Some(Value::NativeInt(1))));
    on(vm, e, REC, &["DisposeNative"], 1, true, |_, _, _| Ok(None));
    on(vm, e, REC, &["DisposeNative", "CollectFromAllThreads", "FilterToCurrentThread"], 0, false, |_, _, _| Ok(None));
    on(vm, e, REC, &["IsEnabled", "get_enabled"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, REC, &["SetEnabled", "set_enabled"], 1, false, |_, _, a| {
        let _ = bool_arg(&a[1]);
        Ok(None)
    });
    on(vm, e, REC, &["GetElapsedNanoseconds", "get_elapsedNanoseconds"], 0, false, |_, _, _| Ok(Some(Value::I64(0))));
    on(vm, e, REC, &["GetSampleBlockCount", "get_sampleBlockCount"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    const PM: &str = "Unity.Profiling.ProfilerMarker";
    on(vm, e, PM, &["Internal_Create"], 2, true, |e, vm, a| {
        let name = if a[0].is_null() { String::new() } else { crate::native::text(vm, &a[0])? };
        let _ = e;
        let ptr = marker_names().lock().map(|mut m| {
            m.push(name);
            m.len() as isize
        }).unwrap_or(0);
        Ok(Some(Value::NativeInt(ptr)))
    });
    on(vm, e, PM, &["Internal_GetName"], 1, true, |e, vm, a| {
        let i = match a[0] {
            Value::NativeInt(p) => p as usize,
            _ => 0,
        };
        let name = marker_names().lock().ok().and_then(|m| m.get(i.wrapping_sub(1)).cloned()).unwrap_or_default();
        e.string(vm, &name)
    });
    on(vm, e, PM, &["Internal_Begin", "Internal_End"], 1, true, |_, _, _| Ok(None));
    on(vm, e, PM, &["Internal_BeginWithObject"], 2, true, |_, _, _| Ok(None));
    on(vm, e, PM, &["Internal_Emit"], 4, true, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.Profiling.Memory.Experimental.MemoryProfiler", &["StartOperation"], 4, true, |_, _, _| Ok(None));
}

/// Registers a profiler marker/sampler name; its handle is 1-based.
pub(crate) fn marker(name: &str) -> isize {
    marker_names().lock().map(|mut m| {
        if let Some(i) = m.iter().position(|n| n == name) {
            return i as isize + 1;
        }
        m.push(name.to_owned());
        m.len() as isize
    }).unwrap_or(0)
}

/// The handle of a registered name.
pub(crate) fn find_marker(name: &str) -> Option<isize> {
    marker_names().lock().ok()?.iter().position(|n| n == name).map(|i| i as isize + 1)
}

pub(crate) fn marker_name(handle: isize) -> String {
    marker_names().lock().ok().and_then(|m| m.get((handle as usize).wrapping_sub(1)).cloned()).unwrap_or_default()
}

pub(crate) fn marker_names_list() -> Vec<String> {
    marker_names().lock().map(|m| m.clone()).unwrap_or_default()
}

fn marker_names() -> &'static std::sync::Mutex<Vec<String>> {
    static NAMES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    &NAMES
}
