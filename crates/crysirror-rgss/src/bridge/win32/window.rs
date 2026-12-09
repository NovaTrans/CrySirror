// SPDX-License-Identifier: MPL-2.0
//! USER32 exports over `crysirror_win32::user32`. The RGSS Player window
//! (HWND 1) mirrors the host window: geometry, title, visibility, cursor
//! and MessageBox go through shared UI commands. Guest window procedures,
//! hooks, timer procedures and dialog procedures need a guest CPU.
use super::{
    dword,
    gdi::{self as gdib, HostFonts},
    kernel::{R, encode, exit_process, guest_alloc, module_image, put32, resource_key, text, word},
    memory::{read_bytes, read_fixed, store},
    null, state,
};
use crate::{Event, WindowView};
use anyhow::{Result, bail};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::{
    gdi::{self, Brush, Gdi, Object, Target, raster, text as gtext},
    pe, process,
    user32::{self, ClassKey, MAIN, Msg, Proc, Request, User, keyboard, metrics, wm},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const INVALID_PARAMETER: u32 = 87;

pub(super) const EXPORTS: &[&str] = &[
    "AdjustWindowRect", "AdjustWindowRectEx", "AppendMenuA", "BeginPaint", "CallWindowProcA", "CharLowerA",
    "CharLowerBuffA", "CheckDlgButton", "CheckMenuItem", "CheckRadioButton", "ClientToScreen", "CreateCursor",
    "CreatePopupMenu", "CreateWindowExA", "CreateWindowExW", "DefWindowProcA", "DefWindowProcW", "DeleteMenu",
    "DestroyWindow", "DialogBoxIndirectParamA", "DialogBoxParamA", "DialogBoxParamW", "DispatchMessageA",
    "DispatchMessageW", "DrawMenuBar", "DrawTextW", "EnableMenuItem", "EnableWindow", "EndDialog", "EndPaint",
    "FillRect", "FrameRect", "GetActiveWindow", "GetCapture", "GetClassLongA", "GetClientRect", "GetCursorPos",
    "GetDC", "GetDesktopWindow", "GetDlgItem", "GetDlgItemInt", "GetDlgItemTextW", "GetFocus",
    "GetForegroundWindow", "GetKeyNameTextA", "GetKeyboardLayout", "GetKeyboardLayoutList", "GetKeyboardState",
    "GetKeyboardType", "GetLastActivePopup", "GetMenu", "GetMenuItemRect", "GetMessageA", "GetMessageW",
    "GetMonitorInfoA", "GetProcessWindowStation", "GetQueueStatus", "GetSubMenu", "GetSysColor", "GetSystemMenu",
    "GetSystemMetrics", "GetUpdateRect", "GetUserObjectInformationW", "GetWindowDC", "GetWindowLongA",
    "GetWindowPlacement", "GetWindowRect", "InvalidateRect", "InvalidateRgn", "InvertRect", "IsDlgButtonChecked",
    "IsIconic", "IsWindow", "IsWindowVisible", "KillTimer", "LoadAcceleratorsW", "LoadBitmapA", "LoadCursorA",
    "LoadCursorW", "LoadIconA", "LoadIconW", "LoadImageA", "LoadImageW", "LoadMenuA", "LoadMenuW", "LoadStringA",
    "LoadStringW", "MapVirtualKeyA", "MapWindowPoints", "MessageBoxA", "MessageBoxW", "MoveWindow",
    "MsgWaitForMultipleObjects", "OemToCharA", "PeekMessageA", "PeekMessageW", "PostMessageA", "PostMessageW",
    "PostQuitMessage", "PostThreadMessageA", "RedrawWindow", "RegisterClassA", "RegisterClassExA",
    "RegisterClassExW", "RegisterClassW", "RegisterClipboardFormatA", "RegisterWindowMessageA",
    "RegisterWindowMessageW", "ReleaseCapture", "ReleaseDC", "SendDlgItemMessageA", "SendMessageA", "SendMessageW",
    "SetCapture", "SetClassLongA", "SetCursor", "SetCursorPos", "SetDlgItemInt", "SetDlgItemTextA",
    "SetDlgItemTextW", "SetFocus", "SetForegroundWindow", "SetMenu", "SetMenuItemInfoA", "SetTimer",
    "SetWindowLongA", "SetWindowPos", "SetWindowTextA", "SetWindowsHookExA", "ShowCursor", "ShowWindow",
    "SystemParametersInfoA", "TrackMouseEvent", "_TrackMouseEvent", "TranslateAcceleratorW", "TranslateMessage",
    "UnregisterClassA", "UpdateWindow", "ValidateRect", "WaitMessage", "WinHelpW", "wsprintfA", "wsprintfW",
    // Local companions.
    "ScreenToClient", "GetWindowTextA", "GetWindowTextW", "GetWindowTextLengthA", "SetWindowTextW",
    "GetClassNameA", "GetParent", "GetWindowThreadProcessId", "IsWindowEnabled", "ClipCursor", "GetClipCursor",
    "MonitorFromWindow", "MonitorFromPoint", "CreateMenu", "DestroyMenu", "GetMenuItemCount", "GetMenuItemID",
    "GetMenuState", "DrawTextA", "GetSysColorBrush", "GetWindowLongW", "SetWindowLongW",
    "FindWindowA", "FindWindowW", "FindWindowExA", "keybd_event", "UnhookWindowsHookEx", "CallNextHookEx",
    "SendInput", "mouse_event", "IsDialogMessageA", "GetDlgCtrlID",
    "GetWindow", "GetTopWindow", "GetAncestor", "IsChild", "EnumWindows", "EnumChildWindows", "EnumThreadWindows",
    "WindowFromPoint", "ChildWindowFromPoint", "ChildWindowFromPointEx", "RealChildWindowFromPoint",
    "BringWindowToTop", "SetActiveWindow",
    // Character-set twins of the exports above.
    "DialogBoxIndirectParamW", "CallWindowProcW", "SendDlgItemMessageW", "SystemParametersInfoW", "GetMonitorInfoW",
    "UnregisterClassW", "GetClassLongW", "SetClassLongW", "GetClassNameW", "GetWindowTextLengthW", "GetKeyNameTextW",
    "MapVirtualKeyW", "MapVirtualKeyExA", "MapVirtualKeyExW", "PostThreadMessageW", "TranslateAcceleratorA",
    "TranslateAccelerator", "SetWindowsHookExW", "SetWindowsHookExAW", "SetWindowsHookA", "SetWindowsHookW",
    "FindWindowExW", "RegisterClipboardFormatW", "GetUserObjectInformationA", "WinHelpA", "GetDlgItemTextA",
    "AppendMenuW", "SetMenuItemInfoW", "LoadAcceleratorsA", "LoadBitmapW", "CharLowerW", "CharUpperW",
    "CharLowerBuffW", "CharUpperBuffW", "CharUpperA", "CharUpperBuffA", "OemToCharW", "OemToCharBuffA",
    "OemToCharBuffW", "CharToOemA", "CharToOemW", "CharToOemBuffA", "CharToOemBuffW", "IsDialogMessageW",
    "IsDialogMessage",
];

pub(super) struct CursorImage {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) hotspot: [u32; 2],
    pub(super) rgba: Vec<u8>,
    pub(super) defined: bool,
}

#[derive(Default)]
pub(in crate::bridge) struct UiState {
    pub(in crate::bridge) user: User,
    pub(in crate::bridge) gdi: Gdi,
    pub(in crate::bridge) canvas: [u32; 2],
    view: Option<Arc<Mutex<WindowView>>>,
    keys_prev: Vec<bool>,
    pointer_prev: Option<[i32; 2]>,
    pub(super) cursors: BTreeMap<u32, CursorImage>,
    pub(super) next_image: u32,
    strings: BTreeMap<u32, u32>,
    pub(super) dialogs: u32,
    procs: Option<[u32; 2]>,
    /// (handle, WH_* id, guest procedure)
    pub(super) hooks: Vec<(u32, i32, u32)>,
    pub(in crate::bridge) dialogs_table: super::dialog::Dialogs,
    alt: bool,
    di_pointer: Option<[i32; 2]>,
    /// WM_INPUT records by HRAWINPUT.
    pub(super) raw_inputs: BTreeMap<u32, Vec<u8>>,
    pub(super) raw_next: u32,
    /// EnableMouseInPointer, once set.
    pub(super) mouse_in_pointer: Option<bool>,
    pub(super) dde: super::dde::Ddeml,
    /// GetdfDIJoystick's data format in guest memory.
    pub(super) df_joystick: Option<u32>,
}

pub(super) const SYSTEM_ICON: u32 = 0x0010_0000;
pub(super) const SYSTEM_CURSOR: u32 = 0x0011_0000;
pub(super) const IMAGE_BASE_HANDLE: u32 = 0x0012_0000;

pub(super) fn rect_at(vm: &mut Vm, v: Value) -> R<[i32; 4]> {
    let b: [u8; 16] = read_fixed(vm, v).ok_or(998u32)?;
    Ok(std::array::from_fn(|i| i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())))
}
pub(super) fn put_rect(vm: &mut Vm, v: Value, r: [i32; 4]) -> R<()> {
    let b: Vec<u8> = r.iter().flat_map(|x| x.to_le_bytes()).collect();
    store(vm, v, &b).then_some(()).ok_or(998)
}
pub(super) fn point_at(vm: &mut Vm, v: Value) -> R<[i32; 2]> {
    let b: [u8; 8] = read_fixed(vm, v).ok_or(998u32)?;
    Ok([i32::from_le_bytes(b[..4].try_into().unwrap()), i32::from_le_bytes(b[4..].try_into().unwrap())])
}
pub(super) fn put_point(vm: &mut Vm, v: Value, p: [i32; 2]) -> R<()> {
    let b: Vec<u8> = p.iter().flat_map(|x| x.to_le_bytes()).collect();
    store(vm, v, &b).then_some(()).ok_or(998)
}
pub(super) fn signed(v: Value) -> R<i32> {
    word(v).map(|n| n as i32)
}
pub(super) fn now(vm: &mut Vm) -> R<u64> {
    Ok(state(vm).map_err(|_| 8u32)?.win32_clock.counter() / 10_000)
}

fn game_title(b: &mut crate::bridge::Bridge) -> String {
    let Ok(bytes) = b.assets.storage.read(&VfsPath::new(Mount::Asset, "Game.ini").unwrap()) else {
        return String::new();
    };
    let text = String::from_utf16_lossy(&crysirror_win32::nls::cp932::decode(&bytes));
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            inside = line[1..line.len() - 1].eq_ignore_ascii_case("Game");
        } else if inside && let Some((k, v)) = line.split_once('=') && k.trim().eq_ignore_ascii_case("Title") {
            return v.trim().into();
        }
    }
    String::new()
}

/// Create the RGSS Player window and synchronize it with the host window.
pub(super) fn sync(vm: &mut Vm) -> Result<()> {
    let b = state(vm)?;
    if b.win32_ui.view.is_none() {
        let (reply, result) = std::sync::mpsc::sync_channel(1);
        b.exchange(Event::WatchWindow(reply))?;
        b.win32_ui.view = Some(result.recv()?);
    }
    let view = b.win32_ui.view.as_ref().unwrap().lock().map_err(|_| anyhow::anyhow!("RGSS window view"))?.clone();
    if b.win32_ui.procs.is_none() {
        let p = b.kernel.process();
        let user = p.module_handle(Some("user32.dll")).unwrap_or(0);
        let a = p.proc_address(user, Ok("DefWindowProcA"), None).unwrap_or(1);
        let w = p.proc_address(user, Ok("DefWindowProcW"), None).unwrap_or(1);
        b.win32_ui.procs = Some([a, w]);
    }
    let (screen, work) = match view.display {
        Some(d) => (d.screen, d.work),
        None => ([1920, 1080], [0, 0, 1920, 1040]),
    };
    b.win32_ui.gdi.screen = screen;
    let canvas = if b.win32_ui.canvas == [0, 0] { [640, 480] } else { b.win32_ui.canvas };
    if !b.win32_ui.user.windows.contains_key(&MAIN) {
        let title = game_title(b);
        b.win32_ui.user.init_main(&title, canvas, screen, work);
    }
    // a mode set with ChangeDisplaySettings is what the guest sees
    let (screen, work) = match b.win32_ui.user.session.display_mode {
        Some(m) => ([m.width, m.height], [0, 0, m.width as i32, (m.height as i32 - (screen[1] as i32 - work[3])).max(1)]),
        None => (screen, work),
    };
    b.win32_ui.user.screen = screen;
    b.win32_ui.user.work = work;
    if let Some(g) = view.geometry {
        let f = metrics::frame(0x14ca_0000, 0x100, false);
        let origin = g.outer_position.map(|[x, y]| [x + f[0], y + f[1]]);
        b.win32_ui.user.sync_main(g.inner_size, origin);
    }
    if let Some(min) = view.minimized
        && let Ok(w) = b.win32_ui.user.window_mut(MAIN)
    {
        if min { w.style |= metrics::WS_MINIMIZE } else { w.style &= !metrics::WS_MINIMIZE }
    }
    Ok(())
}

pub(super) fn default_procs(vm: &mut Vm) -> [u32; 2] {
    state(vm).ok().and_then(|b| b.win32_ui.procs).unwrap_or([1, 1])
}

/// Canvas-space pointer converted to guest screen coordinates.
pub(super) fn cursor_screen(vm: &mut Vm) -> R<[i32; 2]> {
    let b = state(vm).map_err(|_| 8u32)?;
    let canvas = if b.win32_ui.canvas == [0, 0] { [640, 480] } else { b.win32_ui.canvas };
    let origin = b.win32_ui.user.client_origin(MAIN)?;
    let client = b.win32_ui.user.client_rect(MAIN)?;
    let (px, py) = (b.input.pointer_x, b.input.pointer_y);
    Ok([
        origin[0] + (i64::from(px) * i64::from(client[2]) / i64::from(canvas[0].max(1))) as i32,
        origin[1] + (i64::from(py) * i64::from(client[3]) / i64::from(canvas[1].max(1))) as i32,
    ])
}

/// Send host requests the window manager queued.
pub(super) fn flush(vm: &mut Vm) -> Result<()> {
    let b = state(vm)?;
    let requests = std::mem::take(&mut b.win32_ui.user.requests);
    if requests.is_empty() {
        return Ok(());
    }
    let canvas = if b.win32_ui.canvas == [0, 0] { [640, 480] } else { b.win32_ui.canvas };
    let mut ops = Vec::new();
    let mut close = false;
    for r in requests {
        ops.push(match r {
            Request::Title(t) => json!({"op":"set_title","text":t}),
            Request::ClientSize(s) => json!({"op":"set_window_size","size":s}),
            Request::Position(p) => json!({"op":"set_window_position","position":p}),
            Request::Visible(v) => json!({"op":"set_window_visible","visible":v}),
            Request::Minimized(m) => json!({"op":"set_window_minimized","minimized":m}),
            Request::Decorated(d) => json!({"op":"set_window_policy","decorated":d,"resizable":false}),
            Request::CursorVisible(v) => json!({"op":"set_cursor_visible","visible":v}),
            Request::Warp([x, y]) => {
                let origin = b.win32_ui.user.client_origin(MAIN).unwrap_or([0, 0]);
                let client = b.win32_ui.user.client_rect(MAIN).unwrap_or([0, 0, 1, 1]);
                let cx = i64::from(x - origin[0]) * i64::from(canvas[0]) / i64::from(client[2].max(1));
                let cy = i64::from(y - origin[1]) * i64::from(canvas[1]) / i64::from(client[3].max(1));
                json!({"op":"warp_pointer","position":[cx as i32, cy as i32]})
            }
            Request::Close => {
                close = true;
                continue;
            }
        });
    }
    if !ops.is_empty() {
        b.exchange(Event::Ui(ops))?;
    }
    if close {
        exit_process(vm, 0)?;
    }
    Ok(())
}

