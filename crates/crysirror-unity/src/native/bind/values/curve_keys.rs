// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::math::put;

fn index(c: &Curve, value: &Value, method: &str) -> R<usize> {
    let i = value.as_i32()?;
    if i >= 0 && (i as usize) < c.keys.len() {
        Ok(i as usize)
    } else {
        Err(crysirror_dotnet::clr::Error::Managed {
            type_name: "System.IndexOutOfRangeException".to_owned(),
            message: method.to_owned(),
            stack_trace: Vec::new(),
        })
    }
}

fn insert(c: &mut Curve, key: Key) -> Option<usize> {
    let i = c.keys.partition_point(|k| k.time < key.time);
    if c.keys.get(i).is_some_and(|k| k.time == key.time) {
        return None;
    }
    c.keys.insert(i, key);
    Some(i)
}

// AI UnityPlayer 0x4a7e00 resets the affected handle weights. Endpoint
// tangents are one-sided. Interior weight +1 uses the previous segment.
fn smooth(c: &mut Curve, i: usize, weight: f32) {
    let n = c.keys.len();
    if n < 2 {
        return;
    }
    let slope = |a: Key, b: Key| (b.value - a.value) / (b.time - a.time);
    let k = c.keys[i];
    let tangent = if i == 0 {
        slope(k, c.keys[1])
    } else if i + 1 == n {
        slope(c.keys[i - 1], k)
    } else {
        let left = c.keys[i - 1];
        let right = c.keys[i + 1];
        let incoming = if (k.time - left.time).abs() > 1e-5 {
            slope(left, k)
        } else {
            0.
        };
        let outgoing = if (right.time - k.time).abs() > 1e-5 {
            slope(k, right)
        } else {
            0.
        };
        (1. - weight) * 0.5 * outgoing + (1. + weight) * 0.5 * incoming
    };
    let k = &mut c.keys[i];
    k.in_tangent = tangent;
    k.out_tangent = tangent;
    if i > 0 {
        k.in_weight = 1. / 3.;
    }
    if i + 1 < n {
        k.out_weight = 1. / 3.;
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const AC: &str = "UnityEngine.AnimationCurve";
    // Native comparison checks handle identity before comparing even NaN keys.
    on(vm, e, AC, &["Internal_Equals"], 1, false, |e, vm, a| {
        let (p, c) = curve(e, vm, &a[0])?;
        let other = a[1].as_native_int()?;
        let equal = p == other
            || (other != 0
                && matches!(e.native_get(other)?, NativeValue::Curve(ref rhs) if c == *rhs));
        Ok(Some(Value::I32(i32::from(equal))))
    });
    on(vm, e, AC, &["GetKey_Injected"], 2, false, |e, vm, a| {
        let (_, c) = curve(e, vm, &a[0])?;
        let k = &c.keys[index(&c, &a[1], "GetKey")?];
        let value = key_value(e, vm, k)?;
        put(vm, &a[2], value)?;
        Ok(None)
    });
    on(
        vm,
        e,
        AC,
        &["INTERNAL_CALL_GetKey_Internal"],
        3,
        true,
        |e, vm, a| {
            let (_, c) = curve(e, vm, &a[0])?;
            let k = &c.keys[index(&c, &a[1], "GetKey")?];
            let value = key_value(e, vm, k)?;
            put(vm, &a[2], value)?;
            Ok(None)
        },
    );
    on(vm, e, AC, &["AddKey"], 2, false, |e, vm, a| {
        let (p, mut c) = curve(e, vm, &a[0])?;
        let k = Key {
            time: f32_arg(&a[1])?,
            value: f32_arg(&a[2])?,
            in_weight: 1. / 3.,
            out_weight: 1. / 3.,
            ..Default::default()
        };
        let Some(i) = insert(&mut c, k) else {
            return Ok(Some(Value::I32(-1)));
        };
        let last = (i + 1).min(c.keys.len() - 1);
        for j in i.saturating_sub(1)..=last {
            smooth(&mut c, j, 0.);
        }
        e.native_set(p, NativeValue::Curve(c))?;
        Ok(Some(Value::I32(i as i32)))
    });
    for (name, arity, static_method) in [
        ("AddKey_Internal_Injected", 1, false),
        ("INTERNAL_CALL_AddKey_Internal", 2, true),
    ] {
        on(vm, e, AC, &[name], arity, static_method, |e, vm, a| {
            let (p, mut c) = curve(e, vm, &a[0])?;
            let k = key_from(e, vm, &a[1])?;
            let Some(i) = insert(&mut c, k) else {
                return Ok(Some(Value::I32(-1)));
            };
            e.native_set(p, NativeValue::Curve(c))?;
            Ok(Some(Value::I32(i as i32)))
        });
    }
    for (name, arity, static_method) in [
        ("MoveKey_Injected", 2, false),
        ("INTERNAL_CALL_MoveKey", 3, true),
    ] {
        on(vm, e, AC, &[name], arity, static_method, |e, vm, a| {
            let (p, mut c) = curve(e, vm, &a[0])?;
            let i = index(&c, &a[1], "MoveKey")?;
            let mut k = key_from(e, vm, &a[2])?;
            let old = c.keys.remove(i);
            let at = c.keys.partition_point(|other| other.time < k.time);
            let near = |other: &Key| (other.time - k.time).abs() < 1e-5;
            if c.keys.get(at).is_some_and(near)
                || at
                    .checked_sub(1)
                    .and_then(|prev| c.keys.get(prev))
                    .is_some_and(near)
            {
                k.time = old.time;
            }
            let result = insert(&mut c, k).map_or(-1, |i| i as i32);
            e.native_set(p, NativeValue::Curve(c))?;
            Ok(Some(Value::I32(result)))
        });
    }
    on(vm, e, AC, &["RemoveKey"], 1, false, |e, vm, a| {
        let (p, mut c) = curve(e, vm, &a[0])?;
        let i = index(&c, &a[1], "RemoveKey")?;
        c.keys.remove(i);
        e.native_set(p, NativeValue::Curve(c))?;
        Ok(None)
    });
    on(vm, e, AC, &["SmoothTangents"], 2, false, |e, vm, a| {
        let (p, mut c) = curve(e, vm, &a[0])?;
        let i = index(&c, &a[1], "SmoothTangents")?;
        smooth(&mut c, i, f32_arg(&a[2])?);
        e.native_set(p, NativeValue::Curve(c))?;
        Ok(None)
    });
}
