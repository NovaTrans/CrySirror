// SPDX-License-Identifier: MPL-2.0
//! ParticleSystem playback state and the module API. Module accessors
//! (2017/2018 `GetX(ParticleSystem)`/`SetX`, 2019 `get_x_Injected(ref
//! Module)`) read the serialized module values (constants, MinMaxCurve and
//! MinMaxGradient included) and keep what scripts assign.
//!
//! Live particles for scripts (`GetParticles`, `particleCount`) come from a
//! CPU mirror of the presented VFX system: the same spec, seed and fixed
//! clock, advanced to the system's elapsed time. `SetParticles` replaces the
//! system's particles with the script's: they are presented as given (the
//! emitter's explicit particles) and read back until playback restarts;
//! unlike Unity, the system does not simulate them further.
pub(crate) mod legacy;
mod rest;
mod sub_emitters;
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, Shared, host, math::{bool_arg, f32_arg, put}};
use crysirror_dotnet::clr::{ObjectRef, Runtime, TypeHandle, Value, heap::RootedObject, metadata::TypeSig, value::StructValue};
use std::collections::HashMap;

const PS: &str = "UnityEngine.ParticleSystem";

#[derive(Clone, Copy, Default)]
struct Playback {
    playing: bool,
    paused: bool,
    emitting: bool,
    /// Clock time at simulation time zero.
    origin: f64,
    paused_time: f32,
    initialized: bool,
    /// Bumped when live particles are discarded (Clear, Stop with
    /// StopEmittingAndClear, restarting Simulate); the presented VFX
    /// system restarts with it.
    restarts: u64,
}

/// The presented VFX system of a ParticleSystem and its frames.
struct Published {
    system: crysirror_vfx::SystemSpec,
    /// Engine emitter frame (x-mirrored world) and the Unity node's world.
    engine: glam::Mat4,
    unity: glam::Mat4,
    local: bool,
}

/// CPU replay of a published system for particle reads.
struct Mirror {
    world: crysirror_vfx::CpuWorld,
    /// Simulated time; up to one fixed step ahead of playback after an emit.
    elapsed: f64,
    restarts: u64,
    emitted: u64,
    system: crysirror_vfx::SystemSpec,
}

#[derive(Default)]
pub(crate) struct Particles {
    state: HashMap<i32, Playback>,
    published: HashMap<i32, Published>,
    mirrors: HashMap<i32, Mirror>,
    /// Script-set particles (engine frame) by system, with the restart
    /// epoch they belong to and a revision.
    explicit: HashMap<i32, (u64, u64, Vec<crysirror_vfx::Particle>)>,
    explicit_revision: u64,
    /// Scripted `Emit` totals by system for its restart epoch.
    emitted: HashMap<i32, (u64, u64)>,
    emit_params_reported: bool,
    values: HashMap<(i32, String), (Value, Vec<RootedObject>, Option<u64>)>,
    /// Bumped by every script-assigned module value.
    values_revision: u64,
    /// TriggerSubEmitter was reported.
    reported: bool,
    /// Legacy particle emitters by component.
    pub(crate) legacy: HashMap<i32, legacy::Emitter>,
}

impl Engine {
    fn particles(&self) -> R<std::sync::MutexGuard<'_, Particles>> {
        self.particles.try_lock().map_err(|_| host("reentrant particle lock"))
    }
}


fn playback(e: &Engine, id: i32) -> R<Playback> {
    if let Some(p) = e.particles()?.state.get(&id).copied()
        && p.initialized
    {
        return Ok(p);
    }
    let on_awake = props::get_num(e, id, "playOnAwake", 1.0)? != 0.0;
    let now = e.clock()?.time;
    let p = Playback { playing: on_awake, emitting: on_awake, origin: now, initialized: true, ..Playback::default() };
    e.particles()?.state.insert(id, p);
    Ok(p)
}

fn set_playback(e: &Engine, id: i32, f: impl FnOnce(&mut Playback)) -> R<()> {
    let mut p = playback(e, id)?;
    f(&mut p);
    e.particles()?.state.insert(id, p);
    Ok(())
}

fn sim_time(e: &Engine, id: i32) -> R<f32> {
    let p = playback(e, id)?;
    if !p.playing || p.paused {
        return Ok(p.paused_time);
    }
    let speed = props::get_num(e, id, "simulationSpeed", 1.0)? as f32;
    let mut t = ((e.clock()?.time - p.origin) as f32 * speed).max(0.0);
    let duration = props::get_num(e, id, "lengthInSec", 5.0)? as f32;
    if props::get_num(e, id, "looping", 1.0)? != 0.0 && duration > 0.0 {
        t %= duration;
    } else {
        t = t.min(duration);
    }
    Ok(t)
}

/// Particle systems of `id`'s hierarchy (itself first) when `children`.
fn systems(e: &Engine, id: i32, children: bool) -> R<Vec<i32>> {
    if !children {
        return Ok(vec![id]);
    }
    let w = e.world()?;
    let class = w.obj(id)?.class;
    let go = w.owner(id)?;
    Ok(w.hierarchy(go)
        .into_iter()
        .filter_map(|g| w.go(g).ok()?.components.iter().copied().find(|&c| w.obj(c).is_ok_and(|o| o.class == class)))
        .collect())
}

/// Serialized module of an API module type.
fn serialized_module(api: &str) -> Option<&'static str> {
    Some(match api {
        "MainModule" => "InitialModule",
        "EmissionModule" => "EmissionModule",
        "ShapeModule" => "ShapeModule",
        "VelocityOverLifetimeModule" => "VelocityModule",
        "LimitVelocityOverLifetimeModule" => "ClampVelocityModule",
        "InheritVelocityModule" => "InheritVelocityModule",
        "ForceOverLifetimeModule" => "ForceModule",
        "ColorOverLifetimeModule" => "ColorModule",
        "ColorBySpeedModule" => "ColorBySpeedModule",
        "SizeOverLifetimeModule" => "SizeModule",
        "SizeBySpeedModule" => "SizeBySpeedModule",
        "RotationOverLifetimeModule" => "RotationModule",
        "RotationBySpeedModule" => "RotationBySpeedModule",
        "ExternalForcesModule" => "ExternalForcesModule",
        "NoiseModule" => "NoiseModule",
        "CollisionModule" => "CollisionModule",
        "TriggerModule" => "TriggerModule",
        "SubEmittersModule" => "SubModule",
        "TextureSheetAnimationModule" => "UVModule",
        "LightsModule" => "LightsModule",
        "TrailModule" => "TrailModule",
        "CustomDataModule" => "CustomDataModule",
        _ => return None,
    })
}

