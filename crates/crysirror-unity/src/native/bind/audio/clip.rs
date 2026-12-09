// SPDX-License-Identifier: MPL-2.0
use super::{Engine, R, Shared, bool_arg, boolean, f32_arg, host, managed, on, props, text};
use crysirror_dotnet::clr::{
    Runtime, TypeHandle, Value,
    value::{ManagedByRef, ObjectData},
};

pub(crate) struct Resident {
    pub(super) frames: i32,
    pub(super) channels: i32,
    pub(super) rate: i32,
    pub(super) samples: std::sync::Arc<Vec<f32>>,
}

const CLIP: &str = "UnityEngine.AudioClip";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        CLIP,
        &["Init_Internal", "CreateUserSound"],
        5,
        false,
        create,
    );
    // Some 2018 players still call the two-argument instance extern directly.
    let Ok(ty) = e.managed_type(vm, CLIP) else {
        return;
    };
    let Ok(assembly) = vm.assembly(ty.assembly) else {
        return;
    };
    let Ok(class) = assembly.type_def(ty.token) else {
        return;
    };
    let older = class
        .methods
        .iter()
        .filter_map(|t| assembly.method(*t).ok())
        .any(|m| {
            m.name == "SetData"
                && m.body.is_none()
                && m.signature.has_this
                && m.signature.params.len() == 2
        });
    for (name, writing) in [("GetData", false), ("SetData", true)] {
        on(
            vm,
            e,
            CLIP,
            &[name],
            if older { 2 } else { 4 },
            !older,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let array = a[1].as_object()?;
                let ObjectData::Array { elements, .. } = vm.heap.get(array)? else {
                    return Err(host("AudioClip sample buffer"));
                };
                let count = elements.len();
                if !e.audio()?.runtime_clips.contains_key(&id) {
                    let readable = props::get_num(e, id, "m_LoadType", 0.)? == 0.
                        && super::loading::request(e, id, true)?
                        && e.audio()?.runtime_clips.contains_key(&id);
                    if !readable {
                        if !writing {
                            for i in 0..count {
                                vm.write_byref(
                                    &ManagedByRef::ArrayElement { array, index: i },
                                    Value::F32(0.),
                                )?;
                            }
                        }
                        return Ok(boolean(false));
                    }
                }
                let mut audio = e.audio()?;
                let pcm = audio
                    .runtime_clips
                    .get_mut(&id)
                    .ok_or_else(|| host("AudioClip sample state"))?;
                let channels = pcm.channels as usize;
                let offset = a
                    .last()
                    .ok_or_else(|| host("missing sample offset"))?
                    .as_i32()?;
                if offset < 0 || offset >= pcm.frames {
                    return Ok(boolean(false));
                }
                let requested = if older {
                    count / channels
                } else {
                    usize::try_from(a[2].as_i32()?).map_err(|_| host("negative sample count"))?
                };
                let len = requested
                    .checked_mul(channels)
                    .filter(|&n| n <= count)
                    .ok_or_else(|| host("AudioClip buffer is too short"))?;
                let start = offset as usize * channels;
                if writing {
                    let samples = std::sync::Arc::make_mut(&mut pcm.samples);
                    for (i, v) in elements.iter().take(len).enumerate() {
                        let k = (start + i) % samples.len();
                        samples[k] = f32_arg(&v)?;
                    }
                } else {
                    for i in 0..len {
                        vm.write_byref(
                            &ManagedByRef::ArrayElement { array, index: i },
                            Value::F32(pcm.samples[(start + i) % pcm.samples.len()]),
                        )?;
                    }
                }
                Ok(boolean(true))
            },
        );
    }
}

fn create(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    let name = text(vm, &a[1])?;
    let (frames, channels, rate) = (a[2].as_i32()?, a[3].as_i32()?, a[4].as_i32()?);
    if bool_arg(&a[5])? {
        return Err(host(
            "streamed AudioClip callbacks require an audio playback cursor",
        ));
    }
    if frames <= 0 || channels <= 0 || rate <= 0 {
        return Err(host("invalid AudioClip dimensions"));
    }
    let n = (frames as usize)
        .checked_mul(channels as usize)
        .filter(|&n| n <= 2 * crysirror_core::service::MAX_PCM_FRAMES)
        .ok_or_else(|| host("resident AudioClip exceeds PCM capacity"))?;
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(n)
        .map_err(|_| host("AudioClip allocation failed"))?;
    samples.resize(n, 0.);
    e.world()?.obj_mut(id)?.name = name;
    props::update_fields(e, id, |f| {
        for (field, value) in [("m_Channels", channels), ("m_Frequency", rate)] {
            props::set_field(f, field, managed::Value::Int(i64::from(value)));
        }
        props::set_field(
            f,
            "m_Length",
            managed::Value::Float(f64::from(frames) / f64::from(rate)),
        );
    })?;
    if !vm
        .get_field(a[0].as_object()?, "m_PCMReaderCallback")?
        .is_null()
    {
        let float = TypeHandle::builtin(12);
        let array_ty = vm.sz_array_type(&float)?;
        let ty = e.managed_type(vm, CLIP)?;
        let callback =
            vm.find_method_by_signature(&ty, "InvokePCMReaderCallback_Internal", &[array_ty])?;
        let zero = Value::F32(0.);
        vm.heap.check_array_allocation(n, 1, &zero)?;
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(n)
            .map_err(|_| host("PCM callback allocation failed"))?;
        buffer.resize(n, zero);
        let buf = vm.new_array(float, buffer)?;
        let _root = vm.root(buf)?;
        vm.invoke(callback, &[a[0].clone(), Value::Object(buf)])?;
        let ObjectData::Array { elements, .. } = vm.heap.get(buf)? else {
            return Err(host("invalid PCM callback buffer"));
        };
        for (s, v) in samples.iter_mut().zip(elements.iter()) {
            *s = f32_arg(&v)?;
        }
    }
    e.audio()?.runtime_clips.insert(
        id,
        Resident {
            frames,
            channels,
            rate,
            samples: std::sync::Arc::new(samples),
        },
    );
    Ok(None)
}
