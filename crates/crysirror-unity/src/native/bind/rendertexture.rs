// SPDX-License-Identifier: MPL-2.0
//! RenderTexture objects: descriptor state as serialized-style `m_*`
//! fields (plain accessors are served by the state binder), creation,
//! the temporary pool, color/depth buffer handles and `active`. A render
//! texture owns transparent pixels until a camera renders into it.
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{
    Engine, R, Shared,
    gfx::Pixels,
    host,
    math::put,
};
use crysirror_dotnet::clr::{Runtime, Value, value::StructValue};

pub(crate) const CLASS_RENDER_TEXTURE: i32 = 84;
pub(crate) const CLASS_CUSTOM_RENDER_TEXTURE: i32 = 86;

/// RenderTexture and its CustomRenderTexture subclass.
pub(crate) fn is_render_texture(class: i32) -> bool {
    matches!(class, CLASS_RENDER_TEXTURE | CLASS_CUSTOM_RENDER_TEXTURE)
}
const RT: &str = "UnityEngine.RenderTexture";

pub(crate) struct Temporary {
    descriptor: Vec<(&'static str, i64)>,
    released: Option<i32>,
}

/// Gameplay may acquire several targets with identical descriptors at once.
/// Only a returned lease can be reused. Drop cold wrappers and their storage
/// after a few frames, or sooner when inactive buffers fill the cache.
pub(crate) fn prune(e: &Engine, vm: &mut Runtime) -> R<()> {
    const IDLE_BYTES: usize = (crysirror_core::limits::LARGE_ASSET_BYTES / 8) as usize;
    let frame = e.clock()?.frame;
    let mut gfx = e.gfx()?;
    let mut idle: Vec<_> = gfx.temporary_textures.iter().filter_map(|(&id, t)| {
        t.released.map(|released| (released, id, gfx.textures.get(&id).map_or(0, |p| p.rgba.len())))
    }).collect();
    idle.sort_unstable_by_key(|&(released,id,_)| (std::cmp::Reverse(released),id));
    let mut bytes = 0usize;
    let mut removed = Vec::new();
    for (index, (released, id, len)) in idle.into_iter().enumerate() {
        if index >= 8 || bytes.saturating_add(len) > IDLE_BYTES.min(16 << 20) || frame.saturating_sub(released) >= 3 {
            gfx.forget_texture(id);
            removed.push(id);
        } else {
            bytes += len;
        }
    }
    drop(gfx);
    if !removed.is_empty() {
        let mut world = e.world()?;
        for &id in &removed {
            world.forget(vm, id)?;
        }
        world.order.retain(|id| !removed.contains(id));
    }
    Ok(())
}

/// Descriptor member → stored field.
fn field_for(member: &str) -> Option<&'static str> {
    let m = member.trim_start_matches('<').split('>').next().unwrap_or(member).trim_start_matches('_');
    Some(match m {
        "width" => "m_Width",
        "height" => "m_Height",
        "msaaSamples" => "m_AntiAliasing",
        "volumeDepth" => "m_VolumeDepth",
        "mipCount" => "m_MipCount",
        "bindMS" => "m_BindTextureMS",
        "colorFormat" => "m_Format",
        "graphicsFormat" => "m_GraphicsFormat",
        "stencilFormat" => "m_StencilFormat",
        "depthBufferBits" => "m_Depth",
        "dimension" => "m_Dimension",
        "shadowSamplingMode" => "m_ShadowSamplingMode",
        "vrUsage" => "m_VrUsage",
        "flags" => "m_Flags",
        "memoryless" => "m_MemorylessMode",
        _ => return None,
    })
}

pub(crate) fn defaults(width: i32, height: i32) -> Fields {
    let mut f = Fields::default();
    for (k, v) in [
        ("m_Width", width),
        ("m_Height", height),
        ("m_AntiAliasing", 1),
        ("m_VolumeDepth", 1),
        ("m_MipCount", -1),
        ("m_Depth", 24),
        ("m_Dimension", 2),
        ("m_Format", 0),
        ("m_Flags", 0),
    ] {
        f.0.push((k.into(), managed::Value::Int(i64::from(v))));
    }
    f
}

