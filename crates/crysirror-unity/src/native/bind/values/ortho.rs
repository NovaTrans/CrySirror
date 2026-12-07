// SPDX-License-Identifier: MPL-2.0
use super::{Runtime, Shared, on};
use glam::Vec3;

const EPSILON: f32 = 1e-5;

// UnityPlayer 2018.2 RVAs 0x4b55b0, 0x4b5670, 0x4b5a30.
fn orthogonal(n: Vec3) -> Vec3 {
    if n.z.abs() > std::f32::consts::FRAC_1_SQRT_2 {
        Vec3::new(0.0, -n.z, n.y).normalize()
    } else {
        Vec3::new(-n.y, n.x, 0.0).normalize()
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (arity, names) in [
        (
            2,
            ["OrthoNormalize2", "INTERNAL_CALL_Internal_OrthoNormalize2"],
        ),
        (
            3,
            ["OrthoNormalize3", "INTERNAL_CALL_Internal_OrthoNormalize3"],
        ),
    ] {
        on(
            vm,
            e,
            "UnityEngine.Vector3",
            &names,
            arity,
            true,
            move |e, vm, a| {
                let n = e.layouts.vec3(vm, &a[0])?;
                let len = n.length();
                let n = if len > EPSILON { n / len } else { Vec3::X };
                e.layouts.put_vec3(vm, &a[0], n)?;
                let t = e.layouts.vec3(vm, &a[1])?;
                let t = t - n * n.dot(t);
                let len = t.length();
                // The two-vector native overload normalizes the equality case.
                let normalize = if arity == 2 {
                    !(len < EPSILON)
                } else {
                    len > EPSILON
                };
                let t = if normalize { t / len } else { orthogonal(n) };
                e.layouts.put_vec3(vm, &a[1], t)?;
                if arity == 3 {
                    let b = e.layouts.vec3(vm, &a[2])?;
                    let b = b - (n * n.dot(b) + t * t.dot(b));
                    let len = b.length();
                    let b = if len > EPSILON { b / len } else { n.cross(t) };
                    e.layouts.put_vec3(vm, &a[2], b)?;
                }
                Ok(None)
            },
        );
    }
}
