// SPDX-License-Identifier: MPL-2.0
//! AudioSource, AudioClip, AudioMixer and AudioListener state. Playback
//! position follows the player clock; the session hands active voices to the
//! host's audio service.
mod clip;
pub(crate) mod loading;
pub(crate) mod output;
mod remaining;
use super::{
    on,
    props::{self, P, table},
};
use crate::managed;
use crate::native::{
    Engine, R, Shared, host,
    math::{bool_arg, boolean, f32_arg, put},
    text,
    world::{self, Kind},
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::{HashMap, HashSet};

pub(crate) const CLASS_AUDIO_SOURCE: i32 = 82;
pub(crate) const CLASS_AUDIO_CLIP: i32 = 83;

#[derive(Clone, Debug, Default)]
pub(crate) struct Voice {
    pub clip: Option<i32>,
    /// DSP time corresponding to the stored source cursor.
    pub started: f64,
    pub paused_at: Option<f64>,
    pub cursor: f64,
    pub scheduled_end: Option<f64>,
    pub one_shots: Vec<(i32, f64, f32)>,
    pub outstanding_shots: usize,
    pub playing: bool,
    pub revision: u64,
    pub stop_shots: u64,
}

impl Voice {
    fn stop_one_shots(&mut self) {
        self.stop_shots = self.stop_shots.wrapping_add(1);
        self.one_shots.clear();
        self.outstanding_shots = 0;
    }
}

#[derive(Default)]
pub(crate) struct Audio {
    pub voices: HashMap<i32, Voice>,
    pub(crate) active_sources: HashSet<i32>,
    pub mixer_values: HashMap<(i32, String), f32>,
    pub listener_volume: f32,
    pub listener_paused: bool,
    pub runtime_clips: HashMap<i32, clip::Resident>,
    pub(super) vorbis_setups: std::sync::Arc<std::sync::Mutex<HashMap<u32, Vec<u8>>>>,
    imported: HashMap<i32, loading::State>,
    retired_samples: Vec<crysirror_tasks::Task<loading::Data>>,
    sample_workers: Option<crysirror_tasks::TaskPool>,
}

impl Engine {
    pub(crate) fn audio(&self) -> R<std::sync::MutexGuard<'_, Audio>> {
        self.audio
            .try_lock()
            .map_err(|_| host("reentrant Unity audio lock"))
    }
}

impl Audio {
    pub(crate) fn forget_clip(&mut self, id: i32) {
        self.runtime_clips.remove(&id);
        if let Some(loading::State::Loading(job)) = self.imported.remove(&id) {
            job.cancel();
            self.retired_samples.push(job);
        }
    }
    pub(crate) fn new() -> Self {
        Self { listener_volume: 1., ..Self::default() }
    }
}

/// Replace runtime clip `clip`'s PCM with interleaved stereo frames.
pub(crate) fn set_runtime_stereo(e: &Engine, clip: i32, rate: u32, frames: Vec<[f32; 2]>) -> R<()> {
    let count = i32::try_from(frames.len()).map_err(|_| host("AudioClip too long"))?;
    let samples = frames.into_iter().flatten().collect();
    e.audio()?.runtime_clips.insert(clip, clip::Resident { frames: count, channels: 2, rate: rate as i32, samples: std::sync::Arc::new(samples) });
    Ok(())
}

pub(crate) fn clip_length(e: &Engine, clip: i32) -> R<f32> {
    if let Some(pcm) = e.audio()?.runtime_clips.get(&clip) {
        return Ok(pcm.frames as f32 / pcm.rate as f32);
    }
    Ok(props::get_num(e, clip, "m_Length", 0.0)? as f32)
}

fn now(e: &Engine) -> R<f64> {
    Ok(e.clock()?.realtime)
}

