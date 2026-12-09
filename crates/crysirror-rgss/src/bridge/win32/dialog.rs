// SPDX-License-Identifier: MPL-2.0
//! Modal and modeless dialogs from DLGTEMPLATE/DLGTEMPLATEEX: the dialog and its
//! controls are USER32 windows; the shared UI shows them over the game
//! canvas and returns button, toggle and text edits as WM_COMMAND to the
//! guest dialog procedure. The modal loop runs until EndDialog; modeless
//! dialogs are polled while the game pumps messages.
use super::{guest, state};
use crate::Event;
use anyhow::{Result, bail};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::{pe, user32::{ClassKey, Msg, wm}};
use serde_json::json;
use std::collections::BTreeMap;

const ROOT: u32 = 62_000;
const MODELESS_ROOT: u32 = 100_000;

#[derive(Default)]
pub(in crate::bridge) struct Dialogs {
    /// Dialog HWND -> (dialog procedure, Some(result) after EndDialog).
    pub open: BTreeMap<u32, (u32, Option<u32>)>,
    pub(super) shown: BTreeMap<u32, Shown>,
    next_root: u32,
}

struct Item {
    style: u32,
    rect: [i32; 4],
    id: u32,
    class: String,
    text: String,
}

fn words(b: &[u8], at: &mut usize) -> Result<String> {
    let w = |at: usize| u16::from_le_bytes([b.get(at).copied().unwrap_or(0), b.get(at + 1).copied().unwrap_or(0)]);
    match w(*at) {
        0 => {
            *at += 2;
            Ok(String::new())
        }
        0xffff => {
            let ord = w(*at + 2);
            *at += 4;
            Ok(format!("#{ord}"))
        }
        _ => {
            let mut u = Vec::new();
            while w(*at) != 0 {
                u.push(w(*at));
                *at += 2;
                if *at >= b.len() {
                    bail!("dialog template string");
                }
            }
            *at += 2;
            Ok(String::from_utf16_lossy(&u))
        }
    }
}
fn i16_at(b: &[u8], at: usize) -> i32 {
    i32::from(i16::from_le_bytes([b[at], b[at + 1]]))
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// (style, rect in dialog units, title, items)
fn parse(b: &[u8]) -> Result<(u32, [i32; 4], String, Vec<Item>)> {
    if b.len() < 18 {
        bail!("dialog template too short");
    }
    let ex = u16::from_le_bytes([b[0], b[1]]) == 1 && u16::from_le_bytes([b[2], b[3]]) == 0xffff;
    let (style, count, mut at) = if ex { (u32_at(b, 12), usize::from(u16::from_le_bytes([b[16], b[17]])), 18) } else { (u32_at(b, 0), usize::from(u16::from_le_bytes([b[8], b[9]])), 10) };
    let rect = [i16_at(b, at), i16_at(b, at + 2), i16_at(b, at + 4), i16_at(b, at + 6)];
    at += 8;
    let _menu = words(b, &mut at)?;
    let _class = words(b, &mut at)?;
    let title = words(b, &mut at)?;
    if style & 0x40 != 0 {
        at += if ex { 6 } else { 2 };
        let _font = words(b, &mut at)?;
    }
    let mut items = Vec::new();
    for _ in 0..count.min(512) {
        at = (at + 3) & !3;
        if at + 18 > b.len() {
            break;
        }
        let (style, base) = if ex { (u32_at(b, at + 8), at + 12) } else { (u32_at(b, at), at + 8) };
        let rect = [i16_at(b, base), i16_at(b, base + 2), i16_at(b, base + 4), i16_at(b, base + 6)];
        let (id, mut p) = if ex { (u32_at(b, base + 8), base + 12) } else { (u32::from(u16::from_le_bytes([b[base + 8], b[base + 9]])), base + 10) };
        let class = match words(b, &mut p)?.as_str() {
            "#128" => "Button".into(),
            "#129" => "Edit".into(),
            "#130" => "Static".into(),
            "#131" => "ListBox".into(),
            "#132" => "ScrollBar".into(),
            "#133" => "ComboBox".into(),
            other => other.to_owned(),
        };
        let text = words(b, &mut p)?;
        let extra = usize::from(u16::from_le_bytes([b.get(p).copied().unwrap_or(0), b.get(p + 1).copied().unwrap_or(0)]));
        at = p + 2 + extra;
        items.push(Item { style, rect, id, class, text });
    }
    Ok((style, rect, title, items))
}

/// The shared-UI widget of control `index` under a dialog's root widget.
fn widget_id(root: u32, index: usize) -> u32 {
    root + 1 + index as u32
}

/// A dialog on screen: its root widget, template items and control HWNDs.
pub(in crate::bridge) struct Shown {
    root: u32,
    items: Vec<Item>,
    controls: Vec<u32>,
    modal: bool,
}

/// The template bytes of a dialog resource or an in-memory template.
fn template_bytes(vm: &mut Vm, name: &str, inst: Value, template: Value) -> Result<Vec<u8>> {
    if name.contains("Indirect") {
        let a = super::dword(template).unwrap_or(0);
        let mut b = vec![0u8; 0x4000];
        let mem = &mut state(vm)?.win32_memory;
        // Read as much of the template as is mapped.
        let mut n = b.len();
        while n > 0 && mem.read(a, &mut b[..n]).is_err() {
            n /= 2;
        }
        b.truncate(n);
        Ok(b)
    } else {
        let key = super::kernel::resource_key(vm, template, name.ends_with('W')).map_err(|e| anyhow::anyhow!("dialog name ({e})"))?;
        let image = super::kernel::module_image(vm, super::dword(inst).unwrap_or(0)).map_err(|e| anyhow::anyhow!("dialog resource ({e})"))?;
        let img = pe::Image::parse(&image).map_err(|e| anyhow::anyhow!("module image ({e})"))?;
        let r = img.find(&pe::Key::Id(5), &key, None).map_err(|e| anyhow::anyhow!("RT_DIALOG ({e})"))?;
        img.data(r.rva, r.size).map_err(|e| anyhow::anyhow!("RT_DIALOG ({e})"))
    }
}

/// Create the dialog and control windows, show them through the shared UI
/// and deliver WM_INITDIALOG.
fn build(vm: &mut Vm, bytes: &[u8], parent: u32, proc_: u32, lparam: u32, modal: bool) -> Result<u32> {
    let (style, du, title, items) = parse(bytes)?;
    // Dialog units at 96 DPI with the 9-point UI font (base 7 x 15).
    let px = |r: [i32; 4]| [r[0] * 7 / 4, r[1] * 15 / 8, r[2] * 7 / 4, r[3] * 15 / 8];
    let size = px(du);
    let b = state(vm)?;
    let canvas = if b.win32_ui.canvas == [0, 0] { [640, 480] } else { b.win32_ui.canvas };
    let root = if modal {
        ROOT
    } else {
        b.win32_ui.dialogs_table.next_root += 1;
        MODELESS_ROOT + (b.win32_ui.dialogs_table.next_root % 64) * 1000
    };
    let user = &mut b.win32_ui.user;
    let origin = if style & 0x0800 != 0 || modal { [(canvas[0] as i32 - size[2]) / 2, (canvas[1] as i32 - size[3]) / 2] } else { [du[0] * 7 / 4, du[1] * 15 / 8] };
    // WS_VISIBLE comes from the template for a modeless dialog
    let visible = if modal { 0x1000_0000 } else { style & 0x1000_0000 };
    let dlg = user
        .create_window(0, &ClassKey::Name("#32770".into()), &title, style & !0x1000_0000 | visible, [origin[0], origin[1], size[2], size[3] + 23], parent, 0, 0x0040_0000)
        .map_err(|e| anyhow::anyhow!("dialog window ({e})"))?;
    // DWLP_DLGPROC
    if let Ok(w) = user.window_mut(dlg) {
        w.extra[4..8].copy_from_slice(&proc_.to_le_bytes());
    }
    let mut controls = Vec::new();
    for item in &items {
        let r = px(item.rect);
        let h = user
            .create_window(0, &ClassKey::Name(item.class.clone()), &item.text, item.style | 0x4000_0000, r, dlg, item.id, 0x0040_0000)
            .map_err(|e| anyhow::anyhow!("dialog control ({e})"))?;
        controls.push(h);
    }
    b.win32_ui.dialogs_table.open.insert(dlg, (proc_, None));
    // Shared UI presentation.
    let mut ops = vec![
        json!({"op":"put","widget":{"id":root,"rect":[origin[0], origin[1], size[2], size[3] + 23],"kind":"panel","modal":modal,"visible":visible != 0,"color":[240,240,240,255],"clip_children":true}}),
        json!({"op":"put","widget":{"id":root + 900,"parent":root,"rect":[8, 2, size[2] - 16, 20],"kind":"label","text":title,"font":"default","text_size":15,"text_color":[0,0,0,255],"z":1}}),
    ];
    for (i, item) in items.iter().enumerate() {
        let r = px(item.rect);
        let rect = [r[0], r[1] + 23, r[2], r[3]];
        let kind = match (item.class.as_str(), item.style & 0xf) {
            ("Button", 2 | 3 | 4 | 5 | 9) => "toggle",
            ("Button", 7) => "label",
            ("Button", _) => "button",
            ("Edit", _) => "text_field",
            _ => "label",
        };
        let label = item.text.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&");
        ops.push(json!({"op":"put","widget":{"id":widget_id(root, i),"parent":root,"rect":rect,"kind":kind,"text":label,"font":"default","text_size":14,
            "color":if kind == "label" { [240,240,240,0] } else { [225,225,225,255] },"text_color":[0,0,0,255],"z":2}}));
    }
    state(vm)?.exchange(Event::Ui(ops))?;
    let focus = controls.first().copied().unwrap_or(0);
    state(vm)?.win32_ui.dialogs_table.shown.insert(dlg, Shown { root, items, controls, modal });
    // WM_INITDIALOG with the first tab stop as the focus candidate.
    if proc_ != 0 {
        guest::call(vm, proc_, &[dlg, 0x110, focus, lparam])?;
    }
    Ok(dlg)
}

/// Deliver the dialog's widget activity as WM_COMMAND and keep edit text
/// current. Returns false when the dialog is gone.
fn poll(vm: &mut Vm, dlg: u32) -> Result<bool> {
    let Some(shown) = state(vm)?.win32_ui.dialogs_table.shown.get(&dlg) else { return Ok(false) };
    let (root, count) = (shown.root, shown.items.len());
    let proc_ = state(vm)?.win32_ui.dialogs_table.open.get(&dlg).map_or(0, |e| e.0);
    let (reply, rx) = std::sync::mpsc::sync_channel(1);
    state(vm)?.exchange(Event::UiEvents(root, reply))?;
    let mut commands = Vec::new();
    for event in rx.recv()? {
        let Some(id) = event["widget"]["id"].as_u64().map(|v| v as u32) else { continue };
        if id <= root || id > root + count as u32 {
            continue;
        }
        if matches!(event["kind"].as_str(), Some("activate" | "change" | "value_changed")) {
            commands.push((id - root - 1) as usize);
        }
    }
    let Some(shown) = state(vm)?.win32_ui.dialogs_table.shown.get(&dlg) else { return Ok(false) };
    let edits: Vec<(usize, u32)> = shown.items.iter().enumerate().filter(|(_, it)| it.class == "Edit").map(|(i, _)| (i, shown.controls[i])).collect();
    let info: Vec<(u32, u32, u32, bool)> = shown.items.iter().zip(&shown.controls).map(|(it, &h)| (it.id, h, it.style & 0xf, it.class == "Button")).collect();
    // Text fields keep the control text current.
    for (i, h) in edits {
        let (reply, rx) = std::sync::mpsc::sync_channel(1);
        state(vm)?.exchange(Event::UiWidget(widget_id(root, i), reply))?;
        if let Some(t) = rx.recv()?["text"].as_str() {
            let _ = state(vm)?.win32_ui.user.set_text(h, t);
        }
    }
    for i in commands {
        let (id, h, style, button) = info[i];
        if button && matches!(style, 3 | 5 | 9) {
            let w = state(vm)?.win32_ui.user.window_mut(h).map_err(|e| anyhow::anyhow!("{e}"))?;
            w.check = u32::from(w.check == 0);
        }
        let handled = proc_ != 0 && guest::call(vm, proc_, &[dlg, wm::COMMAND, id & 0xffff, h])? != 0;
        if !handled && matches!(id, 1 | 2) {
            state(vm)?.win32_ui.dialogs_table.open.insert(dlg, (proc_, Some(id)));
        }
    }
    Ok(true)
}

/// Remove a dialog's widgets (DestroyWindow, EndDialog).
pub(super) fn destroyed(vm: &mut Vm, dlg: u32) -> Result<()> {
    if let Some(shown) = state(vm)?.win32_ui.dialogs_table.shown.remove(&dlg) {
        state(vm)?.exchange(Event::Ui(vec![json!({"op":"remove","id":shown.root})]))?;
    }
    state(vm)?.win32_ui.dialogs_table.open.remove(&dlg);
    Ok(())
}

pub(super) fn run(vm: &mut Vm, name: &str, inst: Value, template: Value, parent: Value, proc_: Value, param: Value) -> Result<u32> {
    let bytes = template_bytes(vm, name, inst, template)?;
    let proc_ = super::dword(proc_).unwrap_or(0);
    let dlg = build(vm, &bytes, super::dword(parent).unwrap_or(0), proc_, super::dword(param).unwrap_or(0), true)?;
    let result = loop {
        if let Some((_, Some(r))) = state(vm)?.win32_ui.dialogs_table.open.get(&dlg) {
            break *r;
        }
        state(vm)?.exchange(Event::Slice)?;
        guest::run_threads(vm)?;
        poll(vm, dlg)?;
        // Messages posted to the dialog reach its procedure.
        let now = state(vm)?.win32_clock.counter() / 10_000;
        while let Some(m) = state(vm)?.win32_ui.user.peek(dlg, 0, 0, true, now, [0, 0]) {
            let Msg { message, wparam, lparam, .. } = m;
            if proc_ != 0 {
                guest::call(vm, proc_, &[dlg, message, wparam, lparam])?;
            }
        }
    };
    destroyed(vm, dlg)?;
    let gone = state(vm)?.win32_ui.user.destroy_window(dlg).unwrap_or_default();
    for g in gone {
        state(vm)?.win32_ui.gdi.drop_window(g);
    }
    Ok(result)
}

/// CreateDialogParam/CreateDialogIndirectParam: a modeless dialog whose
/// widget activity is delivered while the game pumps messages.
pub(super) fn create(vm: &mut Vm, name: &str, inst: Value, template: Value, parent: Value, proc_: Value, param: Value) -> Result<u32> {
    let bytes = template_bytes(vm, name, inst, template)?;
    let proc_ = super::dword(proc_).unwrap_or(0);
    build(vm, &bytes, super::dword(parent).unwrap_or(0), proc_, super::dword(param).unwrap_or(0), false)
}

/// Poll every modeless dialog (from the message pump).
pub(super) fn poll_modeless(vm: &mut Vm) -> Result<()> {
    let open: Vec<u32> = state(vm)?.win32_ui.dialogs_table.shown.iter().filter(|(_, s)| !s.modal).map(|(&h, _)| h).collect();
    for dlg in open {
        if !state(vm)?.win32_ui.user.windows.contains_key(&dlg) {
            destroyed(vm, dlg)?;
            continue;
        }
        poll(vm, dlg)?;
        // EndDialog on a modeless dialog hides it; the caller destroys it.
        if let Some((_, Some(_))) = state(vm)?.win32_ui.dialogs_table.open.get(&dlg) {
            let root = state(vm)?.win32_ui.dialogs_table.shown.get(&dlg).map(|s| s.root);
            if let Some(root) = root {
                state(vm)?.exchange(Event::Ui(vec![json!({"op":"put","widget":{"id":root,"visible":false}})]))?;
            }
            let _ = state(vm)?.win32_ui.user.show(dlg, 0);
        }
    }
    Ok(())
}

/// IsDialogMessage: keyboard navigation of a modeless dialog. Enter sends
/// IDOK (or the default push button), Escape IDCANCEL, Tab moves the focus
/// among WS_TABSTOP controls; other messages for the dialog or its
/// controls are dispatched to them.
pub(super) fn is_dialog_message(vm: &mut Vm, dlg: u32, m: &Msg) -> Result<u32> {
    let user = &state(vm)?.win32_ui.user;
    if !user.windows.contains_key(&dlg) || !(m.hwnd == dlg || user.is_child(dlg, m.hwnd)) {
        return Ok(0);
    }
    poll(vm, dlg)?;
    let proc_ = state(vm)?.win32_ui.dialogs_table.open.get(&dlg).map_or(0, |e| e.0);
    if m.message == wm::KEYDOWN {
        let command = match m.wparam {
            0x0d => {
                let user = &state(vm)?.win32_ui.user;
                // the default push button (BS_DEFPUSHBUTTON 1), else IDOK
                let def = user.descendants(dlg).into_iter().find(|&c| user.window(c).is_ok_and(|w| w.style & 0xf == 1 && user.class_of(c).is_ok_and(|k| k.name == "Button")));
                Some(def.and_then(|c| user.window(c).ok().map(|w| (w.id, c))).unwrap_or((1, 0)))
            }
            0x1b => Some((2, 0)),
            0x09 => {
                let user = &mut state(vm)?.win32_ui.user;
                let stops: Vec<u32> = user.descendants(dlg).into_iter().filter(|&c| user.window(c).is_ok_and(|w| w.style & 0x0001_0000 != 0 && w.style & 0x0800_0000 == 0 && w.style & 0x1000_0000 != 0)).collect();
                if !stops.is_empty() {
                    let at = stops.iter().position(|&c| c == user.focus);
                    let shift = super::window::keys(vm)?.get(0x10).copied().unwrap_or(false);
                    let n = stops.len();
                    let next = match at {
                        Some(i) if shift => stops[(i + n - 1) % n],
                        Some(i) => stops[(i + 1) % n],
                        None => stops[0],
                    };
                    state(vm)?.win32_ui.user.focus = next;
                }
                None
            }
            _ => None,
        };
        if let Some((id, from)) = command {
            if proc_ != 0 {
                guest::call(vm, proc_, &[dlg, wm::COMMAND, id & 0xffff, from])?;
            }
            return Ok(1);
        }
        if m.wparam == 0x09 {
            return Ok(1);
        }
    }
    if m.hwnd == dlg && proc_ != 0 {
        guest::call(vm, proc_, &[dlg, m.message, m.wparam, m.lparam])?;
    } else if m.hwnd != dlg {
        super::window::send(vm, m.hwnd, m.message, m.wparam, Value::Int(m.lparam.into()), false)?.ok();
    }
    Ok(1)
}

/// EndDialog for a running modal dialog.
pub(super) fn end(vm: &mut Vm, dlg: u32, result: u32) -> Result<bool> {
    let open = &mut state(vm)?.win32_ui.dialogs_table.open;
    match open.get_mut(&dlg) {
        Some(entry) => {
            entry.1 = Some(result);
            Ok(true)
        }
        None => Ok(false),
    }
}