pub(super) fn keys(vm: &mut Vm) -> Result<Vec<bool>> {
    let b = state(vm)?;
    if b.keys.is_none() {
        let (reply, result) = std::sync::mpsc::sync_channel(1);
        b.exchange(Event::WatchKeys(reply))?;
        b.keys = Some(result.recv()?);
    }
    let frame = b.key_frame;
    let mut k = b.keys.as_ref().unwrap().lock().map_err(|_| anyhow::anyhow!("RGSS keyboard lock"))?;
    k.sync(frame);
    Ok((0..256u32).map(|vk| k.read(vk, false) < 0).collect())
}
pub(super) fn toggles(vm: &mut Vm) -> Result<Vec<bool>> {
    let b = state(vm)?;
    let Some(k) = &b.keys else { return Ok(vec![false; 256]) };
    let mut k = k.lock().map_err(|_| anyhow::anyhow!("RGSS keyboard lock"))?;
    Ok((0..256u32).map(|vk| k.read(vk, false) & 1 != 0).collect())
}

/// Turn observed keyboard and pointer changes into input messages.
pub(super) fn pump(vm: &mut Vm) -> Result<()> {
    sync(vm)?;
    super::winmm::poll_waves(vm)?;
    super::screen::present(vm, false)?;
    let down = keys(vm)?;
    let time = now(vm).unwrap_or(0) as u32;
    let pt = cursor_screen(vm).unwrap_or([0, 0]);
    let b = state(vm)?;
    let ui = &mut b.win32_ui;
    if ui.keys_prev.len() != 256 {
        ui.keys_prev = down.clone();
    }
    let target = if ui.user.focus != 0 { ui.user.focus } else { MAIN };
    let origin = ui.user.client_origin(MAIN).unwrap_or([0, 0]);
    let client = [pt[0] - origin[0], pt[1] - origin[1]];
    let lp = (client[1] as u32 & 0xffff) << 16 | (client[0] as u32 & 0xffff);
    let mk = u32::from(down[1]) | u32::from(down[2]) << 1 | u32::from(down[0x10]) << 2 | u32::from(down[0x11]) << 3 | u32::from(down[4]) << 4;
    let mut pending = Vec::new();
    for vk in 1..255usize {
        if down[vk] == ui.keys_prev[vk] {
            continue;
        }
        let pressed = down[vk];
        let msg = match vk {
            1 => if pressed { 0x201 } else { 0x202 },
            2 => if pressed { 0x204 } else { 0x205 },
            4 => if pressed { 0x207 } else { 0x208 },
            _ => {
                let sys = down[0x12] && vk != 0x12 || vk == 0x79 || vk == 0x12;
                match (pressed, sys) {
                    (true, false) => wm::KEYDOWN,
                    (false, false) => wm::KEYUP,
                    (true, true) => wm::SYSKEYDOWN,
                    (false, true) => wm::SYSKEYUP,
                }
            }
        };
        let (hwnd, wparam, lparam) = if matches!(vk, 1 | 2 | 4) {
            (if ui.user.capture != 0 { ui.user.capture } else { MAIN }, mk, lp)
        } else {
            let scan = keyboard::map_virtual_key(vk as u32, 4);
            let lparam = 1 | (scan & 0xff) << 16 | u32::from(scan & 0xe000 != 0) << 24
                | u32::from(down[0x12]) << 29 | u32::from(!pressed) << 30 | u32::from(!pressed) << 31;
            (target, vk as u32, lparam)
        };
        pending.push((matches!(vk, 1 | 2 | 4), Msg { hwnd, message: msg, wparam, lparam, time, pt }));
    }
    if ui.pointer_prev != Some(pt) {
        if ui.pointer_prev.is_some() {
            let _ = ui.user.post(Msg { hwnd: MAIN, message: wm::MOUSEMOVE, wparam: mk, lparam: lp, time, pt });
        }
        ui.pointer_prev = Some(pt);
        if let Some((flags, hwnd, _)) = ui.user.tracking
            && flags & 2 != 0
            && let Ok(r) = ui.user.client_rect(hwnd)
            && (client[0] < 0 || client[1] < 0 || client[0] >= r[2] || client[1] >= r[3])
        {
            let _ = ui.user.post(Msg { hwnd, message: wm::MOUSELEAVE, time, pt, ..Default::default() });
            ui.user.tracking = None;
        }
    }
    ui.keys_prev = down;
    let transitions: Vec<(u32, bool)> = pending.iter().map(|(mouse, m)| {
        let vk = if *mouse { match m.message { 0x201 | 0x202 => 1, 0x204 | 0x205 => 2, _ => 4 } } else { m.wparam };
        (vk, matches!(m.message, 0x100 | 0x104 | 0x201 | 0x204 | 0x207))
    }).collect();
    let moved = ui.pointer_prev;
    // Keyboard and mouse hooks may discard an input message.
    for (mouse, m) in pending {
        let keep = if mouse {
            !call_hooks(vm, 7, m.hwnd, m.message, m.wparam, m.lparam)?
        } else {
            !call_hooks(vm, 2, m.wparam, m.lparam, 0, 0)?
        };
        if keep {
            let _ = state(vm)?.win32_ui.user.post(m);
        }
    }
    super::user_ext::input(vm, &transitions, moved, time)?;
    super::dialog::poll_modeless(vm)?;
    Ok(())
}

/// Call hooks of one WH_* kind; true when a hook asked to discard.
pub(super) fn call_hooks(vm: &mut Vm, id: i32, a: u32, b: u32, c: u32, d: u32) -> Result<bool> {
    let hooks: Vec<u32> = state(vm)?.win32_ui.hooks.iter().filter(|h| h.1 == id).map(|h| h.2).collect();
    let Some(&first) = hooks.first() else { return Ok(false) };
    let r = match id {
        // WH_KEYBOARD: (HC_ACTION, vk, key flags)
        2 => super::guest::call(vm, first, &[0, a, b])?,
        // WH_CALLWNDPROC: CWPSTRUCT {lParam, wParam, message, hwnd}
        4 | 7 => {
            let block = guest_block(vm, &[d, c, b, a])?;
            super::guest::call(vm, first, &[0, 0, block])?
        }
        _ => 0,
    };
    Ok(id != 4 && r != 0)
}

fn guest_block(vm: &mut Vm, words: &[u32]) -> Result<u32> {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let p = super::kernel::interned(vm, "hook-block", &" ".repeat(32), false).map_err(|e| anyhow::anyhow!("{e}"))?;
    state(vm)?.win32_memory.write(p, &bytes).map_err(|e| anyhow::anyhow!("hook block ({e})"))?;
    Ok(p)
}

/// FindWindow(Ex): class and/or title over top-level windows.
pub(super) fn find(vm: &mut Vm, class: Value, title: Value, wide: bool, after: u32) -> R<u32> {
    let class = match class {
        Value::Int(n) if (1..0x10000).contains(&n) => Some(ClassKey::Atom(n as u16)),
        v if null(v) => None,
        v => Some(ClassKey::Name(text(vm, v, wide)?)),
    };
    let title = if null(title) { None } else { Some(text(vm, title, wide)?) };
    let u = u(vm)?;
    let atom = match &class {
        Some(ClassKey::Atom(a)) => Some(*a),
        Some(ClassKey::Name(n)) => match u.class_atom(n) {
            Some(a) => Some(a),
            None => return Err(1407),
        },
        None => None,
    };
    Ok(u.windows
        .iter()
        .filter(|(h, w)| w.parent == 0 && **h > after)
        .find(|(_, w)| atom.is_none_or(|a| w.class == a) && title.as_ref().is_none_or(|t| w.text == *t))
        .map_or(0, |(h, _)| *h))
}

pub(super) fn find_window(vm: &mut Vm, class: Value, title: Value) -> Result<Value> {
    sync(vm)?;
    Ok(Value::Int(find(vm, class, title, false, 0).unwrap_or(0).into()))
}
pub(super) fn keybd_event(vm: &mut Vm, args: &[Value]) -> Result<Value> {
    let vk = args.first().and_then(|v| super::dword(*v)).unwrap_or(0);
    let flags = args.get(2).and_then(|v| super::dword(*v)).unwrap_or(0);
    inject_key(vm, vk & 0xff, flags & 2 == 0)?;
    Ok(Value::Int(0))
}

/// Synthesized key input: guest key states and messages; Alt+Enter is the
/// RGSS Player's fullscreen shortcut.
fn inject_key(vm: &mut Vm, vk: u32, down: bool) -> Result<()> {
    keys(vm)?;
    let b = state(vm)?;
    if let Some(k) = &b.keys {
        k.lock().map_err(|_| anyhow::anyhow!("RGSS keyboard lock"))?.inject(vk, down);
    }
    if vk == 0x12 || vk == 0xa4 || vk == 0xa5 {
        b.win32_ui.alt = down;
    }
    if vk == 0x0d && down && b.win32_ui.alt {
        b.exchange(Event::ToggleFullscreen)?;
    }
    Ok(())
}

/// Synthesized mouse input: MOUSEEVENTF_MOVE (relative or absolute) and
/// button transitions.
fn mouse_input(vm: &mut Vm, dx: i32, dy: i32, flags: u32) -> Result<()> {
    sync(vm)?;
    if flags & 1 != 0 {
        let pt = cursor_screen(vm).unwrap_or([0, 0]);
        let target = if flags & 0x8000 != 0 {
            let s = state(vm)?.win32_ui.user.screen;
            [(i64::from(dx) * i64::from(s[0]) / 65536) as i32, (i64::from(dy) * i64::from(s[1]) / 65536) as i32]
        } else {
            [pt[0] + dx, pt[1] + dy]
        };
        state(vm)?.win32_ui.user.requests.push(Request::Warp(target));
        flush(vm)?;
    }
    keys(vm)?;
    let b = state(vm)?;
    if let Some(k) = &b.keys {
        let mut k = k.lock().map_err(|_| anyhow::anyhow!("RGSS keyboard lock"))?;
        for (down, up, vk) in [(2u32, 4u32, 1u32), (8, 0x10, 2), (0x20, 0x40, 4)] {
            if flags & down != 0 {
                k.inject(vk, true);
            }
            if flags & up != 0 {
                k.inject(vk, false);
            }
        }
    }
    Ok(())
}

pub(super) fn key_states(vm: &mut Vm) -> Result<Vec<bool>> {
    keys(vm)
}
pub(super) fn controller(vm: &mut Vm, index: usize) -> Result<Option<([f32; 8], [f32; 17])>> {
    keys(vm)?;
    let b = state(vm)?;
    Ok(b.keys.as_ref().and_then(|k| k.lock().ok().and_then(|k| k.controllers().get(index).map(|c| (c.axes, c.buttons)))))
}
/// The host window has the input focus (the game window is foreground).
pub(super) fn host_focused(vm: &mut Vm) -> Result<bool> {
    sync(vm)?;
    let b = state(vm)?;
    Ok(b.win32_ui.view.as_ref().and_then(|v| v.lock().ok()?.focused).unwrap_or(true))
}
pub(super) fn pointer_delta(vm: &mut Vm) -> Result<(i32, i32)> {
    sync(vm)?;
    let pt = cursor_screen(vm).unwrap_or([0, 0]);
    let ui = &mut state(vm)?.win32_ui;
    let previous = ui.di_pointer.replace(pt).unwrap_or(pt);
    Ok((pt[0] - previous[0], pt[1] - previous[1]))
}

/// WM_NCCREATE/WM_CREATE for a window whose procedure is guest code.
pub(super) fn creation_messages(vm: &mut Vm, h: u32, title: &str, class: Value, param: Value, wide: bool) -> R<u32> {
    let w = u(vm)?.window(h)?.clone();
    let Proc::Guest(proc_) = w.proc_ else { return Ok(h) };
    let class_ptr = match class {
        Value::Int(n) => n as u32,
        v => {
            let name = text(vm, v, wide)?;
            let mut b = encode(&name, wide);
            b.extend_from_slice(if wide { &[0, 0] } else { &[0] });
            guest_alloc(vm, &b)?
        }
    };
    let mut tb = encode(title, wide);
    tb.extend_from_slice(if wide { &[0, 0] } else { &[0] });
    let title_ptr = guest_alloc(vm, &tb)?;
    let origin = u(vm)?.client_origin(w.parent)?;
    let cs: Vec<u32> = vec![
        super::dword(param).unwrap_or(0), w.instance, if w.parent != 0 { w.id } else { w.menu }, w.parent,
        (w.rect[3] - w.rect[1]) as u32, (w.rect[2] - w.rect[0]) as u32, (w.rect[1] - origin[1]) as u32,
        (w.rect[0] - origin[0]) as u32, w.style, title_ptr, class_ptr, w.ex_style,
    ];
    let cs_bytes: Vec<u8> = cs.iter().flat_map(|v| v.to_le_bytes()).collect();
    let cs_ptr = guest_alloc(vm, &cs_bytes)?;
    let nc = super::guest::call(vm, proc_, &[h, wm::NCCREATE, 0, cs_ptr]).map_err(|_| 1235u32)?;
    let created = nc != 0 && super::guest::call(vm, proc_, &[h, wm::CREATE, 0, cs_ptr]).map_err(|_| 1235u32)? != u32::MAX;
    if !created {
        let _ = u(vm)?.destroy_window(h);
        return Err(1400 + 0); // CreateWindowEx fails
    }
    if w.style & metrics::WS_VISIBLE != 0 {
        let _ = super::guest::call(vm, proc_, &[h, wm::SHOWWINDOW, 1, 0]);
    }
    Ok(h)
}

/// WM_DESTROY (parent first) and WM_NCDESTROY (children first) to guest
/// window procedures.
pub(super) fn destroy_messages(vm: &mut Vm, h: u32) -> Result<()> {
    let user = &state(vm)?.win32_ui.user;
    if h == MAIN || user.window(h).is_err() {
        return Ok(());
    }
    let mut order = vec![h];
    let mut i = 0;
    while i < order.len() {
        let p = order[i];
        order.extend(user.windows.iter().filter(|(_, w)| w.parent == p || w.owner == p).map(|(&k, _)| k).filter(|&k| k != MAIN));
        i += 1;
    }
    let procs: Vec<(u32, u32)> = order.iter().filter_map(|&w| match user.window(w).ok()?.proc_ {
        Proc::Guest(p) => Some((w, p)),
        Proc::Default => None,
    }).collect();
    for &(w, p) in &procs {
        super::guest::call(vm, p, &[w, wm::DESTROY, 0, 0])?;
    }
    for &(w, p) in procs.iter().rev() {
        super::guest::call(vm, p, &[w, wm::NCDESTROY, 0, 0])?;
    }
    Ok(())
}

