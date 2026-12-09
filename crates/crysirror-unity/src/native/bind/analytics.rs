// SPDX-License-Identifier: MPL-2.0
//! Unity Analytics, performance reporting and remote settings.
//!
//! The Windows player runs these as online services. This player sends no
//! telemetry and fetches no remote configuration: event, transaction and
//! continuous-event calls return `AnalyticsResult.UnsupportedPlatform` (7),
//! the session is stopped with id/count/elapsed 0, and remote settings are
//! an empty configuration that was never updated from a server (every
//! getter returns its default). Flags games set (enabled, device stats,
//! user tracking limits, custom ids) are stored and read back, and custom
//! event data accepts values so building events behaves as in the player.
use super::on;
use crate::native::math::{bool_arg, boolean};
use crate::native::{R, Shared, host, text};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::HashMap;

const UNSUPPORTED: i32 = 7;

#[derive(Default)]
struct State {
    enabled: bool,
    device_stats: bool,
    limit_tracking: bool,
    initialize_on_startup: bool,
    performance: bool,
    custom_user: String,
    custom_device: String,
    handlers: HashMap<isize, bool>,
    events: HashMap<isize, (String, Vec<String>)>,
    next: isize,
}

fn state() -> R<std::sync::MutexGuard<'static, State>> {
    static S: std::sync::OnceLock<std::sync::Mutex<State>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default).lock().map_err(|_| host("analytics lock"))
}

fn alloc() -> R<isize> {
    let mut s = state()?;
    s.next += 1;
    Ok(s.next)
}

