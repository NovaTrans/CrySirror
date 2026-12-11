// SPDX-License-Identifier: MPL-2.0
//! Avatar queries over the serialized human skeleton: a human bone's
//! skeleton node (`m_Human.data.m_HumanBoneIndex`) selects its axes
//! (`m_Skeleton.data.m_Node[].m_AxesId` → `m_AxesArray[]`) with the pre and
//! post rotations, limit signs and length. Bones without a node or axes
//! report identity rotations and zero vectors/lengths. 2019.4 passes native
//! bone indices to the Internal_* calls; 2017.4 passes HumanBodyBones.
use super::*;
use crate::managed;
use glam::{Quat, Vec3};

fn ints(v: Option<&managed::Value>) -> Vec<i64> {
    match v {
        Some(managed::Value::Array(items)) => items.iter().map(|i| props::num(Some(i)).unwrap_or(-1.0) as i64).collect(),
        _ => Vec::new(),
    }
}

/// The axes record of a native human bone.
fn axes(f: &managed::Fields, bone: usize) -> Option<managed::Fields> {
    let node = *ints(props::field(f, "m_Avatar.m_Human.data.m_HumanBoneIndex")).get(bone)?;
    let node = usize::try_from(node).ok()?;
    let Some(managed::Value::Array(nodes)) = props::field(f, "m_Avatar.m_Human.data.m_Skeleton.data.m_Node") else { return None };
    let managed::Value::Struct(n) = nodes.get(node)? else { return None };
    let axes_id = usize::try_from(props::num(props::field(n, "m_AxesId"))? as i64).ok()?;
    let Some(managed::Value::Array(all)) = props::field(f, "m_Avatar.m_Human.data.m_Skeleton.data.m_AxesArray") else { return None };
    match all.get(axes_id)? {
        managed::Value::Struct(a) => Some(a.clone()),
        _ => None,
    }
}

fn quat(a: &managed::Fields, name: &str) -> Quat {
    props::floats(props::field(a, name), 4).map_or(Quat::IDENTITY, |q| Quat::from_xyzw(q[0], q[1], q[2], q[3]))
}

fn bone(id: i32, mono: bool) -> Option<usize> {
    if mono {
        crate::humanoid::from_mono(id)
    } else {
        usize::try_from(id).ok().filter(|&b| b < crate::humanoid::BONES)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const AV: &str = "UnityEngine.Avatar";
    fn fields(e: &Engine, v: &Value) -> R<managed::Fields> {
        let id = e.world()?.id(v)?;
        Ok(props::component_fields(e, id)?.0)
    }
    on(vm, e, AV, &["get_isValid"], 0, false, |e, _, a| Ok(Some(Value::I32(i32::from(props::field(&fields(e, &a[0])?, "m_Avatar").is_some())))));
    // Editor-side tuning (muscle limits in degrees, human parameters such
    // as twist and stretch): kept on the avatar; muscle-space retargeting
    // does not consume them yet.
    on(vm, e, AV, &["SetMuscleMinMax"], 3, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (muscle, min, max) = (a[1].as_i32()?, crate::native::math::f32_arg(&a[2])?, crate::native::math::f32_arg(&a[3])?);
        props::update_fields(e, id, |f| props::set_field(f, &format!("crysirror.muscleLimit{muscle}"), managed::Value::Floats(vec![min, max])))?;
        Ok(None)
    });
    on(vm, e, AV, &["SetParameter"], 2, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (parameter, value) = (a[1].as_i32()?, crate::native::math::f32_arg(&a[2])?);
        props::update_fields(e, id, |f| props::set_field(f, &format!("crysirror.humanParameter{parameter}"), managed::Value::Float(f64::from(value))))?;
        Ok(None)
    });
    on(vm, e, AV, &["get_isHuman"], 0, false, |e, _, a| {
        Ok(Some(Value::I32(i32::from(!ints(props::field(&fields(e, &a[0])?, "m_Avatar.m_HumanSkeletonIndexArray")).is_empty()))))
    });
    for (name, mono) in [("Internal_GetAxisLength", false), ("GetAxisLength", true)] {
        on(vm, e, AV, &[name], 1, false, move |e, _, a| {
            let f = fields(e, &a[0])?;
            let len = bone(a[1].as_i32()?, mono).and_then(|b| axes(&f, b)).and_then(|x| props::num(props::field(&x, "m_Length")));
            Ok(Some(Value::F32(len.unwrap_or(0.0) as f32)))
        });
    }
    // (field, 2019 name, 2017 name)
    for (field, modern, legacy) in [("m_PreQ", "Internal_GetPreRotation_Injected", "INTERNAL_CALL_GetPreRotation"), ("m_PostQ", "Internal_GetPostRotation_Injected", "INTERNAL_CALL_GetPostRotation")] {
        let get = move |e: &Engine, vm: &mut Runtime, this: &Value, human: &Value, out: &Value, mono: bool| -> R<()> {
            let f = fields(e, this)?;
            let q = bone(human.as_i32()?, mono).and_then(|b| axes(&f, b)).map_or(Quat::IDENTITY, |x| quat(&x, field));
            let v = e.layouts.make(vm, "UnityEngine.Quaternion", &q.to_array())?;
            crate::native::math::put(vm, out, v)
        };
        on(vm, e, AV, &[modern], 2, false, move |e, vm, a| { get(e, vm, &a[0], &a[1], &a[2], false)?; Ok(None) });
        on(vm, e, AV, &[legacy], 3, true, move |e, vm, a| { get(e, vm, &a[0], &a[1], &a[2], true)?; Ok(None) });
    }
    let sign = |e: &Engine, vm: &mut Runtime, this: &Value, human: &Value, out: &Value, mono: bool| -> R<()> {
        let f = fields(e, this)?;
        let s = bone(human.as_i32()?, mono).and_then(|b| axes(&f, b)).and_then(|x| props::floats(props::field(&x, "m_Sgn"), 3)).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]));
        e.layouts.put_vec3(vm, out, s)
    };
    on(vm, e, AV, &["Internal_GetLimitSign_Injected"], 2, false, move |e, vm, a| { sign(e, vm, &a[0], &a[1], &a[2], false)?; Ok(None) });
    on(vm, e, AV, &["INTERNAL_CALL_GetLimitSign"], 3, true, move |e, vm, a| { sign(e, vm, &a[0], &a[1], &a[2], true)?; Ok(None) });
}
