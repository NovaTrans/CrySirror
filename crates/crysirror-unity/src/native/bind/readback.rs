// SPDX-License-Identifier: MPL-2.0
//! `AsyncGPUReadback` of textures.
//!
//! A request copies the texture's current pixels (base level, Unity's
//! bottom-up row order) in the requested region and destination format,
//! and completes at the start of the next frame, when its completion
//! callback runs; `WaitForCompletion` and `WaitAllRequests` complete
//! immediately. Data stays readable through the frame after completion.
//! Textures keep only their base level on the CPU here, so requests for
//! other mip levels, for formats without an uncompressed encoding, or for
//! textures without pixels report `hasError`. Compute buffer readbacks fail
//! visibly: compute buffers are not executed on a GPU in this player.
use super::{material, on};
use crate::native::bind::extras::{get_field, put_fields};
use crate::native::math::boolean;
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::heap::RootedObject;
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

struct Request {
    /// Per layer (depth slice) bytes; empty with `error`.
    layers: Vec<Vec<u8>>,
    width: i32,
    height: i32,
    depth: i32,
    error: bool,
    done: bool,
    /// Frame on which the request completed.
    completed: Option<i32>,
    callback: Option<Arc<RootedObject>>,
    /// Native copies handed to managed code (released with the request).
    native: BTreeMap<i32, usize>,
}

#[derive(Default)]
struct Requests {
    live: BTreeMap<isize, Request>,
    next: isize,
}

fn requests() -> R<std::sync::MutexGuard<'static, Requests>> {
    static Q: std::sync::OnceLock<std::sync::Mutex<Requests>> = std::sync::OnceLock::new();
    Q.get_or_init(Default::default).lock().map_err(|_| host("readback lock"))
}

fn handle(vm: &Runtime, v: &Value) -> R<isize> {
    get_field(vm, v, "m_Ptr")?.as_native_int()
}

fn put_request(vm: &mut Runtime, out: &Value, h: isize) -> R<()> {
    put_fields(vm, out, &[("m_Ptr", Value::NativeInt(h)), ("m_Version", Value::I32(1))])
}

/// The texture's format as a TextureFormat id (GraphicsFormat mapped).
fn source_format(e: &Engine, id: i32) -> R<i32> {
    let (f, _) = material::asset_fields(e, id)?;
    if let Some(t) = f.int("m_TextureFormat") {
        return Ok(t as i32);
    }
    match f.int("m_GraphicsFormat").or_else(|| f.int("m_ColorFormat")) {
        Some(g) => super::graphics_format::texture_id(g as i32),
        None => Ok(4),
    }
}

/// Bytes of the region in `format`, bottom-up rows; None on error.
fn capture(e: &Engine, id: i32, mip: i32, region: Option<[i32; 6]>, format: Option<i32>) -> R<Option<(Vec<Vec<u8>>, [i32; 3])>> {
    if mip != 0 {
        return Ok(None);
    }
    let Some(p) = material::pixels(e, id)? else { return Ok(None) };
    let edits = e.gfx()?.texture_edits.get(&id).cloned();
    let p = edits.unwrap_or(p);
    let (w, h) = (p.width as i32, p.height as i32);
    let [x, rw, y, rh, z, depth] = region.unwrap_or([0, w, 0, h, 0, 1]);
    if x < 0 || y < 0 || rw <= 0 || rh <= 0 || x + rw > w || y + rh > h || z != 0 || depth != 1 {
        return Ok(None);
    }
    let bottom_up = super::material::textures::flip_rows(&p.rgba, p.width, p.height);
    let mut block = Vec::with_capacity((rw * rh * 4) as usize);
    for row in y..y + rh {
        let start = ((row * w + x) * 4) as usize;
        block.extend_from_slice(&bottom_up[start..start + (rw * 4) as usize]);
    }
    let format = match format {
        Some(f) => f,
        None => source_format(e, id)?,
    };
    match super::material::textures::encode_texels(&block, format) {
        Ok(bytes) => Ok(Some((vec![bytes], [rw, rh, depth]))),
        Err(_) => Ok(None),
    }
}

