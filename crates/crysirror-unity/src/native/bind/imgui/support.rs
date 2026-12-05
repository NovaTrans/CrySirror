// SPDX-License-Identifier: MPL-2.0
//! The remaining IMGUI engine services: windows (drawn with their style and
//! title, then run inside their clip), control names and focus, tooltips,
//! permanent control ids, window/screen point mapping, the 2017.4 GUIClip
//! transform calls and the UIElements container hooks. The GUI debugger
//! (an editor tool) and the editor-only toggles record nothing.
use super::{Engine, R, Shared, draw, on, state::gui};
use crate::native::math::{boolean, put};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec2, Vec3};

#[derive(Default)]
pub(crate) struct Services {
    windows: std::collections::HashMap<i32, [f32; 4]>,
    moved: std::collections::HashMap<i32, [f32; 4]>,
    next_name: String,
    focused: String,
    tooltip: String,
    permanent_id: i32,
    parents: Vec<Mat4>,
    srgb: bool,
}

fn services() -> R<std::sync::MutexGuard<'static, Services>> {
    static S: std::sync::OnceLock<std::sync::Mutex<Services>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default).lock().map_err(|_| crate::native::host("IMGUI services lock"))
}

fn string_arg(vm: &Runtime, v: &Value) -> R<String> {
    if v.is_null() { Ok(String::new()) } else { crate::native::text(vm, v) }
}