/// Serialized path of a module property (and whether it reads a curve's
/// multiplier).
fn serialized_path(module: &str, prop: &str) -> (String, bool) {
    let main_root = |p: &str| -> Option<&'static str> {
        Some(match p {
            "duration" => "lengthInSec",
            "loop" => "looping",
            "prewarm" => "prewarm",
            "startDelay" => "startDelay",
            "playOnAwake" => "playOnAwake",
            "simulationSpeed" => "simulationSpeed",
            "useUnscaledTime" => "useUnscaledTime",
            "simulationSpace" => "moveWithTransform",
            "customSimulationSpace" => "moveWithCustomTransform",
            "scalingMode" => "scalingMode",
            "stopAction" => "stopAction",
            _ => return None,
        })
    };
    let (prop, multiplier) = match prop.strip_suffix("Multiplier") {
        Some(p) if !p.is_empty() && prop != "octaveMultiplier" && prop != "multiplier" => (p.to_owned(), true),
        _ => (prop.to_owned(), false),
    };
    if module == "MainModule" {
        if let Some(r) = main_root(&prop) {
            return (r.to_owned(), multiplier);
        }
        let field = match prop.as_str() {
            "maxParticles" => "maxNumParticles",
            "startSizeX" => "startSize",
            "startRotationZ" => "startRotation",
            "startSize3D" => "size3D",
            "startRotation3D" => "rotation3D",
            "flipRotation" => "randomizeRotationDirection",
            p => p,
        };
        return (format!("InitialModule.{field}"), multiplier);
    }
    let ser = serialized_module(module).unwrap_or(module);
    let field = match (module, prop.as_str()) {
        ("EmissionModule", "burstCount") => "m_BurstCount",
        ("ShapeModule", "shapeType") => "type",
        ("ShapeModule", "position") => "m_Position",
        ("ShapeModule", "rotation") => "m_Rotation",
        ("ShapeModule", "scale") => "m_Scale",
        ("ShapeModule", "mesh") => "m_Mesh",
        ("LimitVelocityOverLifetimeModule", "limit") => "magnitude",
        ("ColorOverLifetimeModule" | "ColorBySpeedModule", "color") => "gradient",
        ("SizeOverLifetimeModule" | "SizeBySpeedModule", "size" | "x") => "curve",
        ("RotationOverLifetimeModule" | "RotationBySpeedModule", "z") => "curve",
        ("TextureSheetAnimationModule", "numTilesX") => "tilesX",
        ("TextureSheetAnimationModule", "numTilesY") => "tilesY",
        ("ForceOverLifetimeModule", "randomized") => "randomizePerFrame",
        ("InheritVelocityModule", "mode") => "m_Mode",
        ("InheritVelocityModule", "curve") => "m_Curve",
        ("VelocityOverLifetimeModule" | "ForceOverLifetimeModule", "space" | "worldSpace") => "inWorldSpace",
        (_, p) => p,
    };
    (format!("{ser}.{field}"), multiplier)
}

/// A managed value of `ty` from a serialized value.
pub(crate) fn from_serialized(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, v: &managed::Value, multiplier: bool) -> R<Option<Value>> {
    let name = vm.type_name(ty)?;
    let num = |v: &managed::Value| props::num(Some(v));
    Ok(Some(match (name.as_str(), v) {
        ("UnityEngine.ParticleSystem/MinMaxCurve" | "UnityEngine.ParticleSystem+MinMaxCurve", managed::Value::Struct(f)) => {
            if multiplier {
                return Ok(f.float("scalar").map(|s| Value::F32(s as f32)));
            }
            min_max_curve(e, vm, ty, f)?
        }
        ("UnityEngine.ParticleSystem/MinMaxGradient" | "UnityEngine.ParticleSystem+MinMaxGradient", managed::Value::Struct(f)) => min_max_gradient(e, vm, ty, f)?,
        ("System.Boolean", _) => Value::I32(i32::from(num(v).unwrap_or(0.0) != 0.0)),
        ("System.Single", managed::Value::Struct(f)) => Value::F32(f.float("scalar").unwrap_or(0.0) as f32),
        ("System.Single", _) => Value::F32(num(v).unwrap_or(0.0) as f32),
        ("System.Int32" | "System.UInt32", _) => Value::I32(num(v).unwrap_or(0.0) as i64 as i32),
        (_, managed::Value::Floats(c)) if name.starts_with("UnityEngine.Vector") || name == "UnityEngine.Color" => e.layouts.make(vm, &name, c)?,
        _ => {
            if vm.enum_underlying(ty)?.is_some() {
                Value::I32(num(v).unwrap_or(0.0) as i64 as i32)
            } else {
                return Ok(None);
            }
        }
    }))
}

fn set_struct_field(vm: &mut Runtime, s: &mut StructValue, ty: &TypeHandle, field: &str, v: Value) -> R<()> {
    for f in vm.instance_fields(ty)? {
        if vm.assembly(f.assembly)?.field(f.token)?.name == field {
            s.fields.insert(f, v);
            return Ok(());
        }
    }
    Ok(())
}

fn native_object(e: &Engine, vm: &mut Runtime, class: &str, f: &Fields) -> R<Value> {
    let ty = e.managed_type(vm, class)?;
    let obj = vm.new_object(&ty)?;
    super::values::restore_native(e, vm, class, obj, f)?;
    Ok(Value::Object(obj))
}