fn submit(vm: &mut Runtime, out: &Value, captured: Option<(Vec<Vec<u8>>, [i32; 3])>) -> R<Option<Value>> {
    let h = {
        let mut q = requests()?;
        q.next += 1;
        let h = q.next;
        let (layers, [width, height, depth], error) = match captured {
            Some((l, d)) => (l, d, false),
            None => (Vec::new(), [0, 0, 0], true),
        };
        q.live.insert(h, Request { layers, width, height, depth, error, done: false, completed: None, callback: None, native: BTreeMap::new() });
        h
    };
    put_request(vm, out, h)?;
    Ok(None)
}

/// Complete pending requests (callbacks run in submission order) and
/// release requests completed before the previous frame.
fn complete(e: &Engine, vm: &mut Runtime, only: Option<isize>) -> R<()> {
    let frame = e.clock()?.frame;
    let callbacks: Vec<(isize, Value)> = {
        let mut q = requests()?;
        let mut out = Vec::new();
        for (&h, r) in q.live.iter_mut() {
            if r.done || only.is_some_and(|o| o != h) {
                continue;
            }
            r.done = true;
            r.completed = Some(frame);
            if let Some(cb) = &r.callback {
                out.push((h, Value::Object(cb.object())));
            }
        }
        out
    };
    for (h, cb) in callbacks {
        let ty = e.managed_type(vm, "UnityEngine.Rendering.AsyncGPUReadbackRequest")?;
        let Value::Struct(mut req) = vm.default_value(&ty)? else { return Err(host("AsyncGPUReadbackRequest layout")) };
        let fields: Vec<_> = req.fields.iter().map(|(f, _)| f.clone()).collect();
        for f in fields {
            match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "m_Ptr" => { req.fields.insert(f, Value::NativeInt(h)); }
                "m_Version" => { req.fields.insert(f, Value::I32(1)); }
                _ => {}
            }
        }
        let cb_ty = vm.runtime_type(&cb)?;
        let invoke = {
            let asm = vm.assembly(cb_ty.assembly)?;
            asm.type_def(cb_ty.token)?.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m| m.name == "Invoke"))
        };
        let Some(invoke) = invoke else { return Err(host("AsyncGPUReadback callback without Invoke")) };
        let invoke = crysirror_dotnet::clr::MethodHandle::new(cb_ty.assembly, invoke);
        crate::native::lifecycle::guarded(e, vm, "AsyncGPUReadback callback", |vm| vm.invoke(invoke, &[cb.clone(), Value::Struct(req)]))?;
    }
    Ok(())
}

