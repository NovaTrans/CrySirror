// SPDX-License-Identifier: MPL-2.0
//! Layer identifiers and AnimatorStateInfo come from the original controller.
use super::{Engine, R, Shared, prepare};
use crate::{
    animator::{Controller, items},
    managed::Fields,
    native::{bind::on, host, math::put, text},
};
use crysirror_dotnet::clr::{Runtime, Value};

pub(super) struct LayerData {
    pub(super) mask: super::layers::Mask,
    name: String,
    states: Vec<(u32, bool)>,
}

pub(super) fn layers(fields: &Fields, controller: &Controller) -> R<Vec<LayerData>> {
    let graph = fields
        .fields("m_Controller")
        .ok_or_else(|| host("missing controller data"))?;
    let machines: Vec<_> = items(graph, "m_StateMachineArray").collect();
    let mut result = Vec::new();
    for layer in items(graph, "m_LayerArray") {
        let machine = machines
            .get(layer.int("m_StateMachineIndex").unwrap_or(0) as usize)
            .ok_or_else(|| host("invalid controller layer state machine"))?;
        let states: Vec<_> = items(machine, "m_StateConstantArray")
            .map(|s| {
                (
                    s.int("m_TagID").unwrap_or(0) as u32,
                    s.bool("m_Loop").unwrap_or(false),
                )
            })
            .collect();
        if !states.is_empty()
            && machine
                .int("m_DefaultState")
                .is_some_and(|s| s < 0 || s as usize >= states.len())
        {
            return Err(host("invalid controller default state"));
        }
        let id = layer.int("m_Binding").unwrap_or(0) as u32;
        let name = controller.names.get(&id).cloned().unwrap_or_default();
        result.push(LayerData {
            name,
            states,
            mask: super::layers::Mask::read(layer)?,
        });
    }
    Ok(result)
}

const ANIMATOR: &str = "UnityEngine.Animator";
const STATE: &str = "UnityEngine.AnimatorStateInfo";

fn state_info(e: &Engine, vm: &mut Runtime, id: i32, layer: i32, index: i32) -> R<Value> {
    let layout = e.layouts.get(vm, STATE)?;
    let Value::Struct(mut value) = vm.default_value(&layout.ty)? else {
        return Err(host("AnimatorStateInfo layout"));
    };
    if !prepare(e, id)? {
        return Ok(Value::Struct(value));
    }
    let state = e.animators()?;
    let inst = &state.instances[&id];
    let li = layer as usize;
    if index != 0 && index != 1 {
        return Err(host(format!("unsupported AnimatorStateInfo index {index}")));
    }
    let Some((i, elapsed)) = inst.playback.state_cursor(li, index == 1) else {
        return Ok(Value::Struct(value));
    };
    let Some(s) = inst.motion.controller.layers[li].states.get(i) else {
        return Ok(Value::Struct(value));
    };
    let (tag, loops) = inst.motion.layers[li].states[i];
    let length = s
        .clip
        .and_then(|c| inst.motion.length(c, &inst.params))
        .unwrap_or(0.);
    for field in &layout.fields {
        let name = &vm.assembly(field.assembly)?.field(field.token)?.name;
        let v = match name.as_str() {
            "m_Name" => Value::I32(s.name_id as i32),
            "m_Path" => Value::I32(s.path_id as i32),
            "m_FullPath" => Value::I32(s.full_path_id as i32),
            "m_NormalizedTime" => Value::F32(if length > 0. { elapsed / length } else { 0. }),
            "m_Length" => Value::F32(length),
            "m_Speed" => Value::F32(s.speed),
            "m_SpeedMultiplier" => Value::F32(1.),
            "m_Tag" => Value::I32(tag as i32),
            "m_Loop" => Value::I32(i32::from(loops)),
            _ => return Err(host(format!("unknown AnimatorStateInfo field {name}"))),
        };
        value.fields.insert(field.clone(), v);
    }
    Ok(Value::Struct(value))
}

