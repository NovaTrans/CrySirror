// SPDX-License-Identifier: MPL-2.0
//! PhysicsModule call conventions for 2017.4, 2018.2 and 2019.4.
mod cooked;
mod bounds;
pub(crate) mod body;
mod planes;
mod geometry;
pub(crate) use cooked::MeshCache;
mod queries;
mod character;
use super::{auto, on};
use crate::native::{
    Engine, R, Shared, anyhow_err, host,
    math::{boolean, deref, f32_arg, put},
};
use crysirror_dotnet::clr::{
    Runtime, Value,
    metadata::TypeSig,
    value::{ManagedByRef, ObjectData},
};
use crysirror_physics::{Pose, Shape, ShapeQuery, SurfaceHit};
use glam::Vec3;

const COL: &str = "UnityEngine.Collider";
const PHYS: &str = "UnityEngine.Physics";
const SCENE: &str = "UnityEngine.PhysicsScene";
const HIT: &str = "UnityEngine.RaycastHit";

fn named(e: &Engine, vm: &mut Runtime, ty: &str, values: &[(&str, Value)]) -> R<Value> {
    let layout = e.layouts.get(vm, ty)?;
    let Value::Struct(mut s) = vm.default_value(&layout.ty)? else {
        return Err(host(format!("invalid {ty} layout")));
    };
    for (name, value) in values {
        let field = layout
            .fields
            .iter()
            .find(|f| {
                vm.assembly(f.assembly)
                    .and_then(|a| a.field(f.token))
                    .is_ok_and(|d| d.name == *name)
            })
            .ok_or_else(|| host(format!("{ty}.{name} missing")))?;
        s.fields.insert(field.clone(), value.clone());
    }
    Ok(Value::Struct(s))
}

pub(crate) fn member(vm: &Runtime, value: &Value, name: &str) -> R<Value> {
    let Value::Struct(s) = deref(vm, value)? else {
        return Err(host(format!("expected value type with {name}")));
    };
    for (f, v) in &s.fields {
        if vm.assembly(f.assembly)?.field(f.token)?.name == name {
            return Ok(v.clone());
        }
    }
    Err(host(format!("missing {name}")))
}

fn ray(e: &Engine, vm: &mut Runtime, value: &Value) -> R<(Vec3, Vec3)> {
    let origin = member(vm, value, "m_Origin")?;
    let direction = member(vm, value, "m_Direction")?;
    Ok((
        e.layouts.vec3(vm, &origin)?,
        e.layouts.vec3(vm, &direction)?,
    ))
}

fn hit_value(e: &Engine, vm: &mut Runtime, hit: Option<(i32, &SurfaceHit)>) -> R<Value> {
    let layout = e.layouts.get(vm, HIT)?;
    let Some((id, hit)) = hit else {
        return vm.default_value(&layout.ty);
    };
    let field = layout
        .fields
        .iter()
        .find_map(|f| {
            vm.assembly(f.assembly)
                .ok()?
                .field(f.token)
                .ok()
                .filter(|d| d.name == "m_Collider")
        })
        .ok_or_else(|| host("RaycastHit.m_Collider missing"))?;
    let collider = match field.ty {
        TypeSig::I4 => Value::I32(id),
        TypeSig::Class(_) => e.world()?.wrapper_opt(Some(id)),
        _ => return Err(host("unknown RaycastHit collider representation")),
    };
    let (face, weights) = hit.triangle.unwrap_or((u32::MAX, [1., 0., 0.]));
    let uv = e
        .layouts
        .new_vec2(vm, glam::Vec2::new(weights[1], weights[2]))?;
    let point = e.layouts.new_vec3(vm, hit.point)?;
    let normal = e.layouts.new_vec3(vm, hit.normal)?;
    named(
        e,
        vm,
        HIT,
        &[
            ("m_Point", point),
            ("m_Normal", normal),
            ("m_Distance", Value::F32(hit.distance)),
            ("m_FaceID", Value::I32(face as i32)),
            ("m_UV", uv),
            ("m_Collider", collider),
        ],
    )
}

fn results(
    e: &Engine,
    vm: &mut Runtime,
    ty: &str,
    items: Vec<Value>,
    out: Option<&Value>,
) -> R<Option<Value>> {
    if let Some(out) = out {
        if out.is_null() {
            return Ok(Some(Value::I32(0)));
        }
        let array = out.as_object()?;
        let ObjectData::Array { elements, .. } = vm.heap.get(array)? else {
            return Err(host("physics result buffer must be an array"));
        };
        let n = items.len().min(elements.len());
        for (index, v) in items.into_iter().take(n).enumerate() {
            vm.write_byref(&ManagedByRef::ArrayElement { array, index }, v)?
        }
        return Ok(Some(Value::I32(n as i32)));
    }
    let ty = e.managed_type(vm, ty)?;
    Ok(Some(Value::Object(vm.new_array(ty, items)?)))
}