/// SendMessage to a window: system procedures run here; guest procedures
/// need guest code.
pub(super) fn send(vm: &mut Vm, hwnd: u32, msg: u32, wparam: u32, lparam: Value, wide: bool) -> Result<R<u32>> {
    let b = state(vm)?;
    if hwnd == 0xffff {
        let tops: Vec<u32> = b.win32_ui.user.windows.iter().filter(|(_, w)| w.parent == 0).map(|(&h, _)| h).collect();
        for h in tops {
            if let Err(e) = send(vm, h, msg, wparam, lparam, wide)? {
                return Ok(Err(e));
            }
        }
        return Ok(Ok(1));
    }
    let proc_ = match b.win32_ui.user.window(hwnd) {
        Ok(w) => w.proc_,
        Err(e) => return Ok(Err(e)),
    };
    call_hooks(vm, 4, hwnd, msg, wparam, super::dword(lparam).unwrap_or(0))?;
    if let Some(&(dlgproc, _)) = state(vm)?.win32_ui.dialogs_table.open.get(&hwnd)
        && dlgproc != 0
        && super::guest::call(vm, dlgproc, &[hwnd, msg, wparam, super::dword(lparam).unwrap_or(0)])? != 0
    {
        return Ok(Ok(1));
    }
    if let Proc::Guest(addr) = proc_ {
        // A Ruby string lParam is shared with the guest procedure.
        let args = [Value::Int(hwnd.into()), Value::Int(msg.into()), Value::Int(wparam.into()), lparam];
        return Ok(Ok(super::guest::call_from_ruby(vm, Value::Int(addr.into()), &args)?));
    }
    if let Some(r) = super::controls::handle(vm, hwnd, msg, wparam, lparam, wide)? {
        return Ok(r);
    }
    default_message(vm, hwnd, msg, wparam, lparam, wide)
}

pub(super) fn default_message(vm: &mut Vm, hwnd: u32, msg: u32, wparam: u32, lparam: Value, wide: bool) -> Result<R<u32>> {
    let result = match msg {
        wm::SETTEXT => {
            let t = if null(lparam) { Ok(String::new()) } else { text(vm, lparam, wide) };
            match t {
                Ok(t) => state(vm)?.win32_ui.user.default_proc(hwnd, msg, wparam, 0, Some(&t)),
                Err(e) => Err(e),
            }
        }
        wm::GETTEXT => {
            let t = match state(vm)?.win32_ui.user.window(hwnd) {
                Ok(w) => w.text.clone(),
                Err(e) => return Ok(Err(e)),
            };
            let cap = wparam as usize;
            let width = if wide { 2 } else { 1 };
            let mut bytes = encode(&t, wide);
            if cap == 0 {
                return Ok(Ok(0));
            }
            bytes.truncate((cap - 1) * width);
            let n = bytes.len() / width;
            bytes.extend_from_slice(&vec![0; width]);
            Ok(if store(vm, lparam, &bytes) { n as u32 } else { 0 })
        }
        wm::GETTEXTLENGTH if !wide => {
            let t = state(vm)?.win32_ui.user.window(hwnd).map(|w| w.text.clone());
            t.map(|t| encode(&t, false).len() as u32)
        }
        wm::ERASEBKGND => {
            let background = state(vm)?.win32_ui.user.class_of(hwnd).map(|c| c.background).unwrap_or(0);
            if background != 0 && let Some(hdc) = dword(Value::Int(i64::from(wparam))) {
                let client = state(vm)?.win32_ui.user.client_rect(hwnd).unwrap_or([0; 4]);
                let _ = fill(vm, hdc, client, background);
                Ok(1)
            } else {
                Ok(0)
            }
        }
        _ => {
            let lp = dword(lparam).unwrap_or(0);
            let r = state(vm)?.win32_ui.user.default_proc(hwnd, msg, wparam, lp, None);
            flush(vm)?;
            r
        }
    };
    flush(vm)?;
    Ok(result)
}

/// FillRect with a brush handle or COLOR_* + 1.
pub(super) fn fill(vm: &mut Vm, hdc: u32, r: [i32; 4], brush: u32) -> R<u32> {
    let brush = if brush <= 31 {
        Brush::Solid(gdi::rgb(metrics::sys_color(brush.saturating_sub(1))))
    } else {
        match state(vm).map_err(|_| 8u32)?.win32_ui.gdi.get(brush) {
            Some(Object::Brush(b)) => b.clone(),
            _ => return Err(6),
        }
    };
    gdib::with_surface(vm, hdc, |s, dc, _| {
        s.fill(r, &brush, dc.brush_org, gdi::rgb(dc.bk_color), dc.bk_mode == 2, 13);
        Ok(1)
    })
}

pub(super) fn class_key(vm: &mut Vm, v: Value, wide: bool) -> R<ClassKey> {
    match v {
        Value::Int(n) if (1..0x10000).contains(&n) => Ok(ClassKey::Atom(n as u16)),
        _ => text(vm, v, wide).map(ClassKey::Name),
    }
}

pub(super) fn register(vm: &mut Vm, info: Value, ex: bool, wide: bool) -> R<u32> {
    let size = if ex { 48 } else { 40 };
    let b = read_bytes(vm, info, size)?;
    let w = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let o = if ex { 4 } else { 0 };
    if ex && w(0) != 48 {
        return Err(INVALID_PARAMETER);
    }
    let name_ptr = w(o + 36);
    let name = if name_ptr < 0x10000 {
        return Err(INVALID_PARAMETER);
    } else {
        text(vm, Value::Int(name_ptr.into()), wide)?
    };
    let procs = default_procs(vm);
    let p = w(o + 4);
    let proc_ = if p == 0 { return Err(INVALID_PARAMETER) } else if procs.contains(&p) { Proc::Default } else { Proc::Guest(p) };
    let small = if ex { w(44) } else { 0 };
    state(vm).map_err(|_| 8u32)?.win32_ui.user
        .register_class(&name, w(o), proc_, w(o + 8), w(o + 12), w(o + 16), w(o + 20), w(o + 24), w(o + 28), w(o + 32), small)
        .map(u32::from)
}

pub(super) fn new_image_handle(ui: &mut UiState) -> u32 {
    ui.next_image += 4;
    IMAGE_BASE_HANDLE + ui.next_image
}

/// Decode an icon/cursor DIB image (XOR bitmap above an AND mask) to RGBA.
pub(super) fn icon_rgba(data: &[u8]) -> R<(u32, u32, Vec<u8>)> {
    if data.starts_with(b"\x89PNG") {
        return Err(50);
    }
    let mut dib = raster::parse_dib(data, 0, &[])?;
    let height = dib.height / 2;
    let xor_size = dib.stride() * height;
    dib.height = height;
    let offset = (dib.header_size + dib.table_bytes) as usize;
    let xor = data.get(offset..offset + xor_size as usize).ok_or(13u32)?;
    let view = raster::dib_bitmap(&dib);
    let colors = view.decode(xor);
    let and_stride = dib.width.div_ceil(32) * 4;
    let and = data.get(offset + xor_size as usize..).unwrap_or(&[]);
    let mut rgba = Vec::with_capacity((dib.width * height * 4) as usize);
    for y in 0..height {
        for x in 0..dib.width {
            let c = colors.pixels[(y * dib.width + x) as usize];
            let row = height - 1 - y;
            let masked = and
                .get((row * and_stride + x / 8) as usize)
                .is_some_and(|m| m >> (7 - x % 8) & 1 != 0);
            let alpha = if dib.bpp == 32 {
                let raw = &xor[(row * dib.stride() + x * 4) as usize..][..4];
                if raw[3] != 0 { raw[3] } else if masked { 0 } else { 255 }
            } else if masked { 0 } else { 255 };
            rgba.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, alpha]);
        }
    }
    Ok((dib.width, height, rgba))
}

pub(super) fn load_group(vm: &mut Vm, inst: u32, name: Value, cursor: bool, wide: bool) -> R<u32> {
    let key = resource_key(vm, name, wide)?;
    let image = module_image(vm, inst)?;
    let pe_image = pe::Image::parse(&image)?;
    let group_kind = if cursor { 12 } else { 14 };
    let group = pe_image.find(&pe::Key::Id(group_kind), &key, None)?;
    let dir = pe_image.data(group.rva, group.size)?;
    let count = u16::from_le_bytes([dir[4], dir[5]]) as usize;
    // Prefer the largest 32x32-or-smaller entry, as LoadIcon's default size.
    let mut best: Option<(u32, u16)> = None;
    for i in 0..count {
        let e = &dir.get(6 + i * 14..6 + i * 14 + 14).ok_or(13u32)?;
        let (w, bits, id) = (if e[0] == 0 { 256 } else { u32::from(e[0]) }, u16::from_le_bytes([e[6], e[7]]), u16::from_le_bytes([e[12], e[13]]));
        let score = (u32::from(w <= 32) << 20) | w << 8 | u32::from(bits);
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, id));
        }
    }
    let (_, id) = best.ok_or(1814u32)?;
    let res = pe_image.find(&pe::Key::Id(if cursor { 1 } else { 3 }), &pe::Key::Id(id), None)?;
    let data = pe_image.data(res.rva, res.size)?;
    let (hotspot, body) = if cursor {
        ([u32::from(u16::from_le_bytes([data[0], data[1]])), u32::from(u16::from_le_bytes([data[2], data[3]]))], &data[4..])
    } else {
        ([16, 16], &data[..])
    };
    let (w, h, rgba) = icon_rgba(body)?;
    let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
    let handle = new_image_handle(ui);
    let hotspot = if cursor { hotspot } else { [w / 2, h / 2] };
    ui.cursors.insert(handle, CursorImage { width: w, height: h, hotspot, rgba, defined: false });
    Ok(handle)
}

pub(super) fn system_cursor(id: u32) -> Option<&'static str> {
    Some(match id {
        32512 | 32516 => "default",
        32513 => "text",
        32514 => "wait",
        32515 => "crosshair",
        32640 | 32646 => "move",
        32642 => "nwse_resize",
        32643 => "nesw_resize",
        32644 => "ew_resize",
        32645 => "ns_resize",
        32648 => "not_allowed",
        32649 => "pointer",
        32650 => "progress",
        32651 => "help",
        _ => return None,
    })
}

/// SetCursor on the host: a standard shape or a defined custom image.
pub(super) fn apply_cursor(vm: &mut Vm, h: u32) -> Result<()> {
    let b = state(vm)?;
    let mut ops = Vec::new();
    if h == 0 {
        ops.push(json!({"op":"set_cursor_visible","visible":false}));
    } else if h & 0xffff_0000 == SYSTEM_CURSOR {
        let shape = system_cursor(h & 0xffff).unwrap_or("default");
        ops.push(json!({"op":"set_cursor","cursor":{"kind":"standard","shape":shape}}));
        ops.push(json!({"op":"set_cursor_visible","visible":b.win32_ui.user.cursor_shown()}));
    } else if let Some(c) = b.win32_ui.cursors.get_mut(&h) {
        let id = h & 0xffff;
        if !c.defined && c.width <= 256 && c.height <= 256 {
            ops.push(json!({"op":"define_cursor","id":id,"cursor":{"frames":[{"width":c.width,"height":c.height,"hotspot":c.hotspot,"rgba":c.rgba}],"steps":[[0,0]]}}));
            c.defined = true;
        }
        ops.push(json!({"op":"set_cursor","cursor":{"kind":"custom","id":id}}));
        ops.push(json!({"op":"set_cursor_visible","visible":b.win32_ui.user.cursor_shown()}));
    }
    if !ops.is_empty() {
        b.exchange(Event::Ui(ops))?;
    }
    Ok(())
}

/// MessageBox over the shared modal dialog; blocks the game thread.
pub(super) fn message_box(vm: &mut Vm, message: &str, caption: &str, kind: u32) -> Result<u32> {
    let buttons: &[(u32, &str)] = match kind & 0xf {
        1 => &[(1, "OK"), (2, "キャンセル")],
        2 => &[(3, "中止(A)"), (4, "再試行(R)"), (5, "無視(I)")],
        3 => &[(6, "はい(Y)"), (7, "いいえ(N)"), (2, "キャンセル")],
        4 => &[(6, "はい(Y)"), (7, "いいえ(N)")],
        5 => &[(4, "再試行(R)"), (2, "キャンセル")],
        6 => &[(2, "キャンセル"), (10, "再実行(T)"), (11, "続行(C)")],
        _ => &[(1, "OK")],
    };
    let default = buttons.get((kind >> 8 & 0xf) as usize).unwrap_or(&buttons[0]).0;
    let cancel = buttons.iter().find(|(id, _)| *id == 2).map(|b| b.0).or((buttons.len() == 1).then_some(buttons[0].0));
    let b = state(vm)?;
    b.win32_ui.dialogs += 1;
    let id = 61_000 + b.win32_ui.dialogs % 4000;
    let list: Vec<_> = buttons.iter().map(|(i, l)| json!({"id":i,"label":l})).collect();
    b.exchange(Event::Ui(vec![json!({"op":"open_dialog","dialog":{
        "id":id,"title":caption,"message":message,"buttons":list,"default":default,"cancel":cancel,"font":"default","text_size":18}})]))?;
    loop {
        let (reply, result) = std::sync::mpsc::sync_channel(1);
        b.exchange(Event::UiEvents(id, reply))?;
        for event in result.recv()? {
            if event["kind"] == "dialog_result" && event["widget"]["id"].as_u64() == Some(u64::from(id)) {
                return Ok(event["value"].as_f64().unwrap_or(1.) as u32);
            }
        }
    }
}

struct Printf<'a> {
    vm: &'a mut Vm,
    args: &'a [Value],
    at: usize,
    pending: Option<Value>,
}
impl user32::format::Args for Printf<'_> {
    fn next(&mut self) -> R<u32> {
        let v = *self.args.get(self.at).ok_or(INVALID_PARAMETER)?;
        self.at += 1;
        if self.vm.str_bytes(v).is_some() {
            self.pending = Some(v);
            return Ok(1);
        }
        self.pending = None;
        word(v)
    }
    fn text(&mut self, pointer: u32, wide: bool) -> R<String> {
        let v = self.pending.take().unwrap_or(Value::Int(pointer.into()));
        text(self.vm, v, wide)
    }
}