fn clips(e: &Engine, id: i32, layer: i32, next: bool) -> R<Vec<(super::overrides::Asset, f32)>> {
    if !prepare(e, id)? {
        return Ok(Vec::new());
    }
    let state = e.animators()?;
    let inst = &state.instances[&id];
    let layer = layer as usize;
    let Some((i, _)) = inst.playback.state_cursor(layer, next) else {
        return Ok(Vec::new());
    };
    let ctrl = &inst.motion.controller;
    let Some(slot) = ctrl.layers[layer].states.get(i).and_then(|s| s.clip) else {
        return Ok(Vec::new());
    };
    let weight = inst.playback.state_weight(layer, next);
    let mut out = Vec::new();
    inst.motion
        .clip_weights(slot, &inst.params, weight, &mut out);
    Ok(out
        .into_iter()
        .filter_map(|(i, w)| {
            inst.motion
                .clip_assets
                .get(i)
                .copied()
                .flatten()
                .map(|clip| (clip, w))
        })
        .collect())
}
fn clip_info(
    e: &Engine,
    vm: &mut Runtime,
    entries: Vec<(super::overrides::Asset, f32)>,
) -> R<Vec<Value>> {
    let layout = e.layouts.get(vm, "UnityEngine.AnimatorClipInfo")?;
    let mut out = Vec::with_capacity(entries.len());
    for (clip, weight) in entries {
        let obj = clip.wrapper(e, vm)?;
        let id = e.world()?.try_id(&obj).unwrap_or(0);
        let Value::Struct(mut s) = vm.default_value(&layout.ty)? else {
            return Err(host("invalid AnimatorClipInfo"));
        };
        for f in &layout.fields {
            let v = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "m_ClipInstanceID" => Value::I32(id),
                "m_Weight" => Value::F32(weight),
                n => return Err(host(format!("unknown AnimatorClipInfo field {n}"))),
            };
            s.fields.insert(f.clone(), v);
        }
        out.push(Value::Struct(s));
    }
    Ok(out)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    super::on_twin(vm, e, &["ResolveHash"], 1, &["ResolveHashInternal"], |e, vm, a| {
        let id = super::subject(e, vm, &a[0])?;
        let hash = a[1].as_i32()? as u32;
        let name = if prepare(e, id)? {
            e.animators()?.instances[&id]
                .motion
                .controller
                .names
                .get(&hash)
                .cloned()
                .unwrap_or_default()
        } else {
            String::new()
        };
        Ok(Some(Value::Object(vm.string(&name)?)))
    });
    // These release players implement the logging-only name accessor by
    // returning the empty managed string, independent of layer/state. Its
    // native entry is RVA 0x757e40 in 2018.2 and 0x347820 in 2019.4.
    if e.unity_version == "2018.2.21f1" || e.unity_version == "2019.4.9f1" {
        on(
            vm,
            e,
            ANIMATOR,
            &["GetAnimatorStateName"],
            2,
            false,
            |_, vm, _| Ok(Some(Value::Object(vm.string("")?))),
        );
    }

    for (method, next) in [
        ("GetCurrentAnimatorClipInfo", false),
        ("GetNextAnimatorClipInfo", true),
    ] {
        let twin: &'static str = if next { "GetNextAnimatorClipInfoInternal" } else { "GetCurrentAnimatorClipInfoInternal" };
        super::on_twin(vm, e, &[method], 1, &[twin], move |e, vm, a| {
            let id = super::subject(e, vm, &a[0])?;
            let entries = clips(e, id, a[1].as_i32()?, next)?;
            let values = clip_info(e, vm, entries)?;
            let ty = e.managed_type(vm, "UnityEngine.AnimatorClipInfo")?;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        });
    }
    for (method, next) in [("GetCurrentAnimatorClipInfoCount", false), ("GetNextAnimatorClipInfoCount", true)] {
        on(vm, e, ANIMATOR, &[method], 1, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(clips(e, id, a[1].as_i32()?, next)?.len() as i32)))
        });
    }
    // Rebind drops the evaluated controller instance, so the next use binds
    // the hierarchy again and starts every layer in its default state.
    for arity in [0, 1] {
        on(vm, e, ANIMATOR, &["Rebind"], arity, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            e.animators()?.instances.remove(&id);
            Ok(None)
        });
    }
    super::on_twin(
        vm,
        e,
        &["GetAnimatorClipInfoCount"],
        2,
        &["GetAnimatorClipInfoCountInternal"],
        |e, vm, a| {
            let id = super::subject(e, vm, &a[0])?;
            Ok(Some(Value::I32(
                clips(e, id, a[1].as_i32()?, a[2].as_i32()? == 0)?.len() as i32,
            )))
        },
    );
    super::on_twin(
        vm,
        e,
        &["GetAnimatorClipInfoInternal"],
        3,
        &["GetAnimatorClipInfoInternal", "INTERNAL_CALL_GetAnimatorClipInfoInternal"],
        |e, vm, a| {
            let id = super::subject(e, vm, &a[0])?;
            let entries = clips(e, id, a[1].as_i32()?, a[2].as_i32()? == 0)?;
            let values = clip_info(e, vm, entries)?;
            vm.list_assign(a[3].as_object()?, values)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        "UnityEngine.AnimatorClipInfo",
        &["ClipInstanceToScriptingObject"],
        1,
        true,
        |e, _, a| Ok(Some(e.world()?.wrapper_opt(Some(a[0].as_i32()?)))),
    );
    super::on_twin(vm, e, &["GetLayerIndex"], 1, &["GetLayerIndexInternal"], |e, vm, a| {
        let id = super::subject(e, vm, &a[0])?;
        let name = text(vm, &a[1])?;
        let layer = if prepare(e, id)? {
            e.animators()?.instances[&id]
                .motion
                .layers
                .iter()
                .position(|l| l.name == name)
        } else {
            None
        };
        Ok(Some(Value::I32(layer.map_or(-1, |i| i as i32))))
    });
    super::on_twin(vm, e, &["GetLayerName"], 1, &["GetLayerNameInternal"], |e, vm, a| {
        let id = super::subject(e, vm, &a[0])?;
        let name = if prepare(e, id)? {
            e.animators()?.instances[&id]
                .motion
                .layers
                .get(a[1].as_i32()? as usize)
                .map(|l| l.name.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        Ok(Some(Value::Object(vm.string(&name)?)))
    });
    super::on_twin(vm, e, &["IsInTransition"], 1, &["IsInTransitionInternal"], |e, vm, a| {
        let id = super::subject(e, vm, &a[0])?;
        let yes = prepare(e, id)?
            && e.animators()?.instances[&id]
                .playback
                .state_cursor(a[1].as_i32()? as usize, true)
                .is_some();
        Ok(Some(Value::I32(i32::from(yes))))
    });
    // Unity 2017.4 returns each struct directly. 2018.2+ wrappers share
    // an out argument and select current or next with StateInfoIndex.
    for (method, index) in [
        ("GetCurrentAnimatorStateInfo", 0),
        ("GetNextAnimatorStateInfo", 1),
    ] {
        on(vm, e, ANIMATOR, &[method], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(state_info(e, vm, id, a[1].as_i32()?, index)?))
        });
    }
    on(
        vm,
        e,
        ANIMATOR,
        &["GetAnimatorStateInfo"],
        3,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let result = state_info(e, vm, id, a[1].as_i32()?, a[2].as_i32()?)?;
            put(vm, &a[3], result)?;
            Ok(None)
        },
    );
    // Transition info carries the active cross-fade's duration (seconds)
    // and progress. Transition identities are not tracked by playback, so
    // the name hashes and type are 0.
    for (owner, name, arity, is_static) in [
        (ANIMATOR, "GetAnimatorTransitionInfo", 2, false),
        (super::ACP, "GetAnimatorTransitionInfoInternal_Injected", 3, true),
    ] {
        on(vm, e, owner, &[name], arity, is_static, move |e, vm, a| {
            let id = super::subject(e, vm, &a[0])?;
            let layer = a[1].as_i32()?.max(0) as usize;
            let fade = if prepare(e, id)? { e.animators()?.instances[&id].playback.fade(layer) } else { None };
            let layout = e.layouts.get(vm, "UnityEngine.AnimatorTransitionInfo")?;
            let Value::Struct(mut value) = vm.default_value(&layout.ty)? else { return Err(host("AnimatorTransitionInfo layout")) };
            if let Some((elapsed, duration)) = fade {
                for field in &layout.fields {
                    let v = match vm.assembly(field.assembly)?.field(field.token)?.name.as_str() {
                        "m_HasFixedDuration" => Value::I32(1),
                        "m_Duration" => Value::F32(duration),
                        "m_NormalizedTime" => Value::F32(if duration > 0. { (elapsed / duration).min(1.) } else { 1. }),
                        _ => continue,
                    };
                    value.fields.insert(field.clone(), v);
                }
            }
            put(vm, &a[2], Value::Struct(value))?;
            Ok(None)
        });
    }
    for (name, index) in [("GetCurrentAnimatorStateInfoInternal_Injected", 0), ("GetNextAnimatorStateInfoInternal_Injected", 1)] {
        on(vm, e, super::ACP, &[name], 3, true, move |e, vm, a| {
            let id = super::subject(e, vm, &a[0])?;
            let result = state_info(e, vm, id, a[1].as_i32()?, index)?;
            put(vm, &a[2], result)?;
            Ok(None)
        });
    }
}
