// SPDX-License-Identifier: MPL-2.0
//! Absent Steamworks (`steam_api` / `steam_api64`) bindings for standalone
//! Unity players when no Steam client is present on the host.
//!
//! `SteamAPI_RestartAppIfNecessary(0)` (`k_uAppIdInvalid`, the default in
//! Steamworks.NET's `SteamManager`) is a documented no-op returning `false`;
//! non-zero AppID relaunch checks are never spoofed and fail visibly.
//! `SteamAPI_Init` and `SteamAPI_IsSteamRunning` report the absent client
//! honestly (`false`).
use super::super::{R, Shared};
use crysirror_dotnet::clr::{Error, Runtime, Value};

fn app_id(arg: &Value) -> R<u32> {
    match arg {
        Value::I32(v) => Ok(*v as u32),
        Value::Struct(s) if s.fields.len() == 1 => {
            let v = s.fields.values().next().expect("checked len");
            Ok(v.as_i32()? as u32)
        }
        other => Err(Error::Host(format!(
            "steam_api AppId_t argument has unsupported value {other:?}"
        ))),
    }
}

pub(crate) fn install(vm: &mut Runtime, _engine: &Shared) {
    for lib in ["steam_api", "steam_api64"] {
        let _ = vm.bind_native_export(lib, "SteamAPI_RestartAppIfNecessary", |_, a| {
            let id = a
                .first()
                .ok_or_else(|| Error::Host("SteamAPI_RestartAppIfNecessary missing AppID".into()))?;
            let id = app_id(id)?;
            if id == 0 {
                Ok(Some(Value::I32(0)))
            } else {
                Err(Error::Unsupported(format!(
                    "SteamAPI_RestartAppIfNecessary({id}) requires an active Steam client"
                )))
            }
        });
        let _ = vm.bind_native_export(lib, "SteamAPI_Init", |_, _| Ok(Some(Value::I32(0))));
        let _ = vm.bind_native_export(lib, "SteamAPI_InitSafe", |_, _| Ok(Some(Value::I32(0))));
        let _ = vm.bind_native_export(lib, "SteamAPI_IsSteamRunning", |_, _| {
            Ok(Some(Value::I32(0)))
        });
        let _ = vm.bind_native_export(lib, "SteamAPI_Shutdown", |_, _| Ok(None));
        let _ = vm.bind_native_export(lib, "SteamAPI_RunCallbacks", |_, _| Ok(None));
        let _ = vm.bind_native_export(lib, "SteamAPI_ReleaseCurrentThreadMemory", |_, _| Ok(None));
    }
}