fn triggers(e: &Engine, vm: &mut Runtime, v: &Value) -> R<bool> {
    match v.as_i32()? {
        0 => auto::physics_flag(e, vm, "m_QueriesHitTriggers", true),
        1 => Ok(false),
        2 => Ok(true),
        n => Err(host(format!("unknown QueryTriggerInteraction {n}"))),
    }
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    bounds::install(vm, e);
    body::install(vm, e);
    planes::install(vm, e);
    queries::install(vm, e);
    character::install(vm, e);
    on(
        vm,
        e,
        "UnityEngine.LayerMask",
        &["NameToLayer"],
        1,
        true,
        |e, vm, a| {
            let name = crate::native::text(vm, &a[0])?;
            Ok(Some(Value::I32(if name.is_empty() {
                -1
            } else {
                e.layers
                    .iter()
                    .take(32)
                    .position(|n| *n == name)
                    .map_or(-1, |n| n as i32)
            })))
        },
    );
    on(
        vm,
        e,
        "UnityEngine.LayerMask",
        &["LayerToName"],
        1,
        true,
        |e, vm, a| {
            let layer = a[0].as_i32()?;
            e.string(vm, e.layers.get(layer as usize).map_or("", String::as_str))
        },
    );
    on(
        vm,
        e,
        SCENE,
        &["IsValid_Internal_Injected"],
        1,
        true,
        |_, vm, a| Ok(boolean(member(vm, &a[0], "m_Handle")?.as_i32()? == 0)),
    );
    on(
        vm,
        e,
        PHYS,
        &[
            "INTERNAL_CALL_ComputePenetration",
            "Query_ComputePenetration_Injected",
        ],
        8,
        true,
        |e, vm, a| {
            let mut query = |args: &[Value]| {
                let id = e.world()?.id(&args[0])?;
                let pose = Pose {
                    translation: e.layouts.vec3(vm, &args[1])?,
                    rotation: e.layouts.quat(vm, &args[2])?,
                };
                geometry::at_pose(e, vm, id, Some(pose))
            };
            let left = query(&a[..3])?;
            let right = query(&a[3..6])?;
            let contact = match (left, right) {
                (Some(l), Some(r)) => l.separation(&r).map_err(anyhow_err)?,
                _ => None,
            };
            let (direction, distance) = contact.unwrap_or((Vec3::ZERO, 0.));
            e.layouts.put_vec3(vm, &a[6], direction)?;
            put(vm, &a[7], Value::F32(distance))?;
            Ok(boolean(contact.is_some()))
        },
    );
    for (name, legacy) in [
        ("INTERNAL_CALL_ClosestPoint", true),
        ("Query_ClosestPoint_Injected", false),
    ] {
        on(vm, e, PHYS, &[name], 5, true, move |e, vm, a| {
            let (c, pt, pos, rot) = if legacy { (1, 0, 2, 3) } else { (0, 3, 1, 2) };
            let id = e.world()?.id(&a[c])?;
            let point = e.layouts.vec3(vm, &a[pt])?;
            let pose = Pose {
                translation: e.layouts.vec3(vm, &a[pos])?,
                rotation: e.layouts.quat(vm, &a[rot])?,
            };
            let closest =
                geometry::at_pose(e, vm, id, Some(pose))?.map_or(point, |s| s.closest_point(point));
            e.layouts.put_vec3(vm, &a[4], closest)?;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        PHYS,
        &["get_defaultPhysicsScene_Injected"],
        1,
        true,
        |e, vm, a| {
            let scene = named(e, vm, SCENE, &[("m_Handle", Value::I32(0))])?;
            put(vm, &a[0], scene)?;
            Ok(None)
        },
    );
    // Every loaded scene shares the one physics world (handle 0).
    on(vm, e, "UnityEngine.PhysicsSceneExtensions", &["GetPhysicsScene_Internal_Injected"], 2, true, |e, vm, a| {
        let scene = named(e, vm, SCENE, &[("m_Handle", Value::I32(0))])?;
        put(vm, &a[1], scene)?;
        Ok(None)
    });
    on(vm, e, SCENE, &["IsEmpty_Internal_Injected"], 1, true, |e, _, _| Ok(crate::native::math::boolean(e.world()?.physics_colliders.is_empty())));
    // Meshes are cooked when a collider first uses them, and the backend's
    // broadphase needs no region subdivision.
    on(vm, e, PHYS, &["BakeMesh"], 2, true, |_, _, _| Ok(None));
    on(vm, e, PHYS, &["Internal_RebuildBroadphaseRegions_Injected", "INTERNAL_CALL_RebuildBroadphaseRegions"], 2, true, |_, _, _| Ok(None));
    // Joints are serialized state, not simulated: they apply no force.
    on(vm, e, "UnityEngine.Joint", &["GetCurrentForces"], 2, false, |e, vm, a| {
        e.layouts.put_vec3(vm, &a[1], glam::Vec3::ZERO)?;
        e.layouts.put_vec3(vm, &a[2], glam::Vec3::ZERO)?;
        Ok(None)
    });
    on(
        vm,
        e,
        COL,
        &["INTERNAL_get_bounds", "get_bounds_Injected"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let (lo, hi) =
                geometry::placed(e, vm, id)?.map_or((Vec3::ZERO, Vec3::ZERO), |s| s.bounds());
            let center = e.layouts.new_vec3(vm, (hi + lo) * 0.5)?;
            let extents = e.layouts.new_vec3(vm, (hi - lo) * 0.5)?;
            let bounds = named(
                e,
                vm,
                "UnityEngine.Bounds",
                &[("m_Center", center), ("m_Extents", extents)],
            )?;
            put(vm, &a[1], bounds)?;
            Ok(None)
        },
    );
    for (name, is_static, bounds, with_distance) in [
        ("ClosestPoint_Injected", false, false, false),
        ("INTERNAL_CALL_ClosestPoint", true, false, false),
        ("Internal_ClosestPointOnBounds_Injected", false, true, true),
        ("INTERNAL_CALL_ClosestPointOnBounds", true, true, false),
    ] {
        let arity = 2 + usize::from(is_static) + usize::from(with_distance);
        on(vm, e, COL, &[name], arity, is_static, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let p = e.layouts.vec3(vm, &a[1])?;
            let closest = geometry::placed(e, vm, id)?.map_or(p, |s| {
                if bounds {
                    let (lo, hi) = s.bounds();
                    p.clamp(lo, hi)
                } else {
                    s.closest_point(p)
                }
            });
            e.layouts.put_vec3(vm, &a[2], closest)?;
            if with_distance {
                put(vm, &a[3], Value::F32(closest.distance(p)))?
            }
            Ok(None)
        });
    }
    for (name, is_static) in [
        ("Raycast_Injected", false),
        ("INTERNAL_CALL_Internal_Raycast", true),
    ] {
        on(vm, e, COL, &[name], 4, is_static, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let (o, d) = ray(e, vm, &a[1])?;
            let max = f32_arg(&a[if is_static { 3 } else { 2 }])?;
            let backfaces = auto::physics_flag(e, vm, "m_QueriesHitBackfaces", false)?;
            let hit =
                geometry::placed(e, vm, id)?.and_then(|s| s.ray_from_outside(o, d, max, backfaces));
            let v = hit_value(e, vm, hit.as_ref().map(|h| (id, h)))?;
            put(vm, &a[if is_static { 2 } else { 4 }], v)?;
            if is_static {
                return Ok(boolean(hit.is_some()));
            }
            put(vm, &a[3], Value::I32(i32::from(hit.is_some())))?;
            Ok(None)
        });
    }
}

/// The collider a ray hits first within `distance` on `mask` layers, with
/// triggers per `Physics.queriesHitTriggers` (OnMouse event picking).
pub(crate) fn first_hit(e: &Engine, vm: &mut Runtime, origin: Vec3, direction: Vec3, distance: f32, mask: i32) -> R<Option<i32>> {
    let triggers = auto::physics_flag(e, vm, "m_QueriesHitTriggers", true)?;
    let backfaces = auto::physics_flag(e, vm, "m_QueriesHitBackfaces", false)?;
    let mut best: Option<(i32, f32)> = None;
    for id in geometry::eligible(e, mask, triggers)? {
        if let Some(hit) = geometry::placed(e, vm, id)?.and_then(|s| s.ray_from_outside(origin, direction, distance, backfaces))
            && best.is_none_or(|(_, d)| hit.distance < d)
        {
            best = Some((id, hit.distance));
        }
    }
    Ok(best.map(|(id, _)| id))
}