pub(crate) fn ensure_pixels(e: &Engine, id: i32) -> R<()> {
    let (w, h) = {
        let (f, _) = props::component_fields(e, id)?;
        (f.int("m_Width").unwrap_or(1).clamp(1, 8192) as u32, f.int("m_Height").unwrap_or(1).clamp(1, 8192) as u32)
    };
    let mut g = e.gfx()?;
    if g.textures.get(&id).is_some_and(|p| p.width == w && p.height == h) {
        return Ok(());
    }
    let len = (w * h * 4) as usize;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(len).map_err(|err| host(format!("RenderTexture {w}x{h}: {err}")))?;
    rgba.resize(len, 0);
    let revision = g.revision();
    g.textures.insert(id, Pixels { width: w, height: h, rgba: rgba.into(), revision });
    Ok(())
}

/// A newly constructed or released target allocates its color storage on its
/// first binding. Publish the binding only after allocation succeeds.
pub(super) fn bind_target(e: &Engine, target: Option<i32>) -> R<()> {
    if let Some(id) = target && !e.gfx()?.textures.contains_key(&id) {
        ensure_pixels(e, id)?;
    }
    e.gfx()?.active_render_texture = target;
    Ok(())
}

/// Unity renders into the *whole* target texture; Camera.rect and pixelRect
/// only select the viewport for back-buffer rendering.
pub(crate) fn clear_color(e: &Engine, id: i32, color: [f32; 4]) -> R<()> {
    ensure_pixels(e, id)?;
    let rgba = color.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let mut g = e.gfx()?;
    let revision = g.revision();
    let target = g.textures.get_mut(&id).ok_or_else(|| host("missing render texture pixels"))?;
    for texel in std::sync::Arc::make_mut(&mut target.rgba).chunks_exact_mut(4) {
        texel.copy_from_slice(&rgba);
    }
    target.revision = revision;
    Ok(())
}

fn register(e: &Engine, vm: &mut Runtime, this: &Value) -> R<i32> {
    if let Some(id) = e.world()?.try_id(this) {
        return Ok(id);
    }
    super::material::new_asset(e, vm, this.as_object()?, CLASS_RENDER_TEXTURE, "", defaults(256, 256))
}

fn read_descriptor(e: &Engine, vm: &mut Runtime, desc: &Value) -> R<Vec<(&'static str, i64)>> {
    let v = crate::native::math::deref(vm, desc)?;
    let Value::Struct(s) = v else { return Err(host("RenderTextureDescriptor")) };
    let mut out = Vec::new();
    for (f, value) in s.fields.into_iter() {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        if let Some(target) = field_for(&name) {
            let n = match value {
                Value::I32(i) => i64::from(i),
                Value::I64(i) => i,
                _ => continue,
            };
            out.push((target, n));
        }
    }
    // CLR struct fields are keyed by metadata handles, with no iteration
    // order. Equal descriptors must compare equal across separate calls.
    out.sort_unstable_by_key(|(member, _)| *member);
    let _ = e;
    Ok(out)
}

fn write_descriptor(e: &Engine, vm: &mut Runtime, id: i32, out: &Value) -> R<()> {
    let ty = e.managed_type(vm, "UnityEngine.RenderTextureDescriptor")?;
    let mut s = match vm.default_value(&ty)? {
        Value::Struct(s) => *s,
        _ => StructValue::new(ty.clone()),
    };
    let (fields, _) = props::component_fields(e, id)?;
    for f in vm.instance_fields(&ty)? {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        if let Some(src) = field_for(&name)
            && let Some(v) = fields.int(src)
        {
            s.fields.insert(f, Value::I32(v as i32));
        }
    }
    put(vm, out, Value::Struct(Box::new(s)))
}