fn min_max_curve(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, f: &Fields) -> R<Value> {
    let mut s = match vm.default_value(ty)? {
        Value::Struct(s) => *s,
        _ => StructValue::new(ty.clone()),
    };
    let mode = f.int("minMaxState").unwrap_or(0);
    let scalar = f.float("scalar").unwrap_or(0.0) as f32;
    set_struct_field(vm, &mut s, ty, "m_Mode", Value::I32(mode as i32))?;
    set_struct_field(vm, &mut s, ty, "m_CurveMultiplier", Value::F32(scalar))?;
    set_struct_field(vm, &mut s, ty, "m_ConstantMax", Value::F32(scalar))?;
    set_struct_field(vm, &mut s, ty, "m_ConstantMin", Value::F32(f.float("minScalar").unwrap_or(0.0) as f32))?;
    if matches!(mode, 1 | 2) {
        for (src, dst) in [("maxCurve", "m_CurveMax"), ("minCurve", "m_CurveMin")] {
            if let Some(c) = f.fields(src) {
                let v = native_object(e, vm, "UnityEngine.AnimationCurve", c)?;
                set_struct_field(vm, &mut s, ty, dst, v)?;
            }
        }
    }
    Ok(Value::Struct(Box::new(s)))
}

fn min_max_gradient(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, f: &Fields) -> R<Value> {
    let mut s = match vm.default_value(ty)? {
        Value::Struct(s) => *s,
        _ => StructValue::new(ty.clone()),
    };
    let mode = f.int("minMaxState").unwrap_or(0);
    set_struct_field(vm, &mut s, ty, "m_Mode", Value::I32(mode as i32))?;
    for (src, dst) in [("maxColor", "m_ColorMax"), ("minColor", "m_ColorMin")] {
        let c = f.components(src).unwrap_or_else(|| vec![1.0; 4]);
        let v = e.layouts.make(vm, "UnityEngine.Color", &c)?;
        set_struct_field(vm, &mut s, ty, dst, v)?;
    }
    if matches!(mode, 1 | 3 | 4) {
        for (src, dst) in [("maxGradient", "m_GradientMax"), ("minGradient", "m_GradientMin")] {
            if let Some(g) = f.fields(src) {
                let v = native_object(e, vm, "UnityEngine.Gradient", g)?;
                set_struct_field(vm, &mut s, ty, dst, v)?;
            }
        }
    }
    Ok(Value::Struct(Box::new(s)))
}

fn collect_refs(v: &Value, out: &mut Vec<ObjectRef>) {
    match v {
        Value::Object(o) => out.push(*o),
        Value::Struct(s) => {
            for (_, f) in s.fields.iter() {
                collect_refs(f, out);
            }
        }
        _ => {}
    }
}

fn get_value(e: &Engine, vm: &mut Runtime, ps: i32, module: &str, prop: &str, key_suffix: &str, ty: &TypeHandle) -> R<Value> {
    if let Some(axis) = lifetime_axis_multiplier(module, prop) {
        let curve_ty = e.managed_type(vm, "UnityEngine.ParticleSystem+MinMaxCurve")?;
        let Value::Struct(curve) = get_value(e, vm, ps, module, axis, key_suffix, &curve_ty)?
            else { return Err(host("particle axis is not a MinMaxCurve")); };
        let mut mode = 0;
        let mut multiplier = 0.;
        let mut constant = 0.;
        for (field, value) in curve.fields.iter() {
            match vm.assembly(field.assembly)?.field(field.token)?.name.as_str() {
                "m_Mode" => mode = value.as_i32()?,
                "m_CurveMultiplier" => multiplier = f32_arg(value)?,
                "m_ConstantMax" => constant = f32_arg(value)?,
                _ => {}
            }
        }
        return Ok(Value::F32(if matches!(mode, 1 | 2) { multiplier } else { constant }));
    }
    let key = format!("{module}.{prop}{key_suffix}");
    if let Some((v, _, _)) = e.particles()?.values.get(&(ps, key.clone())) {
        return Ok(v.clone());
    }
    let (path, multiplier) = serialized_path(module, prop);
    let (fields, _) = props::component_fields(e, ps)?;
    let initial = match props::field(&fields, &path).cloned() {
        Some(v) => from_serialized(e, vm, ty, &v, multiplier)?,
        None => None,
    };
    let v = match initial {
        Some(v) => v,
        None if prop == "enabled" => Value::I32(i32::from(module == "MainModule")),
        None => vm.default_value(ty)?,
    };
    let mut refs = Vec::new();
    collect_refs(&v, &mut refs);
    let roots = refs.into_iter().map(|o| vm.root(o)).collect::<Result<Vec<_>, _>>()?;
    e.particles()?.values.insert((ps, key), (v.clone(), roots, None));
    Ok(v)
}

fn lifetime_axis_multiplier<'a>(module: &str, prop: &'a str) -> Option<&'a str> {
    if !matches!(module, "ForceOverLifetimeModule" | "VelocityOverLifetimeModule" | "RotationOverLifetimeModule") {
        return None;
    }
    prop.strip_suffix("Multiplier").filter(|axis| matches!(*axis, "x" | "y" | "z"))
}

fn set_value(e: &Engine, vm: &mut Runtime, ps: i32, module: &str, prop: &str, key_suffix: &str, v: Value) -> R<()> {
    if let Some(axis) = lifetime_axis_multiplier(module, prop) {
        let ty = e.managed_type(vm, "UnityEngine.ParticleSystem+MinMaxCurve")?;
        let Value::Struct(mut curve) = get_value(e, vm, ps, module, axis, key_suffix, &ty)?
            else { return Err(host("particle axis is not a MinMaxCurve")); };
        set_struct_field(vm, &mut curve, &ty, "m_CurveMultiplier", v.clone())?;
        set_struct_field(vm, &mut curve, &ty, "m_ConstantMax", v)?;
        return set_value(e, vm, ps, module, axis, key_suffix, Value::Struct(curve));
    }
    let mut refs = Vec::new();
    collect_refs(&v, &mut refs);
    let roots = refs.into_iter().map(|o| vm.root(o)).collect::<Result<Vec<_>, _>>()?;
    let mut p = e.particles()?;
    p.values_revision += 1;
    let revision = p.values_revision;
    p.values.insert((ps, format!("{module}.{prop}{key_suffix}")), (v, roots, Some(revision)));
    Ok(())
}

