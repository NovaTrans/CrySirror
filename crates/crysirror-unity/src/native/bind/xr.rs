// SPDX-License-Identifier: MPL-2.0
//! XR with no device and no XR provider, as the Windows player behaves
//! when no VR SDK or XR plugin is loaded (2019.4 player: every XRSettings,
//! XRDevice, Boundary and XRStats entry first reads the loaded device and
//! falls back when it is null; XR input queries search an empty device
//! list).
//!
//! Fallbacks taken from the player: numeric and boolean getters 0/false,
//! `XRDevice.fovZoomFactor` 1.0, `trackingOriginMode` 2 (Unknown),
//! `userPresence` -1 (Unsupported), device names empty, device ids at a
//! node -1 (`ulong.MaxValue`), node positions zero and rotations identity,
//! with singleton-node checks for `XRNode` values above 5. Setters do
//! nothing. Device lists, node states and feature queries are empty or
//! false, and bone, hand and eye queries fail because no device data exists.
//!
//! Subsystems and their descriptors are created only by XR providers, of
//! which there are none, so their instance calls fail visibly.
use super::on;
use crate::native::math::boolean;
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Quat, Vec3};

fn empty_list(vm: &mut Runtime, list: &Value) -> R<()> {
    if let Value::Object(l) = list {
        vm.list_assign(*l, Vec::new())?;
    }
    Ok(())
}

