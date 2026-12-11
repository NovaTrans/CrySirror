// SPDX-License-Identifier: MPL-2.0
//! Smaller UnityEngine internal calls of the Mono players: XR, on-screen
//! keyboard, legacy GUIText/GUITexture, Gizmos state, capture timing,
//! spherical harmonics, property names and unsafe type queries.
//!
//! The standalone desktop player has no XR device and no touch keyboard;
//! these report Unity's "not present" values. Gizmos draw only in the editor
//! Scene view, so a player keeps their colour and matrix state and draws
//! nothing, as the shipped player does.
use super::{on, props};
use crate::managed;
use crate::native::{Engine, R, Shared, host, math::{bool_arg, boolean, f32_arg, put}, text};
use crysirror_dotnet::clr::value::{FieldHandle, ManagedByRef};
use crysirror_dotnet::clr::{Error, Runtime, Value};
use std::collections::HashMap;
use std::sync::Mutex;

/// Write named fields of the struct an out/ref argument designates.
pub(crate) fn put_fields(vm: &mut Runtime, out: &Value, values: &[(&str, Value)]) -> R<()> {
    let Value::ByRef(r) = out else { return Err(host("struct output is not a reference")) };
    let Value::Struct(record) = vm.read_byref(r)? else { return Err(host("output is not a struct")) };
    let ty = record.ty.clone();
    for (name, value) in values {
        let asm = vm.assembly(ty.assembly)?;
        let token = asm
            .type_def(ty.token)?
            .fields
            .iter()
            .copied()
            .find(|&t| asm.field(t).is_ok_and(|f| f.name == *name && f.flags & 0x10 == 0))
            .ok_or_else(|| host(format!("struct has no field {name}")))?;
        let field = FieldHandle::new(ty.assembly, token, ty.clone());
        vm.write_byref(&ManagedByRef::StructField { parent: Box::new(r.clone()), field }, value.clone())?;
    }
    Ok(())
}

/// Read a named field of a struct value (or of a byref to one).
pub(crate) fn get_field(vm: &Runtime, value: &Value, name: &str) -> R<Value> {
    let value = match value {
        Value::ByRef(r) => vm.read_byref(r)?,
        v => v.clone(),
    };
    let Value::Struct(s) = value else { return Err(host(format!("expected struct for {name}"))) };
    for (f, v) in s.fields.iter() {
        if vm.assembly(f.assembly)?.field(f.token)?.name == name {
            return Ok(v.clone());
        }
    }
    Err(host(format!("missing managed field {name}")))
}

#[derive(Default)]
struct Keyboard {
    text: String,
    active: bool,
}

#[derive(Default)]
struct State {
    keyboards: HashMap<isize, Keyboard>,
    next_keyboard: isize,
    gizmo_color: Option<Vec<f32>>,
    gizmo_matrix: Option<Vec<f32>>,
    property_names: HashMap<String, i32>,
}

fn state() -> R<std::sync::MutexGuard<'static, State>> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(Default::default).lock().map_err(|_| host("player extras lock"))
}

/// Ambient SH from the RenderSettings ambient colours (flat or trilight;
/// a skybox ambient uses the sky colour), in Unity's premultiplied
/// SphericalHarmonicsL2 coefficient order (L00, L1-1 = y, L10 = z, L11 = x, ...).
pub(crate) fn ambient_sh(e: &Engine) -> R<[f32; 27]> {
    let (f, _) = super::auto::static_fields(e, "UnityEngine.RenderSettings")?;
    let color = |name: &str, d: [f32; 3]| f.components(name).filter(|c| c.len() >= 3).map_or(d, |c| [c[0], c[1], c[2]]);
    let intensity = f.float("m_AmbientIntensity").unwrap_or(1.0) as f32;
    let sky = color("m_AmbientSkyColor", [0.212, 0.227, 0.259]);
    let equator = color("m_AmbientEquatorColor", [0.114, 0.125, 0.133]);
    let ground = color("m_AmbientGroundColor", [0.047, 0.043, 0.035]);
    let mode = f.int("m_AmbientMode").unwrap_or(0);
    let mut sh = [0f32; 27];
    for c in 0..3 {
        if mode == 1 {
            sh[c * 9] = (sky[c] + 2.0 * equator[c] + ground[c]) * 0.25 * intensity;
            sh[c * 9 + 1] = (sky[c] - ground[c]) * 0.5 * intensity;
        } else {
            sh[c * 9] = sky[c] * intensity;
        }
    }
    Ok(sh)
}