/// The ParticleSystem a module accessor addresses.
fn owner(e: &Engine, vm: &mut Runtime, first: &Value, by_module: bool) -> R<Option<i32>> {
    if !by_module {
        return Ok(e.world()?.try_id(first));
    }
    let v = crate::native::math::deref(vm, first)?;
    let Value::Struct(s) = v else { return Ok(None) };
    for (f, value) in s.fields.iter() {
        if vm.assembly(f.assembly)?.field(f.token)?.name == "m_ParticleSystem" {
            return Ok(e.world()?.try_id(value));
        }
    }
    Ok(None)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    rest::install(vm, e);
    on(vm, e, PS, &["Play"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let now = e.clock()?.time;
        for s in systems(e, id, bool_arg(&a[1])?)? {
            set_playback(e, s, |p| {
                if !p.playing || !p.emitting {
                    p.origin = now - f64::from(if p.paused { p.paused_time } else { 0.0 });
                }
                p.playing = true;
                p.paused = false;
                p.emitting = true;
            })?;
        }
        Ok(None)
    });
    on(vm, e, PS, &["Stop"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        // ParticleSystemStopBehavior: 0 StopEmittingAndClear, 1 StopEmitting.
        let clear = a[2].as_i32()? == 0;
        for s in systems(e, id, bool_arg(&a[1])?)? {
            set_playback(e, s, |p| {
                p.playing = false;
                p.emitting = false;
                p.paused = false;
                p.paused_time = 0.0;
                if clear {
                    p.restarts += 1;
                }
            })?;
        }
        Ok(None)
    });
    on(vm, e, PS, &["Pause"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        for s in systems(e, id, bool_arg(&a[1])?)? {
            let t = sim_time(e, s)?;
            set_playback(e, s, |p| {
                p.paused = true;
                p.paused_time = t;
            })?;
        }
        Ok(None)
    });
    on(vm, e, PS, &["Clear"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        for s in systems(e, id, bool_arg(&a[1])?)? {
            set_playback(e, s, |p| p.restarts += 1)?;
        }
        Ok(None)
    });
    on(vm, e, PS, &["IsAlive"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mut alive = false;
        for s in systems(e, id, bool_arg(&a[1])?)? {
            alive |= playback(e, s)?.playing;
        }
        Ok(Some(Value::I32(i32::from(alive))))
    });
    for (name, which) in [("get_isPlaying", 0u8), ("get_isEmitting", 1), ("get_isStopped", 2), ("get_isPaused", 3)] {
        on(vm, e, PS, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let p = playback(e, id)?;
            Ok(Some(Value::I32(i32::from(match which {
                0 => p.playing && !p.paused,
                1 => p.emitting && !p.paused,
                2 => !p.playing,
                _ => p.paused,
            }))))
        });
    }
    on(vm, e, PS, &["get_time"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(sim_time(e, id)?)))
    });
    on(vm, e, PS, &["set_time"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let t = f32_arg(&a[1])?;
        let now = e.clock()?.time;
        set_playback(e, id, |p| {
            p.origin = now - f64::from(t);
            p.paused_time = t;
        })?;
        Ok(None)
    });
    on(vm, e, PS, &["Simulate"], 4, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let t = f32_arg(&a[1])?;
        let restart = bool_arg(&a[3])?;
        for s in systems(e, id, bool_arg(&a[2])?)? {
            let base = if restart { 0.0 } else { sim_time(e, s)? };
            set_playback(e, s, |p| {
                p.paused = true;
                p.paused_time = base + t;
                if restart {
                    p.restarts += 1;
                }
            })?;
        }
        Ok(None)
    });
    on(vm, e, PS, &["get_particleCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(live(e, id)?.len() as i32)))
    });
    for arity in [1usize, 2, 3] {
        on(vm, e, PS, &["GetParticles"], arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let Value::Object(array) = a[1] else { return Err(host("GetParticles: null particle array")) };
            let capacity = vm.array_values(&a[1])?.len();
            // A negative size (2019 wrappers pass -1) means the whole array.
            let size = match arity { 1 => capacity, _ => usize::try_from(a[2].as_i32()?).map_or(capacity, |n| n.min(capacity)) };
            let offset = if arity == 3 { a[3].as_i32()?.max(0) as usize } else { 0 };
            let particles = live(e, id)?;
            let ty = particle_layout(e, vm)?;
            let mut n = 0;
            for (i, p) in particles.iter().skip(offset).take(size).enumerate() {
                let value = to_unity(e, vm, &ty, id, p)?;
                vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index: i }, value)?;
                n += 1;
            }
            Ok(Some(Value::I32(n as i32)))
        });
    }
    for arity in [1usize, 2, 3] {
        on(vm, e, PS, &["SetParticles"], arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let items = vm.array_values(&a[1])?;
            let size = match arity { 1 => items.len(), _ => usize::try_from(a[2].as_i32()?).map_or(items.len(), |n| n.min(items.len())) };
            let offset = if arity == 3 { a[3].as_i32()?.max(0) as usize } else { 0 };
            // SetParticles with an offset replaces from that index on.
            let mut list = if offset > 0 { live(e, id)?.into_iter().take(offset).collect() } else { Vec::new() };
            for item in items.iter().take(size) {
                if let Some(p) = from_unity(e, vm, id, item, list.len() as u64)? {
                    list.push(p);
                }
            }
            let restarts = playback(e, id)?.restarts;
            let mut s = e.particles()?;
            s.explicit_revision += 1;
            let revision = s.explicit_revision;
            s.explicit.insert(id, (restarts, revision, list));
            Ok(None)
        });
    }
    for arity in [1usize, 2, 3, 4] {
        on(vm, e, PS, &["TriggerSubEmitter", "Internal_TriggerSubEmitter"], arity, false, |e, _, _| {
            let first = e.particles().map(|mut p| !std::mem::replace(&mut p.reported, true)).unwrap_or(false);
            if first {
                e.warn("ParticleSystem.TriggerSubEmitter: manual sub-emitters are not converted");
            }
            Ok(None)
        });
    }
    // Emit(count) spawns with the system's own initial values. EmitParams
    // and legacy particle overrides are not applied (reported once).
    on(vm, e, PS, &["Emit_Internal"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        emit(e, id, a[1].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, PS, &["INTERNAL_CALL_Emit"], 2, true, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        emit(e, id, a[1].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, PS, &["Internal_EmitOld"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        report_params(e)?;
        emit(e, id, 1)?;
        Ok(None)
    });
    on(vm, e, PS, &["Emit_Injected", "Internal_Emit"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        report_params(e)?;
        emit(e, id, a[2].as_i32()?)?;
        Ok(None)
    });
    // Without simulated particles there are no collision events.
    const EXT: &str = "UnityEngine.ParticleSystemExtensionsImpl";
    on(vm, e, EXT, &["GetCollisionEvents"], 3, true, |_, vm, a| {
        if let Value::Object(list) = &a[2] {
            vm.list_assign(*list, Vec::new())?;
        }
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, "UnityEngine.ParticleCollisionEvent", &["InstanceIDToColliderComponent"], 1, true, |e, _, a| {
        let id = a[0].as_i32()?;
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(w.objects.contains_key(&id).then_some(id))))
    });
    on(vm, e, PS, &["SetCustomParticleDataInternal"], 2, false, |_, _, _| Ok(None));
    on(vm, e, PS, &["GetCustomParticleDataInternal"], 2, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, PS, &["EnableMeshNonUniformScaleFix", "ResetPreMappedBufferMemory"], 1, true, |_, _, _| Ok(None));
    on(vm, e, PS, &["ResetPreMappedBufferMemory"], 0, true, |_, _, _| Ok(None));

    sub_emitters::install(vm, e);
    // Module accessors (and the ParticleSystem's own legacy properties).
    let Ok(root) = e.managed_type(vm, PS) else { return };
    let mut plans = Vec::new();
    {
        let Ok(asm) = vm.assembly(root.assembly) else { return };
        let owners: Vec<u32> = std::iter::once(root.token)
            .chain(asm.nested_types.iter().filter(|(_, outer)| *outer == root.token).map(|(n, _)| *n))
            .collect();
        for t in owners {
            let Ok(def) = asm.type_def(t) else { continue };
            let module = if t == root.token { "MainModule".to_owned() } else { def.name.clone() };
            let type_name = if t == root.token { PS.to_owned() } else { format!("{PS}+{}", def.name) };
            for &m in &def.methods {
                let Ok(md) = asm.method(m) else { continue };
                if md.body.is_some() || md.flags & 0x0400 != 0 {
                    continue;
                }
                plans.push((type_name.clone(), module.clone(), md.name.clone(), md.signature.clone()));
            }
        }
    }
    let asm_id = root.assembly;
    for (type_name, module, name, sig) in plans {
        let is_static = !sig.has_this;
        let arity = sig.params.len();
        if vm.has_named_binding(&type_name, &name, arity, is_static) {
            continue;
        }
        let bare = name.trim_start_matches("INTERNAL_CALL_").trim_start_matches("INTERNAL_").trim_end_matches("_Injected");
        let (getter, prop) = if let Some(p) = bare.strip_prefix("get_").or_else(|| bare.strip_prefix("Get")) {
            (true, p)
        } else if let Some(p) = bare.strip_prefix("set_").or_else(|| bare.strip_prefix("Set")) {
            (false, p)
        } else {
            continue;
        };
        let mut prop = prop.to_owned();
        if let Some(c) = prop.get_mut(0..1) {
            c.make_ascii_lowercase();
        }
        // Owner: `this` (ParticleSystem), a ParticleSystem first parameter, or a module struct.
        let first_is_module = matches!(sig.params.first(), Some(TypeSig::ByRef(_))) && is_static && type_name != PS;
        let first_is_system = is_static && !first_is_module;
        let skip = usize::from(first_is_system || first_is_module);
        let rest = &sig.params[skip.min(sig.params.len())..];
        // Value: the return, or the last (byref) parameter; ints before it index.
        let (value_sig, out_param, extra) = if getter {
            match (&sig.return_type, rest.last()) {
                (TypeSig::Void, Some(TypeSig::ByRef(inner))) => ((**inner).clone(), true, rest.len() - 1),
                (TypeSig::Void, _) => continue,
                (r, _) => (r.clone(), false, rest.len()),
            }
        } else {
            match rest.last() {
                Some(TypeSig::ByRef(inner)) => ((**inner).clone(), false, rest.len() - 1),
                Some(s) => (s.clone(), false, rest.len() - 1),
                None => continue,
            }
        };
        let Ok(value_ty) = vm.signature_type(asm_id, &value_sig, &[], &[]) else { continue };
        let label: &'static str = Box::leak(name.into_boxed_str());
        let type_name: &'static str = Box::leak(type_name.into_boxed_str());
        let module: &'static str = Box::leak(module.into_boxed_str());
        let prop: &'static str = Box::leak(prop.into_boxed_str());
        on(vm, e, type_name, &[label], arity, is_static, move |e, vm, a| {
            let Some(ps) = owner(e, vm, &a[0], first_is_module)? else { return Ok(if getter && !out_param { Some(vm.default_value(&value_ty)?) } else { None }) };
            let start = if is_static { skip } else { 1 };
            let suffix: String = a[start..start + extra].iter().map(|v| format!("[{}]", v.as_i32().unwrap_or(0))).collect();
            if getter {
                let v = get_value(e, vm, ps, module, prop, &suffix, &value_ty)?;
                if out_param {
                    put(vm, &a[a.len() - 1], v)?;
                    return Ok(None);
                }
                Ok(Some(v))
            } else {
                let v = crate::native::math::deref(vm, &a[a.len() - 1])?;
                set_value(e, vm, ps, module, prop, &suffix, v)?;
                Ok(None)
            }
        });
    }
}

/// Playback as presented: emission on, frozen, restart epoch and the
/// normalized system time.
pub(crate) struct Presented {
    pub emitting: bool,
    pub paused: bool,
    pub restarts: u64,
    pub time: f32,
}

pub(crate) fn values_revision(e: &Engine) -> R<u64> {
    Ok(e.particles()?.values_revision)
}

fn report_params(e: &Engine) -> R<()> {
    let first = !std::mem::replace(&mut e.particles()?.emit_params_reported, true);
    if first {
        e.warn("ParticleSystem.Emit: EmitParams/particle overrides are not applied; the system's initial values are used");
    }
    Ok(())
}

fn emit(e: &Engine, id: i32, count: i32) -> R<()> {
    let restarts = playback(e, id)?.restarts;
    let mut s = e.particles()?;
    let entry = s.emitted.entry(id).or_insert((restarts, 0));
    if entry.0 != restarts {
        *entry = (restarts, 0);
    }
    entry.1 = entry.1.saturating_add(count.max(0) as u64);
    Ok(())
}

/// Scripted `Emit` total of `ps` for the current playback.
pub(crate) fn emitted(e: &Engine, ps: i32) -> R<u64> {
    let restarts = playback(e, ps)?.restarts;
    Ok(e.particles()?.emitted.get(&ps).filter(|(r, _)| *r == restarts).map_or(0, |(_, n)| *n))
}

/// Record the presented VFX system of `ps` (see `Published`).
pub(crate) fn publish(e: &Engine, ps: i32, system: &crysirror_vfx::SystemSpec, engine: glam::Mat4, unity: glam::Mat4, local: bool) -> R<()> {
    e.particles()?.published.insert(ps, Published { system: system.clone(), engine, unity, local });
    Ok(())
}

/// Script-set particles of `ps` for the current playback, with their revision.
pub(crate) fn explicit(e: &Engine, ps: i32) -> R<Option<(u64, Vec<crysirror_vfx::Particle>)>> {
    let restarts = playback(e, ps)?.restarts;
    let mut s = e.particles()?;
    match s.explicit.get(&ps) {
        Some((r, _, _)) if *r != restarts => {
            s.explicit.remove(&ps);
            Ok(None)
        }
        Some((_, revision, list)) => Ok(Some((*revision, list.clone()))),
        None => Ok(None),
    }
}

/// Unscaled-loop elapsed simulation time of `id` (seconds).
fn elapsed(e: &Engine, id: i32) -> R<f64> {
    let p = playback(e, id)?;
    if !p.playing || p.paused {
        return Ok(f64::from(p.paused_time));
    }
    let speed = props::get_num(e, id, "simulationSpeed", 1.0)?;
    Ok(((e.clock()?.time - p.origin) * speed).max(0.0))
}

/// Live particles of `id` in the engine frame: the script-set ones, else the
/// main emitter of the mirror advanced to the elapsed time.
fn live(e: &Engine, id: i32) -> R<Vec<crysirror_vfx::Particle>> {
    if let Some((_, list)) = explicit(e, id)? {
        return Ok(list);
    }
    let elapsed = elapsed(e, id)?;
    let restarts = playback(e, id)?.restarts;
    let emitted_total = emitted(e, id)?;
    let mut s = e.particles()?;
    let Some(published) = s.published.get(&id) else { return Ok(Vec::new()) };
    let (system, transform) = (published.system.clone(), published.engine);
    // Time-dependent conversions change the spec as playback advances; the
    // mirror keeps simulating across those and restarts with playback.
    let tick = 1.0 / f64::from(system.fixed_step_hz.max(1));
    let fresh = s.mirrors.get(&id).is_none_or(|m| m.restarts != restarts || m.elapsed > elapsed + tick + 1e-6 || m.system.emitters.len() != system.emitters.len());
    if fresh {
        s.mirrors.insert(id, Mirror { world: crysirror_vfx::CpuWorld::default(), elapsed: 0.0, restarts, emitted: 0, system: system.clone() });
    }
    let mirror = s.mirrors.get_mut(&id).expect("mirror");
    let mut spec = system;
    // The mirror always runs on the CPU, unpaused, at the system's own rate.
    for emitter in &mut spec.emitters {
        emitter.target = crysirror_vfx::SimulationTarget::Cpu;
    }
    if let Some(main) = spec.emitters.first_mut() {
        main.emitted = emitted_total;
    }
    spec.paused = false;
    let instance = crysirror_vfx::SystemInstance { key: id as u32 as u64, client: 1, transform: transform.to_cols_array_2d(), spec };
    // Catch-up is bounded: a looping system is in its steady state after
    // its particle lifetimes; that replay window starts at the bound.
    const CATCH_UP: f64 = 30.0;
    let mut remaining = elapsed - mirror.elapsed;
    if remaining > CATCH_UP {
        remaining = CATCH_UP;
    }
    // New emits are simulated at once: at least one fixed step runs.
    let mut target = elapsed;
    if emitted_total != mirror.emitted && remaining < tick {
        remaining = tick;
        target = mirror.elapsed + tick;
    }
    mirror.emitted = emitted_total;
    let mut snapshot = mirror.world.snapshot().clone();
    let step = mirror.world.budget().max_pending_seconds.min(1.0).max(1e-3);
    if remaining > 1e-9 || fresh {
        loop {
            let delta = remaining.min(step);
            snapshot = mirror.world.advance_seconds(std::slice::from_ref(&instance), delta).map_err(|err| host(format!("particle mirror: {err:#}")))?;
            remaining -= delta;
            if remaining <= 1e-9 {
                break;
            }
        }
        mirror.elapsed = target.max(mirror.elapsed);
    }
    let main = instance.spec.emitters.first().map(|m| m.id.clone()).unwrap_or_default();
    Ok(snapshot.emitters.iter().find(|f| f.system_key == instance.key && f.emitter_id == main).map(|f| f.particles.to_vec()).unwrap_or_default())
}

fn particle_layout(e: &Engine, vm: &mut Runtime) -> R<crate::native::math::Layout> {
    e.layouts.get(vm, "UnityEngine.ParticleSystem+Particle").or_else(|_| e.layouts.get(vm, "UnityEngine.ParticleSystem/Particle"))
}

/// The frames of `id`'s presented system, if it was published.
fn published_frame(e: &Engine, id: i32) -> R<Option<Published>> {
    Ok(e.particles()?.published.get(&id).map(|p| Published { system: crysirror_vfx::SystemSpec::default(), engine: p.engine, unity: p.unity, local: p.local }))
}

fn srgb(e: &Engine) -> R<bool> {
    Ok(e.settings()?.quality.color_space == 1)
}

/// Engine-frame position of `id`'s particle to the Unity simulation space.
fn unity_point(p: &Published, v: glam::Vec3, point: bool) -> glam::Vec3 {
    let mirror = |v: glam::Vec3| glam::Vec3::from(crate::gltf::mirror_point(v.to_array()));
    let world = if p.local { if point { p.engine.transform_point3(v) } else { p.engine.transform_vector3(v) } } else { v };
    let world = mirror(world);
    if !p.local {
        return world;
    }
    let inv = p.unity.inverse();
    if point { inv.transform_point3(world) } else { inv.transform_vector3(world) }
}

fn engine_point(p: &Published, v: glam::Vec3, point: bool) -> glam::Vec3 {
    let mirror = |v: glam::Vec3| glam::Vec3::from(crate::gltf::mirror_point(v.to_array()));
    let world = if p.local { if point { p.unity.transform_point3(v) } else { p.unity.transform_vector3(v) } } else { v };
    let world = mirror(world);
    if !p.local {
        return world;
    }
    let inv = p.engine.inverse();
    if point { inv.transform_point3(world) } else { inv.transform_vector3(world) }
}

fn to_unity(e: &Engine, vm: &mut Runtime, layout: &crate::native::math::Layout, id: i32, p: &crysirror_vfx::Particle) -> R<Value> {
    let published = {
        let s = e.particles()?;
        let pb = s.published.get(&id).ok_or_else(|| host("unpublished particle system"))?;
        Published { system: crysirror_vfx::SystemSpec::default(), engine: pb.engine, unity: pb.unity, local: pb.local }
    };
    let linear = srgb(e)?;
    let gamma = |c: f32| {
        let c = c.clamp(0., 1.);
        let c = if linear { if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1. / 2.4) - 0.055 } } else { c };
        (c * 255.).round()
    };
    let position = unity_point(&published, glam::Vec3::from(p.position), true);
    let velocity = unity_point(&published, glam::Vec3::from(p.velocity), false);
    let Value::Struct(mut s) = vm.default_value(&layout.ty)? else { return Err(host("ParticleSystem.Particle layout")) };
    for field in &layout.fields {
        let name = vm.assembly(field.assembly)?.field(field.token)?.name.clone();
        let v = match name.as_str() {
            "m_Position" => e.layouts.new_vec3(vm, position)?,
            "m_Velocity" => e.layouts.new_vec3(vm, velocity)?,
            "m_StartSize" => e.layouts.new_vec3(vm, glam::Vec3::new(p.size[0], p.size[1], p.size[0]))?,
            "m_Rotation" => e.layouts.new_vec3(vm, glam::Vec3::new(0., 0., -p.rotation))?,
            "m_AxisOfRotation" => e.layouts.new_vec3(vm, glam::Vec3::Z)?,
            "m_StartColor" => e.layouts.make(vm, "UnityEngine.Color32", &[gamma(p.color[0]), gamma(p.color[1]), gamma(p.color[2]), (p.color[3].clamp(0., 1.) * 255.).round()])?,
            "m_RandomSeed" => Value::I32(p.id as u32 as i32),
            "m_Lifetime" => Value::F32((p.lifetime - p.age).max(0.)),
            "m_StartLifetime" => Value::F32(p.lifetime),
            _ => continue,
        };
        s.fields.insert(field.clone(), v);
    }
    Ok(Value::Struct(s))
}

