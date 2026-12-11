// SPDX-License-Identifier: MPL-2.0
//! State properties of built-in classes that hold serialized settings
//! (renderers, lights, colliders, rigidbodies, render/quality/physics
//! settings, …). Every body-less `get_X`/`set_X` accessor of the listed
//! classes that no subsystem binds reads and writes the object's serialized
//! field (`m_X`, or a documented alias); static settings classes use their
//! serialized settings object. Properties whose value is computed by an
//! engine system belong to that subsystem's bindings, which take precedence.
//! First use of each property is logged so the coverage stays visible.
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, Shared, host, loader, math::{bool_arg, f32_arg, put}};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig};
use std::collections::{HashMap, HashSet};

/// Classes whose unbound accessors are serialized state.
const CLASSES: &[&str] = &[
    "UnityEngine.Renderer", "UnityEngine.MeshRenderer", "UnityEngine.SkinnedMeshRenderer", "UnityEngine.LineRenderer",
    "UnityEngine.TrailRenderer", "UnityEngine.SpriteRenderer", "UnityEngine.ParticleSystemRenderer", "UnityEngine.BillboardRenderer",
    "UnityEngine.Light", "UnityEngine.LightProbeGroup", "UnityEngine.ReflectionProbe", "UnityEngine.Projector", "UnityEngine.Skybox",
    "UnityEngine.LODGroup", "UnityEngine.Collider", "UnityEngine.BoxCollider", "UnityEngine.SphereCollider", "UnityEngine.CapsuleCollider",
    "UnityEngine.MeshCollider", "UnityEngine.WheelCollider", "UnityEngine.TerrainCollider", "UnityEngine.CharacterController",
    "UnityEngine.Rigidbody", "UnityEngine.Joint", "UnityEngine.HingeJoint", "UnityEngine.SpringJoint", "UnityEngine.FixedJoint",
    "UnityEngine.CharacterJoint", "UnityEngine.ConfigurableJoint", "UnityEngine.PhysicMaterial", "UnityEngine.Collider2D",
    "UnityEngine.BoxCollider2D", "UnityEngine.CircleCollider2D", "UnityEngine.PolygonCollider2D", "UnityEngine.EdgeCollider2D",
    "UnityEngine.CapsuleCollider2D", "UnityEngine.CompositeCollider2D", "UnityEngine.Rigidbody2D", "UnityEngine.WindZone",
    "UnityEngine.AudioReverbZone", "UnityEngine.AudioEchoFilter", "UnityEngine.AudioLowPassFilter", "UnityEngine.AudioHighPassFilter",
    "UnityEngine.AudioDistortionFilter", "UnityEngine.AudioChorusFilter", "UnityEngine.AudioReverbFilter", "UnityEngine.TextMesh",
    "UnityEngine.AI.NavMeshAgent", "UnityEngine.AI.NavMeshObstacle", "UnityEngine.AI.OffMeshLink", "UnityEngine.Cloth",
    "UnityEngine.Playables.PlayableDirector", "UnityEngine.Video.VideoPlayer", "UnityEngine.Terrain", "UnityEngine.TerrainData",
    "UnityEngine.Tree", "UnityEngine.OcclusionArea", "UnityEngine.OcclusionPortal", "UnityEngine.LensFlare", "UnityEngine.Flare",
    "UnityEngine.Halo", "UnityEngine.RenderSettings", "UnityEngine.QualitySettings", "UnityEngine.Physics", "UnityEngine.Physics2D",
    "UnityEngine.LightmapSettings", "UnityEngine.Rendering.GraphicsSettings", "UnityEngine.RenderTexture", "UnityEngine.Texture",
];

/// Key of the BuildSettings object (globalgamemanagers) for `static_fields`.
pub(crate) const BUILD_SETTINGS: &str = "crysirror:BuildSettings";

