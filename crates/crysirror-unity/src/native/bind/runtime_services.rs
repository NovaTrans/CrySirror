// SPDX-License-Identifier: MPL-2.0
//! Profiler samplers, the garbage-collector mode, frame timing statistics,
//! the Burst compiler service and asynchronous file reads.
//!
//! - The profiler is not enabled (`instrument.rs`): samplers and custom
//!   samplers are named handles over the shared marker registry, record
//!   no samples, and their recorders report disabled; a sampler is found by
//!   name only once created.
//! - The managed collector always runs; the mode and incremental slice are
//!   kept as set, and an incremental collection runs a full one.
//! - Frame timing statistics are not captured: no timings, zero timer
//!   frequencies, 60 vsyncs per second.
//! - There is no Burst compiler: it reports uninitialized, and compile
//!   requests yield no function pointer, so callers keep the managed code.
//! - `AsyncReadManager` reads complete when issued, into guest memory, from
//!   the scoped player file system.
use super::on;
use super::extras::put_fields;
use crate::native::math::{boolean, put};
use crate::native::{Engine, R, Shared, host, text};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::BTreeMap;

/// Per-session state: GC mode, incremental slice and async read statuses.
pub(crate) struct Services {
    gc_mode: i32,
    slice_ns: u64,
    next_read: isize,
    reads: BTreeMap<isize, i32>,
}

impl Default for Services {
    fn default() -> Self {
        Self { gc_mode: 1, slice_ns: 3_000_000, next_read: 0, reads: BTreeMap::new() }
    }
}