/// Whether a source is audible now (looping clips play until stopped).
pub(crate) fn is_playing(e: &Engine, id: i32) -> R<bool> {
    let Some(v) = e.audio()?.voices.get(&id).cloned() else {
        return Ok(false);
    };
    if v.paused_at.is_some() {
        return Ok(false);
    }
    if v.outstanding_shots != 0 {
        return Ok(true);
    }
    if !v.playing {
        return Ok(false);
    }
    let Some(clip) = v.clip else { return Ok(false) };
    let now = now(e)?;
    if v.scheduled_end.is_some_and(|end| now >= end) {
        return Ok(false);
    }
    Ok(props::get_num(e, id, "Loop", 0.0)? != 0.0
        || cursor(e, id, &v)? < f64::from(clip_length(e, clip)?))
}

fn cursor(e: &Engine, id: i32, v: &Voice) -> R<f64> {
    let elapsed = if v.playing {
        (v.paused_at.unwrap_or(now(e)?) - v.started).max(0.)
    } else {
        0.
    };
    let pos = v.cursor + elapsed * props::get_num(e, id, "m_Pitch", 1.)?;
    if let Some(clip) = v.clip {
        let len = f64::from(clip_length(e, clip)?);
        if len > 0. {
            return Ok(if props::get_num(e, id, "Loop", 0.)? != 0. {
                pos.rem_euclid(len)
            } else {
                pos.clamp(0., len)
            });
        }
    }
    Ok(pos.max(0.))
}
fn seek(e: &Engine, vm: &mut Runtime, id: i32, seconds: f64) -> R<()> {
    let clip = props::object_id(e, vm, id, "m_audioClip")?;
    let now = now(e)?;
    let mut audio = e.audio()?;
    let v = audio.voices.entry(id).or_default();
    v.clip = clip;
    v.cursor = seconds.max(0.);
    v.started = now;
    if v.paused_at.is_some() {
        v.paused_at = Some(now);
    }
    v.revision = v.revision.wrapping_add(1);
    Ok(())
}
pub(crate) fn play(e: &Engine, vm: &mut Runtime, id: i32, delay: f64) -> R<()> {
    let clip = props::object_id(e, vm, id, "m_audioClip")?;
    let t = now(e)? + delay;
    let mut a = e.audio()?;
    let v = a.voices.entry(id).or_default();
    v.revision = v.revision.wrapping_add(1);
    if v.playing || v.clip != clip {
        v.cursor = 0.;
    }
    v.clip = clip;
    v.scheduled_end = None;
    v.started = t;
    v.paused_at = None;
    v.playing = clip.is_some();
    Ok(())
}