fn from_unity(e: &Engine, vm: &mut Runtime, id: i32, item: &Value, index: u64) -> R<Option<crysirror_vfx::Particle>> {
    let published = {
        let s = e.particles()?;
        let Some(pb) = s.published.get(&id) else { return Ok(None) };
        Published { system: crysirror_vfx::SystemSpec::default(), engine: pb.engine, unity: pb.unity, local: pb.local }
    };
    let linear = srgb(e)?;
    let Value::Struct(s) = crate::native::math::deref(vm, item)? else { return Err(host("ParticleSystem.Particle value")) };
    let mut fields = HashMap::new();
    for (f, v) in s.fields.iter() {
        fields.insert(vm.assembly(f.assembly)?.field(f.token)?.name.clone(), v.clone());
    }
    let num = |n: &str| match fields.get(n) { Some(Value::F32(v)) => *v, Some(Value::F64(v)) => *v as f32, _ => 0. };
    let (remaining, start) = (num("m_Lifetime"), num("m_StartLifetime"));
    if remaining <= 0. {
        return Ok(None);
    }
    let vec = |vm: &mut Runtime, n: &str| fields.get(n).map(|v| e.layouts.vec3(vm, v)).transpose().map(|v| v.unwrap_or(glam::Vec3::ZERO));
    let position = engine_point(&published, vec(vm, "m_Position")?, true);
    let velocity = engine_point(&published, vec(vm, "m_Velocity")?, false);
    let size = vec(vm, "m_StartSize")?;
    let rotation = vec(vm, "m_Rotation")?;
    let color = match fields.get("m_StartColor") { Some(v) => e.layouts.read(vm, "UnityEngine.Color32", v)?, None => vec![255.; 4] };
    let to_linear = |c: f32| {
        let c = c / 255.;
        if linear { if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } } else { c }
    };
    let lifetime = start.max(remaining);
    Ok(Some(crysirror_vfx::Particle {
        id: index,
        position: position.to_array(),
        previous_position: position.to_array(),
        velocity: velocity.to_array(),
        age: lifetime - remaining,
        lifetime,
        color: [to_linear(color[0]), to_linear(color[1]), to_linear(color[2]), color[3] / 255.],
        size: [size.x, size.y],
        rotation: -rotation.z,
        ribbon_id: 0,
    }))
}