pub(super) fn draw_text(vm: &mut Vm, hdc: u32, s: &str, rect: Value, format: u32) -> R<u32> {
    let mut r = rect_at(vm, rect)?;
    let b = state(vm).map_err(|_| 8u32)?;
    let font = b.win32_ui.gdi.font_of(hdc)?;
    let mut fonts = HostFonts(b);
    let m = gtext::Fonts::metrics(&mut fonts, &font)?;
    let text = if format & 0x800 == 0 {
        // DT_NOPREFIX unset: "&&" is "&", a single "&" underlines the next key.
        s.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&")
    } else {
        s.to_owned()
    };
    let text = if format & 0x40 != 0 { text.replace('\t', "        ") } else { text };
    let width = r[2] - r[0];
    let mut lines: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let para = para.trim_end_matches('\r');
        if format & 0x20 != 0 || format & 0x10 == 0 {
            lines.push(para.into());
            continue;
        }
        let mut line = String::new();
        for word_ in para.split_inclusive(' ') {
            let trial = format!("{line}{word_}");
            if !line.is_empty() && gtext::Fonts::extent(&mut fonts, &font, trial.trim_end())? > width {
                lines.push(std::mem::take(&mut line).trim_end().into());
                line.push_str(word_);
            } else {
                line = trial;
            }
        }
        lines.push(line.trim_end().into());
        if format & 0x20 != 0 {
            break;
        }
    }
    if format & 0x20 != 0 {
        lines.truncate(1);
    }
    let height = m.height * lines.len() as i32;
    if format & 0x400 != 0 {
        let widest = lines.iter().map(|l| gtext::Fonts::extent(&mut fonts, &font, l)).collect::<R<Vec<_>>>()?.into_iter().max().unwrap_or(0);
        r[2] = r[0] + widest;
        r[3] = r[1] + height;
        put_rect(vm, rect, r)?;
        return Ok(height as u32);
    }
    let mut y = match format & 0x0c {
        4 if format & 0x20 != 0 => r[1] + (r[3] - r[1] - m.height) / 2,
        8 if format & 0x20 != 0 => r[3] - m.height,
        _ => r[1],
    };
    for line in lines {
        let w = gtext::Fonts::extent(&mut HostFonts(state(vm).map_err(|_| 8u32)?), &font, &line)?;
        let x = match format & 3 {
            1 => r[0] + (width - w) / 2,
            2 => r[2] - w,
            _ => r[0],
        };
        // TextOut aligns from the top-left; restore the DC alignment after.
        let old = std::mem::replace(&mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi.dc_mut(hdc)?.text_align, 0);
        let result = gdib::text_out(vm, hdc, x, y, &line);
        state(vm).map_err(|_| 8u32)?.win32_ui.gdi.dc_mut(hdc)?.text_align = old;
        result?;
        y += m.height;
    }
    Ok(height as u32)
}

pub(super) fn string_resource(vm: &mut Vm, inst: u32, id: u32) -> R<Vec<u16>> {
    let image = module_image(vm, inst)?;
    let img = pe::Image::parse(&image)?;
    let block = img.find(&pe::Key::Id(6), &pe::Key::Id((id / 16 + 1) as u16), None)?;
    let data = img.data(block.rva, block.size)?;
    let mut at = 0;
    for i in 0..16 {
        let len = u16::from_le_bytes(data.get(at..at + 2).ok_or(13u32)?.try_into().unwrap()) as usize;
        at += 2;
        if i == id % 16 {
            return Ok(data.get(at..at + len * 2).ok_or(13u32)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect());
        }
        at += len * 2;
    }
    Err(1814)
}

pub(super) fn parse_menu(data: &[u8], at: &mut usize, user: &mut User, menu: u32) -> R<()> {
    loop {
        let flags = u16::from_le_bytes(data.get(*at..*at + 2).ok_or(13u32)?.try_into().unwrap());
        *at += 2;
        let id = if flags & 0x10 == 0 {
            let id = u16::from_le_bytes(data.get(*at..*at + 2).ok_or(13u32)?.try_into().unwrap());
            *at += 2;
            u32::from(id)
        } else {
            0
        };
        let mut t = Vec::new();
        loop {
            let u = u16::from_le_bytes(data.get(*at..*at + 2).ok_or(13u32)?.try_into().unwrap());
            *at += 2;
            if u == 0 {
                break;
            }
            t.push(u);
        }
        let submenu = if flags & 0x10 != 0 {
            let s = user.create_menu()?;
            parse_menu(data, at, user, s)?;
            s
        } else {
            0
        };
        let item_flags = u32::from(flags & !0x80) | if t.is_empty() && flags & 0x10 == 0 && id == 0 { 0x800 } else { 0 };
        user.menu(menu)?.items.push(user32::MenuItem { flags: item_flags, id, text: String::from_utf16_lossy(&t), submenu, data: 0, bitmaps: [0; 3] });
        if flags & 0x80 != 0 {
            return Ok(());
        }
    }
}