/// Frame start: complete last frame's requests; free expired data.
pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    if requests()?.live.is_empty() {
        return Ok(());
    }
    let frame = e.clock()?.frame;
    let expired: Vec<(isize, Vec<usize>)> = {
        let q = requests()?;
        q.live.iter().filter(|(_, r)| r.completed.is_some_and(|c| c + 1 < frame)).map(|(&h, r)| (h, r.native.values().copied().collect())).collect()
    };
    for (h, addresses) in expired {
        for a in addresses {
            vm.release_domain_storage(a)?;
        }
        requests()?.live.remove(&h);
    }
    complete(e, vm, None)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const A: &str = "UnityEngine.Rendering.AsyncGPUReadback";
    const Q: &str = "UnityEngine.Rendering.AsyncGPUReadbackRequest";
    on(vm, e, A, &["Request_Internal_Texture_1_Injected"], 3, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let c = capture(e, id, a[1].as_i32()?, None, None)?;
        submit(vm, &a[2], c)
    });
    // Destination TextureFormat (2019.4: GraphicsFormat in some overloads).
    on(vm, e, A, &["Request_Internal_Texture_2_Injected"], 4, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let f = a[2].as_i32()?;
        let c = capture(e, id, a[1].as_i32()?, None, Some(f))?;
        submit(vm, &a[3], c)
    });
    on(vm, e, A, &["Request_Internal_Texture_3_Injected"], 9, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let r = [a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, a[5].as_i32()?, a[6].as_i32()?, a[7].as_i32()?];
        let c = capture(e, id, a[1].as_i32()?, Some(r), None)?;
        submit(vm, &a[8], c)
    });
    on(vm, e, A, &["Request_Internal_Texture_4_Injected"], 10, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let r = [a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?, a[5].as_i32()?, a[6].as_i32()?, a[7].as_i32()?];
        let c = capture(e, id, a[1].as_i32()?, Some(r), Some(a[8].as_i32()?))?;
        submit(vm, &a[9], c)
    });
    for (name, arity) in [
        ("Request_Internal_ComputeBuffer_1_Injected", 2usize), ("Request_Internal_ComputeBuffer_2_Injected", 4),
        ("Request_Internal_ComputeBuffer_3_Injected", 3), ("Request_Internal_ComputeBuffer_4_Injected", 5),
        ("Request_Internal_Texture_5_Injected", 4), ("Request_Internal_Texture_6_Injected", 5), ("Request_Internal_Texture_7_Injected", 11),
    ] {
        on(vm, e, A, &[name], arity, true, move |_, _, _| {
            Err(host(format!("AsyncGPUReadback.{name}: compute buffer and NativeArray-destination readbacks are not implemented")))
        });
    }
    on(vm, e, A, &["WaitAllRequests"], 0, true, |e, vm, _| { complete(e, vm, None)?; Ok(None) });

    on(vm, e, Q, &["IsDone_Injected"], 1, true, |_, vm, a| { let h = handle(vm, &a[0])?; Ok(boolean(requests()?.live.get(&h).is_none_or(|r| r.done))) });
    on(vm, e, Q, &["HasError_Injected"], 1, true, |_, vm, a| { let h = handle(vm, &a[0])?; Ok(boolean(requests()?.live.get(&h).is_none_or(|r| r.error))) });
    on(vm, e, Q, &["Update_Injected"], 1, true, |_, _, _| Ok(None));
    on(vm, e, Q, &["WaitForCompletion_Injected"], 1, true, |e, vm, a| { let h = handle(vm, &a[0])?; complete(e, vm, Some(h))?; Ok(None) });
    for (name, field) in [("GetWidth_Injected", 0usize), ("GetHeight_Injected", 1), ("GetDepth_Injected", 2), ("GetLayerCount_Injected", 3), ("GetLayerDataSize_Injected", 4)] {
        on(vm, e, Q, &[name], 1, true, move |_, vm, a| {
            let h = handle(vm, &a[0])?;
            let q = requests()?;
            let Some(r) = q.live.get(&h) else { return Ok(Some(Value::I32(0))) };
            Ok(Some(Value::I32(match field {
                0 => r.width,
                1 => r.height,
                2 => r.depth,
                3 => r.layers.len() as i32,
                _ => r.layers.first().map_or(0, |l| l.len() as i32),
            })))
        });
    }
    on(vm, e, Q, &["SetScriptingCallback_Injected"], 2, true, |_, vm, a| {
        let h = handle(vm, &a[0])?;
        let cb = match &a[1] { Value::Object(o) => Some(Arc::new(vm.root(*o)?)), _ => None };
        if let Some(r) = requests()?.live.get_mut(&h) {
            r.callback = cb;
        }
        Ok(None)
    });
    on(vm, e, Q, &["GetDataRaw_Injected"], 2, true, |_, vm, a| {
        let h = handle(vm, &a[0])?;
        let layer = a[1].as_i32()?;
        let (existing, bytes) = {
            let q = requests()?;
            let r = q.live.get(&h).ok_or_else(|| host("AsyncGPUReadbackRequest is no longer valid"))?;
            if !r.done || r.error {
                return Err(host("AsyncGPUReadbackRequest data is not available"));
            }
            let bytes = r.layers.get(usize::try_from(layer).unwrap_or(usize::MAX)).cloned().ok_or_else(|| host("AsyncGPUReadbackRequest layer out of range"))?;
            (r.native.get(&layer).copied(), bytes)
        };
        let address = match existing {
            Some(a) => a,
            None => {
                let a = vm.allocate_domain_storage(bytes.len().max(1), 16)?;
                vm.write_native(a, &bytes)?;
                if let Some(r) = requests()?.live.get_mut(&h) {
                    r.native.insert(layer, a);
                }
                a
            }
        };
        Ok(Some(Value::NativeInt(address as isize)))
    });
}