pub(crate) fn presented(e: &Engine, id: i32) -> R<Presented> {
    let p = playback(e, id)?;
    let duration = props::get_num(e, id, "lengthInSec", 5.0)?.max(1e-3) as f32;
    Ok(Presented { emitting: p.playing && p.emitting, paused: p.paused, restarts: p.restarts, time: (sim_time(e, id)? / duration).clamp(0.0, 1.0) })
}

/// The serialized fields of `id` with script-assigned module values applied
/// at their serialized paths.
pub(crate) fn effective_fields(e: &Engine, vm: &mut Runtime, id: i32) -> R<Fields> {
    let (mut fields, _) = props::component_fields(e, id)?;
    // Reads can cache managed wrappers but do not write them back to the scene.
    // When two setters address the same serialized field, the last one wins.
    let mut overrides: Vec<_> = e.particles()?.values.iter()
        .filter(|((ps, _), _)| *ps == id)
        .filter_map(|((_, key), (value, _, revision))| Some(((*revision)?, key.clone(), value.clone())))
        .collect();
    overrides.sort_unstable_by_key(|(revision, _, _)| *revision);
    for (_, key, value) in overrides {
        let Some((module, prop)) = key.split_once('.') else { continue };
        // Indexed entries (bursts, sprites) keep their serialized arrays.
        if prop.contains('[') {
            continue;
        }
        let (path, multiplier) = serialized_path(module, prop);
        let Some(serialized) = to_serialized(e, vm, &value, prop)? else { continue };
        if multiplier {
            let mut existing = match props::field(&fields, &path) {
                Some(managed::Value::Struct(s)) => s.clone(),
                _ => Fields::default(),
            };
            props::set_field(&mut existing, "scalar", serialized);
            props::set_field(&mut fields, &path, managed::Value::Struct(existing));
        } else {
            props::set_field(&mut fields, &path, serialized);
        }
    }
    Ok(fields)
}