fn singleton_node(e: &Engine, node: i32, what: &str) -> bool {
    if node > 5 {
        e.warn(format!(
            "Calling InputTracking.{what}(XRNode) with a non-singleton node.  Please use InputTracking.GetNodeStates to retrieve variable quantity XRNode types."
        ));
        return false;
    }
    true
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    // ---- XRSettings ----
    const S: &str = "UnityEngine.XR.XRSettings";
    on(vm, e, S, &["get_enabled", "get_isDeviceActive", "get_showDeviceView", "get_useOcclusionMesh"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, S, &["get_eyeTextureWidth", "get_eyeTextureHeight", "get_deviceEyeTextureDimension", "get_stereoRenderingMode", "get_gameViewRenderMode"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, S, &["get_eyeTextureResolutionScale", "get_renderViewportScaleInternal", "get_occlusionMaskScale", "get_renderScale"], 0, true, |_, _, _| Ok(Some(Value::F32(0.0))));
    on(vm, e, S, &[
        "set_enabled", "set_eyeTextureResolutionScale", "set_renderViewportScaleInternal", "set_occlusionMaskScale", "set_renderScale",
        "set_showDeviceView", "set_useOcclusionMesh", "set_gameViewRenderMode", "LoadDeviceByName",
    ], 1, true, |_, _, _| Ok(None));
    on(vm, e, S, &["get_loadedDeviceName"], 0, true, |e, vm, _| e.string(vm, ""));
    // Non-VR builds list no supported devices.
    on(vm, e, S, &["get_supportedDevices"], 0, true, |_, vm, _| Ok(Some(crate::player_bindings::string_array(vm, std::iter::empty())?)));
    // The eye texture descriptor output is left as passed.
    on(vm, e, S, &["get_eyeTextureDesc_Injected", "INTERNAL_get_eyeTextureDesc"], 1, true, |_, _, _| Ok(None));

    // ---- XRDevice ----
    const D: &str = "UnityEngine.XR.XRDevice";
    on(vm, e, D, &["get_isPresent"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, D, &["get_family", "get_model"], 0, true, |e, vm, _| e.string(vm, ""));
    on(vm, e, D, &["get_refreshRate"], 0, true, |_, _, _| Ok(Some(Value::F32(0.0))));
    on(vm, e, D, &["get_fovZoomFactor"], 0, true, |_, _, _| Ok(Some(Value::F32(1.0))));
    on(vm, e, D, &["set_fovZoomFactor", "SetTrackingSpaceType"], 1, true, |_, _, _| Ok(None));
    on(vm, e, D, &["get_trackingOriginMode"], 0, true, |_, _, _| Ok(Some(Value::I32(2))));
    on(vm, e, D, &["get_userPresence"], 0, true, |_, _, _| Ok(Some(Value::I32(-1))));
    on(vm, e, D, &["GetTrackingSpaceType"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, D, &["GetNativePtr"], 0, true, |_, _, _| Ok(Some(Value::NativeInt(0))));
    on(vm, e, D, &["INTERNAL_CALL_GetNativePtr"], 1, true, |_, vm, a| { crate::native::math::put(vm, &a[0], Value::NativeInt(0))?; Ok(None) });
    on(vm, e, D, &["UpdateEyeTextureMSAASetting"], 0, true, |_, _, _| Ok(None));
    on(vm, e, D, &["DisableAutoXRCameraTracking", "DisableAutoXRCameraTrackingInternal"], 2, true, |_, _, _| Ok(None));

    // ---- Boundary and stats ----
    const B: &str = "UnityEngine.Experimental.XR.Boundary";
    on(vm, e, B, &["get_configured", "get_visible"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, B, &["set_visible"], 1, true, |_, _, _| Ok(None));
    on(vm, e, B, &["TryGetDimensionsInternal"], 2, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, B, &["TryGetGeometryInternal", "TryGetGeometryScriptingInternal"], 2, true, |_, vm, a| { empty_list(vm, &a[0])?; Ok(boolean(false)) });
    for owner in ["UnityEngine.XR.XRStats", "UnityEngine.XR.Provider.XRStats"] {
        on(vm, e, owner, &["TryGetDroppedFrameCount", "TryGetFramePresentCount", "TryGetGPUTimeLastFrame"], 1, true, |_, _, _| Ok(boolean(false)));
    }

    // ---- InputTracking: no tracked nodes ----
    const T: &str = "UnityEngine.XR.InputTracking";
    on(vm, e, T, &["GetLocalPosition_Injected", "INTERNAL_CALL_GetLocalPosition"], 2, true, |e, vm, a| {
        singleton_node(e, a[0].as_i32()?, "GetLocalPosition");
        e.layouts.put_vec3(vm, &a[1], Vec3::ZERO)?;
        Ok(None)
    });
    on(vm, e, T, &["GetLocalRotation_Injected", "INTERNAL_CALL_GetLocalRotation"], 2, true, |e, vm, a| {
        singleton_node(e, a[0].as_i32()?, "GetLocalRotation");
        let v = e.layouts.make(vm, "UnityEngine.Quaternion", &Quat::IDENTITY.to_array())?;
        crate::native::math::put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, T, &["GetDeviceIdAtXRNode"], 1, true, |_, _, _| Ok(Some(Value::I64(-1))));
    on(vm, e, T, &["GetDeviceIdsAtXRNode_Internal"], 2, true, |_, vm, a| { empty_list(vm, &a[1])?; Ok(None) });
    on(vm, e, T, &["GetNodeStates_Internal", "GetNodeStatesInternal"], 1, true, |_, vm, a| { empty_list(vm, &a[0])?; Ok(None) });
    on(vm, e, T, &["GetNodeName"], 1, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, T, &["Recenter"], 0, true, |_, _, _| Ok(None));
    on(vm, e, T, &["get_disablePositionalTracking"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, T, &["set_disablePositionalTracking"], 1, true, |_, _, _| Ok(None));

    // ---- InputDevices: the device list is empty ----
    const I: &str = "UnityEngine.XR.InputDevices";
    on(vm, e, I, &["GetDevices_Internal"], 1, true, |_, vm, a| { empty_list(vm, &a[0])?; Ok(None) });
    on(vm, e, I, &["IsDeviceValid"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, I, &["GetDeviceName", "GetDeviceManufacturer", "GetDeviceSerialNumber"], 1, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, I, &["GetDeviceCharacteristics", "GetDeviceRole"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, I, &["StopHaptics"], 1, true, |_, _, _| Ok(None));
    on(vm, e, I, &["SendHapticImpulse"], 4, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, I, &["SendHapticBuffer"], 3, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, I, &["TryGetHapticCapabilities"], 2, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, I, &["TryGetFeatureUsages"], 2, true, |_, vm, a| { empty_list(vm, &a[1])?; Ok(boolean(false)) });
    for kind in ["bool", "UInt32", "float", "Vector2f", "Vector3f", "Quaternionf", "Custom", "XRHand", "XRBone", "XREyes", "InputTrackingState"] {
        let now: &'static str = Box::leak(format!("TryGetFeatureValue_{kind}").into_boxed_str());
        let at: &'static str = Box::leak(format!("TryGetFeatureValueAtTime_{kind}").into_boxed_str());
        on(vm, e, I, &[now], 3, true, |_, _, _| Ok(boolean(false)));
        on(vm, e, I, &[at], 4, true, |_, _, _| Ok(boolean(false)));
    }
    // Bone, hand and eye data come only from devices.
    for (owner, names, arity) in [
        ("UnityEngine.XR.Bone", &["Bone_TryGetParentBone_Injected", "Bone_TryGetPosition_Injected", "Bone_TryGetRotation_Injected", "Bone_TryGetChildBones_Injected"][..], 2usize),
        ("UnityEngine.XR.Hand", &["Hand_TryGetRootBone_Injected"][..], 2),
        ("UnityEngine.XR.Hand", &["Hand_TryGetFingerBonesAsList_Injected"][..], 3),
        ("UnityEngine.XR.Eyes", &["Eyes_TryGetFixationPoint_Injected"][..], 2),
        ("UnityEngine.XR.Eyes", &["Eyes_TryGetEyePosition_Injected", "Eyes_TryGetEyeRotation_Injected", "Eyes_TryGetEyeOpenAmount_Injected"][..], 3),
    ] {
        on(vm, e, owner, names, arity, true, |_, _, _| Ok(boolean(false)));
    }

    install_providerless(vm, e);
}

/// Internal calls of XR subsystem, descriptor and provider types that no
/// other module bound: no XR provider exists to create their instances.
fn install_providerless(vm: &mut Runtime, e: &Shared) {
    let mut found = Vec::new();
    for (_, asm) in vm.assemblies() {
        if !asm.name.starts_with("UnityEngine") {
            continue;
        }
        for index in 0..asm.types.len() {
            let token = 0x0200_0001 + index as u32;
            let Ok(type_name) = asm.type_name(token) else { continue };
            let name = type_name.replace('/', "+");
            let xr = name.starts_with("UnityEngine.XR.") || name.starts_with("UnityEngine.Experimental.XR.");
            let providerless = xr && (name.contains("Subsystem") || name.starts_with("UnityEngine.XR.Provider.") || name.starts_with("UnityEngine.Experimental.XR.BoundedPlane"));
            if !providerless {
                continue;
            }
            let Ok(t) = asm.type_def(token) else { continue };
            for &m in &t.methods {
                let Ok(method) = asm.method(m) else { continue };
                if method.body.is_some() || method.flags & 0x0400 != 0 || method.impl_flags & 0x1000 == 0 {
                    continue;
                }
                found.push((name.clone(), method.name.clone(), method.signature.params.len(), !method.signature.has_this));
            }
        }
    }
    for (ty, method, arity, is_static) in found {
        if vm.has_any_binding(&ty, &method, arity, is_static) {
            continue;
        }
        let label = format!("{ty}::{method}");
        on(vm, e, &ty, &[method.as_str()], arity, is_static, move |_, _, _| {
            Err(host(format!("{label}: no XR provider is loaded, so XR subsystems do not exist")))
        });
    }
}