pub(super) fn invoke(vm: &mut Vm, name: &str, form: Value, args: &[Value]) -> Result<Value> {
    let wide = name.ends_with('W');
    sync(vm)?;
    // Calls that block on host input or need guest code leave early.
    match (name, args) {
        ("DialogBoxParamA" | "DialogBoxParamW" | "DialogBoxIndirectParamA" | "DialogBoxIndirectParamW", [inst, template, parent, proc_, param]) => {
            let r = super::dialog::run(vm, name, *inst, *template, *parent, *proc_, *param)?;
            return Ok(Value::Int(r.into()));
        }
        ("MessageBoxA" | "MessageBoxW", [_hwnd, msg, caption, kind]) => {
            let message = if null(*msg) { String::new() } else { text(vm, *msg, wide).unwrap_or_default() };
            let caption = if null(*caption) { "エラー".into() } else { text(vm, *caption, wide).unwrap_or_default() };
            let kind = word(*kind).unwrap_or(0);
            let r = message_box(vm, &message, &caption, kind)?;
            return Ok(Value::Int(r.into()));
        }
        ("GetMessageA" | "GetMessageW", [out, hwnd, min, max]) => {
            let (hwnd, min, max) = (word(*hwnd).unwrap_or(0), word(*min).unwrap_or(0), word(*max).unwrap_or(0));
            if hwnd != 0 && hwnd != u32::MAX && !state(vm)?.win32_ui.user.windows.contains_key(&hwnd) {
                state(vm)?.wininet.set_last_error(1400);
                return Ok(Value::Int(-1));
            }
            loop {
                pump(vm)?;
                let t = now(vm).unwrap_or(0);
                let pt = cursor_screen(vm).unwrap_or([0, 0]);
                let b = state(vm)?;
                if let Some(m) = b.win32_ui.user.peek(hwnd, min, max, true, t, pt) {
                    if !store(vm, *out, &m.to_bytes()) {
                        bail!("GetMessage output");
                    }
                    return Ok(Value::Int(i64::from(m.message != wm::QUIT)));
                }
                match b.win32_ui.user.next_timer(t) {
                    Some(ms) if ms < 20 => std::thread::sleep(std::time::Duration::from_millis(ms.max(1))),
                    _ => b.exchange(Event::Slice)?,
                }
            }
        }
        ("WaitMessage", []) => {
            loop {
                pump(vm)?;
                let t = now(vm).unwrap_or(0);
                let b = state(vm)?;
                if b.win32_ui.user.queue_status(0xff, t) >> 16 != 0 {
                    return Ok(Value::Int(1));
                }
                b.exchange(Event::Slice)?;
            }
        }
        ("MsgWaitForMultipleObjects", [count, handles, all, ms, mask]) => {
            let count = word(*count).unwrap_or(0);
            let list: Vec<u32> = if count == 0 { Vec::new() } else {
                read_bytes(vm, *handles, count as usize * 4).map(|b| b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()).unwrap_or_default()
            };
            let (all, ms, mask) = (word(*all).unwrap_or(0) != 0, word(*ms).unwrap_or(0), word(*mask).unwrap_or(0));
            let deadline = (ms != u32::MAX).then(|| std::time::Instant::now() + std::time::Duration::from_millis(ms.into()));
            loop {
                pump(vm)?;
                let t = now(vm).unwrap_or(0);
                let b = state(vm)?;
                if !list.is_empty() {
                    match b.win32_events.wait(&list, all, 0) {
                        Ok(crysirror_win32::events::WaitStart::Ready(n)) if n != crysirror_win32::events::TIMEOUT => return Ok(Value::Int(n.into())),
                        Err(code) => {
                            b.wininet.set_last_error(code);
                            return Ok(Value::Int(i64::from(u32::MAX)));
                        }
                        _ => {}
                    }
                }
                if b.win32_ui.user.queue_status(mask, t) & 0xffff != 0 {
                    return Ok(Value::Int(count.into()));
                }
                if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                    return Ok(Value::Int(258));
                }
                b.exchange(Event::Slice)?;
            }
        }
        ("DispatchMessageA" | "DispatchMessageW", [msg]) => {
            let m = Msg::from_bytes(&read_fixed(vm, *msg).ok_or_else(|| anyhow::anyhow!("DispatchMessage MSG"))?);
            if m.message == wm::TIMER && m.lparam != 0 {
                let r = super::guest::call(vm, m.lparam, &[m.hwnd, wm::TIMER, m.wparam, m.time])?;
                return Ok(Value::Int(r.into()));
            }
            if m.hwnd == 0 {
                return Ok(Value::Int(0));
            }
            let r = send(vm, m.hwnd, m.message, m.wparam, Value::Int(m.lparam.into()), wide)?;
            return Ok(Value::Int(r.unwrap_or(0).into()));
        }
        ("SendMessageA" | "SendMessageW" | "CallWindowProcA" | "CallWindowProcW" | "DefWindowProcA" | "DefWindowProcW" | "SendDlgItemMessageA" | "SendDlgItemMessageW", _) => {
            let (proc_, hwnd, msg, wparam, lparam) = match (name, args) {
                ("CallWindowProcA" | "CallWindowProcW", [p, h, m, w, l]) => (Some(word(*p).unwrap_or(0)), word(*h).unwrap_or(0), word(*m).unwrap_or(0), word(*w).unwrap_or(0), *l),
                ("SendDlgItemMessageA" | "SendDlgItemMessageW", [d, id, m, w, l]) => {
                    let (d, id) = (word(*d).unwrap_or(0), word(*id).unwrap_or(0));
                    let child = state(vm)?.win32_ui.user.windows.iter().find(|(_, x)| x.parent == d && x.id == id).map(|(&h, _)| h).unwrap_or(0);
                    (None, child, word(*m).unwrap_or(0), word(*w).unwrap_or(0), *l)
                }
                (_, [h, m, w, l]) => (None, word(*h).unwrap_or(0), word(*m).unwrap_or(0), word(*w).unwrap_or(0), *l),
                _ => bail!("{name} argument count"),
            };
            let r = if name.starts_with("DefWindowProc") {
                default_message(vm, hwnd, msg, wparam, lparam, wide)?
            } else if let Some(p) = proc_ {
                let code = args[0];
                if vm.str_bytes(code).is_some() || p != 0 && !default_procs(vm).contains(&p) {
                    // Guest code: a machine-code Ruby string or a guest address.
                    let r = super::guest::call_from_ruby(vm, code, &args[1..])?;
                    return Ok(Value::Int(r.into()));
                }
                default_message(vm, hwnd, msg, wparam, lparam, wide)?
            } else {
                send(vm, hwnd, msg, wparam, lparam, wide)?
            };
            let n = match r {
                Ok(n) => n,
                Err(e) => {
                    state(vm)?.wininet.set_last_error(e);
                    0
                }
            };
            return Ok(Value::Int(n.into()));
        }
        ("wsprintfA" | "wsprintfW", [buf, fmt, rest @ ..]) => {
            let fmt = text(vm, *fmt, wide).map_err(|e| anyhow::anyhow!("wsprintf format ({e})"))?;
            let out = {
                let mut a = Printf { vm, args: rest, at: 0, pending: None };
                user32::format::wsprintf(&fmt, &mut a, wide).map_err(|e| anyhow::anyhow!("wsprintf argument ({e})"))?
            };
            let mut bytes = encode(&out, wide);
            let n = bytes.len() / if wide { 2 } else { 1 };
            bytes.extend_from_slice(if wide { &[0, 0] } else { &[0] });
            if !store(vm, *buf, &bytes) {
                bail!("wsprintf output buffer");
            }
            return Ok(Value::Int(n as i64));
        }
        _ => {}
    }
    if matches!(name, "EnumWindows" | "EnumChildWindows" | "EnumThreadWindows") {
        // Guest callbacks run here so an exception can unwind through them.
        let w = |i: usize| args.get(i).and_then(|v| super::dword(*v)).unwrap_or(0);
        let user = &state(vm)?.win32_ui.user;
        let (list, callback, lparam) = match name {
            "EnumWindows" => (user.z_order(0), w(0), w(1)),
            "EnumChildWindows" => {
                let p = w(0);
                let list = if p == 0 { user.z_order(0).into_iter().flat_map(|t| user.descendants(t)).collect() } else { user.descendants(p) };
                (list, w(1), w(2))
            }
            // every window belongs to the game thread
            _ => (if w(0) == process::THREAD_ID { user.z_order(0) } else { Vec::new() }, w(1), w(2)),
        };
        if list.is_empty() && name == "EnumThreadWindows" {
            return Ok(Value::Int(0));
        }
        for h in list {
            // a window destroyed by an earlier callback is skipped
            if !state(vm)?.win32_ui.user.windows.contains_key(&h) {
                continue;
            }
            if super::guest::call(vm, callback, &[h, lparam])? == 0 {
                return Ok(Value::Int(0));
            }
        }
        return Ok(Value::Int(1));
    }
    let run = |vm: &mut Vm| -> R<u32> {
        match (name, args) {
            ("AdjustWindowRect" | "AdjustWindowRectEx", [r, style, menu, rest @ ..]) => {
                let ex = rest.first().map(|v| word(*v)).transpose()?.unwrap_or(0);
                let f = metrics::frame(word(*style)?, ex, word(*menu)? != 0);
                let x = rect_at(vm, *r)?;
                put_rect(vm, *r, [x[0] - f[0], x[1] - f[1], x[2] + f[2], x[3] + f[3]]).map(|_| 1)
            }
            ("GetSystemMetrics", [i]) => {
                let u = u(vm)?;
                Ok(metrics::system_metric(word(*i)?, u.screen, u.work) as u32)
            }
            ("GetSysColor", [i]) => Ok(metrics::sys_color(word(*i)?)),
            ("GetSysColorBrush", [i]) => {
                let c = metrics::sys_color(word(*i)?);
                state(vm).map_err(|_| 8u32)?.win32_ui.gdi.insert(Object::Brush(Brush::Solid(gdi::rgb(c))))
            }
            ("SystemParametersInfoA" | "SystemParametersInfoW", [action, param, pv, _ini]) => {
                let (action, param) = (word(*action)?, word(*param)?);
                match action {
                    0x30 => {
                        let w = u(vm)?.work;
                        put_rect(vm, *pv, w).map(|_| 1)
                    }
                    0x10 => {
                        let v = u32::from(u(vm)?.screensaver);
                        put32(vm, *pv, v).map(|_| 1)
                    }
                    0x11 => {
                        u(vm)?.screensaver = param != 0;
                        Ok(1)
                    }
                    0x3a | 0x34 | 0x32 => {
                        let size = u32::from_le_bytes(read_fixed(vm, *pv).ok_or(998u32)?);
                        let flags = if action == 0x3a { u(vm)?.sticky[0] } else { 0x7e };
                        let mut out = vec![0u8; size.max(8) as usize];
                        out[..4].copy_from_slice(&size.to_le_bytes());
                        out[4..8].copy_from_slice(&flags.to_le_bytes());
                        store(vm, *pv, &out).then_some(1).ok_or(998)
                    }
                    0x3b | 0x35 | 0x33 => {
                        let b = read_bytes(vm, *pv, 8)?;
                        if action == 0x3b {
                            u(vm)?.sticky[0] = u32::from_le_bytes(b[4..8].try_into().unwrap());
                        }
                        Ok(1)
                    }
                    0x0a => put32(vm, *pv, 31).map(|_| 1),
                    0x16 => put32(vm, *pv, 1).map(|_| 1),
                    0x70 => put32(vm, *pv, 10).map(|_| 1),
                    0x68 => put32(vm, *pv, 3).map(|_| 1),
                    0x4a => put32(vm, *pv, 1).map(|_| 1),
                    0x01 => put32(vm, *pv, 1).map(|_| 1),
                    0x05 => put32(vm, *pv, 1).map(|_| 1),
                    0x03 => store(vm, *pv, &[6, 0, 0, 0, 10, 0, 0, 0, 1, 0, 0, 0]).then_some(1).ok_or(998),
                    0x1f => {
                        let font = gdi::LogFont { height: -12, width: 0, escapement: 0, orientation: 0, weight: 400, italic: 0,
                            underline: 0, strike_out: 0, charset: 128, out_precision: 0, clip_precision: 0, quality: 0,
                            pitch_and_family: 0, face: "Yu Gothic UI".into() };
                        let bytes = if wide { font.to_bytes_w().to_vec() } else { font.to_bytes_a().to_vec() };
                        store(vm, *pv, &bytes).then_some(1).ok_or(998)
                    }
                    0x29 => {
                        // NONCLIENTMETRICSA: border, scroll, caption and menu sizes with fonts.
                        let size = u32::from_le_bytes(read_fixed(vm, *pv).ok_or(998u32)?) as usize;
                        if wide {
                            return nonclient_metrics_w(vm, *pv, size);
                        }
                        if size != 340 && size != 344 {
                            return Err(INVALID_PARAMETER);
                        }
                        let mut out = vec![0u8; size];
                        let font = gdi::LogFont { height: -12, width: 0, escapement: 0, orientation: 0, weight: 400, italic: 0,
                            underline: 0, strike_out: 0, charset: 128, out_precision: 0, clip_precision: 0, quality: 0,
                            pitch_and_family: 0, face: "Yu Gothic UI".into() };
                        let lf = font.to_bytes_a();
                        out[..4].copy_from_slice(&(size as u32).to_le_bytes());
                        for (i, v) in [1i32, 17, 17, 36, 22].iter().enumerate() {
                            out[4 + i * 4..8 + i * 4].copy_from_slice(&v.to_le_bytes());
                        }
                        out[24..84].copy_from_slice(&lf);
                        for (i, v) in [22i32, 22].iter().enumerate() {
                            out[84 + i * 4..88 + i * 4].copy_from_slice(&v.to_le_bytes());
                        }
                        out[92..152].copy_from_slice(&lf);
                        for (i, v) in [19i32, 19].iter().enumerate() {
                            out[152 + i * 4..156 + i * 4].copy_from_slice(&v.to_le_bytes());
                        }
                        out[160..220].copy_from_slice(&lf);
                        out[220..280].copy_from_slice(&lf);
                        out[280..340].copy_from_slice(&lf);
                        store(vm, *pv, &out).then_some(1).ok_or(998)
                    }
                    _ => Err(INVALID_PARAMETER),
                }
            }
            ("MonitorFromWindow" | "MonitorFromPoint", _) => Ok(0x0001_0001),
            ("GetMonitorInfoA" | "GetMonitorInfoW", [h, mi]) => {
                if word(*h)? != 0x0001_0001 {
                    return Err(INVALID_PARAMETER);
                }
                let size = u32::from_le_bytes(read_fixed(vm, *mi).ok_or(998u32)?);
                let ex = if wide { 104 } else { 72 };
                if size != 40 && size != ex {
                    return Err(INVALID_PARAMETER);
                }
                let (screen, work) = { let u = u(vm)?; (u.screen, u.work) };
                let mut out = vec![0u8; size as usize];
                out[..4].copy_from_slice(&size.to_le_bytes());
                for (i, v) in [0, 0, screen[0] as i32, screen[1] as i32, work[0], work[1], work[2], work[3]].iter().enumerate() {
                    out[4 + i * 4..8 + i * 4].copy_from_slice(&v.to_le_bytes());
                }
                out[36..40].copy_from_slice(&1u32.to_le_bytes());
                if size == ex {
                    let name = encode("\\\\.\\DISPLAY1", wide);
                    out[40..40 + name.len()].copy_from_slice(&name);
                }
                store(vm, *mi, &out).then_some(1).ok_or(998)
            }
            ("RegisterClassA" | "RegisterClassW" | "RegisterClassExA" | "RegisterClassExW", [info]) => {
                register(vm, *info, name.contains("Ex"), wide)
            }
            ("UnregisterClassA" | "UnregisterClassW", [class, _]) => {
                let key = class_key(vm, *class, wide)?;
                u(vm)?.unregister_class(&key).map(|_| 1)
            }
            ("CreateWindowExA" | "CreateWindowExW", [ex, class, title, style, x, y, w, h, parent, menu, instance, _param]) => {
                let key = class_key(vm, *class, wide)?;
                let title = if null(*title) { String::new() } else { text(vm, *title, wide)? };
                let rect = [signed(*x)?, signed(*y)?, signed(*w)?, signed(*h)?];
                let h = u(vm)?.create_window(word(*ex)?, &key, &title, word(*style)?, rect, word(*parent)?, word(*menu)?, word(*instance)?)?;
                u(vm)?.window_mut(h)?.ext.unicode = wide;
                super::controls::created(vm, h, word(*_param).unwrap_or(0)).map_err(|_| 1235u32)?;
                creation_messages(vm, h, &title, *class, *_param, wide)
            }
            ("DestroyWindow", [h]) => {
                destroy_messages(vm, word(*h)?).map_err(|_| 1235u32)?;
                super::dialog::destroyed(vm, word(*h)?).map_err(|_| 1235u32)?;
                let gone = u(vm)?.destroy_window(word(*h)?)?;
                let g = &mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi;
                for w in gone {
                    g.drop_window(w);
                }
                Ok(1)
            }
            ("GetDesktopWindow", []) => Ok(user32::DESKTOP),
            ("GetWindowLongA" | "GetWindowLongW", [h, i]) => u(vm)?.long(word(*h)?, signed(*i)?),
            ("SetWindowLongA" | "SetWindowLongW", [h, i, v]) => {
                let p = default_procs(vm)[usize::from(wide)];
                u(vm)?.set_long(word(*h)?, signed(*i)?, word(*v)?, p)
            }
            ("GetClassLongA" | "GetClassLongW", [h, i]) => u(vm)?.class_long(word(*h)?, signed(*i)?),
            ("SetClassLongA" | "SetClassLongW", [h, i, v]) => {
                let p = default_procs(vm)[usize::from(wide)];
                u(vm)?.set_class_long(word(*h)?, signed(*i)?, word(*v)?, p)
            }
            ("GetClassNameA" | "GetClassNameW", [h, buf, cap]) => {
                let name_ = u(vm)?.class_of(word(*h)?)?.name.clone();
                let cap = word(*cap)? as usize;
                if cap == 0 {
                    return Ok(0);
                }
                let width = if wide { 2 } else { 1 };
                let mut b = encode(&name_, wide);
                b.truncate((cap - 1) * width);
                let n = b.len() / width;
                b.extend_from_slice(&vec![0; width]);
                store(vm, *buf, &b).then_some(n as u32).ok_or(998)
            }
            ("GetParent", [h]) => {
                let w = u(vm)?.window(word(*h)?)?.clone();
                Ok(if w.style & metrics::WS_CHILD != 0 { w.parent } else { w.owner })
            }
            ("GetWindowThreadProcessId", [h, pid]) => {
                u(vm)?.window(word(*h)?)?;
                put32(vm, *pid, process::PROCESS_ID)?;
                Ok(process::THREAD_ID)
            }
            ("GetWindowRect", [h, r]) => {
                let x = u(vm)?.window_rect(word(*h)?)?;
                put_rect(vm, *r, x).map(|_| 1)
            }
            ("GetClientRect", [h, r]) => {
                let x = u(vm)?.client_rect(word(*h)?)?;
                put_rect(vm, *r, x).map(|_| 1)
            }
            ("ClientToScreen" | "ScreenToClient", [h, p]) => {
                let o = u(vm)?.client_origin(word(*h)?)?;
                let pt = point_at(vm, *p)?;
                let s = if name == "ClientToScreen" { 1 } else { -1 };
                put_point(vm, *p, [pt[0] + s * o[0], pt[1] + s * o[1]]).map(|_| 1)
            }
            ("MapWindowPoints", [from, to, pts, count]) => {
                let (a, b) = (u(vm)?.client_origin(word(*from)?)?, u(vm)?.client_origin(word(*to)?)?);
                let (dx, dy) = (a[0] - b[0], a[1] - b[1]);
                let n = word(*count)? as usize;
                let data = read_bytes(vm, *pts, n * 8)?;
                let out: Vec<u8> = data.chunks_exact(4).enumerate().flat_map(|(i, c)| {
                    (i32::from_le_bytes(c.try_into().unwrap()) + if i % 2 == 0 { dx } else { dy }).to_le_bytes()
                }).collect();
                if !store(vm, *pts, &out) {
                    return Err(998);
                }
                Ok((dy as u32 & 0xffff) << 16 | (dx as u32 & 0xffff))
            }
            ("MoveWindow", [h, x, y, w, hh, _repaint]) => {
                let h = word(*h)?;
                u(vm)?.set_pos(h, Some([signed(*x)?, signed(*y)?]), Some([signed(*w)?, signed(*hh)?]), None).map(|_| 1)
            }
            ("SetWindowPos", [h, after, x, y, cx, cy, flags]) => {
                let flags = word(*flags)?;
                if flags & 4 == 0 {
                    // not SWP_NOZORDER: hWndInsertAfter places the window
                    u(vm)?.insert_after(word(*h)?, word(*after)?)?;
                } else if flags & 0x10 == 0 && u(vm)?.window(word(*h)?)?.parent == 0 {
                    // an activating move of a top-level window raises it
                    u(vm)?.raise(word(*h)?);
                }
                let pos = (flags & 2 == 0).then(|| Ok::<_, u32>([signed(*x)?, signed(*y)?])).transpose()?;
                let size = (flags & 1 == 0).then(|| Ok::<_, u32>([signed(*cx)?, signed(*cy)?])).transpose()?;
                let show = if flags & 0x40 != 0 { Some(true) } else if flags & 0x80 != 0 { Some(false) } else { None };
                u(vm)?.set_pos(word(*h)?, pos, size, show).map(|_| 1)
            }
            ("ShowWindow", [h, cmd]) => u(vm)?.show(word(*h)?, word(*cmd)?).map(u32::from),
            ("SetWindowTextA" | "SetWindowTextW", [h, t]) => {
                let t = if null(*t) { String::new() } else { text(vm, *t, wide)? };
                u(vm)?.set_text(word(*h)?, &t).map(|_| 1)
            }
            ("GetWindowTextA" | "GetWindowTextW", [h, buf, cap]) => {
                let t = u(vm)?.window(word(*h)?)?.text.clone();
                let cap = word(*cap)? as usize;
                if cap == 0 {
                    return Ok(0);
                }
                let width = if wide { 2 } else { 1 };
                let mut b = encode(&t, wide);
                b.truncate((cap - 1) * width);
                let n = b.len() / width;
                b.extend_from_slice(&vec![0; width]);
                store(vm, *buf, &b).then_some(n as u32).ok_or(998)
            }
            ("GetWindowTextLengthA" | "GetWindowTextLengthW", [h]) => {
                let t = u(vm)?.window(word(*h)?)?.text.clone();
                Ok(if wide { t.encode_utf16().count() as u32 } else { encode(&t, false).len() as u32 })
            }
            ("IsWindow", [h]) => Ok(u32::from(u(vm)?.windows.contains_key(&word(*h)?))),
            ("IsWindowVisible", [h]) => {
                let u = u(vm)?;
                let mut h = word(*h)?;
                loop {
                    let Ok(w) = u.window(h) else { return Ok(0) };
                    if w.style & metrics::WS_VISIBLE == 0 {
                        return Ok(0);
                    }
                    if w.parent == 0 {
                        return Ok(1);
                    }
                    h = w.parent;
                }
            }
            ("IsIconic", [h]) => Ok(u32::from(u(vm)?.window(word(*h)?).is_ok_and(|w| w.style & metrics::WS_MINIMIZE != 0))),
            ("IsWindowEnabled", [h]) => Ok(u32::from(u(vm)?.window(word(*h)?).is_ok_and(|w| w.style & metrics::WS_DISABLED == 0))),
            ("EnableWindow", [h, on]) => {
                let w = u(vm)?.window_mut(word(*h)?)?;
                let was_disabled = w.style & metrics::WS_DISABLED != 0;
                if word(*on)? != 0 { w.style &= !metrics::WS_DISABLED } else { w.style |= metrics::WS_DISABLED }
                Ok(u32::from(was_disabled))
            }
            ("GetWindowPlacement", [h, wp]) => {
                let w = u(vm)?.window(word(*h)?)?.clone();
                let cmd = if w.style & metrics::WS_MINIMIZE != 0 { 2 } else if w.maximized { 3 } else { 1 };
                let mut out = vec![0u8; 44];
                out[..4].copy_from_slice(&44u32.to_le_bytes());
                out[8..12].copy_from_slice(&(cmd as u32).to_le_bytes());
                for (i, v) in [-1i32, -1, -1, -1, w.normal[0], w.normal[1], w.normal[2], w.normal[3]].iter().enumerate() {
                    out[12 + i * 4..16 + i * 4].copy_from_slice(&v.to_le_bytes());
                }
                store(vm, *wp, &out).then_some(1).ok_or(998)
            }
            ("GetActiveWindow", []) => Ok(u(vm)?.active),
            ("GetForegroundWindow", []) => {
                let focused = state(vm).map_err(|_| 8u32)?.win32_ui.view.as_ref().and_then(|v| v.lock().ok()?.focused).unwrap_or(true);
                Ok(if focused { u(vm)?.active } else { 0 })
            }
            ("SetForegroundWindow", [h]) => {
                let h = word(*h)?;
                u(vm)?.window(h)?;
                u(vm)?.active = h;
                u(vm)?.raise(h);
                Ok(1)
            }
            ("SetActiveWindow", [h]) => {
                let h = word(*h)?;
                if h != 0 && u(vm)?.window(h)?.parent != 0 {
                    return Err(INVALID_PARAMETER);
                }
                let previous = std::mem::replace(&mut u(vm)?.active, h);
                if h != 0 {
                    u(vm)?.raise(h);
                }
                Ok(previous)
            }
            ("BringWindowToTop", [h]) => {
                let h = word(*h)?;
                u(vm)?.window(h)?;
                u(vm)?.raise(h);
                Ok(1)
            }
            ("GetWindow", [h, cmd]) => u(vm)?.get_window(word(*h)?, word(*cmd)?),
            ("GetTopWindow", [h]) => {
                let h = word(*h)?;
                if h != 0 && h != user32::DESKTOP {
                    u(vm)?.window(h)?;
                }
                Ok(u(vm)?.z_order(h).first().copied().unwrap_or(0))
            }
            ("GetAncestor", [h, flags]) => u(vm)?.ancestor(word(*h)?, word(*flags)?),
            ("IsChild", [parent, h]) => Ok(u32::from(u(vm)?.is_child(word(*parent)?, word(*h)?))),
            ("WindowFromPoint", [x, y]) => Ok(u(vm)?.window_from_point([signed(*x)?, signed(*y)?])),
            ("ChildWindowFromPoint" | "RealChildWindowFromPoint", [h, x, y]) => {
                let skip = if name == "RealChildWindowFromPoint" { 1 } else { 0 };
                u(vm)?.child_from_point(word(*h)?, [signed(*x)?, signed(*y)?], skip)
            }
            ("ChildWindowFromPointEx", [h, x, y, flags]) => u(vm)?.child_from_point(word(*h)?, [signed(*x)?, signed(*y)?], word(*flags)?),

            ("GetFocus", []) => Ok(u(vm)?.focus),
            ("SetFocus", [h]) => {
                let h = word(*h)?;
                if h != 0 {
                    u(vm)?.window(h)?;
                }
                Ok(std::mem::replace(&mut u(vm)?.focus, h))
            }
            ("GetLastActivePopup", [h]) => {
                let h = word(*h)?;
                u(vm)?.window(h).map(|_| h)
            }
            ("GetCapture", []) => Ok(u(vm)?.capture),
            ("SetCapture", [h]) => {
                let h = word(*h)?;
                u(vm)?.window(h)?;
                Ok(std::mem::replace(&mut u(vm)?.capture, h))
            }
            ("ReleaseCapture", []) => {
                u(vm)?.capture = 0;
                Ok(1)
            }
            ("GetCursorPos", [p]) => {
                let pt = cursor_screen(vm)?;
                put_point(vm, *p, pt).map(|_| 1)
            }
            ("SetCursorPos", [x, y]) => {
                let mut pt = [signed(*x)?, signed(*y)?];
                if let Some(c) = u(vm)?.clip {
                    pt = [pt[0].clamp(c[0], c[2] - 1), pt[1].clamp(c[1], c[3] - 1)];
                }
                u(vm)?.requests.push(Request::Warp(pt));
                Ok(1)
            }
            ("ClipCursor", [r]) => {
                let clip = if null(*r) { None } else { Some(rect_at(vm, *r)?) };
                u(vm)?.clip = clip;
                Ok(1)
            }
            ("GetClipCursor", [r]) => {
                let c = { let u = u(vm)?; u.clip.unwrap_or([0, 0, u.screen[0] as i32, u.screen[1] as i32]) };
                put_rect(vm, *r, c).map(|_| 1)
            }
            ("ShowCursor", [show]) => {
                let u = u(vm)?;
                let was = u.cursor_shown();
                u.cursor_count += if word(*show)? != 0 { 1 } else { -1 };
                let now_shown = u.cursor_shown();
                if was != now_shown {
                    u.requests.push(Request::CursorVisible(now_shown));
                }
                Ok(u.cursor_count as u32)
            }
            ("SetCursor", [h]) => {
                let h = word(*h)?;
                let previous = std::mem::replace(&mut u(vm)?.cursor, h);
                apply_cursor(vm, h).map_err(|_| 1235u32)?;
                Ok(previous)
            }
            ("LoadCursorA" | "LoadCursorW" | "LoadIconA" | "LoadIconW", [inst, id]) => {
                let cursor = name.starts_with("LoadCursor");
                let inst = word(*inst)?;
                if inst == 0 {
                    let id = word(*id)?;
                    let known = if cursor { system_cursor(id).is_some() } else { (32512..=32518).contains(&id) };
                    return if known { Ok(if cursor { SYSTEM_CURSOR } else { SYSTEM_ICON } | id) } else { Err(1814) };
                }
                load_group(vm, inst, *id, cursor, wide)
            }
            ("CreateCursor", [_inst, hx, hy, w, h, and, xor]) => {
                let (w, h) = (word(*w)?, word(*h)?);
                if w == 0 || h == 0 || w > 256 || h > 256 {
                    return Err(INVALID_PARAMETER);
                }
                let stride = w.div_ceil(16) as usize * 2;
                let (a, x) = (read_bytes(vm, *and, stride * h as usize)?, read_bytes(vm, *xor, stride * h as usize)?);
                let mut rgba = Vec::with_capacity((w * h * 4) as usize);
                for y in 0..h as usize {
                    for i in 0..w as usize {
                        let bit = |p: &[u8]| p[y * stride + i / 8] >> (7 - i % 8) & 1;
                        rgba.extend_from_slice(match (bit(&a), bit(&x)) {
                            (0, 0) => &[0, 0, 0, 255],
                            (0, _) => &[255, 255, 255, 255],
                            (_, 0) => &[0, 0, 0, 0],
                            _ => &[0, 0, 0, 255], // screen inversion approximated by black
                        });
                    }
                }
                let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
                let handle = new_image_handle(ui);
                ui.cursors.insert(handle, CursorImage { width: w, height: h, hotspot: [word(*hx)?.min(w - 1), word(*hy)?.min(h - 1)], rgba, defined: false });
                Ok(handle)
            }
            ("TrackMouseEvent" | "_TrackMouseEvent", [tme]) => {
                let b = read_bytes(vm, *tme, 16)?;
                let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
                if w(0) != 16 {
                    return Err(INVALID_PARAMETER);
                }
                let (flags, hwnd, hover) = (w(1), w(2), w(3));
                if flags & 0x4000_0000 != 0 {
                    let t = u(vm)?.tracking.unwrap_or((0, 0, 0));
                    let out: Vec<u8> = [16, t.0, t.1, t.2].iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
                    return store(vm, *tme, &out).then_some(1).ok_or(998);
                }
                u(vm)?.window(hwnd)?;
                u(vm)?.tracking = if flags & 0x8000_0000 != 0 { None } else { Some((flags, hwnd, hover)) };
                Ok(1)
            }
            ("GetKeyboardState", [out]) => {
                let down = keys(vm).map_err(|_| 1235u32)?;
                let toggled = toggles(vm).map_err(|_| 1235u32)?;
                let bytes: Vec<u8> = (0..256).map(|i| u8::from(down[i]) << 7 | u8::from(toggled[i])).collect();
                store(vm, *out, &bytes).then_some(1).ok_or(998)
            }
            ("GetKeyNameTextA" | "GetKeyNameTextW", [lparam, buf, cap]) => {
                let name_ = keyboard::key_name(word(*lparam)?).unwrap_or("");
                let cap = word(*cap)? as usize;
                if cap == 0 {
                    return Ok(0);
                }
                let width = if wide { 2 } else { 1 };
                let mut b = encode(name_, wide);
                b.truncate((cap - 1) * width);
                let n = b.len() / width;
                b.extend_from_slice(&vec![0; width]);
                store(vm, *buf, &b).then_some(n as u32).ok_or(998)
            }
            ("MapVirtualKeyA" | "MapVirtualKeyW" | "MapVirtualKeyExA" | "MapVirtualKeyExW", [code, kind, ..]) => Ok(keyboard::map_virtual_key(word(*code)?, word(*kind)?)),
            ("GetKeyboardLayout", [_]) => Ok(keyboard::LAYOUT),
            ("GetKeyboardLayoutList", [n, list]) => {
                if word(*n)? == 0 {
                    return Ok(1);
                }
                put32(vm, *list, keyboard::LAYOUT).map(|_| 1)
            }
            ("GetKeyboardType", [i]) => Ok(keyboard::keyboard_type(word(*i)?)),
            ("PeekMessageA" | "PeekMessageW", [out, hwnd, min, max, remove]) => {
                pump(vm).map_err(|_| 1235u32)?;
                let t = now(vm)?;
                let pt = cursor_screen(vm).unwrap_or([0, 0]);
                let (hwnd, min, max, remove) = (word(*hwnd)?, word(*min)?, word(*max)?, word(*remove)? & 1 != 0);
                match u(vm)?.peek(hwnd, min, max, remove, t, pt) {
                    Some(m) => store(vm, *out, &m.to_bytes()).then_some(1).ok_or(998),
                    None => Ok(0),
                }
            }
            ("PostMessageA" | "PostMessageW", [h, m, w, l]) => {
                let t = now(vm)?;
                u(vm)?.post(Msg { hwnd: word(*h)?, message: word(*m)?, wparam: word(*w)?, lparam: word(*l)?, time: t as u32, pt: [0, 0] }).map(|_| 1)
            }
            ("PostThreadMessageA" | "PostThreadMessageW", [tid, m, w, l]) => {
                if word(*tid)? != process::THREAD_ID {
                    return Err(1444); // ERROR_INVALID_THREAD_ID
                }
                let t = now(vm)?;
                u(vm)?.post(Msg { hwnd: 0, message: word(*m)?, wparam: word(*w)?, lparam: word(*l)?, time: t as u32, pt: [0, 0] }).map(|_| 1)
            }
            ("PostQuitMessage", [code]) => {
                u(vm)?.post_quit(word(*code)?);
                Ok(0)
            }
            ("GetQueueStatus", [flags]) => {
                pump(vm).map_err(|_| 1235u32)?;
                let t = now(vm)?;
                Ok(u(vm)?.queue_status(word(*flags)?, t))
            }
            ("TranslateMessage", [msg]) => {
                let m = Msg::from_bytes(&read_fixed(vm, *msg).ok_or(998u32)?);
                if !matches!(m.message, wm::KEYDOWN | wm::SYSKEYDOWN) {
                    return Ok(0);
                }
                let down = keys(vm).map_err(|_| 1235u32)?;
                let base = keyboard::map_virtual_key(m.wparam, 2);
                if base == 0 {
                    return Ok(0);
                }
                let shift = down[0x10] != (toggles(vm).map_err(|_| 1235u32)?[0x14]);
                let c = match (base as u8, down[0x10]) {
                    (b'A'..=b'Z', _) => if shift { base } else { base + 32 },
                    (c, true) => u32::from(match c {
                        b'1' => b'!', b'2' => b'"', b'3' => b'#', b'4' => b'$', b'5' => b'%', b'6' => b'&',
                        b'7' => b'\'', b'8' => b'(', b'9' => b')', b'-' => b'=', b'^' => b'~', b'\\' => b'|',
                        b'@' => b'`', b'[' => b'{', b';' => b'+', b':' => b'*', b']' => b'}', b',' => b'<',
                        b'.' => b'>', b'/' => b'?', other => other,
                    }),
                    _ => base,
                };
                let message = if m.message == wm::SYSKEYDOWN { wm::SYSCHAR } else { wm::CHAR };
                u(vm)?.post(Msg { message, wparam: c, ..m }).map(|_| 1)
            }
            ("TranslateAcceleratorW" | "TranslateAcceleratorA" | "TranslateAccelerator", [hwnd, table, msg]) => {
                let m = Msg::from_bytes(&read_fixed(vm, *msg).ok_or(998u32)?);
                if !matches!(m.message, wm::KEYDOWN | wm::SYSKEYDOWN | wm::CHAR | wm::SYSCHAR) {
                    return Ok(0);
                }
                let down = keys(vm).map_err(|_| 1235u32)?;
                let (hwnd, table) = (word(*hwnd)?, word(*table)?);
                let u = u(vm)?;
                let entries = u.accelerators.get(&table).ok_or(6u32)?;
                let found = entries.iter().find(|a| {
                    let virt = a.flags & 1 != 0;
                    let key_match = if virt { matches!(m.message, wm::KEYDOWN | wm::SYSKEYDOWN) && u32::from(a.key) == m.wparam } else { matches!(m.message, wm::CHAR | wm::SYSCHAR) && u32::from(a.key) == m.wparam };
                    key_match && (a.flags & 4 != 0) == down[0x10] && (a.flags & 8 != 0) == down[0x11] && (a.flags & 0x10 != 0) == down[0x12]
                });
                match found {
                    Some(a) => {
                        let cmd = 1 << 16 | u32::from(a.cmd);
                        u.post(Msg { hwnd, message: wm::COMMAND, wparam: cmd, ..m }).map(|_| 1)
                    }
                    None => Ok(0),
                }
            }
            ("SetTimer", [h, id, elapse, proc_]) => {
                let t = now(vm)?;
                u(vm)?.set_timer(word(*h)?, word(*id)?, word(*elapse)?, word(*proc_)?, t)
            }
            ("KillTimer", [h, id]) => u(vm)?.kill_timer(word(*h)?, word(*id)?).map(|_| 1),
            ("SetWindowsHookExA" | "SetWindowsHookExW" | "SetWindowsHookExAW" | "SetWindowsHookA" | "SetWindowsHookW", [id, proc_, rest @ ..]) => {
                let (id, proc_) = (signed(*id)?, word(*proc_)?);
                let thread = match rest {
                    [_module, thread, ..] => word(*thread)?,
                    _ => process::THREAD_ID,
                };
                if proc_ == 0 || !matches!(id, -1 | 2 | 3 | 4 | 5 | 7 | 12 | 13 | 14) || thread != 0 && thread != process::THREAD_ID {
                    return Err(INVALID_PARAMETER);
                }
                let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
                let h = 0x0006_0000 + (ui.hooks.len() as u32 + 1) * 2;
                ui.hooks.insert(0, (h, id, proc_));
                Ok(h)
            }
            ("UnhookWindowsHookEx", [h]) => {
                let h = word(*h)?;
                let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
                let n = ui.hooks.len();
                ui.hooks.retain(|x| x.0 != h);
                if ui.hooks.len() == n { Err(1404) } else { Ok(1) }
            }
            ("CallNextHookEx", [h, code, wp, lp]) => {
                let h = word(*h)?;
                let hooks = state(vm).map_err(|_| 8u32)?.win32_ui.hooks.clone();
                let Some(i) = hooks.iter().position(|x| x.0 == h) else { return Ok(0) };
                let id = hooks[i].1;
                match hooks[i + 1..].iter().find(|x| x.1 == id) {
                    Some(&(_, _, next)) => super::guest::call(vm, next, &[word(*code)?, word(*wp)?, word(*lp)?]).map_err(|_| 1235),
                    None => Ok(0),
                }
            }
            ("FindWindowA" | "FindWindowW", [class, title]) => {
                find(vm, *class, *title, wide, 0)
            }
            ("FindWindowExA" | "FindWindowExW", [parent, after, class, title]) => {
                let _ = parent;
                find(vm, *class, *title, wide, word(*after)?)
            }
            ("keybd_event", [vk, _scan, flags, _extra]) => {
                inject_key(vm, word(*vk)? & 0xff, word(*flags)? & 2 == 0).map_err(|_| 1235u32)?;
                Ok(0)
            }
            ("SendInput", [count, inputs, size]) => {
                // INPUT (28 bytes): keyboard records inject keys; mouse records move/click.
                let (n, size) = (word(*count)?, word(*size)?);
                if size != 28 {
                    return Err(INVALID_PARAMETER);
                }
                let data = read_bytes(vm, *inputs, (n * 28) as usize)?;
                for rec in data.chunks_exact(28) {
                    let v = |o: usize| u32::from_le_bytes(rec[o..o + 4].try_into().unwrap());
                    match v(0) {
                        1 => {
                            let vk = u32::from(u16::from_le_bytes([rec[4], rec[5]]));
                            inject_key(vm, vk, v(8) & 2 == 0).map_err(|_| 1235u32)?;
                        }
                        0 => mouse_input(vm, v(4) as i32, v(8) as i32, v(16)).map_err(|_| 1235u32)?,
                        _ => {}
                    }
                }
                Ok(n)
            }
            ("mouse_event", [flags, dx, dy, _data, _extra]) => {
                mouse_input(vm, signed(*dx)?, signed(*dy)?, word(*flags)?).map_err(|_| 1235u32)?;
                Ok(0)
            }
            ("IsDialogMessageA" | "IsDialogMessageW" | "IsDialogMessage", [d, m]) => {
                let m = Msg::from_bytes(&read_fixed(vm, *m).ok_or(998u32)?);
                super::dialog::is_dialog_message(vm, word(*d)?, &m).map_err(|_| 1235u32)
            }
            ("GetDlgCtrlID", [h]) => Ok(u(vm)?.window(word(*h)?)?.id),
            ("RegisterWindowMessageA" | "RegisterWindowMessageW" | "RegisterClipboardFormatA" | "RegisterClipboardFormatW", [s]) => {
                let s = text(vm, *s, wide)?;
                u(vm)?.register_name(&s)
            }
            ("GetProcessWindowStation", []) => Ok(0x0000_00a4),
            ("GetUserObjectInformationW" | "GetUserObjectInformationA", [h, index, info, len, needed]) => {
                let h = word(*h)?;
                let (name_, kind) = {
                    let s = &u(vm)?.session;
                    match (s.stations.get(&h), s.desktops.get(&h)) {
                        (Some(n), _) => (n.clone(), "WindowStation"),
                        (_, Some(n)) => (n.clone(), "Desktop"),
                        _ => return Err(6),
                    }
                };
                let z = |t: &str| { let mut b = encode(t, wide); b.extend_from_slice(if wide { &[0, 0] } else { &[0] }); b };
                let data: Vec<u8> = match word(*index)? {
                    // UOI_FLAGS: WSF_VISIBLE for the interactive station
                    1 => [0u32, 0, u32::from(kind == "WindowStation")].iter().flat_map(|v| v.to_le_bytes()).collect(),
                    2 => z(&name_),
                    3 => z(kind),
                    // UOI_USER_SID: no SID is reported
                    4 => Vec::new(),
                    // UOI_HEAPSIZE in KB
                    5 => 12288u32.to_le_bytes().to_vec(),
                    // UOI_IO: the input desktop
                    6 => 1u32.to_le_bytes().to_vec(),
                    _ => return Err(INVALID_PARAMETER),
                };
                put32(vm, *needed, data.len() as u32)?;
                if (word(*len)? as usize) < data.len() {
                    return Err(122);
                }
                store(vm, *info, &data).then_some(1).ok_or(998)
            }
            ("WinHelpW" | "WinHelpA", _) => Err(2), // no help viewer in the guest
            ("EndDialog", [h, result]) => {
                let h = word(*h)?;
                if super::dialog::end(vm, h, word(*result)?).map_err(|_| 1235u32)? {
                    return Ok(1);
                }
                let class = u(vm)?.class_of(h)?.name.clone();
                if class != "#32770" {
                    return Err(1420); // ERROR_WINDOW_NOT_DIALOG
                }
                u(vm)?.destroy_window(h).map(|_| 1)
            }
            ("GetDlgItem", [d, id]) => {
                let (d, id) = (word(*d)?, word(*id)?);
                let u = u(vm)?;
                u.window(d)?;
                u.windows.iter().find(|(_, w)| w.parent == d && w.id == id).map(|(&h, _)| h).ok_or(1421)
            }
            ("GetDlgItemInt" | "SetDlgItemInt" | "GetDlgItemTextW" | "GetDlgItemTextA" | "SetDlgItemTextA" | "SetDlgItemTextW" | "CheckDlgButton" | "IsDlgButtonChecked", [d, id, rest @ ..]) => {
                let (d, id) = (word(*d)?, word(*id)?);
                let child = u(vm)?.windows.iter().find(|(_, w)| w.parent == d && w.id == id).map(|(&h, _)| h).ok_or(1421u32)?;
                match (name, rest) {
                    ("GetDlgItemInt", [ok, sign]) => {
                        let t = u(vm)?.window(child)?.text.trim().to_owned();
                        let signed_ = word(*sign)? != 0;
                        let v = if signed_ { t.parse::<i32>().ok().map(|n| n as u32) } else { t.parse::<u32>().ok() };
                        put32(vm, *ok, u32::from(v.is_some()))?;
                        Ok(v.unwrap_or(0))
                    }
                    ("SetDlgItemInt", [v, sign]) => {
                        let t = if word(*sign)? != 0 { (word(*v)? as i32).to_string() } else { word(*v)?.to_string() };
                        u(vm)?.set_text(child, &t).map(|_| 1)
                    }
                    ("GetDlgItemTextW" | "GetDlgItemTextA", [buf, cap]) => {
                        let t = u(vm)?.window(child)?.text.clone();
                        let cap = word(*cap)? as usize;
                        if cap == 0 {
                            return Ok(0);
                        }
                        let width = if wide { 2 } else { 1 };
                        let mut bytes = encode(&t, wide);
                        bytes.truncate((cap - 1) * width);
                        let n = bytes.len() / width;
                        bytes.extend_from_slice(&vec![0; width]);
                        store(vm, *buf, &bytes).then_some(n as u32).ok_or(998)
                    }
                    ("SetDlgItemTextA" | "SetDlgItemTextW", [s]) => {
                        let t = if null(*s) { String::new() } else { text(vm, *s, wide)? };
                        u(vm)?.set_text(child, &t).map(|_| 1)
                    }
                    ("CheckDlgButton", [check]) => {
                        u(vm)?.window_mut(child)?.check = word(*check)?;
                        Ok(1)
                    }
                    ("IsDlgButtonChecked", []) => Ok(u(vm)?.window(child)?.check),
                    _ => Err(INVALID_PARAMETER),
                }
            }
            ("CheckRadioButton", [d, first, last, check]) => {
                let (d, first, last, check) = (word(*d)?, word(*first)?, word(*last)?, word(*check)?);
                let u = u(vm)?;
                for w in u.windows.values_mut().filter(|w| w.parent == d && (first..=last).contains(&w.id)) {
                    w.check = u32::from(w.id == check);
                }
                Ok(1)
            }
            ("CreatePopupMenu" | "CreateMenu", []) => u(vm)?.create_menu(),
            ("DestroyMenu", [m]) => {
                let m = word(*m)?;
                u(vm)?.menu(m)?;
                u(vm)?.destroy_menu(m);
                Ok(1)
            }
            ("AppendMenuA" | "AppendMenuW", [m, flags, id, item]) => {
                let (m, flags, id) = (word(*m)?, word(*flags)?, word(*id)?);
                let text_ = if flags & 0x800 != 0 || flags & 0x104 != 0 || null(*item) { String::new() } else { text(vm, *item, wide)? };
                let submenu = if flags & 0x10 != 0 { id } else { 0 };
                u(vm)?.menu(m)?.items.push(user32::MenuItem { flags, id, text: text_, submenu, data: 0, bitmaps: [0; 3] });
                Ok(1)
            }
            ("DeleteMenu", [m, pos, flags]) => {
                let (m, pos, flags) = (word(*m)?, word(*pos)?, word(*flags)?);
                let (owner, index) = u(vm)?.find_item(m, pos, flags & 0x400 != 0).ok_or(1456u32)?;
                let item = u(vm)?.menu(owner)?.items.remove(index);
                if item.submenu != 0 {
                    u(vm)?.destroy_menu(item.submenu);
                }
                Ok(1)
            }
            ("CheckMenuItem" | "EnableMenuItem", [m, item, flags]) => {
                let (m, item, flags) = (word(*m)?, word(*item)?, word(*flags)?);
                let Some((owner, index)) = u(vm)?.find_item(m, item, flags & 0x400 != 0) else { return Ok(u32::MAX) };
                let it = &mut u(vm)?.menu(owner)?.items[index];
                let mask = if name == "CheckMenuItem" { 8 } else { 3 };
                let previous = it.flags & mask;
                it.flags = it.flags & !mask | flags & mask;
                Ok(previous)
            }
            ("GetMenuState", [m, item, flags]) => {
                let (m, item, flags) = (word(*m)?, word(*item)?, word(*flags)?);
                let Some((owner, index)) = u(vm)?.find_item(m, item, flags & 0x400 != 0) else { return Ok(u32::MAX) };
                let it = u(vm)?.menu(owner)?.items[index].clone();
                if it.submenu != 0 {
                    let n = u(vm)?.menu(it.submenu)?.items.len() as u32;
                    return Ok(n << 8 | (it.flags & 0xff));
                }
                Ok(it.flags & 0xffff)
            }
            ("GetMenuItemCount", [m]) => Ok(u(vm)?.menu(word(*m)?)?.items.len() as u32),
            ("GetMenuItemID", [m, pos]) => {
                let it = u(vm)?.menu(word(*m)?)?.items.get(word(*pos)? as usize).cloned();
                Ok(it.map_or(u32::MAX, |i| if i.submenu != 0 { u32::MAX } else { i.id }))
            }
            ("GetSubMenu", [m, pos]) => Ok(u(vm)?.menu(word(*m)?)?.items.get(word(*pos)? as usize).map_or(0, |i| i.submenu)),
            ("GetMenu", [h]) => Ok(u(vm)?.window(word(*h)?)?.menu),
            ("SetMenu", [h, m]) => {
                let (h, m) = (word(*h)?, word(*m)?);
                if m != 0 {
                    u(vm)?.menu(m)?;
                }
                // The client area shrinks below a new menu bar; the window keeps its size.
                u(vm)?.window_mut(h)?.menu = m;
                Ok(1)
            }
            ("DrawMenuBar", [h]) => u(vm)?.window(word(*h)?).map(|_| 1),
            ("GetSystemMenu", [h, revert]) => u(vm)?.system_menu(word(*h)?, word(*revert)? != 0),
            ("SetMenuItemInfoA" | "SetMenuItemInfoW", [m, item, by_pos, info]) => {
                let (m, item, by_pos) = (word(*m)?, word(*item)?, word(*by_pos)? != 0);
                let b = read_bytes(vm, *info, 44)?;
                let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
                if w(0) != 44 && w(0) != 48 {
                    return Err(INVALID_PARAMETER);
                }
                let mask = w(1);
                let (owner, index) = u(vm)?.find_item(m, item, by_pos).ok_or(1456u32)?;
                let label = if mask & 0x40 != 0 || mask & 0x10 != 0 && w(2) & 0x800 == 0 {
                    let p = w(9);
                    if p != 0 { Some(text(vm, Value::Int(p.into()), wide)?) } else { Some(String::new()) }
                } else {
                    None
                };
                let it = &mut u(vm)?.menu(owner)?.items[index];
                if mask & 0x100 != 0 || mask & 0x10 != 0 {
                    it.flags = it.flags & 0xffff_fb00 | w(2) & 0x4ff;
                }
                if mask & 1 != 0 {
                    it.flags = it.flags & !0x108b | w(3) & 0x108b;
                }
                if mask & 2 != 0 {
                    it.id = w(4);
                }
                if mask & 4 != 0 {
                    it.submenu = w(5);
                }
                if mask & 0x20 != 0 {
                    it.data = w(8);
                }
                if let Some(l) = label {
                    it.text = l;
                }
                Ok(1)
            }
            ("GetMenuItemRect", [h, m, item, r]) => {
                let (h, m, item) = (word(*h)?, word(*m)?, word(*item)? as usize);
                let menu = u(vm)?.menu(m)?.items.clone();
                if item >= menu.len() {
                    return Err(INVALID_PARAMETER);
                }
                // Menu bar items laid out from the left of the client origin.
                let origin = u(vm)?.client_origin(h)?;
                let width = |t: &str| t.replace('&', "").chars().count() as i32 * 8 + 12;
                let x: i32 = menu[..item].iter().map(|i| width(&i.text)).sum();
                let top = origin[1] - metrics::MENU;
                put_rect(vm, *r, [origin[0] + x, top, origin[0] + x + width(&menu[item].text), origin[1]]).map(|_| 1)
            }
            ("LoadMenuA" | "LoadMenuW", [inst, id]) => {
                let key = resource_key(vm, *id, wide)?;
                let image = module_image(vm, word(*inst)?)?;
                let img = pe::Image::parse(&image)?;
                let r = img.find(&pe::Key::Id(4), &key, None)?;
                let data = img.data(r.rva, r.size)?;
                let user = u(vm)?;
                let m = user.create_menu()?;
                let mut at = 4;
                parse_menu(&data, &mut at, user, m)?;
                Ok(m)
            }
            ("LoadAcceleratorsW" | "LoadAcceleratorsA", [inst, id]) => {
                let key = resource_key(vm, *id, wide)?;
                let image = module_image(vm, word(*inst)?)?;
                let img = pe::Image::parse(&image)?;
                let r = img.find(&pe::Key::Id(9), &key, None)?;
                let data = img.data(r.rva, r.size)?;
                let mut entries = Vec::new();
                for e in data.chunks_exact(8) {
                    entries.push(user32::Accelerator { flags: e[0], key: u16::from_le_bytes([e[2], e[3]]), cmd: u16::from_le_bytes([e[4], e[5]]) });
                    if e[0] & 0x80 != 0 {
                        break;
                    }
                }
                let user = u(vm)?;
                let h = 0x0004_0000 + user.accelerators.len() as u32 * 2 + 2;
                user.accelerators.insert(h, entries);
                Ok(h)
            }
            ("LoadStringA" | "LoadStringW", [inst, id, buf, cap]) => {
                let (inst, id, cap) = (word(*inst)?, word(*id)?, word(*cap)?);
                let s = string_resource(vm, inst, id)?;
                if wide && cap == 0 && inst & !3 != 0 && inst != crysirror_win32::process::IMAGE_BASE {
                    // A game DLL's string: a fresh read-only copy.
                    let bytes: Vec<u8> = s.iter().flat_map(|w| w.to_le_bytes()).chain([0, 0]).collect();
                    let p = guest_alloc(vm, &bytes)?;
                    put32(vm, *buf, p)?;
                    return Ok(s.len() as u32);
                }
                if wide && cap == 0 {
                    // A zero capacity returns a pointer to the read-only resource text.
                    let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
                    let p = match ui.strings.get(&id) {
                        Some(&p) => p,
                        None => {
                            let bytes: Vec<u8> = s.iter().flat_map(|w| w.to_le_bytes()).chain([0, 0]).collect();
                            let p = guest_alloc(vm, &bytes)?;
                            state(vm).map_err(|_| 8u32)?.win32_ui.strings.insert(id, p);
                            p
                        }
                    };
                    put32(vm, *buf, p)?;
                    return Ok(s.len() as u32);
                }
                if cap == 0 {
                    return Err(INVALID_PARAMETER);
                }
                let mut bytes = if wide { s.iter().flat_map(|w| w.to_le_bytes()).collect() } else { crysirror_win32::nls::cp932::encode(&s) };
                let width = if wide { 2 } else { 1 };
                bytes.truncate((cap as usize - 1) * width);
                let n = bytes.len() / width;
                bytes.extend_from_slice(&vec![0; width]);
                store(vm, *buf, &bytes).then_some(n as u32).ok_or(998)
            }
            ("LoadBitmapA" | "LoadBitmapW", [inst, id]) => {
                if word(*inst)? == 0 {
                    return Err(1814); // OEM bitmaps are not provided
                }
                let key = resource_key(vm, *id, wide)?;
                let image = module_image(vm, word(*inst)?)?;
                let img = pe::Image::parse(&image)?;
                let r = img.find(&pe::Key::Id(2), &key, None)?;
                let data = img.data(r.rva, r.size)?;
                bitmap_from_dib(vm, &data)
            }
            ("LoadImageA" | "LoadImageW", [inst, id, kind, _cx, _cy, flags]) => {
                let (kind, flags) = (word(*kind)?, word(*flags)?);
                let data = if flags & 0x10 != 0 {
                    let path = text(vm, *id, wide)?;
                    let b = state(vm).map_err(|_| 8u32)?;
                    let p = b.win32_files.disk_name(&path)?;
                    let storage = b.assets.storage.clone();
                    let mut found = None;
                    for mount in [Mount::Save, Mount::Asset] {
                        let req = VfsPath::new(mount, p.relative()).map_err(|_| 123u32)?;
                        if let Ok(Some(f)) = crysirror_resource::capability_lookup::resolve_ascii_case_insensitive(storage.as_ref(), &req)
                            && let Ok(bytes) = storage.read(&f)
                        {
                            found = Some(bytes);
                            break;
                        }
                    }
                    found.ok_or(2u32)?
                } else {
                    if word(*inst)? == 0 {
                        let id = word(*id)?;
                        return match kind {
                            1 if (32512..=32518).contains(&id) => Ok(SYSTEM_ICON | id),
                            2 if system_cursor(id).is_some() => Ok(SYSTEM_CURSOR | id),
                            _ => Err(1814),
                        };
                    }
                    if kind != 0 {
                        return load_group(vm, word(*inst)?, *id, kind == 2, wide);
                    }
                    let key = resource_key(vm, *id, wide)?;
                    let image = module_image(vm, word(*inst)?)?;
                    let img = pe::Image::parse(&image)?;
                    let r = img.find(&pe::Key::Id(2), &key, None)?;
                    let mut d = vec![0u8; 0];
                    d.extend(img.data(r.rva, r.size)?);
                    // Resource bitmaps have no file header.
                    let mut with_header = b"BM".to_vec();
                    with_header.extend_from_slice(&[0; 12]);
                    with_header.extend(d);
                    with_header
                };
                match kind {
                    0 => {
                        if data.get(..2) != Some(b"BM") {
                            return Err(13);
                        }
                        bitmap_from_dib(vm, &data[14..])
                    }
                    1 | 2 => {
                        // ICO/CUR files: ICONDIR then entries with file offsets.
                        let count = u16::from_le_bytes(data.get(4..6).ok_or(13u32)?.try_into().unwrap()) as usize;
                        let mut best: Option<(u32, usize)> = None;
                        for i in 0..count {
                            let e = data.get(6 + i * 16..22 + i * 16).ok_or(13u32)?;
                            let w = if e[0] == 0 { 256 } else { u32::from(e[0]) };
                            let score = (u32::from(w <= 32) << 20) | w << 8 | u32::from(u16::from_le_bytes([e[6], e[7]]));
                            if best.is_none_or(|(s, _)| score > s) {
                                best = Some((score, i));
                            }
                        }
                        let (_, i) = best.ok_or(13u32)?;
                        let e = &data[6 + i * 16..22 + i * 16];
                        let hotspot = [u32::from(u16::from_le_bytes([e[4], e[5]])), u32::from(u16::from_le_bytes([e[6], e[7]]))];
                        let (size, offset) = (u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize, u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize);
                        let (w, h, rgba) = icon_rgba(data.get(offset..offset + size).ok_or(13u32)?)?;
                        let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
                        let handle = new_image_handle(ui);
                        let hotspot = if kind == 2 { hotspot } else { [w / 2, h / 2] };
                        ui.cursors.insert(handle, CursorImage { width: w, height: h, hotspot, rgba, defined: false });
                        Ok(handle)
                    }
                    _ => Err(INVALID_PARAMETER),
                }
            }
            ("GetDC" | "GetWindowDC", [h]) => {
                let h = word(*h)?;
                let target = if h == 0 || h == user32::DESKTOP { Target::Screen } else {
                    u(vm)?.window(h)?;
                    Target::Window(h)
                };
                state(vm).map_err(|_| 8u32)?.win32_ui.gdi.create_dc(target)
            }
            ("ReleaseDC", [_h, hdc]) => {
                let hdc = word(*hdc)?;
                let g = &mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi;
                if g.dc(hdc).map(|d| d.target == Target::Memory).unwrap_or(true) {
                    return Ok(0);
                }
                g.delete_dc(hdc).map(|_| 1)
            }
            ("BeginPaint", [h, ps]) => {
                let h = word(*h)?;
                let update = u(vm)?.window(h)?.update;
                let client = u(vm)?.client_rect(h)?;
                let paint = update.unwrap_or([0, 0, 0, 0]);
                u(vm)?.validate(h, None)?;
                let hdc = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.create_dc(Target::Window(h))?;
                let background = u(vm)?.class_of(h)?.background;
                let erased = update.is_some() && background != 0;
                if erased {
                    fill(vm, hdc, client, background)?;
                }
                let mut out = vec![0u8; 64];
                out[..4].copy_from_slice(&hdc.to_le_bytes());
                out[4..8].copy_from_slice(&u32::from(!erased && update.is_some()).to_le_bytes());
                for (i, v) in paint.iter().enumerate() {
                    out[8 + i * 4..12 + i * 4].copy_from_slice(&v.to_le_bytes());
                }
                store(vm, *ps, &out).then_some(hdc).ok_or(998)
            }
            ("EndPaint", [_h, ps]) => {
                let b = read_bytes(vm, *ps, 4)?;
                let hdc = u32::from_le_bytes(b[..4].try_into().unwrap());
                let _ = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.delete_dc(hdc);
                Ok(1)
            }
            ("InvalidateRect" | "InvalidateRgn", [h, r, _erase]) => {
                let h = word(*h)?;
                let rect = if name == "InvalidateRect" && !null(*r) { Some(rect_at(vm, *r)?) } else { None };
                if h == 0 {
                    let all: Vec<u32> = u(vm)?.windows.keys().copied().collect();
                    for w in all {
                        u(vm)?.invalidate(w, None)?;
                    }
                    return Ok(1);
                }
                u(vm)?.invalidate(h, rect).map(|_| 1)
            }
            ("ValidateRect", [h, r]) => {
                let rect = if null(*r) { None } else { Some(rect_at(vm, *r)?) };
                u(vm)?.validate(word(*h)?, rect).map(|_| 1)
            }
            ("GetUpdateRect", [h, r, _erase]) => {
                let update = u(vm)?.window(word(*h)?)?.update;
                if !null(*r) {
                    put_rect(vm, *r, update.unwrap_or([0; 4]))?;
                }
                Ok(u32::from(update.is_some()))
            }
            ("UpdateWindow", [h]) => {
                let h = word(*h)?;
                if u(vm)?.window(h)?.update.is_some() && u(vm)?.window(h)?.proc_ == Proc::Default {
                    u(vm)?.validate(h, None)?;
                }
                Ok(1)
            }
            ("RedrawWindow", [h, r, _rgn, flags]) => {
                let (h, flags) = (word(*h)?, word(*flags)?);
                let h = if h == 0 { MAIN } else { h };
                let rect = if null(*r) { None } else { Some(rect_at(vm, *r)?) };
                if flags & 1 != 0 {
                    u(vm)?.invalidate(h, rect)?;
                }
                if flags & 8 != 0 {
                    u(vm)?.validate(h, rect)?;
                }
                Ok(1)
            }
            ("FillRect", [hdc, r, brush]) => {
                let r = rect_at(vm, *r)?;
                fill(vm, word(*hdc)?, r, word(*brush)?)
            }
            ("FrameRect", [hdc, r, brush]) => {
                let r = rect_at(vm, *r)?;
                let (hdc, brush) = (word(*hdc)?, word(*brush)?);
                for side in [[r[0], r[1], r[2], r[1] + 1], [r[0], r[3] - 1, r[2], r[3]], [r[0], r[1], r[0] + 1, r[3]], [r[2] - 1, r[1], r[2], r[3]]] {
                    fill(vm, hdc, side, brush)?;
                }
                Ok(1)
            }
            ("InvertRect", [hdc, r]) => {
                let r = rect_at(vm, *r)?;
                gdib::with_surface(vm, word(*hdc)?, |s, _, _| {
                    for y in r[1]..r[3] {
                        for x in r[0]..r[2] {
                            if let Some(v) = s.get(x, y) {
                                s.set(x, y, !v);
                            }
                        }
                    }
                    Ok(1)
                })
            }
            ("DrawTextW" | "DrawTextA", [hdc, s, count, r, format]) => {
                let count = signed(*count)?;
                let t = if count < 0 { text(vm, *s, wide)? } else { gdib::counted(vm, *s, count, wide)? };
                draw_text(vm, word(*hdc)?, &t, *r, word(*format)?)
            }
            ("CharLowerW" | "CharUpperW" | "CharLowerBuffW" | "CharUpperBuffW" | "CharUpperA" | "CharUpperBuffA", _) => {
                super::user_ext::char_case(vm, name, args)
            }
            ("CharLowerA", [s]) => {
                if let Value::Int(n) = s
                    && (0..0x10000).contains(n)
                {
                    let c = *n as u8;
                    return Ok(u32::from(c.to_ascii_lowercase()));
                }
                let n = super::memory::length(vm, *s, false).map_err(|_| 998u32)? as usize;
                let bytes = read_bytes(vm, *s, n)?;
                let lower = lower_cp932(&bytes);
                store(vm, *s, &lower).then_some(dword(*s).unwrap_or(1)).ok_or(998)
            }
            ("CharLowerBuffA", [s, n]) => {
                let n = word(*n)? as usize;
                let bytes = read_bytes(vm, *s, n)?;
                let lower = lower_cp932(&bytes);
                store(vm, *s, &lower).then_some(n as u32).ok_or(998)
            }
            ("OemToCharW" | "OemToCharBuffA" | "OemToCharBuffW" | "CharToOemA" | "CharToOemW" | "CharToOemBuffA" | "CharToOemBuffW", _) => {
                super::user_ext::oem(vm, name, args)
            }
            ("OemToCharA", [src, dst]) => {
                // The OEM and ANSI code pages are both 932.
                let n = super::memory::length(vm, *src, false).map_err(|_| 998u32)? as usize;
                let mut bytes = read_bytes(vm, *src, n)?;
                bytes.push(0);
                store(vm, *dst, &bytes).then_some(1).ok_or(998)
            }
            _ => Err(INVALID_PARAMETER),
        }
    };
    let result = run(vm);
    flush(vm)?;
    let b = state(vm)?;
    let n = match result {
        Ok(n) => n,
        Err(user32::NEEDS_GUEST_CODE) => bail!("{name} needs a guest window procedure"),
        Err(code) => {
            b.wininet.set_last_error(code);
            match name {
                "CheckMenuItem" | "EnableMenuItem" | "GetMenuState" => u32::MAX,
                _ => 0,
            }
        }
    };
    let signed_form = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    Ok(Value::Int(if signed_form { i64::from(n as i32) } else { i64::from(n) }))
}