fn apply(e: &Engine, id: i32, values: &[(&'static str, i64)]) -> R<()> {
    props::update_fields(e, id, |f| {
        for (k, v) in values {
            props::set_field(f, k, managed::Value::Int(*v));
        }
    })
}

fn buffer(e: &Engine, vm: &mut Runtime, id: i32, depth: bool, out: &Value) -> R<()> {
    let ty = e.managed_type(vm, "UnityEngine.RenderBuffer")?;
    let mut s = match vm.default_value(&ty)? {
        Value::Struct(s) => *s,
        _ => StructValue::new(ty.clone()),
    };
    for f in vm.instance_fields(&ty)? {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        match name.as_str() {
            "m_RenderTextureInstanceID" => {
                s.fields.insert(f, Value::I32(id));
            }
            "m_BufferPtr" => {
                s.fields.insert(f, Value::NativeInt((id as isize) << 1 | isize::from(depth)));
            }
            _ => {}
        }
    }
    put(vm, out, Value::Struct(Box::new(s)))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, RT, &["Internal_Create", "Internal_CreateRenderTexture"], 1, true, |e, vm, a| {
        register(e, vm, &a[0])?;
        Ok(None)
    });
    for (names, arity, is_static) in [
        (&["Create"][..], 0usize, false),
        (&["INTERNAL_CALL_Create"], 1, true),
    ] {
        on(vm, e, RT, names, arity, is_static, |e, vm, a| {
            let id = register(e, vm, &a[0])?;
            ensure_pixels(e, id)?;
            Ok(Some(Value::I32(1)))
        });
    }
    for (names, arity, is_static) in [(&["IsCreated"][..], 0usize, false), (&["INTERNAL_CALL_IsCreated"], 1, true)] {
        on(vm, e, RT, names, arity, is_static, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(i32::from(e.gfx()?.textures.contains_key(&id)))))
        });
    }
    for (names, arity, is_static) in [(&["Release"][..], 0usize, false), (&["INTERNAL_CALL_Release"], 1, true)] {
        on(vm, e, RT, names, arity, is_static, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let mut g = e.gfx()?;
            g.textures.remove(&id);
            g.offscreen_depth.remove(&id);
            g.mip_chains.remove(&id);
            if g.offscreen_mips.as_ref().is_some_and(|(texture, _)| *texture == id) {
                g.offscreen_mips = None;
            }
            if let Some((_, path)) = g.uploads.remove(&id) {
                g.retired_uploads.insert(path);
            }
            Ok(None)
        });
    }
    for (names, arity, is_static) in [
        (&["DiscardContents"][..], 2usize, false),
        (&["INTERNAL_CALL_DiscardContents"], 1, true),
        (&["GenerateMips", "MarkRestoreExpected", "ResolveAA"], 0, false),
        (&["INTERNAL_CALL_GenerateMips", "INTERNAL_CALL_MarkRestoreExpected"], 1, true),
        (&["ResolveAATo", "SetSRGBReadWrite", "SetGlobalShaderProperty"], 1, false),
        (&["Internal_ResolveAntiAliasedSurface"], 1, false),
        (&["Internal_SetSRGBReadWrite"], 2, true),
        (&["ConvertToEquirect"], 2, false),
    ] {
        on(vm, e, RT, names, arity, is_static, |_, _, _| Ok(None));
    }
    for (names, arity, is_static) in [(&["GetDescriptor_Injected"][..], 1usize, false), (&["INTERNAL_CALL_GetDescriptor"], 2, true)] {
        on(vm, e, RT, names, arity, is_static, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            write_descriptor(e, vm, id, &a[1])?;
            Ok(None)
        });
    }
    for (names, arity, is_static) in [(&["SetRenderTextureDescriptor_Injected"][..], 1usize, false), (&["INTERNAL_CALL_SetRenderTextureDescriptor"], 2, true)] {
        on(vm, e, RT, names, arity, is_static, |e, vm, a| {
            let id = register(e, vm, &a[0])?;
            let values = read_descriptor(e, vm, &a[1])?;
            apply(e, id, &values)?;
            Ok(None)
        });
    }
    for (names, arity) in [(&["GetTemporary_Internal_Injected"][..], 1usize), (&["INTERNAL_CALL_GetTemporary_Internal"], 1)] {
        on(vm, e, RT, names, arity, true, |e, vm, a| {
            let values = read_descriptor(e, vm, &a[0])?;
            let reusable = e.gfx()?.temporary_textures.iter().filter_map(|(&id,t)| {
                (t.descriptor == values && t.released.is_some()).then_some(id)
            }).min();
            if let Some(id) = reusable {
                apply(e, id, &values)?;
                ensure_pixels(e, id)?;
                if let Some(t) = e.gfx()?.temporary_textures.get_mut(&id) {
                    t.released = None;
                }
                return Ok(Some(e.world()?.wrapper(id)?));
            }
            let ty = e.managed_type(vm, RT)?;
            let obj = vm.new_object(&ty)?;
            let id = register(e, vm, &Value::Object(obj))?;
            apply(e, id, &values)?;
            ensure_pixels(e, id)?;
            e.gfx()?.temporary_textures.insert(id, Temporary { descriptor: values, released: None });
            e.world()?.obj_mut(id)?.name = "TempBuffer".into();
            Ok(Some(Value::Object(obj)))
        });
    }
    on(vm, e, RT, &["ReleaseTemporary"], 1, true, |e, vm, a| {
        let Some(id) = e.world()?.try_id(&a[0]) else { return Ok(None) };
        let frame = e.clock()?.frame;
        if let Some(t) = e.gfx()?.temporary_textures.get_mut(&id) {
            t.released.get_or_insert(frame);
        }
        prune(e, vm)?;
        Ok(None)
    });
    for (names, depth, arity, is_static) in [
        (&["GetColorBuffer_Injected"][..], false, 1usize, false),
        (&["GetDepthBuffer_Injected"], true, 1, false),
        (&["GetColorBuffer"], false, 1, false),
        (&["GetDepthBuffer"], true, 1, false),
    ] {
        on(vm, e, RT, names, arity, is_static, move |e, vm, a| {
            let id = register(e, vm, &a[0])?;
            buffer(e, vm, id, depth, &a[1])?;
            Ok(None)
        });
    }
    for (name, field) in [("Internal_GetWidth", "m_Width"), ("Internal_GetHeight", "m_Height"), ("Internal_GetDimension", "m_Dimension"), ("Internal_GetVRUsage", "m_VrUsage")] {
        on(vm, e, RT, &[name], 1, true, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(props::get_num(e, id, field, 0.0)? as i32)))
        });
    }
    for (name, field) in [("Internal_SetWidth", "m_Width"), ("Internal_SetHeight", "m_Height"), ("Internal_SetDimension", "m_Dimension"), ("Internal_SetVRUsage", "m_VrUsage")] {
        on(vm, e, RT, &[name], 2, true, move |e, vm, a| {
            let id = register(e, vm, &a[0])?;
            let v = a[1].as_i32()?;
            apply(e, id, &[(field, i64::from(v))])?;
            Ok(None)
        });
    }
    on(vm, e, RT, &["GetIsPowerOfTwo", "get_isPowerOfTwo"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (w, h) = (props::get_num(e, id, "m_Width", 1.0)? as u32, props::get_num(e, id, "m_Height", 1.0)? as u32);
        Ok(Some(Value::I32(i32::from(w.is_power_of_two() && h.is_power_of_two()))))
    });
    on(vm, e, RT, &["SupportsStencil"], 1, true, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, RT, &["GetNativeDepthBufferPtr"], 0, false, |_, _, _| Ok(Some(Value::NativeInt(0))));
    on(vm, e, RT, &["INTERNAL_CALL_GetNativeDepthBufferPtr"], 2, true, |_, vm, a| {
        put(vm, &a[1], Value::NativeInt(0))?;
        Ok(None)
    });
    on(vm, e, RT, &["GetActiveVRUsage"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, RT, &["get_active", "GetActive"], 0, true, |e, _, _| {
        let id = e.gfx()?.active_render_texture;
        Ok(Some(e.world()?.wrapper_opt(id)))
    });
    on(vm, e, RT, &["set_active", "SetActive"], 1, true, |e, _, a| {
        let id = e.world()?.try_id(&a[0]);
        bind_target(e, id)?;
        Ok(None)
    });
    const TX: &str = "UnityEngine.Texture";
    on(vm, e, TX, &["INTERNAL_CALL_GetNativeTexturePtr"], 2, true, |_, vm, a| {
        put(vm, &a[1], Value::NativeInt(0))?;
        Ok(None)
    });
    on(vm, e, TX, &["Internal_GetActiveTextureColorSpace"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, TX, &["SetStreamingTextureMaterialDebugProperties"], 0, true, |_, _, _| Ok(None));
}