/// The string a PropertyName id was created from.
pub(crate) fn property_name_text(id: i32) -> R<Option<String>> {
    Ok(state()?.property_names.iter().find_map(|(name, &i)| (i == id).then(|| name.clone())))
}

/// Unity's real SH basis (order matching SphericalHarmonicsL2 coefficients).
fn sh_basis(d: [f32; 3]) -> [f32; 9] {
    let [x, y, z] = d;
    [
        0.282_095,
        0.488_603 * y,
        0.488_603 * z,
        0.488_603 * x,
        1.092_548 * x * y,
        1.092_548 * y * z,
        0.315_392 * (3.0 * z * z - 1.0),
        1.092_548 * x * z,
        0.546_274 * (x * x - y * y),
    ]
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    // PhysicMaterial created by script: Unity's defaults.
    on(vm, e, "UnityEngine.PhysicMaterial", &["Internal_CreateDynamicsMaterial"], 2, true, |e, vm, a| {
        let name = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let mut f = managed::Fields::default();
        for (k, v) in [("dynamicFriction", 0.6), ("staticFriction", 0.6), ("bounciness", 0.0)] {
            props::set_field(&mut f, k, managed::Value::Float(v));
        }
        for k in ["frictionCombine", "bounceCombine"] {
            props::set_field(&mut f, k, managed::Value::Int(0));
        }
        super::material::new_asset(e, vm, a[0].as_object()?, 134, &name, f)?;
        Ok(None)
    });
    // Texture coordinate of a MeshCollider hit: the barycentric hit (u, v)
    // weights the face's three vertices as (1 - u - v, u, v).
    // 2018.2+: (collider, uv, point, face, channel, out); 2017.4: (out,
    // collider, uv, point, face, channel).
    on(vm, e, "UnityEngine.RaycastHit", &["CalculateRaycastTexCoord_Injected"], 6, true, |e, vm, a| tex_coord(e, vm, &a[0], &a[1], &a[3], &a[4], &a[5]));
    on(vm, e, "UnityEngine.RaycastHit", &["INTERNAL_CALL_CalculateRaycastTexCoord"], 6, true, |e, vm, a| tex_coord(e, vm, &a[1], &a[2], &a[4], &a[5], &a[0]));
    fn tex_coord(e: &Engine, vm: &mut Runtime, collider: &Value, uv: &Value, face: &Value, channel: &Value, output: &Value) -> R<Option<Value>> {
        let collider = e.world()?.try_id(collider);
        let uv = e.layouts.vec2(vm, uv)?;
        let face = face.as_i32()? as u32 as usize;
        let channel = channel.as_i32()?.clamp(0, 7) as usize;
        let mut out = glam::Vec2::ZERO;
        if let Some(c) = collider
            && let Some(mesh) = props::object_id(e, vm, c, "m_Mesh")?
        {
            let m = super::mesh::mesh(e, mesh)?;
            let indices: Vec<u32> = m.submeshes.iter().filter(|s| s.topology == 0).flat_map(|s| s.indices.iter().map(move |i| i + s.base_vertex)).collect();
            if let Some(tri) = indices.get(face * 3..face * 3 + 3) {
                let set = &m.uv[channel];
                let t = |i: u32| set.get(i as usize).map_or(glam::Vec2::ZERO, |v| v.truncate().truncate());
                out = t(tri[0]) * (1.0 - uv.x - uv.y) + t(tri[1]) * uv.x + t(tri[2]) * uv.y;
            }
        }
        e.layouts.put_vec2(vm, output, out)?;
        Ok(None)
    }
    on(vm, e, "UnityEngine.RenderSettings", &["get_ambientProbe_Injected", "INTERNAL_get_ambientProbe"], 1, true, |e, vm, a| {
        let sh = ambient_sh(e)?;
        let v = e.layouts.make(vm, "UnityEngine.Rendering.SphericalHarmonicsL2", &sh)?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    // LightmapSettings.lightmaps: kept as the serialized m_Lightmaps list.
    on(vm, e, "UnityEngine.LightmapSettings", &["set_lightmaps"], 1, true, |e, vm, a| {
        let items = if a[0].is_null() { Vec::new() } else { vm.array_values(&a[0])? };
        let mut list = Vec::with_capacity(items.len());
        for item in items {
            let mut entry = managed::Fields::default();
            for (src, dst) in [("m_Light", "m_Lightmap"), ("m_Dir", "m_DirLightmap"), ("m_ShadowMask", "m_ShadowMask")] {
                let v = if item.is_null() { Value::Null } else { vm.get_field(item.as_object()?, src).unwrap_or(Value::Null) };
                let id = e.world()?.try_id(&v);
                props::set_field(&mut entry, dst, managed::Value::PPtr(id.map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) })));
            }
            list.push(managed::Value::Struct(entry));
        }
        super::auto::store(e, "UnityEngine.LightmapSettings", None, "m_Lightmaps", managed::Value::Array(list))?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.LightmapSettings", &["get_lightmaps"], 0, true, |e, vm, _| {
        let (f, file) = super::auto::static_fields(e, "UnityEngine.LightmapSettings")?;
        let entries = match f.get("m_Lightmaps") { Some(managed::Value::Array(v)) => v.clone(), _ => Vec::new() };
        let ty = e.managed_type(vm, "UnityEngine.LightmapData")?;
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let managed::Value::Struct(entry) = entry else { continue };
            let obj = vm.new_object(&ty)?;
            for (src, dst) in [("m_Lightmap", "m_Light"), ("m_DirLightmap", "m_Dir"), ("m_ShadowMask", "m_ShadowMask")] {
                let v = match entry.get(src) {
                    Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
                    Some(managed::Value::PPtr(p)) if p.path_id != 0 => match file { Some(file) => crate::native::loader::load_pptr(e, vm, file, *p)?, None => Value::Null },
                    _ => Value::Null,
                };
                let _ = vm.set_field(obj, dst, v);
            }
            out.push(Value::Object(obj));
        }
        Ok(Some(Value::Object(vm.new_array(ty, out)?)))
    });
    // ---- XR: no device in the standalone player ----
    const XRS: &str = "UnityEngine.XR.XRSettings";
    on(vm, e, XRS, &["get_enabled"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, XRS, &["get_eyeTextureResolutionScale"], 0, true, |_, _, _| Ok(Some(Value::F32(1.0))));
    on(vm, e, XRS, &["get_eyeTextureDesc_Injected"], 1, true, |_, _, _| Ok(None));
    const XRT: &str = "UnityEngine.XR.InputTracking";
    on(vm, e, XRT, &["Recenter"], 0, true, |_, _, _| Ok(None));
    on(vm, e, XRT, &["GetLocalPosition_Injected", "INTERNAL_CALL_GetLocalPosition"], 2, true, |e, vm, a| {
        e.layouts.put_vec3(vm, &a[1], glam::Vec3::ZERO)?;
        Ok(None)
    });

    // ---- TouchScreenKeyboard: desktop players report no on-screen keyboard ----
    const TSK: &str = "UnityEngine.TouchScreenKeyboard";
    on(vm, e, TSK, &["TouchScreenKeyboard_InternalConstructorHelper"], 3, true, |_, vm, a| {
        let mut s = state()?;
        s.next_keyboard += 1;
        let id = s.next_keyboard;
        let text = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        s.keyboards.insert(id, Keyboard { text, active: false });
        Ok(Some(Value::NativeInt(id)))
    });
    fn keyboard_id(vm: &mut Runtime, this: &Value) -> R<isize> {
        let Value::Object(o) = this else { return Err(host("keyboard receiver")) };
        Ok(vm.get_field(*o, "m_Ptr")?.as_native_int()?)
    }
    on(vm, e, TSK, &["get_text"], 0, false, |e, vm, a| {
        let id = keyboard_id(vm, &a[0])?;
        let t = state()?.keyboards.get(&id).map(|k| k.text.clone()).unwrap_or_default();
        e.string(vm, &t)
    });
    on(vm, e, TSK, &["set_text"], 1, false, |_, vm, a| {
        let id = keyboard_id(vm, &a[0])?;
        let t = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        state()?.keyboards.entry(id).or_default().text = t;
        Ok(None)
    });
    on(vm, e, TSK, &["get_active"], 0, false, |_, vm, a| {
        let id = keyboard_id(vm, &a[0])?;
        Ok(boolean(state()?.keyboards.get(&id).is_some_and(|k| k.active)))
    });
    on(vm, e, TSK, &["set_active"], 1, false, |_, vm, a| {
        let id = keyboard_id(vm, &a[0])?;
        let active = bool_arg(&a[1])?;
        state()?.keyboards.entry(id).or_default().active = active;
        Ok(None)
    });
    // Status.Done: the desktop player never shows the keyboard.
    on(vm, e, TSK, &["get_status"], 0, false, |_, _, _| Ok(Some(Value::I32(1))));

    // ---- Legacy GUIText / GUITexture components ----
    const GT: &str = "UnityEngine.GUIText";
    props::table(vm, e, GT, &[("font", "m_Font", props::P::Object), ("material", "m_Material", props::P::Object), ("alignment", "m_Alignment", props::P::Int(0))]);
    on(vm, e, GT, &["get_text"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let t = match props::field(&f, "m_Text") {
            Some(managed::Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        e.string(vm, &t)
    });
    on(vm, e, GT, &["set_text"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let t = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        props::update_fields(e, id, |f| props::set_field(f, "m_Text", managed::Value::String(t)))?;
        Ok(None)
    });
    props::table(vm, e, "UnityEngine.GUITexture", &[("texture", "m_Texture", props::P::Object), ("color", "m_Color", props::P::Color([0.5, 0.5, 0.5, 0.5]))]);

    // ---- Gizmos: state only; drawing belongs to the editor Scene view ----
    const GZ: &str = "UnityEngine.Gizmos";
    on(vm, e, GZ, &["set_color_Injected", "INTERNAL_set_color"], 1, true, |e, vm, a| {
        let c = e.layouts.read(vm, "UnityEngine.Color", &a[0])?;
        state()?.gizmo_color = Some(c);
        Ok(None)
    });
    on(vm, e, GZ, &["set_matrix_Injected", "INTERNAL_set_matrix"], 1, true, |e, vm, a| {
        let m = e.layouts.read(vm, "UnityEngine.Matrix4x4", &a[0])?;
        state()?.gizmo_matrix = Some(m);
        Ok(None)
    });
    on(vm, e, GZ, &["get_matrix_Injected"], 1, true, |e, vm, a| {
        let m = state()?.gizmo_matrix.clone().unwrap_or_else(|| glam::Mat4::IDENTITY.to_cols_array().to_vec());
        let v = e.layouts.make(vm, "UnityEngine.Matrix4x4", &m)?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    for (names, arity) in [
        (&["DrawCube_Injected", "INTERNAL_CALL_DrawCube", "DrawWireCube_Injected", "INTERNAL_CALL_DrawWireCube",
            "DrawLine_Injected", "INTERNAL_CALL_DrawLine", "DrawSphere_Injected", "INTERNAL_CALL_DrawSphere",
            "DrawWireSphere_Injected", "INTERNAL_CALL_DrawWireSphere"][..], 2),
        (&["DrawFrustum_Injected", "INTERNAL_CALL_DrawFrustum", "DrawWireMesh_Injected"][..], 5),
        (&["DrawIcon_Injected"][..], 4),
    ] {
        on(vm, e, GZ, names, arity, true, |_, _, _| Ok(None));
    }

    // ---- Timing, capture and global render state ----
    on(vm, e, "UnityEngine.Time", &["set_captureDeltaTime"], 1, true, |e, _, a| {
        let v = f32_arg(&a[0])?.max(0.0);
        let mut c = e.clock.lock().map_err(|_| host("clock"))?;
        c.capture_delta = v;
        c.capture_rate = if v > 0.0 { (1.0 / v).round() as i32 } else { 0 };
        Ok(None)
    });
    for arity in [2, 3] {
        on(vm, e, "UnityEngine.ScreenCapture", &["CaptureScreenshot"], arity, true, move |e, vm, a| {
            let name = text(vm, &a[0])?;
            let scale = if arity == 3 { a[1].as_i32().unwrap_or(1).max(1) as u32 } else { 1 };
            e.captures.lock().map_err(|_| host("capture lock"))?.screenshot(name, scale);
            Ok(None)
        });
    }
    const SVC: &str = "UnityEngine.ShaderVariantCollection";
    // Programs compile when first drawn; warm-up has nothing left to do.
    on(vm, e, SVC, &["WarmUp"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::update_fields(e, id, |f| props::set_field(f, "crysirror:warmed", managed::Value::Bool(true)))?;
        Ok(None)
    });
    on(vm, e, SVC, &["get_isWarmedUp"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(props::get_num(e, id, "crysirror:warmed", 0.0)? != 0.0))
    });
    // No realtime global illumination: environment updates have no target.
    on(vm, e, "UnityEngine.DynamicGI", &["UpdateEnvironment"], 0, true, |_, _, _| Ok(None));
    // BuiltinShaderMode.UseBuiltin, the GraphicsSettings default per type.
    on(vm, e, "UnityEngine.Rendering.GraphicsSettings", &["GetShaderMode"], 1, true, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, "UnityEngine.Cubemap", &["get_format"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(props::get_num(e, id, "m_TextureFormat", 4.0)? as i32)))
    });
    on(vm, e, "UnityEngine.Rendering.SphericalHarmonicsL2", &["EvaluateInternal"], 3, true, |e, vm, a| {
        let sh = match &a[0] { Value::ByRef(r) => vm.read_byref(r)?, v => v.clone() };
        let mut coeff = [[0f32; 9]; 3];
        for (c, channel) in ["shr", "shg", "shb"].iter().enumerate() {
            for (i, slot) in coeff[c].iter_mut().enumerate() {
                *slot = crate::native::math::f32_arg(&get_field(vm, &sh, &format!("{channel}{i}"))?)?;
            }
        }
        let directions = if a[1].is_null() { Vec::new() } else { crate::native::serial::array_items(vm, &a[1])? };
        let color = e.managed_type(vm, "UnityEngine.Color")?;
        let mut out = Vec::with_capacity(directions.len());
        for d in &directions {
            let v = e.layouts.read(vm, "UnityEngine.Vector3", d)?;
            let basis = sh_basis([v[0], v[1], v[2]]);
            let rgb: Vec<f32> = coeff.iter().map(|c| c.iter().zip(basis).map(|(k, b)| k * b).sum()).collect();
            out.push(e.layouts.make(vm, "UnityEngine.Color", &[rgb[0], rgb[1], rgb[2], 1.0])?);
        }
        let array = vm.new_array(color, out)?;
        put(vm, &a[2], Value::Object(array))?;
        Ok(None)
    });
    // PropertyName ids: one id per distinct string, 0 for empty.
    on(vm, e, "UnityEngine.PropertyNameUtils", &["PropertyNameFromString_Injected"], 2, true, |_, vm, a| {
        let name = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        let id = if name.is_empty() {
            0
        } else {
            let mut s = state()?;
            let next = s.property_names.len() as i32 + 1;
            *s.property_names.entry(name).or_insert(next)
        };
        put_fields(vm, &a[1], &[("id", Value::I32(id))])?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.U2D.SpriteAtlas", &["CanBindTo"], 1, false, |e, vm, a| {
        let (Some(atlas), Some(sprite)) = (e.world()?.try_id(&a[0]), e.world()?.try_id(&a[1])) else { return Ok(boolean(false)) };
        let (af, _) = props::component_fields(e, atlas)?;
        let tag = match props::field(&af, "m_Tag") { Some(managed::Value::String(t)) => t.clone(), _ => return Ok(boolean(false)) };
        let (sf, _) = props::component_fields(e, sprite)?;
        let bound = matches!(props::field(&sf, "m_AtlasTags"), Some(managed::Value::Array(tags)) if tags.iter().any(|t| matches!(t, managed::Value::String(s) if *s == tag)));
        let _ = vm;
        Ok(boolean(bound))
    });
    on(vm, e, "UnityEngine.AnimationClip", &["set_legacy"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let legacy = bool_arg(&a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_Legacy", managed::Value::Bool(legacy)))?;
        Ok(None)
    });

    // ---- Touch input: a desktop player has no touches ----
    on(vm, e, "UnityEngine.Input", &["GetTouch_Injected", "INTERNAL_CALL_GetTouch"], 2, true, |_, _, _| {
        Err(Error::Managed {
            type_name: "System.ArgumentException".into(),
            message: "Index out of bounds.".into(),
            stack_trace: Vec::new(),
        })
    });

    // ---- Unsafe type queries ----
    const UU: &str = "Unity.Collections.LowLevel.Unsafe.UnsafeUtility";
    on(vm, e, UU, &["SizeOf"], 1, true, |_, vm, a| {
        let ty = vm.type_of_object(&a[0])?.ok_or_else(|| host("SizeOf requires a type"))?;
        let size = vm.unmanaged_size(&ty)?.ok_or_else(|| host("SizeOf of a value type with references"))?;
        Ok(Some(Value::I32(size as i32)))
    });
    on(vm, e, UU, &["IsBlittable"], 1, true, |_, vm, a| {
        let ty = vm.type_of_object(&a[0])?.ok_or_else(|| host("IsBlittable requires a type"))?;
        Ok(boolean(vm.value_type_handle(&ty)? && vm.is_reference_free(&ty)?))
    });
    on(vm, e, UU, &["MemClear"], 2, true, |_, vm, a| {
        let size = usize::try_from(a[1].as_i64()?).map_err(|_| host("negative MemClear size"))?;
        vm.fill_guest_memory(a[0].as_native_int()? as usize, 0, size)?;
        Ok(None)
    });
    let _ = |_: &Engine| ();
}