/// NONCLIENTMETRICSW (500 bytes, 504 with iPaddedBorderWidth).
fn nonclient_metrics_w(vm: &mut Vm, pv: Value, size: usize) -> R<u32> {
    if size != 500 && size != 504 {
        return Err(INVALID_PARAMETER);
    }
    let font = gdi::LogFont { height: -12, width: 0, escapement: 0, orientation: 0, weight: 400, italic: 0,
        underline: 0, strike_out: 0, charset: 128, out_precision: 0, clip_precision: 0, quality: 0,
        pitch_and_family: 0, face: "Yu Gothic UI".into() };
    let lf = font.to_bytes_w();
    let mut out = vec![0u8; size];
    out[..4].copy_from_slice(&(size as u32).to_le_bytes());
    let mut put = |at: usize, v: i32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    for (i, v) in [1i32, 17, 17, 36, 22].iter().enumerate() {
        put(4 + i * 4, *v);
    }
    put(116, 22);
    put(120, 22);
    put(216, 19);
    put(220, 19);
    if size == 504 {
        put(500, metrics::PADDED_BORDER);
    }
    for at in [24, 124, 224, 316, 408] {
        out[at..at + 92].copy_from_slice(&lf);
    }
    store(vm, pv, &out).then_some(1).ok_or(998)
}