fn unsupported() -> R<Option<Value>> {
    Ok(Some(Value::I32(UNSUPPORTED)))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    // ---- Analytics ----
    const A: &str = "UnityEngine.Analytics.Analytics";
    on(vm, e, A, &["IsInitialized", "FlushArchivedEvents"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, A, &["ResumeInitializationInternal"], 0, true, |_, _, _| unsupported());
    on(vm, e, A, &["SendCustomEvent", "SendCustomEventName", "IsCustomEventWithLimitEnabled"], 1, true, |_, _, _| unsupported());
    on(vm, e, A, &["EnableCustomEventWithLimit"], 2, true, |_, _, _| unsupported());
    on(vm, e, A, &["IsEventWithLimitEnabled"], 3, true, |_, _, _| unsupported());
    on(vm, e, A, &["EnableEventWithLimit", "SendEventWithLimit", "SetEventWithLimitEndPoint", "SetEventWithLimitPriority"], 4, true, |_, _, _| unsupported());
    on(vm, e, A, &["QueueEvent"], 4, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, A, &["Transaction"], 6, true, |_, _, _| unsupported());
    on(vm, e, A, &["RegisterEventWithLimit", "RegisterEventsWithLimit"], 8, true, |_, _, _| unsupported());
    on(vm, e, A, &["get_configUrlInternal", "get_eventUrlInternal"], 0, true, |e, vm, _| e.string(vm, ""));
    on(vm, e, A, &["get_playerOptedOutInternal"], 0, true, |_, _, _| Ok(boolean(false)));
    for (get, set, field) in [
        ("get_enabledInternal", "set_enabledInternal", 0usize),
        ("get_deviceStatsEnabledInternal", "set_deviceStatsEnabledInternal", 1),
        ("get_limitUserTrackingInternal", "set_limitUserTrackingInternal", 2),
        ("get_initializeOnStartupInternal", "set_initializeOnStartupInternal", 3),
    ] {
        fn slot(s: &mut State, i: usize) -> &mut bool {
            match i { 0 => &mut s.enabled, 1 => &mut s.device_stats, 2 => &mut s.limit_tracking, _ => &mut s.initialize_on_startup }
        }
        on(vm, e, A, &[get], 0, true, move |_, _, _| { let mut s = state()?; Ok(boolean(*slot(&mut s, field))) });
        on(vm, e, A, &[set], 1, true, move |_, _, a| { let v = bool_arg(&a[0])?; let mut s = state()?; *slot(&mut s, field) = v; Ok(None) });
    }

    // ---- Session ----
    const SI: &str = "UnityEngine.Analytics.AnalyticsSessionInfo";
    on(vm, e, SI, &["get_sessionState"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, SI, &["get_sessionId", "get_sessionCount", "get_sessionElapsedTime"], 0, true, |_, _, _| Ok(Some(Value::I64(0))));
    on(vm, e, SI, &["get_sessionFirstRun"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, SI, &["get_userId", "get_identityTokenInternal"], 0, true, |e, vm, _| e.string(vm, ""));
    on(vm, e, SI, &["get_customUserIdInternal"], 0, true, |e, vm, _| { let v = state()?.custom_user.clone(); e.string(vm, &v) });
    on(vm, e, SI, &["get_customDeviceIdInternal"], 0, true, |e, vm, _| { let v = state()?.custom_device.clone(); e.string(vm, &v) });
    on(vm, e, SI, &["set_customUserIdInternal"], 1, true, |_, vm, a| { let v = if a[0].is_null() { String::new() } else { text(vm, &a[0])? }; state()?.custom_user = v; Ok(None) });
    on(vm, e, SI, &["set_customDeviceIdInternal"], 1, true, |_, vm, a| { let v = if a[0].is_null() { String::new() } else { text(vm, &a[0])? }; state()?.custom_device = v; Ok(None) });

    // ---- Continuous events ----
    const CE: &str = "UnityEngine.Analytics.ContinuousEvent";
    on(vm, e, CE, &["InternalRegisterCollector"], 3, true, |_, _, _| unsupported());
    on(vm, e, CE, &["InternalSetCustomEventHistogramThresholds"], 4, true, |_, _, _| unsupported());
    on(vm, e, CE, &["InternalConfigureCustomEvent"], 5, true, |_, _, _| unsupported());
    on(vm, e, CE, &["InternalSetEventHistogramThresholds"], 6, true, |_, _, _| unsupported());
    on(vm, e, CE, &["InternalConfigureEvent"], 7, true, |_, _, _| unsupported());

    // ---- CustomEventData: a name and its accepted keys ----
    const CD: &str = "UnityEngine.Analytics.CustomEventData";
    on(vm, e, CD, &["Internal_Create"], 2, true, |_, vm, a| {
        let name = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let h = alloc()?;
        state()?.events.insert(h, (name, Vec::new()));
        Ok(Some(Value::NativeInt(h)))
    });
    on(vm, e, CD, &["Internal_Destroy"], 1, true, |_, _, a| { let h = a[0].as_native_int()?; state()?.events.remove(&h); Ok(None) });
    on(vm, e, CD, &["InternalCreate"], 1, false, |_, vm, a| {
        let name = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let h = alloc()?;
        state()?.events.insert(h, (name, Vec::new()));
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(h))?;
        Ok(None)
    });
    on(vm, e, CD, &["InternalDestroy"], 0, false, |_, vm, a| {
        let h = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        state()?.events.remove(&h);
        Ok(None)
    });
    for name in ["AddBool", "AddByte", "AddChar", "AddDouble", "AddInt16", "AddInt32", "AddInt64", "AddSByte", "AddString", "AddUInt16", "AddUInt32", "AddUInt64"] {
        on(vm, e, CD, &[name], 2, false, |_, vm, a| {
            let h = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
            let key = if a[1].is_null() { return Ok(boolean(false)) } else { text(vm, &a[1])? };
            let mut s = state()?;
            let Some((_, keys)) = s.events.get_mut(&h) else { return Ok(boolean(false)) };
            if !keys.contains(&key) {
                keys.push(key);
            }
            Ok(boolean(true))
        });
    }

    // ---- UnityAnalyticsHandler (2017.4 / 2018.2) ----
    const H: &str = "UnityEngine.Analytics.UnityAnalyticsHandler";
    on(vm, e, H, &["Internal_Create"], 1, true, |_, _, _| { let h = alloc()?; state()?.handlers.insert(h, false); Ok(Some(Value::NativeInt(h))) });
    on(vm, e, H, &["Internal_Destroy"], 1, true, |_, _, a| { let h = a[0].as_native_int()?; state()?.handlers.remove(&h); Ok(None) });
    on(vm, e, H, &["InternalCreate"], 0, false, |_, vm, a| {
        let h = alloc()?;
        state()?.handlers.insert(h, false);
        vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(h))?;
        Ok(None)
    });
    on(vm, e, H, &["InternalDestroy"], 0, false, |_, vm, a| {
        let h = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        state()?.handlers.remove(&h);
        Ok(None)
    });
    on(vm, e, H, &["get_enabled"], 0, false, |_, vm, a| {
        let h = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        Ok(boolean(state()?.handlers.get(&h).copied().unwrap_or(false)))
    });
    on(vm, e, H, &["set_enabled"], 1, false, |_, vm, a| {
        let h = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        let v = bool_arg(&a[1])?;
        state()?.handlers.insert(h, v);
        Ok(None)
    });
    on(vm, e, H, &["FlushEvents", "ResumeInitialization"], 0, false, |_, _, _| unsupported());
    on(vm, e, H, &["SetUserId", "SetUserGender", "SetUserBirthYear", "SendCustomEvent", "SendCustomEventName"], 1, false, |_, _, _| unsupported());
    on(vm, e, H, &["Transaction"], 3, false, |_, _, _| unsupported());
    on(vm, e, H, &["SendEvent"], 4, false, |_, _, _| unsupported());
    on(vm, e, H, &["Transaction", "InternalTransaction"], 6, false, |_, _, _| unsupported());
    on(vm, e, H, &["RegisterEvent"], 7, false, |_, _, _| unsupported());
    for (get, set, field) in [("get_deviceStatsEnabled", "set_deviceStatsEnabled", 1usize), ("get_limitUserTracking", "set_limitUserTracking", 2), ("get_initializeOnStartup", "set_initializeOnStartup", 3)] {
        on(vm, e, H, &[get], 0, true, move |_, _, _| {
            let s = state()?;
            Ok(boolean(match field { 1 => s.device_stats, 2 => s.limit_tracking, _ => s.initialize_on_startup }))
        });
        on(vm, e, H, &[set], 1, true, move |_, _, a| {
            let v = bool_arg(&a[0])?;
            let mut s = state()?;
            match field { 1 => s.device_stats = v, 2 => s.limit_tracking = v, _ => s.initialize_on_startup = v }
            Ok(None)
        });
    }

    // ---- Performance reporting ----
    const PR: &str = "UnityEngine.Analytics.PerformanceReporting";
    on(vm, e, PR, &["get_enabled"], 0, true, |_, _, _| Ok(boolean(state()?.performance)));
    on(vm, e, PR, &["set_enabled"], 1, true, |_, _, a| { state()?.performance = bool_arg(&a[0])?; Ok(None) });
    on(vm, e, PR, &["get_graphicsInitializationFinishTime"], 0, true, |_, _, _| Ok(Some(Value::I64(0))));

    // ---- Remote settings: an empty configuration ----
    for (owner, is_static) in [("UnityEngine.RemoteSettings", true), ("UnityEngine.RemoteConfigSettings", false)] {
        let n = usize::from(!is_static);
        on(vm, e, owner, &["GetBool", "GetFloat", "GetInt", "GetLong", "GetString"], 2, is_static, move |_, _, a| Ok(Some(a[n + 1].clone())));
        on(vm, e, owner, &["GetAsScriptingObject"], 3, is_static, move |_, _, a| Ok(Some(a[n + 1].clone())));
        on(vm, e, owner, &["HasKey"], 1, is_static, |_, _, _| Ok(boolean(false)));
        on(vm, e, owner, &["GetCount"], 0, is_static, |_, _, _| Ok(Some(Value::I32(0))));
        on(vm, e, owner, &["GetKeys"], 0, is_static, |_, vm, _| Ok(Some(crate::player_bindings::string_array(vm, std::iter::empty())?)));
        on(vm, e, owner, &["WasLastUpdatedFromServer"], 0, is_static, |_, _, _| Ok(boolean(false)));
        on(vm, e, owner, &["ForceUpdate", "UseSafeLock", "ReleaseSafeLock"], 0, is_static, |_, _, _| Ok(None));
        on(vm, e, owner, &["GetSafeTopMap"], 0, is_static, |_, _, _| Ok(Some(Value::NativeInt(0))));
    }
    const RC: &str = "UnityEngine.RemoteConfigSettings";
    on(vm, e, RC, &["Internal_Create"], 2, true, |_, _, _| Ok(Some(Value::NativeInt(alloc()?))));
    on(vm, e, RC, &["Internal_Destroy", "AddSessionTag"], 1, true, |_, _, _| Ok(None));
    on(vm, e, RC, &["QueueConfig"], 4, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, RC, &["SendDeviceInfoInConfigRequest"], 0, true, |_, _, _| Ok(boolean(false)));
}
