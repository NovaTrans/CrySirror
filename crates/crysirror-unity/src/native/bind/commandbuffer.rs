// SPDX-License-Identifier: MPL-2.0
//! `CommandBuffer`: a native command list. Every body-less member records
//! its name and arguments (object arguments rooted); members that return a
//! value give Unity's result for a recorded command (true for validation,
//! a fence handle, 0 bytes). Executing a buffer applies the commands that
//! change engine state: global shader properties, keywords and blits.
//! Draw, compute and readback commands need a GPU pipeline and are skipped
//! on execution.
use super::on;
use crate::native::{Engine, R, Shared, host, math::f32_arg};
use crysirror_dotnet::clr::{Runtime, Value, heap::RootedObject, metadata::TypeSig};
use std::collections::HashMap;

const CB: &str = "UnityEngine.Rendering.CommandBuffer";

pub(crate) struct Command {
    pub name: String,
    pub args: Vec<Value>,
    _roots: Vec<RootedObject>,
}

#[derive(Default)]
pub(crate) struct Buffers {
    lists: HashMap<isize, (String, Vec<Command>)>,
    next: isize,
}

impl Engine {
    fn buffers(&self) -> R<std::sync::MutexGuard<'_, Buffers>> {
        self.command_buffers.try_lock().map_err(|_| host("reentrant command buffer lock"))
    }
}

fn ptr(vm: &mut Runtime, this: &Value) -> R<isize> {
    match vm.get_field(this.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) => Ok(p),
        _ => Err(host("CommandBuffer without native pointer")),
    }
}

fn new_list(e: &Engine) -> R<isize> {
    let mut b = e.buffers()?;
    b.next += 1;
    let p = 0x6000_0000 + b.next;
    b.lists.insert(p, (String::new(), Vec::new()));
    Ok(p)
}

fn record(e: &Engine, vm: &mut Runtime, buffer: &Value, name: &str, args: &[Value]) -> R<()> {
    let p = ptr(vm, buffer)?;
    let mut roots = Vec::new();
    let mut values = Vec::with_capacity(args.len());
    for a in args {
        let v = crate::native::math::deref(vm, a)?;
        if let Value::Object(o) = &v {
            roots.push(vm.root(*o)?);
        }
        values.push(v);
    }
    if let Some((_, list)) = e.buffers()?.lists.get_mut(&p) {
        list.push(Command { name: name.to_owned(), args: values, _roots: roots });
    }
    Ok(())
}

/// Texture instance id named by a RenderTargetIdentifier argument.
fn target_texture(vm: &mut Runtime, v: &Value) -> R<Option<i32>> {
    let Value::Struct(s) = v else { return Ok(None) };
    for (f, value) in s.fields.iter() {
        if vm.assembly(f.assembly)?.field(f.token)?.name == "m_InstanceID" {
            return Ok(Some(value.as_i32()?).filter(|&id| id != 0));
        }
    }
    Ok(None)
}