pub(super) fn u(vm: &mut Vm) -> R<&mut User> {
    Ok(&mut state(vm).map_err(|_| 8u32)?.win32_ui.user)
}

pub(super) fn lower_cp932(bytes: &[u8]) -> Vec<u8> {
    let units = crysirror_win32::nls::cp932::decode(bytes);
    let lower: Vec<u16> = String::from_utf16_lossy(&units).to_lowercase().encode_utf16().collect();
    let out = crysirror_win32::nls::cp932::encode(&lower);
    if out.len() == bytes.len() { out } else { bytes.to_ascii_lowercase() }
}

/// A 32-bit device-dependent bitmap from a packed DIB (no file header).
pub(super) fn bitmap_from_dib(vm: &mut Vm, data: &[u8]) -> R<u32> {
    let dib = raster::parse_dib(data, 0, &[])?;
    let offset = (dib.header_size + dib.table_bytes) as usize;
    let bits = data.get(offset..offset + dib.image_size() as usize).ok_or(13u32)?;
    let src = raster::dib_bitmap(&dib).decode(bits);
    let b = state(vm).map_err(|_| 8u32)?;
    let h = b.win32_ui.gdi.create_bitmap(dib.width, dib.height, 32, None)?;
    let bm = b.win32_ui.gdi.bitmap_mut(h)?;
    bm.save(&mut b.win32_memory, &src)?;
    Ok(h)
}
