// SPDX-License-Identifier: MPL-2.0
//! ComputeBuffer and ComputeShader. Buffers keep their elements on the CPU
//! so SetData/GetData/CopyCount round-trip. Compute kernels are compiled
//! device programs (DXBC and similar) that this player does not execute:
//! `SystemInfo.supportsComputeShaders` reports false, kernel lookup and
//! parameters follow the asset, and Dispatch reports visibly once per shader.
use super::{on, props};
use crate::managed;
use crate::native::{Engine, R, Shared, host, math::{f32_arg, put}};
use crysirror_dotnet::clr::{Runtime, Value, value::{ManagedByRef, ObjectData}};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};

const CB: &str = "UnityEngine.ComputeBuffer";
const GB: &str = "UnityEngine.GraphicsBuffer";
const CS: &str = "UnityEngine.ComputeShader";

struct Buffer {
    count: usize,
    stride: usize,
    kind: i32,
    elements: Vec<Value>,
    /// Elements written from native memory (`SetData(NativeArray)`), kept
    /// as bytes until read back as the destination's element type.
    raw: BTreeMap<usize, Vec<u8>>,
    counter: u32,
}

fn buffers() -> R<MutexGuard<'static, BTreeMap<isize, Buffer>>> {
    static B: std::sync::OnceLock<Mutex<BTreeMap<isize, Buffer>>> = std::sync::OnceLock::new();
    B.get_or_init(Default::default).lock().map_err(|_| host("ComputeBuffer lock"))
}

fn new_buffer(count: i32, stride: i32, kind: i32) -> R<isize> {
    static NEXT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0x4342_0000);
    if count <= 0 || stride <= 0 || stride % 4 != 0 {
        return Err(host(format!("ComputeBuffer count {count} stride {stride} is invalid")));
    }
    let p = NEXT.fetch_add(16, std::sync::atomic::Ordering::Relaxed);
    buffers()?.insert(p, Buffer { count: count as usize, stride: stride as usize, kind, elements: Vec::new(), raw: BTreeMap::new(), counter: 0 });
    Ok(p)
}

fn ptr(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) if p != 0 => Ok(p),
        _ => Err(host("ComputeBuffer has been released")),
    }
}