/// Apply the state-changing commands of a buffer.
pub(crate) fn execute(e: &Engine, vm: &mut Runtime, buffer: &Value) -> R<()> {
    let p = ptr(vm, buffer)?;
    let commands: Vec<(String, Vec<Value>)> = match e.buffers()?.lists.get(&p) {
        Some((_, list)) => list.iter().map(|c| (c.name.clone(), c.args.clone())).collect(),
        None => return Ok(()),
    };
    for (name, args) in commands {
        let prop = |e: &Engine, v: &Value| -> R<String> { Ok(e.gfx()?.property_name(v.as_i32()?)) };
        match name.as_str() {
            "SetGlobalFloat" | "SetGlobalInt" if args.len() == 2 => {
                let key = prop(e, &args[0])?;
                let v = match &args[1] {
                    Value::I32(i) => *i as f32,
                    other => f32_arg(other)?,
                };
                e.gfx()?.global_floats.insert(key, v);
            }
            "SetGlobalVector_Injected" | "SetGlobalColor_Injected" | "INTERNAL_CALL_SetGlobalVector" | "INTERNAL_CALL_SetGlobalColor" => {
                let (k, v) = if name.starts_with("INTERNAL") { (&args[1], &args[2]) } else { (&args[0], &args[1]) };
                let key = prop(e, k)?;
                let value = if name.contains("Color") { glam::Vec4::from_array(e.layouts.color(vm, v)?) } else { e.layouts.vec4(vm, v)? };
                e.gfx()?.global_vectors.insert(key, value);
            }
            "SetGlobalTexture_Impl" => {
                let key = prop(e, &args[0])?;
                if let Some(t) = target_texture(vm, &args[1])? {
                    e.gfx()?.global_textures.insert(key, t);
                }
            }
            "EnableShaderKeyword" | "DisableShaderKeyword" => {
                let k = crate::native::text(vm, &args[0])?;
                let mut g = e.gfx()?;
                g.global_keywords.retain(|x| x != &k);
                if name.starts_with("Enable") {
                    g.global_keywords.push(k);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, CB, &["InitBuffer"], 0, true, |e, _, _| Ok(Some(Value::NativeInt(new_list(e)?))));
    on(vm, e, CB, &["InitBuffer"], 1, true, |e, vm, a| {
        let p = new_list(e)?;
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(p))?;
        Ok(None)
    });
    on(vm, e, CB, &["ReleaseBuffer"], 0, false, |e, vm, a| {
        if let Ok(p) = ptr(vm, &a[0]) {
            e.buffers()?.lists.remove(&p);
        }
        Ok(None)
    });
    on(vm, e, CB, &["Clear"], 0, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        if let Some((_, list)) = e.buffers()?.lists.get_mut(&p) {
            list.clear();
        }
        Ok(None)
    });
    on(vm, e, CB, &["get_name"], 0, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let n = e.buffers()?.lists.get(&p).map(|(n, _)| n.clone()).unwrap_or_default();
        e.string(vm, &n)
    });
    on(vm, e, CB, &["set_name"], 1, false, |e, vm, a| {
        let p = ptr(vm, &a[0])?;
        let n = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
        if let Some((name, _)) = e.buffers()?.lists.get_mut(&p) {
            *name = n;
        }
        Ok(None)
    });
    on(vm, e, CB, &["get_sizeInBytes"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, "UnityEngine.Graphics", &["ExecuteCommandBuffer"], 1, true, |e, vm, a| {
        execute(e, vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Graphics", &["ExecuteCommandBufferAsync"], 2, true, |e, vm, a| {
        execute(e, vm, &a[0])?;
        Ok(None)
    });
    // Every other member records itself.
    let Ok(ty) = e.managed_type(vm, CB) else { return };
    let mut members = Vec::new();
    {
        let Ok(asm) = vm.assembly(ty.assembly) else { return };
        let Ok(def) = asm.type_def(ty.token) else { return };
        for &t in &def.methods {
            let Ok(m) = asm.method(t) else { continue };
            if m.body.is_some() || m.flags & 0x0400 != 0 {
                continue;
            }
            members.push((m.name.clone(), m.signature.params.len(), !m.signature.has_this, m.signature.return_type.clone()));
        }
    }
    let asm_id = ty.assembly;
    for (name, arity, is_static, ret) in members {
        if vm.has_named_binding(CB, &name, arity, is_static) {
            continue;
        }
        let label: &'static str = Box::leak(name.into_boxed_str());
        on(vm, e, CB, &[label], arity, is_static, move |e, vm, a| {
            // INTERNAL_CALL forms pass the buffer first.
            if !a.is_empty() {
                record(e, vm, &a[0], label, &a[1..])?;
            }
            Ok(match &ret {
                TypeSig::Void => None,
                TypeSig::Bool => Some(Value::I32(1)),
                TypeSig::I => Some(Value::NativeInt(1)),
                TypeSig::I4 | TypeSig::U4 => Some(Value::I32(0)),
                _ => {
                    let t = vm.signature_type(asm_id, &ret, &[], &[])?;
                    Some(vm.default_value(&t)?)
                }
            })
        });
    }
}