/// Serialized settings object behind a static class.
fn settings_class(ty: &str) -> Option<i32> {
    Some(match ty {
        "UnityEngine.RenderSettings" => 104,
        "UnityEngine.QualitySettings" => 47,
        "UnityEngine.Physics" => 55,
        "UnityEngine.Physics2D" => 19,
        "UnityEngine.LightmapSettings" => 157,
        "UnityEngine.Rendering.GraphicsSettings" => 30,
        // Not a managed class: the player's build settings.
        BUILD_SETTINGS => 141,
        _ => return None,
    })
}

/// Properties whose serialized field is not `m_` + PascalCase.
fn alias(ty: &str, prop: &str) -> Option<&'static str> {
    Some(match (ty, prop) {
        ("UnityEngine.RenderSettings", "ambientLight") => "m_AmbientSkyColor",
        ("UnityEngine.RenderSettings", "skybox") => "m_SkyboxMaterial",
        ("UnityEngine.RenderSettings", "fogStartDistance") => "m_LinearFogStart",
        ("UnityEngine.RenderSettings", "fogEndDistance") => "m_LinearFogEnd",
        ("UnityEngine.RenderSettings", "ambientProbe") => "m_AmbientProbe",
        ("UnityEngine.RenderSettings", "defaultReflectionMode") => "m_DefaultReflectionMode",
        ("UnityEngine.Physics", "defaultContactOffset") => "m_DefaultContactOffset",
        ("UnityEngine.QualitySettings", "masterTextureLimit") => "textureQuality",
        ("UnityEngine.QualitySettings", "anisotropicFiltering") => "anisotropicTextures",
        ("UnityEngine.ReflectionProbe", "size") => "m_BoxSize",
        ("UnityEngine.ReflectionProbe", "center") => "m_BoxOffset",
        ("UnityEngine.ReflectionProbe", "intensity") => "m_IntensityMultiplier",
        ("UnityEngine.Light", "shadows") => "m_Shadows.m_Type",
        ("UnityEngine.Light", "shadowStrength") => "m_Shadows.m_Strength",
        ("UnityEngine.Light", "shadowBias") => "m_Shadows.m_Bias",
        ("UnityEngine.Light", "shadowNormalBias") => "m_Shadows.m_NormalBias",
        ("UnityEngine.Light", "shadowNearPlane") => "m_Shadows.m_NearPlane",
        ("UnityEngine.Light", "shadowResolution") => "m_Shadows.m_Resolution",
        ("UnityEngine.Light", "bakingOutput") => "m_BakingOutput",
        (_, "shadowCastingMode") => "m_CastShadows",
        (_, "interpolation") => "m_Interpolate",
        (_, "collisionDetectionMode") => "m_CollisionDetection",
        (_, "sharedMesh") => "m_Mesh",
        (_, "material") | (_, "sharedMaterial") if ty.contains("Collider") => "m_Material",
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Bool,
    Int,
    Long,
    Float,
    Double,
    Str,
    Object,
    /// A Unity value type with numeric fields.
    Struct(&'static str),
    /// A Unity value type matched field by field to a serialized struct
    /// (`m_Limit` ↔ `limit`).
    Composite(&'static str),
}

#[derive(Default)]
pub(crate) struct Statics {
    settings: HashMap<String, (Fields, Option<usize>)>,
    used: HashSet<String>,
}

impl Engine {
    fn statics(&self) -> R<std::sync::MutexGuard<'_, Statics>> {
        self.auto.try_lock().map_err(|_| host("reentrant settings lock"))
    }
}

fn kind_of(e: &Engine, vm: &mut Runtime, ty: &TypeHandle) -> Option<Kind> {
    let name = vm.type_name(ty).ok()?;
    Some(match name.as_str() {
        "System.Boolean" => Kind::Bool,
        "System.Int32" | "System.UInt32" | "System.Int16" | "System.UInt16" | "System.Byte" | "System.SByte" | "System.Char" => Kind::Int,
        "System.Int64" | "System.UInt64" => Kind::Long,
        "System.Single" => Kind::Float,
        "System.Double" => Kind::Double,
        "System.String" => Kind::Str,
        "UnityEngine.Vector2" => Kind::Struct("UnityEngine.Vector2"),
        "UnityEngine.Vector3" => Kind::Struct("UnityEngine.Vector3"),
        "UnityEngine.Vector4" => Kind::Struct("UnityEngine.Vector4"),
        "UnityEngine.Quaternion" => Kind::Struct("UnityEngine.Quaternion"),
        "UnityEngine.Color" => Kind::Struct("UnityEngine.Color"),
        "UnityEngine.Color32" => Kind::Struct("UnityEngine.Color32"),
        "UnityEngine.Rect" => Kind::Struct("UnityEngine.Rect"),
        "UnityEngine.Matrix4x4" => Kind::Struct("UnityEngine.Matrix4x4"),
        "UnityEngine.LayerMask" => Kind::Struct("UnityEngine.LayerMask"),
        "UnityEngine.Vector2Int" => Kind::Struct("UnityEngine.Vector2Int"),
        "UnityEngine.Vector3Int" => Kind::Struct("UnityEngine.Vector3Int"),
        _ => {
            if vm.enum_underlying(ty).ok().flatten().is_some() {
                Kind::Int
            } else if e.derives(vm, ty, "UnityEngine.Object").unwrap_or(false) {
                Kind::Object
            } else if name.starts_with("UnityEngine.") && vm.value_type_handle(ty).unwrap_or(false) && composite_fields(e, vm, &name).is_some() {
                Kind::Composite(Box::leak(name.into_boxed_str()))
            } else {
                return None;
            }
        }
    })
}

/// Fields of the storage behind `this` (instance) or the static class.
fn fields_of(e: &Engine, vm: &mut Runtime, ty: &str, this: Option<&Value>) -> R<(Fields, Option<usize>, Option<i32>)> {
    if let Some(v) = this {
        let id = e.world()?.id(v)?;
        let (f, file) = props::component_fields(e, id)?;
        return Ok((f, file, Some(id)));
    }
    let (f, file) = static_fields(e, ty)?;
    let _ = vm;
    Ok((f, file, None))
}

pub(crate) fn static_fields(e: &Engine, ty: &str) -> R<(Fields, Option<usize>)> {
    if ty == super::quality::OWNER {
        let settings = e.settings()?;
        return Ok((settings.quality.active.clone(), settings.quality.file));
    }
    if let Some(entry) = e.statics()?.settings.get(ty).cloned() {
        return Ok(entry);
    }
    let entry = load_settings(e, ty)?;
    e.statics()?.settings.insert(ty.to_owned(), entry.clone());
    Ok(entry)
}

/// The serialized settings object of a static class (the most recently
/// loaded file holding one); QualitySettings selects the current level.
fn load_settings(e: &Engine, ty: &str) -> R<(Fields, Option<usize>)> {
    let Some(class) = settings_class(ty) else { return Ok((Fields::default(), None)) };
    let scene = if matches!(class, 104 | 157) {
        let w = e.world()?;
        w.scene(w.active_scene).and_then(|s| s.source_file)
    } else { None };
    let files = e.files()?;
    for (index, lf) in files.files.iter().enumerate().rev() {
        if scene.is_some_and(|active| active != index) { continue; }
        let Some(info) = lf.file.objects.iter().find(|o| o.class_id == class) else { continue };
        let src = crate::native::assets::Source { file: index, path_id: info.path_id };
        let Ok(mut f) = files.decode(src) else { continue };
        if class == 47 {
            let current = f.int("m_CurrentQuality").unwrap_or(0) as usize;
            if let Some(managed::Value::Struct(level)) = f.array("m_QualitySettings").and_then(|a| a.get(current)) {
                f = level.clone();
            }
        }
        return Ok((f, Some(index)));
    }
    Ok((Fields::default(), None))
}

pub(crate) fn store(e: &Engine, ty: &str, id: Option<i32>, path: &str, v: managed::Value) -> R<()> {
    match id {
        Some(id) => props::update_fields(e, id, |f| props::set_field(f, path, v)),
        None if ty == super::quality::OWNER => {
            super::quality::set(&mut e.settings()?.quality, path, v);
            Ok(())
        }
        None => {
            if let Some((f, _)) = e.statics()?.settings.get_mut(ty) {
                props::set_field(f, path, v);
            }
            Ok(())
        }
    }
}

/// Normalized serialized name of a managed field: `m_MinBounce` → `minbounce`.
fn plain(name: &str) -> String {
    name.strip_prefix("m_").unwrap_or(name).to_ascii_lowercase()
}

/// Instance fields of a composite value type, all primitive or enum.
fn composite_fields(e: &Engine, vm: &mut Runtime, name: &str) -> Option<Vec<(crysirror_dotnet::clr::value::FieldHandle, String, Kind)>> {
    let layout = e.layouts.get(vm, name).ok()?;
    let mut out = Vec::new();
    for f in &layout.fields {
        let def = vm.assembly(f.assembly).ok()?.field(f.token).ok()?.clone();
        let ty = vm.signature_type(f.assembly, &def.ty, &[], &[]).ok()?;
        let kind = match vm.type_name(&ty).ok()?.as_str() {
            "System.Boolean" => Kind::Bool,
            "System.Single" => Kind::Float,
            "System.Double" => Kind::Double,
            "System.Int32" | "System.UInt32" | "System.Int16" | "System.UInt16" | "System.Byte" => Kind::Int,
            _ if vm.enum_underlying(&ty).ok().flatten().is_some() => Kind::Int,
            _ => return None,
        };
        out.push((f.clone(), plain(&def.name), kind));
    }
    (!out.is_empty()).then_some(out)
}

fn composite_get(e: &Engine, vm: &mut Runtime, name: &str, raw: Option<&managed::Value>) -> R<Value> {
    let layout = e.layouts.get(vm, name)?;
    let Value::Struct(mut s) = vm.default_value(&layout.ty)? else { return Err(host(format!("{name} layout"))) };
    let fields = composite_fields(e, vm, name).ok_or_else(|| host(format!("{name} fields")))?;
    let Some(managed::Value::Struct(src)) = raw else { return Ok(Value::Struct(s)) };
    for (handle, key, kind) in fields {
        let Some(v) = src.0.iter().find(|(n, _)| plain(n) == key).map(|(_, v)| v) else { continue };
        let n = props::num(Some(v)).unwrap_or(0.0);
        s.fields.insert(handle, match kind {
            Kind::Bool => Value::I32(i32::from(n != 0.0)),
            Kind::Float => Value::F32(n as f32),
            Kind::Double => Value::F64(n),
            _ => Value::I32(n as i64 as i32),
        });
    }
    Ok(Value::Struct(s))
}

fn composite_set(e: &Engine, vm: &mut Runtime, name: &str, old: Option<&managed::Value>, value: &Value) -> R<managed::Value> {
    let fields = composite_fields(e, vm, name).ok_or_else(|| host(format!("{name} fields")))?;
    let Value::Struct(s) = value else { return Err(host(format!("{name} value"))) };
    let mut out = match old { Some(managed::Value::Struct(f)) => f.clone(), _ => Fields::default() };
    for (handle, key, kind) in fields {
        let v = s.fields.get(&handle).cloned().unwrap_or(Value::I32(0));
        let mv = match kind {
            Kind::Bool => managed::Value::Bool(bool_arg(&v)?),
            Kind::Float => managed::Value::Float(f64::from(f32_arg(&v)?)),
            Kind::Double => managed::Value::Float(match v { Value::F64(d) => d, other => f64::from(f32_arg(&other)?) }),
            _ => managed::Value::Int(i64::from(v.as_i32()?)),
        };
        match out.0.iter_mut().find(|(n, _)| plain(n) == key) {
            Some((_, slot)) => *slot = mv,
            None => out.0.push((key, mv)),
        }
    }
    Ok(managed::Value::Struct(out))
}

fn path_for(ty: &str, prop: &str, f: &Fields) -> String {
    if let Some(a) = alias(ty, prop) {
        return a.to_owned();
    }
    let mut pascal = prop.to_owned();
    if let Some(c) = pascal.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    for candidate in [format!("m_{pascal}"), format!("m_{prop}"), prop.to_owned()] {
        if props::field(f, &candidate).is_some() {
            return candidate;
        }
    }
    format!("m_{pascal}")
}

fn get(e: &Engine, vm: &mut Runtime, ty: &'static str, prop: &str, kind: Kind, this: Option<&Value>) -> R<Value> {
    let (f, file, _) = fields_of(e, vm, ty, this)?;
    let path = path_for(ty, prop, &f);
    let raw = props::field(&f, &path).cloned();
    let num = |d: f64| match &raw {
        Some(managed::Value::Struct(s)) => s.int("m_Bits").map(|b| b as f64).unwrap_or(d),
        other => props::num(other.as_ref()).unwrap_or(d),
    };
    Ok(match kind {
        Kind::Bool => Value::I32(i32::from(num(0.0) != 0.0)),
        Kind::Int => Value::I32(num(0.0) as i64 as i32),
        Kind::Long => Value::I64(num(0.0) as i64),
        Kind::Float => Value::F32(num(0.0) as f32),
        Kind::Double => Value::F64(num(0.0)),
        Kind::Str => match &raw {
            Some(managed::Value::String(s)) => e.string(vm, s)?.unwrap_or(Value::Null),
            _ => Value::Null,
        },
        Kind::Object => match &raw {
            Some(managed::Value::PPtr(p)) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
            Some(managed::Value::PPtr(p)) => match file {
                Some(file) => loader::load_pptr(e, vm, file, *p)?,
                None => Value::Null,
            },
            _ => Value::Null,
        },
        Kind::Composite(name) => composite_get(e, vm, name, raw.as_ref())?,
        Kind::Struct(name) => {
            let layout = e.layouts.get(vm, name)?;
            let n = layout.fields.len();
            match props::floats(raw.as_ref(), n) {
                Some(v) => e.layouts.make(vm, name, &v)?,
                None => match &raw {
                    Some(managed::Value::Int(i)) => e.layouts.make(vm, name, &[*i as f32])?,
                    _ => vm.default_value(&layout.ty)?,
                },
            }
        }
    })
}

fn set(e: &Engine, vm: &mut Runtime, ty: &'static str, prop: &str, kind: Kind, this: Option<&Value>, value: &Value) -> R<()> {
    let (f, _, id) = fields_of(e, vm, ty, this)?;
    let path = path_for(ty, prop, &f);
    let value = crate::native::math::deref(vm, value)?;
    let v = match kind {
        Kind::Bool => managed::Value::Bool(bool_arg(&value)?),
        Kind::Int => managed::Value::Int(i64::from(value.as_i32()?)),
        Kind::Long => managed::Value::Int(value.as_i64()?),
        Kind::Float => managed::Value::Float(f64::from(f32_arg(&value)?)),
        Kind::Double => managed::Value::Float(match value {
            Value::F64(d) => d,
            other => f64::from(f32_arg(&other)?),
        }),
        Kind::Str => managed::Value::String(if value.is_null() { String::new() } else { crate::native::text(vm, &value)? }),
        Kind::Object => {
            let target = e.world()?.try_id(&value);
            managed::Value::PPtr(target.map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) }))
        }
        Kind::Struct(name) => managed::Value::Floats(e.layouts.read(vm, name, &value)?),
        Kind::Composite(name) => composite_set(e, vm, name, props::field(&f, &path), &value)?,
    };
    store(e, ty, id, &path, v)
}

