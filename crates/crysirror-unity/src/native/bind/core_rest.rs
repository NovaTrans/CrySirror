// SPDX-License-Identifier: MPL-2.0
//! Remaining core-object internal calls of the 2017.4–2019.4 Windows
//! players that need no subsystem of their own.
//!
//! - Contact points resolve their collider by instance id among the 3D
//!   physics colliders (`null` otherwise).
//! - Players strip static editor flags, so no object is static-batchable
//!   (as `isStatic`); a GameObject's scene culling mask is the default
//!   `1 << 63`.
//! - Coroutine and AsyncOperation finalizers release native state the
//!   CrySirror objects do not hold.
//! - `Application.Unload` ends the player like `Quit` (a standalone player
//!   is not embedded); `ForceCrash` fails visibly; user authorization
//!   requests complete at once, as `HasUserAuthorization` grants; the
//!   advertising identifier is unavailable on Windows standalone.
//! - No diagnostic switches are registered and there is no console log
//!   file to open; secondary displays have no native window parameters.
use super::props::{self, P};
use super::on;
use crate::managed::Fields;
use crate::native::math::boolean;
use crate::native::{Shared, bind::scenes::Operation, host};
use crysirror_dotnet::clr::{Runtime, Value};

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    for (ty, name) in [("UnityEngine.ContactPoint", "ColliderFromInstanceId"), ("UnityEngine.ContactPoint", "GetColliderByInstanceID")] {
        on(vm, e, ty, &[name], 1, true, |e, _, a| {
            let id = a[0].as_i32()?;
            let w = e.world()?;
            Ok(Some(w.wrapper_opt(w.physics_colliders.contains(&id).then_some(id))))
        });
    }

    const GO: &str = "UnityEngine.GameObject";
    on(vm, e, GO, &["get_isStaticBatchable"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, GO, &["get_sceneCullingMask"], 0, false, |_, _, _| Ok(Some(Value::I64(i64::MIN))));

    for ty in ["UnityEngine.Coroutine", "UnityEngine.AsyncOperation"] {
        let name = if ty.ends_with("Coroutine") { "ReleaseCoroutine" } else { "InternalDestroy" };
        // 2017.4 instance form and 2018.2+ static IntPtr form.
        on(vm, e, ty, &[name], 0, false, |_, _, _| Ok(None));
        on(vm, e, ty, &[name], 1, true, |_, _, _| Ok(None));
    }

    const A: &str = "UnityEngine.Application";
    on(vm, e, A, &["Unload"], 0, true, |e, _, _| {
        e.settings()?.quit_requested = true;
        Ok(None)
    });
    on(vm, e, A, &["ForceCrash"], 1, true, |_, _, a| Err(host(&format!("Application.ForceCrash({}) requested by the game", a[0].as_i32()?))));
    on(vm, e, A, &["RequestUserAuthorization"], 1, true, |e, vm, _| {
        let (obj, id) = e.new_operation(vm, "UnityEngine.AsyncOperation", Operation::default())?;
        e.defer_op(id)?;
        Ok(Some(Value::Object(obj)))
    });
    on(vm, e, A, &["RequestAdvertisingIdentifierAsync"], 1, true, |_, _, _| Ok(boolean(false)));
    // The licence the player was built with (BuildSettings).
    on(vm, e, A, &["HasAdvancedLicense"], 0, true, |e, _, _| {
        let (f, _) = super::auto::static_fields(e, super::auto::BUILD_SETTINGS)?;
        Ok(boolean(f.bool("m_HasPROVersion").unwrap_or(false)))
    });

    const D: &str = "UnityEngine.Debug";
    on(vm, e, D, &["GetDiagnosticSwitches"], 1, true, |_, _, _| Ok(None));
    on(vm, e, D, &["GetDiagnosticSwitch"], 1, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, D, &["SetDiagnosticSwitch"], 3, true, |_, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        Err(host(&format!("no diagnostic switch named {name}")))
    });
    on(vm, e, D, &["OpenConsoleFile"], 0, true, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.Display", &["SetParamsImpl"], 5, true, |_, _, _| Ok(None));

    // The scene's RenderSettings object (class 104).
    on(vm, e, "UnityEngine.RenderSettings", &["GetRenderSettings"], 0, true, |e, _, _| {
        let w = e.world()?;
        let id = w.order.iter().copied().find(|i| w.objects.get(i).is_some_and(|o| o.class == 104));
        Ok(Some(w.wrapper_opt(id)))
    });
    // Not rendering for a VR device.
    on(vm, e, "UnityEngine.RenderTexture", &["GetActiveVRUsage"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    // Dirty flags and default re-application serve the editor's asset
    // database; a player has nothing to save.
    const SO: &str = "UnityEngine.ScriptableObject";
    on(vm, e, SO, &["SetDirty"], 0, false, |_, _, _| Ok(None));
    on(vm, e, SO, &["INTERNAL_CALL_SetDirty", "ResetAndApplyDefaultInstances"], 1, true, |_, _, _| Ok(None));
    // Layout drivers record what they control (RectTransform editor lock).
    props::table(vm, e, "UnityEngine.RectTransform", &[("drivenByObject", "m_DrivenByObject", P::Object), ("drivenProperties", "m_DrivenProperties", P::Int(0))]);
    // `new Flare()` / 2017.4 `new TextAsset()`.
    on(vm, e, "UnityEngine.Flare", &["Internal_Create"], 1, true, |e, vm, a| {
        super::material::new_asset(e, vm, a[0].as_object()?, 121, "", Fields::default())?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.TextAsset", &["Internal_CreateTextAsset"], 1, true, |e, vm, a| {
        let mut f = Fields::default();
        f.0.push(("m_Script".into(), crate::managed::Value::String(String::new())));
        super::material::new_asset(e, vm, a[0].as_object()?, 49, "", f)?;
        Ok(None)
    });
}
