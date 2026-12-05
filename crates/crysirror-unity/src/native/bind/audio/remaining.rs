// SPDX-License-Identifier: MPL-2.0
//! AudioSettings configuration, spatializer/extension queries and the
//! Microphone for the desktop player.
//!
//! The mixer runs at a fixed 48 kHz stereo output: a configuration asking
//! for another sample rate is refused (SetConfiguration returns false) with
//! a warning, while buffer size and voice counts are kept for read-back.
//! No spatializer, ambisonic decoder or audio extension plugin is loaded, and
//! there is no capture device, so Microphone reports no devices.
use super::*;

#[derive(Clone, Copy)]
struct Config {
    speaker_mode: i32,
    buffer: i32,
    buffers: i32,
    sample_rate: i32,
    real_voices: i32,
    virtual_voices: i32,
}

impl Default for Config {
    fn default() -> Self {
        // AudioSpeakerMode.Stereo, Unity's default "Best latency" buffer.
        Self { speaker_mode: 2, buffer: 1024, buffers: 4, sample_rate: 48000, real_voices: 32, virtual_voices: 512 }
    }
}

const RATE: i32 = 48000;

fn config() -> R<std::sync::MutexGuard<'static, Config>> {
    static C: std::sync::OnceLock<std::sync::Mutex<Config>> = std::sync::OnceLock::new();
    C.get_or_init(Default::default).lock().map_err(|_| crate::native::host("audio configuration lock"))
}

fn velocity_modes() -> R<std::sync::MutexGuard<'static, HashMap<i32, i32>>> {
    static M: std::sync::OnceLock<std::sync::Mutex<HashMap<i32, i32>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default).lock().map_err(|_| crate::native::host("audio listener lock"))
}

fn put_config(e: &Engine, vm: &mut Runtime, out: &Value) -> R<()> {
    let c = *config()?;
    let v = e.layouts.make(vm, "UnityEngine.AudioConfiguration", &[c.speaker_mode as f32, c.buffer as f32, c.sample_rate as f32, c.real_voices as f32, c.virtual_voices as f32])?;
    crate::native::math::put(vm, out, v)
}