/// Detect native AudioSource enable edges, including a scene loaded by its
/// original scripts and an existing object moved to a non-active hierarchy.
pub(crate) fn activate_sources(e: &Engine, vm: &mut Runtime) -> R<()> {
    loading::poll(e)?;
    let w = e.world()?;
    let mut active = HashSet::new();
    let mut initial = Vec::new();
    let mut audio = e.audio()?;
    for &id in w.component_ids(CLASS_AUDIO_SOURCE) {
        let Some(obj) = w.objects.get(&id) else {
            continue;
        };
        let Kind::Component(c) = &obj.kind else {
            continue;
        };
        if !c.enabled
            || !w.active_in_hierarchy(c.go)
            || w.go(c.go)?.scene == crate::native::loader::ASSET_SCENE
        {
            continue;
        }
        active.insert(id);
        if !audio.active_sources.contains(&id)
            && c.fields.bool("m_PlayOnAwake").unwrap_or(true)
            && !audio.voices.get(&id).is_some_and(|v| v.playing)
            && c.fields.pptr("m_audioClip").is_some_and(|p| !p.is_null())
        {
            initial.push(id);
        }
    }
    let old = std::mem::replace(&mut audio.active_sources, active);
    for id in old {
        if !audio.active_sources.contains(&id)
            && let Some(v) = audio.voices.get_mut(&id)
        {
            v.playing = false;
            v.stop_one_shots();
            v.cursor = 0.;
        }
    }
    drop(audio);
    drop(w);
    for id in initial {
        play(e, vm, id, 0.)?;
    }
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    const AS: &str = "UnityEngine.AudioSource";
    table(
        vm,
        e,
        AS,
        &[
            ("volume", "m_Volume", P::Float(1.0)),
            ("loop", "Loop", P::Bool(false)),
            ("playOnAwake", "m_PlayOnAwake", P::Bool(true)),
            ("mute", "Mute", P::Bool(false)),
            ("priority", "Priority", P::Int(128)),
            ("dopplerLevel", "DopplerLevel", P::Float(1.0)),
            ("minDistance", "MinDistance", P::Float(1.0)),
            ("maxDistance", "MaxDistance", P::Float(500.0)),
            ("panStereo", "Pan2D", P::Float(0.0)),
            ("rolloffMode", "rolloffMode", P::Int(0)),
            ("bypassEffects", "BypassEffects", P::Bool(false)),
            (
                "bypassListenerEffects",
                "BypassListenerEffects",
                P::Bool(false),
            ),
            ("bypassReverbZones", "BypassReverbZones", P::Bool(false)),
            (
                "ignoreListenerVolume",
                "crysirror.ignoreListenerVolume",
                P::Bool(false),
            ),
            (
                "ignoreListenerPause",
                "crysirror.ignoreListenerPause",
                P::Bool(false),
            ),
            ("spatialize", "Spatialize", P::Bool(false)),
            ("spatializeInternal", "Spatialize", P::Bool(false)),
            ("spatializePostEffects", "SpatializePostEffects", P::Bool(false)),
            ("velocityUpdateMode", "crysirror.velocityUpdateMode", P::Int(0)),
            ("outputAudioMixerGroup", "OutputAudioMixerGroup", P::Object),
        ],
    );
    for (getter, setter, static_call) in [
        ("get_pitch", "set_pitch", false),
        ("GetPitch", "SetPitch", true),
    ] {
        on(
            vm,
            e,
            AS,
            &[getter],
            usize::from(static_call),
            static_call,
            |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                Ok(Some(Value::F32(
                    props::get_num(e, id, "m_Pitch", 1.)? as f32
                )))
            },
        );
        on(
            vm,
            e,
            AS,
            &[setter],
            1 + usize::from(static_call),
            static_call,
            |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                let pitch = f32_arg(&a[1])?.clamp(-3., 3.);
                let state = e.audio()?.voices.get(&id).cloned();
                if let Some(voice) = state {
                    let now = now(e)?;
                    if now >= voice.started {
                        let pos = cursor(e, id, &voice)?;
                        if let Some(v) = e.audio()?.voices.get_mut(&id) {
                            v.cursor = pos;
                            v.started = v.paused_at.unwrap_or(now);
                        }
                    }
                }
                props::update_fields(e, id, |f| {
                    props::set_field(f, "m_Pitch", managed::Value::Float(f64::from(pitch)))
                })?;
                Ok(None)
            },
        );
    }
    on(vm, e, AS, &["get_clip"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        props::get_object(e, vm, id, "m_audioClip").map(Some)
    });
    on(vm, e, AS, &["set_clip"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::set_object(e, id, "m_audioClip", &a[1])?;
        Ok(None)
    });
    let play_now = |e: &Engine, vm: &mut Runtime, this: &Value, delay: f64| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        play(e, vm, id, delay)?;
        Ok(None)
    };
    on(vm, e, AS, &["Play"], 0, false, move |e, vm, a| {
        play_now(e, vm, &a[0], 0.0)
    });
    on(vm, e, AS, &["Play"], 1, false, move |e, vm, a| {
        if let Value::F64(time) = a[1] {
            return play_now(
                e,
                vm,
                &a[0],
                if time <= 0. {
                    -time
                } else {
                    (time - now(e)?).max(0.)
                },
            );
        }
        let samples = match &a[1] {
            Value::I64(s) => *s as f64,
            v => f64::from(v.as_i32().unwrap_or(0)),
        };
        play_now(e, vm, &a[0], samples / 44100.0)
    });
    on(vm, e, AS, &["PlayHelper"], 2, true, move |e, vm, a| {
        let samples = match &a[1] {
            Value::I64(s) => *s as f64,
            v => f64::from(v.as_i32().unwrap_or(0)),
        };
        play_now(e, vm, &a[0], samples / 44100.0)
    });
    on(vm, e, AS, &["PlayDelayed"], 1, false, move |e, vm, a| {
        play_now(e, vm, &a[0], f64::from(f32_arg(&a[1])?))
    });
    on(vm, e, AS, &["PlayScheduled"], 1, false, move |e, vm, a| {
        let Value::F64(time) = a[1] else {
            return Err(host("AudioSource DSP start time"));
        };
        play_now(e, vm, &a[0], (time - now(e)?).max(0.))
    });
    for (name, start) in [
        ("SetScheduledStartTime", true),
        ("SetScheduledEndTime", false),
    ] {
        on(vm, e, AS, &[name], 1, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let Value::F64(t) = a[1] else {
                return Err(host("AudioSource DSP deadline"));
            };
            if let Some(v) = e.audio()?.voices.get_mut(&id) {
                if start {
                    v.started = t;
                } else {
                    v.scheduled_end = Some(t);
                }
            }
            Ok(None)
        });
    }
    let shot = |e: &Engine, _: &mut Runtime, a: &[Value]| {
        let id = e.world()?.id(&a[0])?;
        let Some(clip) = e.world()?.try_id(&a[1]) else {
            return Ok(None);
        };
        let scale = f32_arg(&a[2])?;
        let t = now(e)?;
        let mut audio = e.audio()?;
        let v = audio.voices.entry(id).or_default();
        v.outstanding_shots = v.outstanding_shots.checked_add(1).ok_or_else(|| host("AudioSource one-shot count"))?;
        v.one_shots.push((clip, t, scale));
        Ok(None)
    };
    on(vm, e, AS, &["PlayOneShotHelper"], 3, true, shot);
    on(vm, e, AS, &["PlayOneShotHelper"], 2, false, shot);
    on(vm, e, AS, &["Stop"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        if let Some(v) = e.audio()?.voices.get_mut(&id) {
            v.playing = false;
            v.cursor = 0.;
            v.stop_one_shots();
        }
        Ok(None)
    });
    on(vm, e, AS, &["Stop"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        if let Some(v) = e.audio()?.voices.get_mut(&id) {
            v.playing = false;
            v.cursor = 0.;
            if bool_arg(&a[1])? {
                v.stop_one_shots();
            }
        }
        Ok(None)
    });
    let pause = |e: &Engine, this: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let t = now(e)?;
        if let Some(v) = e.audio()?.voices.get_mut(&id)
            && v.paused_at.is_none()
        {
            v.paused_at = Some(t);
        }
        Ok(None)
    };
    on(vm, e, AS, &["Pause"], 0, false, move |e, _, a| {
        pause(e, &a[0])
    });
    on(
        vm,
        e,
        AS,
        &["INTERNAL_CALL_Pause"],
        1,
        true,
        move |e, _, a| pause(e, &a[0]),
    );
    let resume = |e: &Engine, _: &mut Runtime, a: &[Value]| {
        let id = e.world()?.id(&a[0])?;
        let t = now(e)?;
        if let Some(v) = e.audio()?.voices.get_mut(&id)
            && let Some(p) = v.paused_at.take()
        {
            v.started += t - p;
        }
        Ok(None)
    };
    on(vm, e, AS, &["UnPause"], 0, false, resume);
    on(vm, e, AS, &["INTERNAL_CALL_UnPause"], 1, true, resume);
    on(vm, e, AS, &["get_isPlaying"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(is_playing(e, id)?))
    });
    for (get, set, frames) in [
        ("get_time", "set_time", false),
        ("get_timeSamples", "set_timeSamples", true),
    ] {
        on(vm, e, AS, &[get], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let v = e.audio()?.voices.get(&id).cloned().unwrap_or_default();
            let t = cursor(e, id, &v)?;
            Ok(Some(if frames {
                let rate = match v.clip {
                    Some(c) => props::get_num(e, c, "m_Frequency", 0.)?,
                    None => 0.,
                };
                Value::I32((t * rate).round() as i32)
            } else {
                Value::F32(t as f32)
            }))
        });
        on(vm, e, AS, &[set], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let seconds = if frames {
                let Some(c) = props::object_id(e, vm, id, "m_audioClip")? else {
                    return Ok(None);
                };
                f64::from(a[1].as_i32()?) / props::get_num(e, c, "m_Frequency", 44100.)?
            } else {
                f64::from(f32_arg(&a[1])?)
            };
            seek(e, vm, id, seconds)?;
            Ok(None)
        });
    }
    // Spatializer extension properties exist only with a spatializer plugin,
    // which this player does not load: the source has none.
    on(vm, e, AS, &["GetNumExtensionProperties"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, AS, &["ReadExtensionPropertyValue"], 1, false, |_, _, _| Ok(Some(Value::F32(0.0))));
    on(vm, e, AS, &["INTERNAL_CALL_ClearExtensionProperties"], 2, true, |_, _, _| Ok(None));
    on(vm, e, AS, &["INTERNAL_CALL_ReadExtensionName", "INTERNAL_CALL_ReadExtensionPropertyName"], 3, true, |e, vm, a| {
        let ty = e.managed_type(vm, "UnityEngine.PropertyName")?;
        let v = vm.default_value(&ty)?;
        crate::native::math::put(vm, &a[2], v)?;
        Ok(None)
    });
    // Sample taps of the playing clip at the voice cursor (post volume).
    // Signatures: instance (samples, channel[, window]) and static
    // (source, samples, channel[, window]); 2017.4 static (samples, channel)
    // forms belong to the listener only.
    for (names, arity, is_static, spectrum) in [
        (&["GetOutputDataHelper"][..], 2usize, false, false),
        (&["GetOutputDataHelper"], 3, true, false),
        (&["GetSpectrumDataHelper"], 3, false, true),
        (&["GetSpectrumDataHelper"], 4, true, true),
    ] {
        on(vm, e, AS, names, arity, is_static, move |e, vm, a| {
            let _ = is_static;
            let id = e.world()?.id(&a[0])?;
            let window = if spectrum { a[3].as_i32()? } else { 0 };
            tap(e, vm, &[id], &a[1], a[2].as_i32()?, spectrum.then_some(window))?;
            Ok(None)
        });
    }
    on(vm, e, AS, &["GetOutputDataHelper", "GetSpectrumDataHelper"], 2, true, |_, _, _| Ok(None));

    const AC: &str = "UnityEngine.AudioClip";
    table(
        vm,
        e,
        AC,
        &[
            ("length", "m_Length", P::Float(0.0)),
            ("channels", "m_Channels", P::Int(2)),
            ("frequency", "m_Frequency", P::Int(44100)),
            ("loadType", "m_LoadType", P::Int(0)),
            ("preloadAudioData", "m_PreloadAudioData", P::Bool(true)),
            ("loadInBackground", "m_LoadInBackground", P::Bool(false)),
            ("ambisonic", "m_Ambisonic", P::Bool(false)),
        ],
    );
    on(vm, e, AC, &["get_samples"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        if let Some(pcm) = e.audio()?.runtime_clips.get(&id) {
            return Ok(Some(Value::I32(pcm.frames)));
        }
        let len = props::get_num(e, id, "m_Length", 0.0)?;
        let freq = props::get_num(e, id, "m_Frequency", 44100.0)?;
        Ok(Some(Value::I32((len * freq) as i32)))
    });
    on(vm, e, AC, &["get_loadState"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(loading::state(e, id)?)))
    });
    on(vm, e, AC, &["get_isReadyToPlay"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(loading::state(e, id)? == 2))
    });
    on(vm, e, AC, &["LoadAudioData"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        Ok(boolean(loading::request(e, id, !f.bool("m_LoadInBackground").unwrap_or(false))?))
    });
    on(vm, e, AC, &["UnloadAudioData"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(loading::unload(e, id)?))
    });
    on(vm, e, AC, &["GetName"], 0, false, |e, vm, a| {
        let n = e.at(&a[0])?.obj()?.name.clone();
        e.string(vm, &n)
    });
    on(vm, e, AC, &["Construct_Internal"], 0, true, |e, vm, _| {
        let ty = e.managed_type(vm, AC)?;
        let obj = vm.new_object(&ty)?;
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(
            vm,
            id,
            obj,
            CLASS_AUDIO_CLIP,
            ty,
            String::new(),
            Kind::Asset(world::Asset {
                source: None,
                fields: None,
            }),
        )?;
        Ok(Some(Value::Object(obj)))
    });
    clip::install(vm, e);

    const MX: &str = "UnityEngine.Audio.AudioMixer";
    on(vm, e, MX, &["SetFloat"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = text(vm, &a[1])?;
        let v = f32_arg(&a[2])?;
        e.audio()?.mixer_values.insert((id, name), v);
        Ok(boolean(true))
    });
    on(vm, e, MX, &["GetFloat"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = text(vm, &a[1])?;
        let v = e.audio()?.mixer_values.get(&(id, name)).copied();
        put(vm, &a[2], Value::F32(v.unwrap_or(0.0)))?;
        Ok(boolean(true))
    });
    on(vm, e, MX, &["ClearFloat"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = text(vm, &a[1])?;
        Ok(boolean(
            e.audio()?.mixer_values.remove(&(id, name)).is_some(),
        ))
    });
    on(vm, e, MX, &["FindMatchingGroups"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let path = if a[1].is_null() {
            String::new()
        } else {
            text(vm, &a[1])?
        };
        let (fields, file) = props::component_fields(e, id)?;
        let mut found = Vec::new();
        // Groups are serialized assets referenced from the controller.
        let mut groups = Vec::new();
        if let Some(managed::Value::PPtr(p)) = fields.get("m_MasterGroup") {
            groups.push(*p);
        }
        for p in groups {
            if let Some(file) = file {
                let v = crate::native::loader::load_pptr(e, vm, file, p)?;
                if let Some(gid) = e.world()?.try_id(&v) {
                    let n = e.world()?.obj(gid)?.name.clone();
                    if path.is_empty()
                        || n.to_ascii_lowercase().contains(&path.to_ascii_lowercase())
                        || path.eq_ignore_ascii_case("master")
                    {
                        found.push(v);
                    }
                }
            }
        }
        let ty = e.managed_type(vm, "UnityEngine.Audio.AudioMixerGroup")?;
        Ok(Some(Value::Object(vm.new_array(ty, found)?)))
    });
    on(vm, e, MX, &["FindSnapshot"], 1, false, |_, _, _| {
        Ok(Some(Value::Null))
    });
    on(
        vm,
        e,
        MX,
        &["TransitionToSnapshot", "TransitionToSnapshotInternal"],
        2,
        false,
        |_, _, _| Ok(None),
    );
    on(
        vm,
        e,
        MX,
        &["TransitionToSnapshots"],
        3,
        false,
        |_, _, _| Ok(None),
    );
    on(
        vm,
        e,
        MX,
        &["get_outputAudioMixerGroup"],
        0,
        false,
        |_, _, _| Ok(Some(Value::Null)),
    );
    on(
        vm,
        e,
        MX,
        &["set_outputAudioMixerGroup"],
        1,
        false,
        |_, _, _| Ok(None),
    );
    on(vm, e, MX, &["get_updateMode"], 0, false, |_, _, _| {
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, MX, &["set_updateMode"], 1, false, |_, _, _| Ok(None));

    const AL: &str = "UnityEngine.AudioListener";
    on(vm, e, AL, &["get_volume"], 0, true, |e, _, _| {
        Ok(Some(Value::F32(e.audio()?.listener_volume)))
    });
    on(vm, e, AL, &["set_volume"], 1, true, |e, _, a| {
        e.audio()?.listener_volume = f32_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, AL, &["get_pause"], 0, true, |e, _, _| {
        Ok(boolean(e.audio()?.listener_paused))
    });
    on(vm, e, AL, &["set_pause"], 1, true, |e, _, a| {
        e.audio()?.listener_paused = bool_arg(&a[0])?;
        Ok(None)
    });
    // The listener taps the sum of every playing source.
    for (arity, spectrum) in [(2usize, false), (3, true)] {
        on(vm, e, AL, &[if spectrum { "GetSpectrumDataHelper" } else { "GetOutputDataHelper" }], arity, true, move |e, vm, a| {
            let ids: Vec<i32> = e.audio()?.voices.iter().filter(|(_, v)| v.playing).map(|(&id, _)| id).collect();
            let window = if spectrum { a[2].as_i32()? } else { 0 };
            tap(e, vm, &ids, &a[0], a[1].as_i32()?, spectrum.then_some(window))?;
            Ok(None)
        });
    }
    const SET: &str = "UnityEngine.AudioSettings";
    on(
        vm,
        e,
        SET,
        &["GetSpatializerPluginName", "GetAmbisonicDecoderPluginName"],
        0,
        true,
        |e, vm, _| e.string(vm, ""),
    );
    on(vm, e, SET, &["get_outputSampleRate"], 0, true, |_, _, _| {
        Ok(Some(Value::I32(48000)))
    });
    on(
        vm,
        e,
        SET,
        &["get_driverCapabilities", "get_speakerMode"],
        0,
        true,
        |_, _, _| Ok(Some(Value::I32(2))),
    );
    on(vm, e, SET, &["get_dspTime"], 0, true, |e, _, _| {
        Ok(Some(Value::F64(e.clock()?.realtime)))
    });
    let _ = (CLASS_AUDIO_SOURCE, props::INSTANCE_FILE);
    remaining::install(vm, e);
}

/// Fill `samples` with output (or, with a window, spectrum) data of the
/// given sources.
fn tap(e: &Engine, vm: &mut Runtime, ids: &[i32], samples: &Value, channel: i32, window: Option<i32>) -> R<()> {
    if samples.is_null() {
        return Ok(());
    }
    let array = samples.as_object()?;
    let n = vm.array_values(samples)?.len();
    let frames = if window.is_some() { n * 2 } else { n };
    let mut mix = vec![0f32; frames];
    for &id in ids {
        if !is_playing(e, id)? {
            continue;
        }
        let v = e.audio()?.voices.get(&id).cloned().unwrap_or_default();
        let Some(clip) = v.clip else { continue };
        let t = cursor(e, id, &v)?;
        let volume = props::get_num(e, id, "m_Volume", 1.)? as f32;
        let (_, data) = match output::tap_window(e, clip, t, frames) {
            Ok(w) => w,
            Err(err) => {
                e.warn(format!("AudioSource sample tap: {err:#}"));
                continue;
            }
        };
        let ch = usize::from(channel.clamp(0, 1) == 1);
        for (m, f) in mix.iter_mut().zip(&data) {
            *m += f[ch] * volume;
        }
    }
    let out = match window {
        None => mix,
        Some(w) => crate::native::bind::audio::spectrum(&mix, w, n),
    };
    for (index, v) in out.into_iter().take(n).enumerate() {
        vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, Value::F32(v))?;
    }
    Ok(())
}