/// Kernel names of a ComputeShader asset across serialized layouts.
fn kernels(e: &Engine, id: i32) -> R<Vec<String>> {
    let (f, _) = props::component_fields(e, id)?;
    let mut names = Vec::new();
    fn walk(v: &managed::Value, out: &mut Vec<String>) {
        match v {
            managed::Value::Struct(s) => {
                for (n, c) in &s.0 {
                    if n == "kernels" || n == "m_Kernels" {
                        if let managed::Value::Array(items) = c {
                            for k in items {
                                if let managed::Value::Struct(k) = k
                                    && let Some(managed::Value::String(name)) = k.get("name").or_else(|| k.get("m_Name"))
                                    && !out.contains(name)
                                {
                                    out.push(name.clone());
                                }
                            }
                        }
                    } else {
                        walk(c, out);
                    }
                }
            }
            managed::Value::Array(items) => items.iter().for_each(|i| walk(i, out)),
            _ => {}
        }
    }
    walk(&managed::Value::Struct(f), &mut names);
    Ok(names)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    // ---- ComputeBuffer ----
    on(vm, e, CB, &["InitBuffer"], 4, true, |_, vm, a| {
        if matches!(a[0], Value::Object(_)) {
            // 2017.4/2018.x: InitBuffer(buffer, count, stride, type) sets m_Ptr.
            let p = new_buffer(a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?)?;
            vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
            return Ok(None);
        }
        Ok(Some(Value::NativeInt(new_buffer(a[0].as_i32()?, a[1].as_i32()?, a[2].as_i32()?)?)))
    });
    on(vm, e, CB, &["DestroyBuffer"], 1, true, |_, vm, a| {
        if let Value::NativeInt(p) = vm.get_field(a[0].as_object()?, "m_Ptr")? {
            buffers()?.remove(&p);
        }
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(0))?;
        Ok(None)
    });
    on(vm, e, CB, &["get_count"], 0, false, |_, vm, a| { let p = ptr(vm, &a[0])?; Ok(Some(Value::I32(buffers()?.get(&p).map_or(0, |b| b.count) as i32))) });
    on(vm, e, CB, &["get_stride"], 0, false, |_, vm, a| { let p = ptr(vm, &a[0])?; Ok(Some(Value::I32(buffers()?.get(&p).map_or(0, |b| b.stride) as i32))) });
    on(vm, e, CB, &["IsValid"], 0, false, |_, vm, a| {
        let valid = matches!(vm.get_field(a[0].as_object()?, "m_Ptr")?, Value::NativeInt(p) if p != 0 && buffers().is_ok_and(|b| b.contains_key(&p)));
        Ok(Some(Value::I32(i32::from(valid))))
    });
    on(vm, e, CB, &["InternalSetData"], 5, false, |_, vm, a| {
        let p = ptr(vm, &a[0])?;
        let items = vm.array_values(&a[1])?;
        let (from, to, count) = (a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let mut g = buffers()?;
        let b = g.get_mut(&p).ok_or_else(|| host("ComputeBuffer handle"))?;
        if from + count > items.len() || to + count > b.count {
            return Err(host("ComputeBuffer.SetData range exceeds the buffer"));
        }
        if b.elements.len() < to + count {
            b.elements.resize(to + count, Value::I32(0));
        }
        b.elements[to..to + count].clone_from_slice(&items[from..from + count]);
        for i in to..to + count {
            b.raw.remove(&i);
        }
        Ok(None)
    });
    on(vm, e, CB, &["InternalGetData"], 5, false, |_, vm, a| {
        let p = ptr(vm, &a[0])?;
        let array = a[1].as_object()?;
        let (to, from, count) = (a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let (mut src, raw): (Vec<Value>, Vec<(usize, Vec<u8>)>) = buffers()?.get(&p).map(|b| (b.elements.iter().skip(from).take(count).cloned().collect(), b.raw.range(from..from + count).map(|(i, v)| (i - from, v.clone())).collect())).unwrap_or_default();
        let (len, element) = match vm.heap.get(array)? { ObjectData::Array { elements, element_type, .. } => (elements.len(), Some(element_type.clone())), _ => (0, None) };
        if let Some(ty) = element.filter(|_| !raw.is_empty()) {
            src.resize(count.min(len.saturating_sub(to)).max(src.len()), Value::I32(0));
            for (i, bytes) in raw {
                let tmp = vm.allocate_domain_storage(bytes.len().max(1), 16)?;
                vm.write_native(tmp, &bytes)?;
                let v = vm.native_typed_read(tmp, &ty);
                vm.release_domain_storage(tmp)?;
                if let Some(slot) = src.get_mut(i) {
                    *slot = v?;
                }
            }
        }
        for (i, v) in src.into_iter().enumerate().take(len.saturating_sub(to)) {
            vm.write_byref(&ManagedByRef::ArrayElement { array, index: to + i }, v)?;
        }
        Ok(None)
    });
    on(vm, e, CB, &["SetCounterValue"], 1, false, |_, vm, a| {
        let p = ptr(vm, &a[0])?;
        let v = a[1].as_i32()? as u32;
        if let Some(b) = buffers()?.get_mut(&p) { b.counter = v; }
        Ok(None)
    });
    // CopyCount writes the append/counter value as a uint at dstOffsetBytes.
    on(vm, e, CB, &["CopyCount"], 3, true, |_, vm, a| {
        let (src, dst) = (ptr(vm, &a[0])?, ptr(vm, &a[1])?);
        let offset = a[2].as_i32()?.max(0) as usize;
        let mut g = buffers()?;
        let counter = g.get(&src).filter(|b| b.kind & 3 != 0).map_or(0, |b| b.counter);
        let b = g.get_mut(&dst).ok_or_else(|| host("ComputeBuffer handle"))?;
        let index = offset / b.stride.max(1);
        if b.stride == 4 {
            if b.elements.len() <= index {
                b.elements.resize(index + 1, Value::I32(0));
            }
            b.elements[index] = Value::I32(counter as i32);
        }
        Ok(None)
    });
    // From native memory (NativeArray): elements kept as bytes.
    for owner in [CB, GB] {
        on(vm, e, owner, &["InternalSetNativeData"], 5, false, |_, vm, a| {
            let p = ptr(vm, &a[0])?;
            let (base, from, to, count, size) = (a[1].as_native_int()? as usize, a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize, a[5].as_i32()?.max(1) as usize);
            let bytes = vm.read_native(base + from * size, count * size)?;
            let mut g = buffers()?;
            let b = g.get_mut(&p).ok_or_else(|| host("buffer handle"))?;
            if to + count > b.count {
                return Err(host("SetData range exceeds the buffer"));
            }
            if b.elements.len() < to + count {
                b.elements.resize(to + count, Value::I32(0));
            }
            for i in 0..count {
                b.raw.insert(to + i, bytes[i * size..(i + 1) * size].to_vec());
            }
            Ok(None)
        });
        // No native graphics buffer object is exposed.
        on(vm, e, owner, &["GetNativeBufferPtr"], 0, false, |_, _, _| Ok(Some(Value::NativeInt(0))));
    }
    // Buffer names are a graphics-debugger label.
    on(vm, e, CB, &["SetName"], 1, false, |_, _, _| Ok(None));
    // GraphicsBuffer (2019.4) shares the CPU buffers.
    on(vm, e, GB, &["InitBuffer"], 3, true, |_, _, a| Ok(Some(Value::NativeInt(new_buffer(a[1].as_i32()?, a[2].as_i32()?, a[0].as_i32()?)?))));
    on(vm, e, GB, &["DestroyBuffer"], 1, true, |_, vm, a| {
        if let Value::NativeInt(p) = vm.get_field(a[0].as_object()?, "m_Ptr")? {
            buffers()?.remove(&p);
        }
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(0))?;
        Ok(None)
    });
    on(vm, e, GB, &["get_count"], 0, false, |_, vm, a| { let p = ptr(vm, &a[0])?; Ok(Some(Value::I32(buffers()?.get(&p).map_or(0, |b| b.count) as i32))) });
    on(vm, e, GB, &["get_stride"], 0, false, |_, vm, a| { let p = ptr(vm, &a[0])?; Ok(Some(Value::I32(buffers()?.get(&p).map_or(0, |b| b.stride) as i32))) });
    on(vm, e, GB, &["InternalSetData"], 5, false, |_, vm, a| {
        let p = ptr(vm, &a[0])?;
        let items = vm.array_values(&a[1])?;
        let (from, to, count) = (a[2].as_i32()?.max(0) as usize, a[3].as_i32()?.max(0) as usize, a[4].as_i32()?.max(0) as usize);
        let mut g = buffers()?;
        let b = g.get_mut(&p).ok_or_else(|| host("GraphicsBuffer handle"))?;
        if from + count > items.len() || to + count > b.count {
            return Err(host("GraphicsBuffer.SetData range exceeds the buffer"));
        }
        if b.elements.len() < to + count {
            b.elements.resize(to + count, Value::I32(0));
        }
        b.elements[to..to + count].clone_from_slice(&items[from..from + count]);
        for i in to..to + count {
            b.raw.remove(&i);
        }
        Ok(None)
    });
    on(vm, e, CB, &["INTERNAL_CALL_GetNativeBufferPtr"], 2, true, |_, vm, a| {
        let p = ptr(vm, &a[0])?;
        put(vm, &a[1], Value::NativeInt(p))?;
        Ok(None)
    });

    // ---- ComputeShader ----
    on(vm, e, CS, &["FindKernel"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = crate::native::text(vm, &a[1])?;
        let found = kernels(e, id)?.iter().position(|k| *k == name);
        match found {
            Some(i) => Ok(Some(Value::I32(i as i32))),
            None => Err(host(format!("ComputeShader kernel {name} not found"))),
        }
    });
    on(vm, e, CS, &["HasKernel"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = crate::native::text(vm, &a[1])?;
        Ok(Some(Value::I32(i32::from(kernels(e, id)?.contains(&name)))))
    });
    on(vm, e, CS, &["GetKernelThreadGroupSizes"], 4, false, |_, vm, a| {
        for out in &a[2..5] {
            put(vm, out, Value::I32(1))?;
        }
        Ok(None)
    });
    // Parameters are kept per shader for diagnostics and later reads.
    fn param(e: &Engine, this: &Value, key: String, v: managed::Value) -> R<()> {
        let id = e.world()?.id(this)?;
        props::update_fields(e, id, |f| props::set_field(f, &format!("crysirror.param.{key}"), v))
    }
    on(vm, e, CS, &["SetFloat"], 2, false, |e, _, a| param(e, &a[0], a[1].as_i32()?.to_string(), managed::Value::Float(f64::from(f32_arg(&a[2])?))).map(|_| None));
    on(vm, e, CS, &["SetInt"], 2, false, |e, _, a| param(e, &a[0], a[1].as_i32()?.to_string(), managed::Value::Int(i64::from(a[2].as_i32()?))).map(|_| None));
    for (names, arity, vector, is_static) in [
        (&["SetVector_Injected"][..], 2usize, true, false), (&["INTERNAL_CALL_SetVector"], 3, true, true),
        (&["SetMatrix_Injected"], 2, false, false), (&["INTERNAL_CALL_SetMatrix"], 3, false, true),
    ] {
        on(vm, e, CS, names, arity, is_static, move |e, vm, a| {
            let v = if vector { e.layouts.vec4(vm, &a[2])?.to_array().to_vec() } else { e.layouts.mat4(vm, &a[2])?.to_cols_array().to_vec() };
            param(e, &a[0], a[1].as_i32()?.to_string(), managed::Value::Floats(v))?;
            Ok(None)
        });
    }
    for name in ["Internal_SetFloats", "SetFloatArray", "Internal_SetInts", "SetIntArray", "SetVectorArray", "SetMatrixArray"] {
        on(vm, e, CS, &[name], 2, false, |e, vm, a| {
            let mut flat = Vec::new();
            if !a[2].is_null() {
                for v in vm.array_values(&a[2])? {
                    match v {
                        Value::Struct(ref sv) => {
                            let name = vm.type_name(&sv.ty)?;
                            flat.extend(e.layouts.read(vm, &name, &v)?);
                        }
                        Value::I32(i) => flat.push(i as f32),
                        other => flat.push(f32_arg(&other)?),
                    }
                }
            }
            param(e, &a[0], a[1].as_i32()?.to_string(), managed::Value::Floats(flat))?;
            Ok(None)
        });
    }
    for name in ["SetTexture", "SetBuffer"] {
        on(vm, e, CS, &[name], 3, false, |e, _, a| {
            let target = e.world()?.try_id(&a[3]).map_or(0, i64::from);
            param(e, &a[0], format!("{}.{}", a[1].as_i32()?, a[2].as_i32()?), managed::Value::Int(target))?;
            Ok(None)
        });
    }
    // 2019.4 SetTexture(kernel, name, texture, mip) / SetRenderTexture(…,
    // mip, element): the bound texture (the mip/sub-element are not used
    // as kernels do not execute).
    on(vm, e, CS, &["SetTexture"], 4, false, |e, _, a| {
        let target = e.world()?.try_id(&a[3]).map_or(0, i64::from);
        param(e, &a[0], format!("{}.{}", a[1].as_i32()?, a[2].as_i32()?), managed::Value::Int(target))?;
        Ok(None)
    });
    on(vm, e, CS, &["SetRenderTexture"], 5, false, |e, _, a| {
        let target = e.world()?.try_id(&a[3]).map_or(0, i64::from);
        param(e, &a[0], format!("{}.{}", a[1].as_i32()?, a[2].as_i32()?), managed::Value::Int(target))?;
        Ok(None)
    });
    on(vm, e, CS, &["SetTextureFromGlobal"], 3, false, |e, _, a| {
        param(e, &a[0], format!("{}.{}", a[1].as_i32()?, a[2].as_i32()?), managed::Value::Int(-i64::from(a[3].as_i32()?)))?;
        Ok(None)
    });
    fn dispatch(e: &Engine, this: &Value, kernel: i32) -> R<Option<Value>> {
        static REPORTED: std::sync::OnceLock<Mutex<BTreeSet<i32>>> = std::sync::OnceLock::new();
        let id = e.world()?.id(this)?;
        if REPORTED.get_or_init(Default::default).lock().map_err(|_| host("compute report lock"))?.insert(id) {
            let name = kernels(e, id)?.get(kernel.max(0) as usize).cloned().unwrap_or_default();
            let shader = e.world()?.obj(id)?.name.clone();
            e.warn(format!("ComputeShader {shader} kernel {name}: compute programs are not executed by this player"));
        }
        Ok(None)
    }
    on(vm, e, CS, &["Dispatch"], 4, false, |e, _, a| dispatch(e, &a[0], a[1].as_i32()?));
    on(vm, e, CS, &["Internal_DispatchIndirect"], 3, false, |e, _, a| dispatch(e, &a[0], a[1].as_i32()?));
}