fn set_config(e: &Engine, vm: &mut Runtime, v: &Value) -> R<bool> {
    let f = e.layouts.read(vm, "UnityEngine.AudioConfiguration", v)?;
    let rate = f[2] as i32;
    if rate != RATE && rate != 0 {
        e.warn(format!("AudioSettings: output sample rate {rate} Hz is not available (the mixer runs at {RATE} Hz)"));
        return Ok(false);
    }
    let mut c = config()?;
    c.speaker_mode = f[0] as i32;
    c.buffer = f[1] as i32;
    c.real_voices = f[3] as i32;
    c.virtual_voices = f[4] as i32;
    Ok(true)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const SET: &str = "UnityEngine.AudioSettings";
    on(vm, e, SET, &["GetConfiguration_Injected", "INTERNAL_CALL_GetConfiguration"], 1, true, |e, vm, a| { put_config(e, vm, &a[0])?; Ok(None) });
    on(vm, e, SET, &["SetConfiguration_Injected", "INTERNAL_CALL_Reset"], 1, true, |e, vm, a| Ok(boolean(set_config(e, vm, &a[0])?)));
    on(vm, e, SET, &["GetDSPBufferSize"], 2, true, |_, vm, a| {
        let c = *config()?;
        crate::native::math::put(vm, &a[0], Value::I32(c.buffer))?;
        crate::native::math::put(vm, &a[1], Value::I32(c.buffers))?;
        Ok(None)
    });
    on(vm, e, SET, &["SetDSPBufferSize"], 2, true, |_, _, a| {
        let mut c = config()?;
        c.buffer = a[0].as_i32()?;
        c.buffers = a[1].as_i32()?;
        Ok(None)
    });
    on(vm, e, SET, &["GetSampleRate", "get_outputSampleRate"], 0, true, |_, _, _| Ok(Some(Value::I32(RATE))));
    on(vm, e, SET, &["set_outputSampleRate"], 1, true, |e, _, a| {
        let rate = a[0].as_i32()?;
        if rate != RATE {
            e.warn(format!("AudioSettings.outputSampleRate = {rate}: the mixer runs at {RATE} Hz"));
        }
        Ok(None)
    });
    on(vm, e, SET, &["GetSpeakerMode", "get_speakerMode"], 0, true, |_, _, _| Ok(Some(Value::I32(config()?.speaker_mode))));
    on(vm, e, SET, &["set_speakerMode"], 1, true, |_, _, a| { config()?.speaker_mode = a[0].as_i32()?; Ok(None) });
    on(vm, e, SET, &["get_profilerCaptureFlags"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, SET, &["get_unityAudioDisabled"], 0, true, |_, _, _| Ok(boolean(false)));

    const AS: &str = "UnityEngine.AudioSource";
    // Sources are never virtualized (no voice limit is applied).
    on(vm, e, AS, &["get_isVirtual"], 0, false, |_, _, _| Ok(boolean(false)));
    for name in ["GetSpatializerFloat", "GetAmbisonicDecoderFloat"] {
        on(vm, e, AS, &[name], 2, false, |_, vm, a| {
            crate::native::math::put(vm, &a[2], Value::F32(0.0))?;
            Ok(boolean(false))
        });
    }
    on(vm, e, AS, &["SetSpatializerFloat", "SetAmbisonicDecoderFloat"], 2, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, AS, &["INTERNAL_CALL_GetNumExtensionPropertiesForThisExtension"], 2, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, AS, &["INTERNAL_CALL_ReadExtensionProperty"], 4, true, |_, _, _| Ok(boolean(false)));

    const AL: &str = "UnityEngine.AudioListener";
    on(vm, e, AL, &["get_velocityUpdateMode"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(*velocity_modes()?.get(&id).unwrap_or(&0)))) });
    on(vm, e, AL, &["set_velocityUpdateMode"], 1, false, |e, _, a| { let id = e.world()?.id(&a[0])?; velocity_modes()?.insert(id, a[1].as_i32()?); Ok(None) });
    on(vm, e, AL, &["GetNumExtensionProperties"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, AL, &["INTERNAL_CALL_GetNumExtensionPropertiesForThisExtension"], 2, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, AL, &["INTERNAL_CALL_ReadExtensionProperty"], 4, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, AL, &["INTERNAL_CALL_ClearExtensionProperties"], 2, true, |_, _, _| Ok(None));
    for name in ["INTERNAL_CALL_ReadExtensionName", "INTERNAL_CALL_ReadExtensionPropertyName"] {
        on(vm, e, AL, &[name], 3, true, |_, _, a| Err(crate::native::host(format!("AudioListener extension index {} out of range (0 extension properties)", a[1].as_i32()?))));
    }
    on(vm, e, AL, &["ReadExtensionPropertyValue"], 1, false, |_, _, a| Err(crate::native::host(format!("AudioListener extension index {} out of range (0 extension properties)", a[1].as_i32()?))));

    const MIC: &str = "UnityEngine.Microphone";
    on(vm, e, MIC, &["get_devices"], 0, true, |_, vm, _| Ok(Some(crate::player_bindings::string_array(vm, std::iter::empty())?)));
    on(vm, e, MIC, &["Start", "StartRecord"], 4, true, |e, _, _| {
        e.warn("Microphone.Start: no microphone device is available");
        Ok(Some(Value::Null))
    });
    on(vm, e, MIC, &["End", "EndRecord"], 1, true, |_, _, _| Ok(None));
    on(vm, e, MIC, &["IsRecording"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, MIC, &["GetPosition", "GetRecordPosition"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, MIC, &["GetMicrophoneDeviceIDFromName"], 1, true, |_, _, _| Ok(Some(Value::I32(-1))));
    on(vm, e, MIC, &["GetDeviceCaps"], 3, true, |_, vm, a| {
        crate::native::math::put(vm, &a[1], Value::I32(0))?;
        crate::native::math::put(vm, &a[2], Value::I32(0))?;
        Ok(None)
    });
}