pub(crate) fn curve_fields(c: &super::values::Curve) -> Fields {
    let keys = c
        .keys
        .iter()
        .map(|k| {
            managed::Value::Struct(Fields(vec![
                ("time".into(), managed::Value::Float(f64::from(k.time))),
                ("value".into(), managed::Value::Float(f64::from(k.value))),
                ("inSlope".into(), managed::Value::Float(f64::from(k.in_tangent))),
                ("outSlope".into(), managed::Value::Float(f64::from(k.out_tangent))),
                ("weightedMode".into(), managed::Value::Int(i64::from(k.mode))),
                ("inWeight".into(), managed::Value::Float(f64::from(k.in_weight))),
                ("outWeight".into(), managed::Value::Float(f64::from(k.out_weight))),
            ]))
        })
        .collect();
    Fields(vec![
        ("m_Curve".into(), managed::Value::Array(keys)),
        ("m_PreInfinity".into(), managed::Value::Int(i64::from(c.pre))),
        ("m_PostInfinity".into(), managed::Value::Int(i64::from(c.post))),
        ("m_RotationOrder".into(), managed::Value::Int(i64::from(c.rotation_order))),
    ])
}

/// A managed module value in its serialized form.
pub(crate) fn to_serialized(e: &Engine, vm: &mut Runtime, v: &Value, prop: &str) -> R<Option<managed::Value>> {
    let bool_prop = matches!(prop, "enabled" | "loop" | "prewarm" | "playOnAwake" | "useUnscaledTime" | "startSize3D" | "startRotation3D");
    Ok(Some(match v {
        Value::I32(i) if bool_prop => managed::Value::Bool(*i != 0),
        Value::I32(i) => managed::Value::Int(i64::from(*i)),
        Value::I64(i) => managed::Value::Int(*i),
        Value::F32(x) => managed::Value::Float(f64::from(*x)),
        Value::F64(x) => managed::Value::Float(*x),
        Value::Struct(s) => {
            let name = vm.type_name(&s.ty)?;
            let named: Vec<(String, Value)> = s
                .fields
                .iter()
                .filter_map(|(f, v)| Some((vm.assembly(f.assembly).ok()?.field(f.token).ok()?.name.clone(), v.clone())))
                .collect();
            let get = |field: &str| -> Option<Value> { named.iter().find(|(n, _)| n == field).map(|(_, v)| v.clone()) };
            let num = |v: Option<Value>| v.and_then(|v| f32_arg(&v).ok()).unwrap_or(0.0);
            if name.ends_with("MinMaxCurve") {
                let mode = get("m_Mode").and_then(|v| v.as_i32().ok()).unwrap_or(0);
                let multiplier = num(get("m_CurveMultiplier"));
                let (min, max) = (num(get("m_ConstantMin")), num(get("m_ConstantMax")));
                let mut out = vec![
                    ("minMaxState".into(), managed::Value::Int(i64::from(mode))),
                    ("scalar".into(), managed::Value::Float(f64::from(if matches!(mode, 1 | 2) { multiplier } else { max }))),
                    ("minScalar".into(), managed::Value::Float(f64::from(min))),
                ];
                for (src, dst) in [("m_CurveMax", "maxCurve"), ("m_CurveMin", "minCurve")] {
                    if let Some(Value::Object(o)) = get(src)
                        && let Ok(Value::NativeInt(p)) = vm.get_field(o, "m_Ptr")
                        && let Ok(super::values::NativeValue::Curve(c)) = e.native_get(p)
                    {
                        out.push((dst.into(), managed::Value::Struct(curve_fields(&c))));
                    }
                }
                managed::Value::Struct(Fields(out))
            } else if name.ends_with("MinMaxGradient") {
                let mode = get("m_Mode").and_then(|v| v.as_i32().ok()).unwrap_or(0);
                let mut out = vec![("minMaxState".into(), managed::Value::Int(i64::from(mode)))];
                for (src, dst) in [("m_ColorMin", "minColor"), ("m_ColorMax", "maxColor")] {
                    if let Some(c) = get(src) {
                        out.push((dst.into(), managed::Value::Floats(e.layouts.read(vm, "UnityEngine.Color", &c)?)));
                    }
                }
                for (src, dst) in [("m_GradientMin", "minGradient"), ("m_GradientMax", "maxGradient")] {
                    if let Some(Value::Object(o)) = get(src)
                        && let Ok(Value::NativeInt(p)) = vm.get_field(o, "m_Ptr")
                        && let Ok(super::values::NativeValue::Gradient(g)) = e.native_get(p)
                    {
                        out.push((dst.into(), managed::Value::Struct(super::lines::gradient_fields(&g))));
                    }
                }
                managed::Value::Struct(Fields(out))
            } else if name.starts_with("UnityEngine.Vector") || name == "UnityEngine.Color" || name == "UnityEngine.Quaternion" {
                managed::Value::Floats(e.layouts.read(vm, &name, v)?)
            } else {
                return Ok(None);
            }
        }
        Value::Object(_) => match e.world()?.try_id(v) {
            Some(id) => managed::Value::PPtr(crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(id) }),
            None => return Ok(None),
        },
        Value::Null => managed::Value::PPtr(crate::PPtr::default()),
        _ => return Ok(None),
    }))
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use super::*;
    /// Pause `id` at simulation time `t` (as `Simulate(t)` does).
    pub fn freeze(e: &Engine, id: i32, t: f32) -> R<()> {
        set_playback(e, id, |p| {
            p.playing = true;
            p.paused = true;
            p.paused_time = t;
        })
    }
}