fn note(e: &Engine, ty: &str, prop: &str) {
    let key = format!("{ty}.{prop}");
    let first = e.statics().map(|mut s| s.used.insert(key.clone())).unwrap_or(false);
    if first {
        e.warn(format!("serialized-state property {key}"));
    }
}

/// Settings objects follow the loaded scenes.
pub(crate) fn scene_changed(e: &Engine) {
    if let Ok(mut s) = e.statics() {
        s.settings.remove("UnityEngine.RenderSettings");
        s.settings.remove("UnityEngine.LightmapSettings");
    }
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    let mut plans = Vec::new();
    for &ty in CLASSES {
        let Ok(handle) = e.managed_type(vm, ty) else { continue };
        let Ok(asm) = vm.assembly(handle.assembly) else { continue };
        let Ok(def) = asm.type_def(handle.token) else { continue };
        for &t in &def.methods {
            let Ok(m) = asm.method(t) else { continue };
            if m.body.is_some() || m.flags & 0x0400 != 0 {
                continue;
            }
            let is_static = !m.signature.has_this;
            let arity = m.signature.params.len();
            if vm.has_named_binding(ty, &m.name, arity, is_static) {
                continue;
            }
            let bare = m.name.strip_prefix("INTERNAL_").unwrap_or(&m.name);
            let (getter, prop) = match (bare.strip_prefix("get_"), bare.strip_prefix("set_")) {
                (Some(p), _) => (true, p.trim_end_matches("_Injected")),
                (_, Some(p)) => (false, p.trim_end_matches("_Injected")),
                _ => continue,
            };
            let sig = if getter && arity == 0 {
                m.signature.return_type.clone()
            } else if arity == 1 {
                match &m.signature.params[0] {
                    TypeSig::ByRef(inner) => (**inner).clone(),
                    other => other.clone(),
                }
            } else {
                continue;
            };
            plans.push((ty, m.name.clone(), prop.to_owned(), getter, arity, is_static, handle.assembly, sig));
        }
    }
    for (ty, name, prop, getter, arity, is_static, asm, sig) in plans {
        let Ok(value_ty) = vm.signature_type(asm, &sig, &[], &[]) else { continue };
        let Some(kind) = kind_of(e, vm, &value_ty) else { continue };
        let label: &'static str = Box::leak(name.into_boxed_str());
        let prop: &'static str = Box::leak(prop.into_boxed_str());
        if getter {
            on(vm, e, ty, &[label], arity, is_static, move |e, vm, a| {
                note(e, ty, prop);
                let this = (!is_static).then(|| &a[0]);
                let v = get(e, vm, ty, prop, kind, this)?;
                if arity == 1 {
                    put(vm, &a[usize::from(!is_static)], v)?;
                    return Ok(None);
                }
                Ok(Some(v))
            });
        } else {
            on(vm, e, ty, &[label], arity, is_static, move |e, vm, a| {
                note(e, ty, prop);
                let this = (!is_static).then(|| &a[0]);
                set(e, vm, ty, prop, kind, this, &a[usize::from(!is_static)])?;
                Ok(None)
            });
        }
    }
}

pub(super) fn physics_vec3(e: &Engine, vm: &mut Runtime, name: &str, default: glam::Vec3) -> R<glam::Vec3> {
    let (fields, _, _) = fields_of(e, vm, "UnityEngine.Physics", None)?;
    Ok(fields.components(name).filter(|c| c.len() == 3).map_or(default, |c| glam::Vec3::new(c[0], c[1], c[2])))
}

pub(super) fn physics_flag(e: &Engine, vm: &mut Runtime, name:&str, default:bool) -> R<bool> {
    let (fields, _, _) = fields_of(e, vm, "UnityEngine.Physics", None)?;
    Ok(fields.bool(name).unwrap_or(default))
}