/// Magnitudes of the first `bins` FFT bins of `x` (length 2·bins, a power of
/// two) after FFTWindow `window` (Rectangular, Triangle, Hamming, Hanning,
/// Blackman, BlackmanHarris).
pub(crate) fn spectrum(x: &[f32], window: i32, bins: usize) -> Vec<f32> {
    let n = x.len().next_power_of_two();
    let tau = std::f32::consts::TAU;
    let mut re: Vec<f32> = (0..n)
        .map(|i| {
            let v = x.get(i).copied().unwrap_or(0.0);
            let p = i as f32 / (n - 1).max(1) as f32;
            v * match window {
                1 => 1.0 - (2.0 * p - 1.0).abs(),
                2 => 0.54 - 0.46 * (tau * p).cos(),
                3 => 0.5 - 0.5 * (tau * p).cos(),
                4 => 0.42 - 0.5 * (tau * p).cos() + 0.08 * (2.0 * tau * p).cos(),
                5 => 0.35875 - 0.48829 * (tau * p).cos() + 0.14128 * (2.0 * tau * p).cos() - 0.01168 * (3.0 * tau * p).cos(),
                _ => 1.0,
            }
        })
        .collect();
    let mut im = vec![0f32; n];
    // Iterative radix-2 Cooley-Tukey.
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -tau / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
    (0..bins).map(|k| (re.get(k).copied().unwrap_or(0.0).hypot(im.get(k).copied().unwrap_or(0.0))) / bins as f32).collect()
}

