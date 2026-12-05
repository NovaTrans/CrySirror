// SPDX-License-Identifier: MPL-2.0
//! The same by-reference Bounds ABI is exposed under two sets of names.
use super::{Engine, R, Shared, Vec3, boolean, member, on, put, ray};
use crysirror_dotnet::clr::{Runtime, Value};

fn vectors(e: &Engine, vm: &mut Runtime, args: &[Value]) -> R<(Vec3, Vec3, Vec3)> {
    let center = member(vm, &args[0], "m_Center")?;
    let extents = member(vm, &args[0], "m_Extents")?;
    Ok((
        e.layouts.vec3(vm, &center)?,
        e.layouts.vec3(vm, &extents)?,
        e.layouts.vec3(vm, &args[1])?,
    ))
}

fn project(center: Vec3, extents: Vec3, point: Vec3) -> (Vec3, f32) {
    let mut relative = point - center;
    let mut squared = 0.;
    for axis in 0..3 {
        let d = relative[axis];
        let e = extents[axis];
        let excess = if d < -e {
            relative[axis] = -e;
            d + e
        } else if d > e {
            relative[axis] = e;
            d - e
        } else {
            continue;
        };
        squared += excess * excess;
    }
    (
        if squared == 0. {
            point
        } else {
            center + relative
        },
        squared,
    )
}

// AI UnityPlayer RVAs 0x7b6560 -> 0x3ac540 -> 0x3ac410. The
// distance is the signed entry parameter even for a ray starting inside.
fn entry(center: Vec3, extents: Vec3, origin: Vec3, direction: Vec3) -> Option<f32> {
    let offset = center - origin;
    let mut enter = f32::NEG_INFINITY;
    let mut exit = f32::INFINITY;
    for axis in 0..3 {
        let inverse = 1. / direction[axis];
        let a = (offset[axis] - extents[axis]) * inverse;
        let b = (offset[axis] + extents[axis]) * inverse;
        let (lo, hi) = if a > b { (b, a) } else { (a, b) };
        enter = lo.max(enter);
        exit = hi.min(exit);
        if enter > exit || exit < 0. {
            return None;
        }
    }
    Some(enter)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const BOUNDS: &str = "UnityEngine.Bounds";
    on(
        vm,
        e,
        BOUNDS,
        &["Contains_Injected", "INTERNAL_CALL_Internal_Contains"],
        2,
        true,
        |e, vm, a| {
            let (c, h, p) = vectors(e, vm, a)?;
            Ok(boolean(!p.cmplt(c - h).any() && !p.cmpgt(c + h).any()))
        },
    );
    on(
        vm,
        e,
        BOUNDS,
        &[
            "ClosestPoint_Injected",
            "INTERNAL_CALL_Internal_GetClosestPoint",
        ],
        3,
        true,
        |e, vm, a| {
            let (c, h, p) = vectors(e, vm, a)?;
            e.layouts.put_vec3(vm, &a[2], project(c, h, p).0)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        BOUNDS,
        &["SqrDistance_Injected", "INTERNAL_CALL_Internal_SqrDistance"],
        2,
        true,
        |e, vm, a| {
            let (c, h, p) = vectors(e, vm, a)?;
            Ok(Some(Value::F32(project(c, h, p).1)))
        },
    );
    on(
        vm,
        e,
        BOUNDS,
        &[
            "IntersectRayAABB_Injected",
            "INTERNAL_CALL_Internal_IntersectRay",
        ],
        3,
        true,
        |e, vm, a| {
            let (origin, direction) = ray(e, vm, &a[0])?;
            let center = member(vm, &a[1], "m_Center")?;
            let extents = member(vm, &a[1], "m_Extents")?;
            let hit = entry(
                e.layouts.vec3(vm, &center)?,
                e.layouts.vec3(vm, &extents)?,
                origin,
                direction,
            );
            if let Some(distance) = hit {
                put(vm, &a[2], Value::F32(distance))?;
            }
            Ok(boolean(hit.is_some()))
        },
    );
}

#[cfg(test)]
#[test]
fn ray_distance_preserves_signed_entry_and_rejects_backward_and_parallel_misses() {
    assert_eq!(
        entry(Vec3::ZERO, Vec3::ONE, -Vec3::X * 3., Vec3::X),
        Some(2.)
    );
    assert_eq!(entry(Vec3::ZERO, Vec3::ONE, Vec3::ZERO, Vec3::X), Some(-1.));
    assert_eq!(entry(Vec3::ZERO, Vec3::ONE, Vec3::X * 3., Vec3::X), None);
    assert_eq!(entry(Vec3::ZERO, Vec3::ONE, Vec3::Y * 3., Vec3::X), None);
}