/// GUI.Window/ModalWindow: the frame is the style drawn with the title; the
/// function then runs inside the window's clip with the window id.
fn do_window(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = a[0].as_i32()?;
    let client = e.layouts.rect(vm, &a[2])?;
    let rect = services()?.moved.remove(&id).unwrap_or(client);
    services()?.windows.insert(id, rect);
    if let Value::Object(style) = &a[5] {
        let p = super::ptr(vm, &Value::Object(*style))?;
        draw::window_frame(e, vm, p, &a[4], rect)?;
    }
    if let Value::Object(f) = &a[3] {
        gui(e)?.clips.push(rect);
        let result = super::state::invoke(e, vm, &Value::Object(*f), Value::I32(id));
        gui(e)?.clips.pop();
        result?;
    }
    e.layouts.put_rect(vm, &a[a.len() - 1], rect)?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const G: &str = "UnityEngine.GUI";
    on(vm, e, G, &["Internal_DoWindow_Injected", "INTERNAL_CALL_Internal_DoWindow"], 9, true, |e, vm, a| do_window(e, vm, a));
    on(vm, e, G, &["Internal_DoModalWindow_Injected", "INTERNAL_CALL_Internal_DoModalWindow"], 8, true, |e, vm, a| do_window(e, vm, a));
    on(vm, e, G, &["INTERNAL_CALL_DragWindow"], 1, true, |_, _, _| Ok(None));
    for name in ["BringWindowToBack", "BringWindowToFront"] {
        on(vm, e, G, &[name], 1, true, |_, _, _| Ok(None));
    }
    for name in ["UnfocusWindow", "InitializeGUIClipTexture", "Internal_BeginWindows", "Internal_EndWindows"] {
        on(vm, e, G, &[name], 0, true, |_, _, _| Ok(None));
    }
    on(vm, e, G, &["SetNextControlName"], 1, true, |_, vm, a| {
        services()?.next_name = string_arg(vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, G, &["FocusControl"], 1, true, |_, vm, a| {
        services()?.focused = string_arg(vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, G, &["GetNameOfFocusedControl"], 0, true, |e, vm, _| {
        let name = services()?.focused.clone();
        e.string(vm, &name)
    });
    on(vm, e, G, &["Internal_GetTooltip", "Internal_GetMouseTooltip"], 0, true, |e, vm, _| {
        let t = services()?.tooltip.clone();
        e.string(vm, &t)
    });
    on(vm, e, G, &["Internal_SetTooltip"], 1, true, |_, vm, a| {
        services()?.tooltip = string_arg(vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_Concatenate"], 2, true, |e, vm, a| {
        let mut out = String::new();
        for c in &a[..2] {
            if let Value::Object(o) = c {
                let t = vm.get_field(*o, "m_Text")?;
                out.push_str(&string_arg(vm, &t)?);
            }
        }
        e.string(vm, &out)
    });

    const S: &str = "UnityEngine.GUIStyle";
    on(vm, e, S, &["INTERNAL_CALL_SetMouseTooltip"], 2, true, |_, vm, a| {
        services()?.tooltip = string_arg(vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, S, &["Internal_GetHyperlinksRect_Injected"], 2, false, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.Rect")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });

    const L: &str = "UnityEngine.GUILayoutUtility";
    on(vm, e, L, &["GetWindowsBounds_Injected", "INTERNAL_CALL_GetWindowsBounds"], 1, true, |e, vm, a| {
        let s = crate::native::bind::core::screen_size(e);
        e.layouts.put_rect(vm, &a[0], [0.0, 0.0, s.x, s.y])?;
        Ok(None)
    });
    on(vm, e, L, &["Internal_GetWindowRect_Injected", "INTERNAL_CALL_Internal_GetWindowRect"], 2, true, |e, vm, a| {
        let r = services()?.windows.get(&a[0].as_i32()?).copied().unwrap_or([0.0; 4]);
        e.layouts.put_rect(vm, &a[1], r)?;
        Ok(None)
    });
    on(vm, e, L, &["Internal_MoveWindow_Injected", "INTERNAL_CALL_Internal_MoveWindow"], 2, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[1])?;
        services()?.moved.insert(a[0].as_i32()?, r);
        Ok(None)
    });

    const U: &str = "UnityEngine.GUIUtility";
    on(vm, e, U, &["Internal_ExitGUI", "Internal_EndContainer", "SetKeyboardControlToFirstControlId", "SetKeyboardControlToLastControlId", "UpdateUndoName"], 0, true, |_, _, _| Ok(None));
    on(vm, e, U, &["BeginContainerFromOwner", "BeginContainer", "SetDidGUIWindowsEatLastEvent"], 1, true, |_, _, _| Ok(None));
    on(vm, e, U, &["Internal_GetBuiltinSkin"], 1, true, |e, vm, _| draw::default_skin(e, vm).map(Some));
    on(vm, e, U, &["GetChanged"], 0, true, |e, _, _| Ok(boolean(gui(e)?.changed)));
    on(vm, e, U, &["SetChanged"], 1, true, |e, _, a| {
        gui(e)?.changed = a[0].as_i32()? != 0;
        Ok(None)
    });
    on(vm, e, U, &["CheckForTabEvent"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, U, &["OwnsId"], 1, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, U, &["GetPermanentControlID"], 0, true, |_, _, _| {
        let mut s = services()?;
        s.permanent_id += 1;
        Ok(Some(Value::I32(0x4000_0000 + s.permanent_id)))
    });
    on(vm, e, U, &["HasFocusableControls", "get_hasModalWindow", "get_mouseUsed", "get_textFieldInput"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, U, &["Internal_GetPixelsPerPoint"], 0, true, |_, _, _| Ok(Some(Value::F32(1.0))));
    on(vm, e, U, &["get_manualTex2SRGBEnabled"], 0, true, |_, _, _| Ok(boolean(services()?.srgb)));
    on(vm, e, U, &["set_manualTex2SRGBEnabled"], 1, true, |_, _, a| {
        services()?.srgb = a[0].as_i32()? != 0;
        Ok(None)
    });
    for name in ["InternalScreenToWindowPoint_Injected", "InternalWindowToScreenPoint_Injected"] {
        on(vm, e, U, &[name], 2, true, |e, vm, a| {
            let p = e.layouts.vec2(vm, &a[0])?;
            e.layouts.put_vec2(vm, &a[1], p)?;
            Ok(None)
        });
    }
    on(vm, e, U, &["Internal_MultiplyPoint_Injected"], 3, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[0])?;
        let m = e.layouts.mat4(vm, &a[1])?;
        e.layouts.put_vec3(vm, &a[2], m.transform_point3(p))?;
        Ok(None)
    });
    for name in ["get_compositionCursorPos_Injected", "get_s_EditorScreenPointOffset_Injected"] {
        on(vm, e, U, &[name], 1, true, |e, vm, a| {
            e.layouts.put_vec2(vm, &a[0], Vec2::ZERO)?;
            Ok(None)
        });
    }
    on(vm, e, U, &["set_s_EditorScreenPointOffset_Injected"], 1, true, |_, _, _| Ok(None));

    const C: &str = "UnityEngine.GUIClip";
    on(vm, e, C, &["INTERNAL_CALL_GetTransform"], 1, true, |e, vm, a| {
        let m = gui(e)?.matrix;
        e.layouts.put_mat4(vm, &a[0], m)?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_CALL_SetTransform"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        gui(e)?.matrix = m;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_get_visibleRect"], 1, true, |e, vm, a| {
        let s = crate::native::bind::core::screen_size(e);
        let r = gui(e)?.clips.last().map_or([0.0, 0.0, s.x, s.y], |c| [0.0, 0.0, c[2], c[3]]);
        e.layouts.put_rect(vm, &a[0], r)?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_get_topmostRect"], 1, true, |e, vm, a| {
        let s = crate::native::bind::core::screen_size(e);
        let r = gui(e)?.clips.last().copied().unwrap_or([0.0, 0.0, s.x, s.y]);
        e.layouts.put_rect(vm, &a[0], r)?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_CALL_Internal_Clip_Rect"], 1, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let o = gui(e)?.clips.last().map_or(Vec2::ZERO, |c| Vec2::new(c[0], c[1]));
        e.layouts.put_rect(vm, &a[0], [r[0] - o.x, r[1] - o.y, r[2], r[3]])?;
        Ok(None)
    });
    // UIElements parent clips: a transform and clip rect around nested GUI.
    on(vm, e, C, &["Internal_PushParentClip_Injected"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        let r = e.layouts.rect(vm, &a[1])?;
        let mut g = gui(e)?;
        services()?.parents.push(g.matrix);
        g.matrix *= m;
        g.clips.push(r);
        Ok(None)
    });
    on(vm, e, C, &["Internal_PopParentClip"], 0, true, |e, _, _| {
        let mut g = gui(e)?;
        if let Some(m) = services()?.parents.pop() {
            g.matrix = m;
            g.clips.pop();
        }
        Ok(None)
    });

    const D: &str = "UnityEngine.GUIDebugger";
    on(vm, e, D, &["LogEndProperty", "LogLayoutEndGroup"], 0, true, |_, _, _| Ok(None));
    on(vm, e, D, &["LogBeginProperty_Injected", "LogLayoutEntry_Injected"], 3, true, |_, _, _| Ok(None));
    on(vm, e, D, &["LogLayoutGroupEntry_Injected"], 4, true, |_, _, _| Ok(None));
    on(vm, e, D, &["LogLayoutEntry_Injected"], 6, true, |_, _, _| Ok(None));
    on(vm, e, D, &["LogLayoutGroupEntry_Injected"], 7, true, |_, _, _| Ok(None));

    const EV: &str = "UnityEngine.Event";
    on(vm, e, EV, &["GetEventCount"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, EV, &["PopEvent"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, EV, &["InitPtr"], 1, false, |_, vm, a| {
        vm.set_field(a[0].as_object()?, "m_Ptr", a[1].clone())?;
        Ok(None)
    });
    let _ = (put, Vec3::ZERO);
}