#[cfg(test)]
mod spectrum_tests {
    #[test]
    fn spectrum_peaks_at_the_tone_bin() {
        let n = 256;
        let x: Vec<f32> = (0..n * 2).map(|i| (std::f32::consts::TAU * 16.0 * i as f32 / (n * 2) as f32).sin()).collect();
        let s = super::spectrum(&x, 0, n);
        let peak = (0..n).max_by(|&a, &b| s[a].total_cmp(&s[b])).unwrap();
        assert_eq!(peak, 16);
        assert!(s[16] > 10.0 * s[40]);
    }
}

/// A new resident AudioClip decoded from an encoded file (WAV/Ogg/MP3/…
/// as the shared decoder accepts), as stereo frames at the source rate.
/// Used by `DownloadHandlerAudioClip` and `WWW`.
pub(crate) fn clip_from_encoded(e: &Engine, vm: &mut Runtime, bytes: &[u8], name: &str) -> R<Value> {
    let mut source = match crysirror_audio::decoder::open_memory(std::sync::Arc::from(bytes), None) {
        Ok(s) => s,
        Err(err) => {
            e.warn(format!("AudioClip download: {err:#}"));
            return Ok(Value::Null);
        }
    };
    let rate = source.sample_rate().max(1);
    let mut samples = Vec::new();
    let mut buf = vec![[0f32; 2]; 4096];
    loop {
        let n = source.read(&mut buf).map_err(crate::native::anyhow_err)?;
        if n == 0 {
            break;
        }
        if samples.len() / 2 + n > crysirror_audio::decoder::MAX_CLIP_FRAMES {
            return Err(host("downloaded AudioClip exceeds the resident clip limit"));
        }
        for f in &buf[..n] {
            samples.extend_from_slice(f);
        }
    }
    let frames = (samples.len() / 2) as i32;
    let ty = e.managed_type(vm, "UnityEngine.AudioClip")?;
    let obj = vm.new_object(&ty)?;
    let id = {
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(vm, id, obj, CLASS_AUDIO_CLIP, ty, name.to_owned(), Kind::Asset(world::Asset { source: None, fields: None }))?;
        id
    };
    props::update_fields(e, id, |f| {
        props::set_field(f, "m_Channels", managed::Value::Int(2));
        props::set_field(f, "m_Frequency", managed::Value::Int(i64::from(rate)));
        props::set_field(f, "m_Length", managed::Value::Float(f64::from(frames) / f64::from(rate)));
    })?;
    e.audio()?.runtime_clips.insert(id, clip::Resident { frames, channels: 2, rate: rate as i32, samples: std::sync::Arc::new(samples) });
    Ok(Value::Object(obj))
}