fn lock(e: &Engine) -> R<std::sync::MutexGuard<'_, Services>> {
    e.services.lock().map_err(|_| host("runtime services lock"))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    // ---- Samplers ----
    const S: &str = "UnityEngine.Profiling.Sampler";
    const CS: &str = "UnityEngine.Profiling.CustomSampler";
    // 2019.4: pointers; 2017.4: Sampler/CustomSampler objects with m_Ptr.
    fn wrap(e: &Engine, vm: &mut Runtime, ty: &str, ptr: isize) -> R<Option<Value>> {
        let t = e.managed_type(vm, ty)?;
        let obj = vm.new_object(&t)?;
        vm.set_field(obj, "m_Ptr", Value::NativeInt(ptr))?;
        Ok(Some(Value::Object(obj)))
    }
    on(vm, e, CS, &["CreateInternal"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let ptr = super::instrument::marker(&name);
        if e.unity_version.starts_with("2017.") { wrap(e, vm, CS, ptr) } else { Ok(Some(Value::NativeInt(ptr))) }
    });
    on(vm, e, S, &["GetSamplerInternal"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let ptr = super::instrument::find_marker(&name).unwrap_or(0);
        if e.unity_version.starts_with("2017.") {
            if ptr == 0 { Ok(Some(Value::Null)) } else { wrap(e, vm, S, ptr) }
        } else {
            Ok(Some(Value::NativeInt(ptr)))
        }
    });
    on(vm, e, S, &["GetSamplerName", "get_name"], 0, false, |e, vm, a| {
        let ptr = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        e.string(vm, &super::instrument::marker_name(ptr))
    });
    // The recorder of a sampler: a disabled Recorder (`instrument.rs`).
    on(vm, e, S, &["GetRecorderInternal"], 1, true, |_, _, a| Ok(Some(Value::NativeInt(if a[0].as_native_int()? == 0 { 0 } else { 1 }))));
    on(vm, e, S, &["GetRecorderInternal"], 0, false, |e, vm, _| wrap(e, vm, "UnityEngine.Profiling.Recorder", 1));
    on(vm, e, S, &["GetSamplerNamesInternal"], 1, true, |e, vm, a| {
        let names = super::instrument::marker_names_list();
        if let Value::Object(list) = &a[0] {
            let values = names.iter().map(|n| e.string(vm, n).map(|v| v.unwrap_or(Value::Null))).collect::<R<Vec<_>>>()?;
            vm.list_assign(*list, values)?;
        }
        Ok(Some(Value::I32(names.len() as i32)))
    });
    on(vm, e, CS, &["Begin", "End"], 0, false, |_, _, _| Ok(None));
    on(vm, e, CS, &["BeginWithObject"], 1, false, |_, _, _| Ok(None));

    // ---- Garbage collector ----
    const GC: &str = "UnityEngine.Scripting.GarbageCollector";
    on(vm, e, GC, &["GetMode"], 0, true, |e, _, _| Ok(Some(Value::I32(lock(e)?.gc_mode))));
    on(vm, e, GC, &["SetMode"], 1, true, |e, _, a| {
        lock(e)?.gc_mode = a[0].as_i32()?.clamp(0, 1);
        Ok(None)
    });
    on(vm, e, GC, &["get_isIncremental"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, GC, &["get_incrementalTimeSliceNanoseconds"], 0, true, |e, _, _| Ok(Some(Value::I64(lock(e)?.slice_ns as i64))));
    on(vm, e, GC, &["set_incrementalTimeSliceNanoseconds"], 1, true, |e, _, a| {
        lock(e)?.slice_ns = a[0].as_i64()? as u64;
        Ok(None)
    });
    on(vm, e, GC, &["CollectIncremental"], 1, true, |_, vm, _| {
        vm.collect_garbage()?;
        Ok(boolean(false))
    });

    // ---- Frame timing ----
    const FT: &str = "UnityEngine.FrameTimingManager";
    on(vm, e, FT, &["CaptureFrameTimings"], 0, true, |_, _, _| Ok(None));
    on(vm, e, FT, &["GetLatestTimings"], 2, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, FT, &["GetCpuTimerFrequency", "GetGpuTimerFrequency"], 0, true, |_, _, _| Ok(Some(Value::I64(0))));
    on(vm, e, FT, &["GetVSyncsPerSecond"], 0, true, |_, _, _| Ok(Some(Value::F32(60.0))));

    // ---- Burst ----
    const B: &str = "Unity.Burst.LowLevel.BurstCompilerService";
    on(vm, e, B, &["get_IsInitialized"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, B, &["InitializeInternal"], 2, true, |e, vm, _| e.string(vm, "Burst compiler is unavailable"));
    on(vm, e, B, &["GetCurrentExecutionMode"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, B, &["SetCurrentExecutionMode"], 1, true, |_, _, _| Ok(None));
    on(vm, e, B, &["CompileAsyncDelegateMethod"], 2, true, |_, _, _| Ok(Some(Value::I32(-1))));
    on(vm, e, B, &["GetAsyncCompiledAsyncDelegateMethod"], 1, true, |_, _, _| Ok(Some(Value::NativeInt(0))));
    on(vm, e, B, &["GetDisassembly"], 2, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, B, &["GetMethodSignature"], 1, true, |_, _, _| Ok(Some(Value::Null)));

    // ---- Async reads ----
    const ARM: &str = "Unity.IO.LowLevel.Unsafe.AsyncReadManager";
    const RH: &str = "Unity.IO.LowLevel.Unsafe.ReadHandle";
    // ReadCommand: void* Buffer, long Offset, long Size.
    on(vm, e, ARM, &["ReadInternal_Injected"], 4, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let (base, count) = (a[1].as_native_int()? as usize, a[2].as_i32()? as u32 as usize);
        let status = (|| -> R<i32> {
            let (m, rel) = crate::player_paths::scope_read(&*e.storage, &name)?;
            let p = crysirror_core::path::VfsPath::new(m, &rel).map_err(|err| host(err.to_string()))?;
            let reader = e.storage.open_read(&p).map_err(|err| host(err.to_string()))?;
            for i in 0..count {
                let cmd = vm.read_native(base + i * 24, 24)?;
                let buffer = usize::from_le_bytes(cmd[0..8].try_into().unwrap());
                let offset = i64::from_le_bytes(cmd[8..16].try_into().unwrap());
                let size = i64::from_le_bytes(cmd[16..24].try_into().unwrap());
                if offset < 0 || !(0..=256 << 20).contains(&size) {
                    return Ok(2);
                }
                let mut data = vec![0u8; size as usize];
                let n = reader.read_at(offset as u64, &mut data).map_err(|err| host(err.to_string()))?;
                if n < data.len() {
                    return Ok(2);
                }
                vm.write_native(buffer, &data)?;
            }
            Ok(0)
        })()
        .unwrap_or(2);
        let id = {
            let mut s = lock(e)?;
            s.next_read += 1;
            let id = s.next_read;
            s.reads.insert(id, status);
            id
        };
        put_fields(vm, &a[3], &[("ptr", Value::NativeInt(id)), ("version", Value::I32(0))])?;
        Ok(None)
    });
    fn read_id(vm: &mut Runtime, h: &Value) -> R<isize> {
        crate::native::bind::extras::get_field(vm, h, "ptr")?.as_native_int()
    }
    on(vm, e, RH, &["GetReadStatus_Injected"], 1, true, |e, vm, a| {
        let id = read_id(vm, &a[0])?;
        Ok(Some(Value::I32(lock(e)?.reads.get(&id).copied().unwrap_or(2))))
    });
    on(vm, e, RH, &["IsReadHandleValid_Injected"], 1, true, |e, vm, a| {
        let id = read_id(vm, &a[0])?;
        Ok(boolean(lock(e)?.reads.contains_key(&id)))
    });
    on(vm, e, RH, &["ReleaseReadHandle_Injected"], 1, true, |e, vm, a| {
        let id = read_id(vm, &a[0])?;
        lock(e)?.reads.remove(&id);
        Ok(None)
    });
    // The read is complete: its job handle is the completed one.
    on(vm, e, RH, &["GetJobHandle_Injected"], 2, true, |_, vm, a| {
        put_fields(vm, &a[1], &[("jobGroup", Value::NativeInt(0)), ("version", Value::I32(0))])?;
        Ok(None)
    });
    let _ = put;
}
