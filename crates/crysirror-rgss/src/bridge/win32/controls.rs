// SPDX-License-Identifier: MPL-2.0
//! Window procedures of the standard USER32 controls: Button, Edit,
//! Static, ListBox, ComboBox (with its list), ScrollBar and MDIClient.
//! Their state lives in `WindowExt::control`; the message set is the
//! documented BM_/EM_/STM_/LB_/CB_/SBM_/WM_MDI* contract. Positions in an
//! edit control count UTF-16 units for a Unicode window and CP932 bytes
//! for an ANSI one, as the native control does.
use super::{
    kernel::{R, encode, put32, text},
    memory::{read_bytes, read_fixed, store},
    null, state,
    window::send,
};
use anyhow::Result;
use crysirror_ruby::{Value, Vm};
use crysirror_win32::user32::{
    User,
    extra::{Control, ListItem, ScrollInfo},
    wm,
};

const LB_ERR: u32 = u32::MAX;
const LB_ERRSPACE: u32 = u32::MAX - 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Button,
    Edit,
    Static,
    ListBox,
    ComboBox,
    ScrollBar,
    MdiClient,
}

fn kind(user: &User, h: u32) -> Option<Kind> {
    let name = user.class_of(h).ok()?.name.to_ascii_uppercase();
    Some(match name.as_str() {
        "BUTTON" => Kind::Button,
        "EDIT" => Kind::Edit,
        "STATIC" => Kind::Static,
        "LISTBOX" | "COMBOLBOX" => Kind::ListBox,
        "COMBOBOX" => Kind::ComboBox,
        "SCROLLBAR" => Kind::ScrollBar,
        "MDICLIENT" => Kind::MdiClient,
        _ => return None,
    })
}

fn ctl(vm: &mut Vm, h: u32) -> R<&mut Control> {
    Ok(&mut state(vm).map_err(|_| 8u32)?.win32_ui.user.window_mut(h)?.ext.control)
}
fn cx(vm: &mut Vm, h: u32) -> Result<&mut Control> {
    ctl(vm, h).map_err(|e| anyhow::anyhow!("control window ({e})"))
}
fn style(vm: &mut Vm, h: u32) -> R<u32> {
    Ok(state(vm).map_err(|_| 8u32)?.win32_ui.user.window(h)?.style)
}
fn unicode(vm: &mut Vm, h: u32) -> bool {
    state(vm).ok().and_then(|b| b.win32_ui.user.window(h).ok().map(|w| w.ext.unicode)).unwrap_or(false)
}

/// Text as the control's position units.
fn units(s: &str, wide: bool) -> Vec<u16> {
    if wide { s.encode_utf16().collect() } else { encode(s, false).into_iter().map(u16::from).collect() }
}
fn from_units(u: &[u16], wide: bool) -> String {
    if wide {
        String::from_utf16_lossy(u)
    } else {
        let bytes: Vec<u8> = u.iter().map(|&b| b as u8).collect();
        String::from_utf16_lossy(&crysirror_win32::nls::cp932::decode(&bytes))
    }
}

/// Copy a string with a terminator to an lParam buffer; returns its length.
fn put_text(vm: &mut Vm, p: Value, s: &str, wide: bool) -> R<u32> {
    let mut b = encode(s, wide);
    let n = if wide { b.len() / 2 } else { b.len() };
    b.extend_from_slice(if wide { &[0, 0] } else { &[0] });
    store(vm, p, &b).then_some(n as u32).ok_or(998)
}

/// WM_COMMAND notification to the parent.
fn notify(vm: &mut Vm, h: u32, code: u32) -> Result<()> {
    let (parent, id) = match state(vm)?.win32_ui.user.window(h) {
        Ok(w) => (w.parent, w.id),
        Err(_) => return Ok(()),
    };
    if parent != 0 {
        send(vm, parent, wm::COMMAND, (code << 16) | (id & 0xffff), Value::Int(h.into()), false)?.ok();
    }
    Ok(())
}

fn find(items: &[ListItem], from: i32, s: &str, exact: bool) -> u32 {
    let n = items.len();
    if n == 0 {
        return LB_ERR;
    }
    let start = if from < 0 || from as usize >= n { 0 } else { from as usize + 1 };
    let key = s.to_lowercase();
    (0..n)
        .map(|i| (start + i) % n)
        .find(|&i| {
            let t = items[i].text.to_lowercase();
            if exact { t == key } else { t.starts_with(&key) }
        })
        .map_or(LB_ERR, |i| i as u32)
}

fn insert(c: &mut Control, at: Option<usize>, text: String, data: u32, sorted: bool) -> u32 {
    if c.items.len() >= 0x7fff_fff0 {
        return LB_ERRSPACE;
    }
    let at = match at {
        _ if sorted => c.items.partition_point(|x| x.text.to_lowercase() <= text.to_lowercase()),
        Some(i) if i <= c.items.len() => i,
        Some(_) => return LB_ERR,
        None => c.items.len(),
    };
    c.items.insert(at, ListItem { text, data, selected: false });
    if c.cur >= at as i32 && c.cur >= 0 && !c.items.is_empty() {
        c.cur += 1;
    }
    at as u32
}

/// Item text from lParam: a string unless the list stores only data.
fn item_arg(vm: &mut Vm, has_strings: bool, lparam: Value, wide: bool) -> R<(String, u32)> {
    if has_strings { Ok((text(vm, lparam, wide)?, 0)) } else { Ok((String::new(), super::dword(lparam).unwrap_or(0))) }
}

/// The control procedure for `msg`, or None to continue with DefWindowProc.
pub(super) fn handle(vm: &mut Vm, h: u32, msg: u32, wparam: u32, lparam: Value, wide: bool) -> Result<Option<R<u32>>> {
    let Some(k) = kind(&state(vm)?.win32_ui.user, h) else { return Ok(None) };
    let lp = super::dword(lparam).unwrap_or(0);
    let r = match k {
        Kind::Button => button(vm, h, msg, wparam, lp)?,
        Kind::Edit => edit(vm, h, msg, wparam, lparam, wide)?,
        Kind::Static => match msg {
            0x170 | 0x172 => {
                let (t, v) = if msg == 0x170 { (1, wparam) } else { (wparam, lp) };
                let c = match ctl(vm, h) {
                    Ok(c) => c,
                    Err(e) => return Ok(Some(Err(e))),
                };
                let old = std::mem::replace(&mut c.image, (t, v));
                Some(Ok(old.1))
            }
            0x171 => Some(ctl(vm, h).map(|c| if c.image.0 == 1 { c.image.1 } else { 0 })),
            0x173 => Some(ctl(vm, h).map(|c| if c.image.0 == wparam { c.image.1 } else { 0 })),
            0x87 => Some(Ok(0x100)), // DLGC_STATIC
            _ => None,
        },
        Kind::ListBox => list(vm, h, msg, wparam, lparam, wide, false)?,
        Kind::ComboBox => combo(vm, h, msg, wparam, lparam, wide)?,
        Kind::ScrollBar => scroll_bar(vm, h, msg, wparam, lparam)?,
        Kind::MdiClient => mdi_client(vm, h, msg, wparam, lparam, wide)?,
    };
    Ok(r)
}

fn button(vm: &mut Vm, h: u32, msg: u32, wparam: u32, lp: u32) -> Result<Option<R<u32>>> {
    let kind = style(vm, h).unwrap_or(0) & 0xf;
    Ok(Some(match msg {
        wm::BM_GETCHECK => Ok(state(vm)?.win32_ui.user.window(h).map_or(0, |w| w.check)),
        wm::BM_SETCHECK => {
            if let Ok(w) = state(vm)?.win32_ui.user.window_mut(h) {
                // only check boxes and radio buttons hold a check state
                if matches!(kind, 2 | 3 | 4 | 5 | 6 | 9) {
                    w.check = wparam.min(if matches!(kind, 5 | 6) { 2 } else { 1 });
                }
            }
            Ok(0)
        }
        0xf2 => {
            let check = state(vm)?.win32_ui.user.window(h).map_or(0, |w| w.check);
            ctl(vm, h).map(|c| check | c.state)
        }
        0xf3 => {
            if let Ok(c) = ctl(vm, h) {
                if wparam != 0 { c.state |= 4 } else { c.state &= !4 }
            }
            Ok(0)
        }
        0xf4 => {
            if let Ok(w) = state(vm)?.win32_ui.user.window_mut(h) {
                w.style = w.style & 0xffff_0000 | wparam & 0xffff;
            }
            Ok(0)
        }
        0xf5 => {
            // BM_CLICK: auto buttons change state, then BN_CLICKED
            let user = &mut state(vm)?.win32_ui.user;
            match kind {
                3 => if let Ok(w) = user.window_mut(h) { w.check = u32::from(w.check == 0) },
                6 => if let Ok(w) = user.window_mut(h) { w.check = (w.check + 1) % 3 },
                9 => {
                    let parent = user.window(h).map_or(0, |w| w.parent);
                    let group: Vec<u32> = user.z_order(parent).into_iter().filter(|&c| user.window(c).is_ok_and(|w| w.style & 0xf == 9)).collect();
                    for c in group {
                        if let Ok(w) = user.window_mut(c) {
                            w.check = u32::from(c == h);
                        }
                    }
                }
                _ => {}
            }
            notify(vm, h, 0)?;
            Ok(0)
        }
        0xf6 => ctl(vm, h).map(|c| if c.image.0 == wparam { c.image.1 } else { 0 }),
        0xf7 => ctl(vm, h).map(|c| std::mem::replace(&mut c.image, (wparam, lp)).1),
        0xf8 => Ok(0),
        // DLGC_BUTTON with DEFPUSHBUTTON/UNDEFPUSHBUTTON or RADIOBUTTON
        0x87 => Ok(match kind {
            1 => 0x2010,
            0 => 0x2020,
            4 | 9 => 0x2040,
            _ => 0x2000,
        }),
        _ => return Ok(None),
    }))
}

fn edit(vm: &mut Vm, h: u32, msg: u32, wparam: u32, lparam: Value, wide: bool) -> Result<Option<R<u32>>> {
    let uni = unicode(vm, h);
    let st = style(vm, h).unwrap_or(0);
    let multiline = st & 4 != 0;
    let current = state(vm)?.win32_ui.user.window(h).map(|w| w.text.clone()).unwrap_or_default();
    let text_units = units(&current, uni);
    let len = text_units.len() as u32;
    let lines: Vec<(u32, u32)> = {
        // (start, length) of each line, split at CR LF
        let mut v = Vec::new();
        let mut start = 0u32;
        let mut i = 0usize;
        while i < text_units.len() {
            if text_units[i] == 13 && text_units.get(i + 1) == Some(&10) {
                v.push((start, i as u32 - start));
                i += 2;
                start = i as u32;
            } else {
                i += 1;
            }
        }
        v.push((start, len - start));
        v
    };
    let line_of = |pos: u32| lines.iter().rposition(|&(s, _)| s <= pos).unwrap_or(0) as u32;
    let set_text = |vm: &mut Vm, t: String, notify_change: bool| -> Result<()> {
        if let Ok(w) = state(vm)?.win32_ui.user.window_mut(h) {
            w.text = t;
            w.ext.control.modified = true;
        }
        if notify_change {
            notify(vm, h, 0x400)?; // EN_UPDATE
            notify(vm, h, 0x300)?; // EN_CHANGE
        }
        Ok(())
    };
    let c = match ctl(vm, h) {
        Ok(c) => c.clone(),
        Err(e) => return Ok(Some(Err(e))),
    };
    let limit = if c.limit == 0 { if multiline { u32::MAX } else { 0x7ffe } } else { c.limit };
    let (s0, s1) = (c.sel.0.min(c.sel.1).min(len), c.sel.0.max(c.sel.1).min(len));
    Ok(Some(match msg {
        wm::SETTEXT => {
            let t = if null(lparam) { String::new() } else { text(vm, lparam, wide).unwrap_or_default() };
            set_text(vm, t, !multiline)?;
            if let Ok(c) = ctl(vm, h) {
                c.sel = (0, 0);
                c.modified = false;
                c.undo = None;
            }
            Ok(1)
        }
        0xb0 => {
            put32(vm, Value::Int(wparam.into()), s0).ok();
            put32(vm, lparam, s1).ok();
            Ok(if s0 > 0xffff || s1 > 0xffff { u32::MAX } else { s1 << 16 | s0 })
        }
        0xb1 => {
            let (a, b) = (wparam as i32, super::dword(lparam).unwrap_or(0) as i32);
            let sel = if a == -1 { (s0, s0) } else if b == -1 { (a.max(0) as u32, len) } else { (a.max(0) as u32, b.max(0) as u32) };
            if let Ok(c) = ctl(vm, h) {
                c.sel = (sel.0.min(len), sel.1.min(len));
            }
            Ok(1)
        }
        0xb2 => {
            let r = state(vm)?.win32_ui.user.client_rect(h).unwrap_or([0; 4]);
            let m = c.margins;
            let rect = [r[0] + (m & 0xffff) as i32, r[1], r[2] - (m >> 16) as i32, r[3]];
            let b: Vec<u8> = rect.iter().flat_map(|v| v.to_le_bytes()).collect();
            store(vm, lparam, &b);
            Ok(0)
        }
        0xb3 | 0xb4 | 0xb7 | 0xc8 | 0xcb | 0xd0 => Ok(u32::from(msg == 0xc8 || msg == 0xcb)),
        0xd1 => Ok(0),
        0xb5 => {
            // EM_SCROLL: lines moved in the low word, TRUE in the high word
            if !multiline {
                return Ok(Some(Ok(0)));
            }
            let delta: i32 = match wparam { 0 => -1, 1 => 1, 2 => -10, 3 => 10, _ => 0 };
            let first = (c.first_line as i32 + delta).clamp(0, lines.len() as i32 - 1) as u32;
            let moved = first as i32 - c.first_line as i32;
            if let Ok(c) = ctl(vm, h) {
                c.first_line = first;
            }
            Ok(1 << 16 | (moved as u32 & 0xffff))
        }
        0xb6 => {
            if !multiline {
                return Ok(Some(Ok(0)));
            }
            let lines_n = super::dword(lparam).unwrap_or(0) as i32;
            if let Ok(cc) = ctl(vm, h) {
                cc.first_line = (c.first_line as i32 + lines_n).clamp(0, lines.len() as i32 - 1) as u32;
            }
            Ok(1)
        }
        0xb8 => Ok(u32::from(c.modified)),
        0xb9 => {
            if let Ok(c) = ctl(vm, h) {
                c.modified = wparam != 0;
            }
            Ok(0)
        }
        0xba => Ok(if multiline { lines.len() as u32 } else { 1 }),
        0xbb => {
            let line = if wparam == u32::MAX { line_of(s0) } else { wparam };
            Ok(lines.get(line as usize).map_or(u32::MAX, |l| l.0))
        }
        0xbc => Ok(0),
        // EM_GETHANDLE: the text in a local memory block owned by the control
        0xbd => {
            let mut b = encode(&current, uni);
            b.extend_from_slice(if uni { &[0, 0] } else { &[0] });
            super::kernel::guest_alloc(vm, &b).map_err(|e| e)
        }
        0xbe => Ok(c.first_line),
        0xc1 => {
            if !multiline {
                return Ok(Some(Ok(len)));
            }
            let at = if wparam == u32::MAX { s0 } else { wparam };
            let l = line_of(at) as usize;
            Ok(lines.get(l).map_or(0, |l| l.1))
        }
        0xc2 => {
            // EM_REPLACESEL (wParam: can undo)
            let t = if null(lparam) { String::new() } else { text(vm, lparam, wide).unwrap_or_default() };
            let mut ins = units(&t, uni);
            let room = limit.saturating_sub(len - (s1 - s0)) as usize;
            ins.truncate(room);
            let mut v = text_units.clone();
            v.splice(s0 as usize..s1 as usize, ins.iter().copied());
            let new_text = from_units(&v, uni);
            if let Ok(c) = ctl(vm, h)
                && wparam != 0
            {
                c.undo = Some(current.clone());
            }
            set_text(vm, new_text, true)?;
            let caret = s0 + ins.len() as u32;
            if let Ok(c) = ctl(vm, h) {
                c.sel = (caret, caret);
            }
            Ok(0)
        }
        0xc4 => {
            // EM_GETLINE: the first word of the buffer is its capacity
            let line = if multiline { wparam as usize } else { 0 };
            let Some(&(start, n)) = lines.get(line) else { return Ok(Some(Ok(0))) };
            let cap = read_fixed::<2>(vm, lparam).map_or(0, |b| u16::from_le_bytes(b)) as usize;
            let slice: Vec<u16> = text_units[start as usize..(start + n) as usize].iter().copied().take(cap).collect();
            let s = from_units(&slice, uni);
            let mut b = encode(&s, wide);
            let count = if wide { b.len() / 2 } else { b.len() };
            if count < cap {
                b.extend_from_slice(if wide { &[0, 0] } else { &[0] });
            }
            store(vm, lparam, &b);
            Ok(count as u32)
        }
        0xc5 => {
            if let Ok(c) = ctl(vm, h) {
                c.limit = wparam;
            }
            Ok(0)
        }
        0xd5 => Ok(limit),
        0xc6 => Ok(u32::from(c.undo.is_some())),
        0xc7 | 0x304 => {
            let Some(previous) = c.undo.clone() else { return Ok(Some(Ok(0))) };
            set_text(vm, previous, true)?;
            if let Ok(cc) = ctl(vm, h) {
                cc.undo = Some(current.clone());
            }
            Ok(1)
        }
        0xc9 => {
            let pos = if wparam == u32::MAX { s0 } else { wparam };
            Ok(if multiline { line_of(pos) } else { 0 })
        }
        0xcc => {
            if let Ok(c) = ctl(vm, h) {
                c.password = wparam as u16;
            }
            if let Ok(w) = state(vm)?.win32_ui.user.window_mut(h) {
                if wparam != 0 { w.style |= 0x20 } else { w.style &= !0x20 }
            }
            Ok(1)
        }
        0xd2 => Ok(u32::from(c.password)),
        0xcd => {
            if let Ok(c) = ctl(vm, h) {
                c.undo = None;
            }
            Ok(0)
        }
        0xce => Ok(if multiline { c.first_line } else { 0 }),
        0xcf => {
            if let Ok(w) = state(vm)?.win32_ui.user.window_mut(h) {
                if wparam != 0 { w.style |= 0x800 } else { w.style &= !0x800 }
            }
            Ok(1)
        }
        0xd3 => {
            // EM_SETMARGINS: EC_LEFTMARGIN 1, EC_RIGHTMARGIN 2, EC_USEFONTINFO 0xffff
            let v = super::dword(lparam).unwrap_or(0);
            if let Ok(c) = ctl(vm, h) {
                let (mut l, mut r) = (c.margins & 0xffff, c.margins >> 16);
                if wparam & 1 != 0 {
                    l = if v & 0xffff == 0xffff { 1 } else { v & 0xffff };
                }
                if wparam & 2 != 0 {
                    r = if v >> 16 == 0xffff { 1 } else { v >> 16 };
                }
                c.margins = r << 16 | l;
            }
            Ok(0)
        }
        0xd4 => Ok(c.margins),
        0xd6 | 0xd7 => {
            // character cells of the 8 x 16 UI font from the client origin
            let (cw, chh) = (8i32, 16i32);
            let left = (c.margins & 0xffff) as i32;
            if msg == 0xd6 {
                if wparam >= len {
                    return Ok(Some(Ok(u32::MAX)));
                }
                let l = line_of(wparam) as usize;
                let x = left + (wparam - lines[l].0) as i32 * cw;
                let y = (l as i32 - c.first_line as i32) * chh;
                Ok((y as u32 & 0xffff) << 16 | (x as u32 & 0xffff))
            } else {
                let lp = super::dword(lparam).unwrap_or(0);
                let (x, y) = (i32::from(lp as u16 as i16), i32::from((lp >> 16) as u16 as i16));
                let l = ((y / chh).max(0) as u32 + c.first_line).min(lines.len() as u32 - 1) as usize;
                let col = ((x - left + cw / 2) / cw).clamp(0, lines[l].1 as i32) as u32;
                Ok((l as u32) << 16 | (lines[l].0 + col) & 0xffff)
            }
        }
        0x300 | 0x301 | 0x303 => {
            // WM_CUT/WM_COPY/WM_CLEAR through the clipboard
            if s0 == s1 {
                return Ok(Some(Ok(0)));
            }
            if msg != 0x303 {
                let s = from_units(&text_units[s0 as usize..s1 as usize], uni);
                super::user_ext::clipboard_set_text(vm, h, &s)?;
            }
            if msg != 0x301 && st & 0x800 == 0 {
                let mut v = text_units.clone();
                v.drain(s0 as usize..s1 as usize);
                if let Ok(cc) = ctl(vm, h) {
                    cc.undo = Some(current.clone());
                    cc.sel = (s0, s0);
                }
                set_text(vm, from_units(&v, uni), true)?;
            }
            Ok(0)
        }
        0x302 => {
            if st & 0x800 != 0 {
                return Ok(Some(Ok(0)));
            }
            let Some(t) = super::user_ext::clipboard_text(vm)? else { return Ok(Some(Ok(0))) };
            let t = if multiline { t } else { t.lines().next().unwrap_or("").to_owned() };
            let mut ins = units(&t, uni);
            ins.truncate(limit.saturating_sub(len - (s1 - s0)) as usize);
            let mut v = text_units.clone();
            v.splice(s0 as usize..s1 as usize, ins.iter().copied());
            if let Ok(cc) = ctl(vm, h) {
                cc.undo = Some(current.clone());
                cc.sel = (s0 + ins.len() as u32, s0 + ins.len() as u32);
            }
            set_text(vm, from_units(&v, uni), true)?;
            Ok(0)
        }
        wm::CHAR => {
            if st & 0x800 != 0 {
                return Ok(Some(Ok(0)));
            }
            let mut v = text_units.clone();
            let caret = match wparam {
                8 => {
                    let from = if s0 == s1 { s0.saturating_sub(1) } else { s0 };
                    v.drain(from as usize..s1 as usize);
                    from
                }
                13 if !multiline => return Ok(Some(Ok(0))),
                c => {
                    let ins: Vec<u16> = if c == 13 { vec![13, 10] } else if uni { vec![c as u16] } else { units(&String::from_utf16_lossy(&[c as u16]), false) };
                    if len - (s1 - s0) + ins.len() as u32 > limit {
                        notify(vm, h, 0x501)?; // EN_MAXTEXT
                        return Ok(Some(Ok(0)));
                    }
                    v.splice(s0 as usize..s1 as usize, ins.iter().copied());
                    s0 + ins.len() as u32
                }
            };
            if let Ok(cc) = ctl(vm, h) {
                cc.sel = (caret, caret);
            }
            set_text(vm, from_units(&v, uni), true)?;
            Ok(0)
        }
        0x87 => Ok(if multiline { 0x89 } else { 0x88 }), // DLGC_WANTCHARS|HASSETSEL|WANTARROWS (+ALLKEYS)
        _ => return Ok(None),
    }))
}

fn list(vm: &mut Vm, h: u32, msg: u32, wparam: u32, lparam: Value, wide: bool, combo: bool) -> Result<Option<R<u32>>> {
    let st = style(vm, h).unwrap_or(0);
    let (sorted, multi, has_strings) = if combo {
        (st & 0x100 != 0, false, st & 0x30 == 0 || st & 0x200 != 0)
    } else {
        (st & 2 != 0, st & 0x808 != 0, st & 0x30 == 0 || st & 0x40 != 0)
    };
    let lp = super::dword(lparam).unwrap_or(0);
    let c = match ctl(vm, h) {
        Ok(c) => c.clone(),
        Err(e) => return Ok(Some(Err(e))),
    };
    let n = c.items.len() as u32;
    // LB_* message numbers; combo boxes are translated by the caller
    Ok(Some(match msg {
        0x180 | 0x181 => {
            let (t, data) = match item_arg(vm, has_strings, lparam, wide) {
                Ok(x) => x,
                Err(e) => return Ok(Some(Err(e))),
            };
            let at = if msg == 0x180 { None } else if wparam == u32::MAX { Some(c.items.len()) } else { Some(wparam as usize) };
            let cc = cx(vm, h)?;
            let i = insert(cc, at, t.clone(), if has_strings { 0 } else { data }, sorted && msg == 0x180);
            Ok(i)
        }
        0x182 => {
            if wparam >= n {
                return Ok(Some(Ok(LB_ERR)));
            }
            let cc = cx(vm, h)?;
            cc.items.remove(wparam as usize);
            if cc.cur == wparam as i32 {
                cc.cur = -1;
            } else if cc.cur > wparam as i32 {
                cc.cur -= 1;
            }
            Ok(n - 1)
        }
        0x184 => {
            let cc = cx(vm, h)?;
            cc.items.clear();
            cc.cur = -1;
            cc.top = 0;
            Ok(0)
        }
        0x185 => {
            // LB_SETSEL (multiple selection): -1 for all items
            if !multi {
                return Ok(Some(Ok(LB_ERR)));
            }
            let cc = cx(vm, h)?;
            if lp == u32::MAX {
                cc.items.iter_mut().for_each(|i| i.selected = wparam != 0);
            } else if let Some(i) = cc.items.get_mut(lp as usize) {
                i.selected = wparam != 0;
                cc.caret = lp as i32;
            } else {
                return Ok(Some(Ok(LB_ERR)));
            }
            Ok(0)
        }
        0x186 => {
            if multi {
                return Ok(Some(Ok(LB_ERR)));
            }
            let cc = cx(vm, h)?;
            if wparam == u32::MAX || wparam >= n {
                cc.cur = -1;
                return Ok(Some(Ok(if wparam == u32::MAX { 0 } else { LB_ERR })));
            }
            cc.cur = wparam as i32;
            cc.caret = wparam as i32;
            Ok(wparam)
        }
        0x187 => Ok(c.items.get(wparam as usize).map_or(LB_ERR, |i| u32::from(if multi { i.selected } else { c.cur == wparam as i32 }))),
        0x188 => Ok(if multi { c.caret as u32 } else { c.cur as u32 }),
        0x189 => match c.items.get(wparam as usize) {
            Some(i) if has_strings => put_text(vm, lparam, &i.text, wide),
            Some(i) => put32(vm, lparam, i.data).map(|_| 4),
            None => Ok(LB_ERR),
        },
        0x18a => Ok(c.items.get(wparam as usize).map_or(LB_ERR, |i| if has_strings { (encode(&i.text, wide).len() / if wide { 2 } else { 1 }) as u32 } else { 4 })),
        0x18b => Ok(n),
        0x18c | 0x18f | 0x1a2 => {
            let key = match item_arg(vm, has_strings, lparam, wide) {
                Ok(x) => x,
                Err(e) => return Ok(Some(Err(e))),
            };
            let i = if has_strings {
                find(&c.items, wparam as i32, &key.0, msg == 0x1a2)
            } else {
                c.items.iter().position(|x| x.data == key.1).map_or(LB_ERR, |p| p as u32)
            };
            if msg == 0x18c && i != LB_ERR {
                let cc = cx(vm, h)?;
                if multi {
                    cc.items[i as usize].selected = true;
                } else {
                    cc.cur = i as i32;
                }
            }
            Ok(i)
        }
        0x18d => match super::user_ext::dir_entries(vm, wparam, lparam, wide) {
            Ok(entries) => {
                let cc = cx(vm, h)?;
                let mut last = LB_ERR;
                for e in entries {
                    last = insert(cc, None, e, 0, true);
                }
                Ok(last)
            }
            Err(e) => Err(e),
        },
        0x18e => Ok(c.top as u32),
        0x197 => {
            if wparam >= n.max(1) {
                return Ok(Some(Ok(LB_ERR)));
            }
            cx(vm, h)?.top = wparam as i32;
            Ok(0)
        }
        0x190 => Ok(if multi { c.items.iter().filter(|i| i.selected).count() as u32 } else { LB_ERR }),
        0x191 => {
            if !multi {
                return Ok(Some(Ok(LB_ERR)));
            }
            let sel: Vec<u8> = c.items.iter().enumerate().filter(|(_, i)| i.selected).take(wparam as usize).flat_map(|(k, _)| (k as u32).to_le_bytes()).collect();
            let count = sel.len() as u32 / 4;
            store(vm, lparam, &sel);
            Ok(count)
        }
        0x192 | 0x195 | 0x1a5 => Ok(u32::from(msg == 0x192)),
        0x1a6 => Ok(0x0411),
        0x193 => Ok(c.extent),
        0x194 => {
            cx(vm, h)?.extent = wparam;
            Ok(0)
        }
        0x196 => {
            let t = match text(vm, lparam, wide) {
                Ok(t) => t,
                Err(e) => return Ok(Some(Err(e))),
            };
            let cc = cx(vm, h)?;
            Ok(insert(cc, None, t, 0, false))
        }
        0x198 => {
            if wparam >= n.max(1) {
                return Ok(Some(Ok(LB_ERR)));
            }
            let ih = if c.item_height == 0 { 16 } else { c.item_height as i32 };
            let width = state(vm)?.win32_ui.user.client_rect(h).map_or(0, |r| r[2]);
            let y = (wparam as i32 - c.top) * ih;
            let b: Vec<u8> = [0, y, width, y + ih].iter().flat_map(|v| v.to_le_bytes()).collect();
            store(vm, lparam, &b);
            Ok(1)
        }
        0x199 => Ok(c.items.get(wparam as usize).map_or(LB_ERR, |i| i.data)),
        0x19a => {
            let cc = cx(vm, h)?;
            match cc.items.get_mut(wparam as usize) {
                Some(i) => {
                    i.data = lp;
                    Ok(0)
                }
                None if wparam == u32::MAX => {
                    cc.items.iter_mut().for_each(|i| i.data = lp);
                    Ok(0)
                }
                None => Ok(LB_ERR),
            }
        }
        0x19b | 0x183 => {
            if !multi {
                return Ok(Some(Ok(LB_ERR)));
            }
            let (from, to, on) = if msg == 0x19b { (lp & 0xffff, lp >> 16, wparam != 0) } else if wparam <= lp { (wparam, lp, true) } else { (lp, wparam, false) };
            let cc = cx(vm, h)?;
            for i in from..=to.min(n.saturating_sub(1)) {
                cc.items[i as usize].selected = on;
            }
            Ok(0)
        }
        0x19c => {
            cx(vm, h)?.anchor = wparam as i32;
            Ok(0)
        }
        0x19d => Ok(c.anchor as u32),
        0x19e => {
            if wparam >= n {
                return Ok(Some(Ok(LB_ERR)));
            }
            cx(vm, h)?.caret = wparam as i32;
            Ok(0)
        }
        0x19f => Ok(if multi { c.caret as u32 } else { c.cur.max(0) as u32 }),
        0x1a0 => {
            cx(vm, h)?.item_height = lp & 0xffff;
            Ok(0)
        }
        0x1a1 => Ok(if c.item_height == 0 { 16 } else { c.item_height }),
        0x1a7 => {
            // LB_SETCOUNT: only for owner-data lists without strings
            if has_strings {
                return Ok(Some(Ok(LB_ERR)));
            }
            cx(vm, h)?.items.resize(wparam as usize, ListItem::default());
            Ok(0)
        }
        0x1a8 => Ok(n + wparam),
        0x1a9 => {
            let ih = if c.item_height == 0 { 16 } else { c.item_height as i32 };
            let y = i32::from((lp >> 16) as u16 as i16);
            let index = c.top + y.max(0) / ih;
            let outside = index >= n as i32 || y < 0;
            Ok(u32::from(outside) << 16 | (index.clamp(0, (n as i32 - 1).max(0)) as u32 & 0xffff))
        }
        0x1b2 => {
            // LB_GETLISTBOXINFO: items per column
            let ih = if c.item_height == 0 { 16 } else { c.item_height as i32 };
            let height = state(vm)?.win32_ui.user.client_rect(h).map_or(0, |r| r[3]);
            Ok((height / ih).max(1) as u32)
        }
        0x87 => Ok(0x4), // DLGC_WANTARROWS
        _ => return Ok(None),
    }))
}

/// ComboBox messages map onto the list box with the edit text kept in sync.
fn combo(vm: &mut Vm, h: u32, msg: u32, wparam: u32, lparam: Value, wide: bool) -> Result<Option<R<u32>>> {
    let lp = super::dword(lparam).unwrap_or(0);
    let mapped = match msg {
        0x143 => 0x180,
        0x14a => 0x181,
        0x144 => 0x182,
        0x14b => 0x184,
        0x146 => 0x18b,
        0x147 => 0x188,
        0x148 => 0x189,
        0x149 => 0x18a,
        0x14c => 0x18f,
        0x158 => 0x1a2,
        0x150 => 0x199,
        0x151 => 0x19a,
        0x15b => 0x18e,
        0x15c => 0x197,
        0x15d => 0x193,
        0x15e => 0x194,
        0x159 => 0x1a5,
        0x15a => 0x1a6,
        0x161 => 0x1a8,
        0x145 => 0x18d,
        _ => 0,
    };
    let edit_text = |vm: &mut Vm| -> Result<()> {
        let c = ctl(vm, h).ok().cloned();
        if let Some(c) = c {
            let t = usize::try_from(c.cur).ok().and_then(|i| c.items.get(i)).map(|i| i.text.clone()).unwrap_or_default();
            if let Ok(w) = state(vm)?.win32_ui.user.window_mut(h) {
                w.text = t;
            }
        }
        Ok(())
    };
    if mapped != 0 {
        let r = list(vm, h, mapped, wparam, lparam, wide, true)?;
        if matches!(msg, 0x14b) {
            edit_text(vm)?;
        }
        return Ok(r.map(|r| r.map(|v| if v == LB_ERRSPACE { u32::MAX - 1 } else { v })));
    }
    let c = match ctl(vm, h) {
        Ok(c) => c.clone(),
        Err(e) => return Ok(Some(Err(e))),
    };
    Ok(Some(match msg {
        0x14e => {
            let n = c.items.len() as u32;
            let cc = cx(vm, h)?;
            if wparam == u32::MAX || wparam >= n {
                cc.cur = -1;
                edit_text(vm)?;
                return Ok(Some(Ok(u32::MAX)));
            }
            cc.cur = wparam as i32;
            edit_text(vm)?;
            Ok(wparam)
        }
        0x14d => {
            let t = match text(vm, lparam, wide) {
                Ok(t) => t,
                Err(e) => return Ok(Some(Err(e))),
            };
            let i = find(&c.items, wparam as i32, &t, false);
            if i != LB_ERR {
                cx(vm, h)?.cur = i as i32;
                edit_text(vm)?;
            }
            Ok(i)
        }
        0x14f => {
            let open = wparam != 0;
            if c.dropped != open {
                cx(vm, h)?.dropped = open;
                notify(vm, h, if open { 7 } else { 8 })?; // CBN_DROPDOWN / CBN_CLOSEUP
            }
            Ok(1)
        }
        0x157 => Ok(u32::from(c.dropped)),
        0x152 => {
            let r = state(vm)?.win32_ui.user.window_rect(h).unwrap_or([0; 4]);
            let b: Vec<u8> = [r[0], r[3], r[2], r[3] + 16 * c.min_visible.max(30) as i32].iter().flat_map(|v| v.to_le_bytes()).collect();
            store(vm, lparam, &b);
            Ok(1)
        }
        0x140 => {
            let len = units(&state(vm)?.win32_ui.user.window(h).map(|w| w.text.clone()).unwrap_or_default(), unicode(vm, h)).len() as u32;
            let (a, b) = (c.sel.0.min(len), c.sel.1.min(len));
            put32(vm, Value::Int(wparam.into()), a).ok();
            put32(vm, lparam, b).ok();
            Ok(b << 16 | a)
        }
        0x142 => {
            cx(vm, h)?.sel = (lp & 0xffff, lp >> 16);
            Ok(1)
        }
        0x141 => {
            cx(vm, h)?.limit = wparam;
            Ok(1)
        }
        0x153 => {
            cx(vm, h)?.item_height = lp & 0xffff;
            Ok(0)
        }
        0x154 => Ok(if c.item_height == 0 { 16 } else { c.item_height }),
        0x155 => {
            cx(vm, h)?.state = u32::from(wparam != 0);
            Ok(0)
        }
        0x156 => Ok(c.state & 1),
        0x15f => Ok(c.extent.max(state(vm)?.win32_ui.user.window_rect(h).map_or(0, |r| (r[2] - r[0]) as u32))),
        0x160 => {
            cx(vm, h)?.extent = wparam;
            Ok(wparam)
        }
        0x164 => {
            // CB_GETCOMBOBOXINFO: COMBOBOXINFO (52 bytes)
            let r = state(vm)?.win32_ui.user.client_rect(h).unwrap_or([0; 4]);
            let mut b = vec![0u8; 52];
            b[..4].copy_from_slice(&52u32.to_le_bytes());
            for (i, v) in [r[0] + 2, r[1] + 2, r[2] - 18, r[3] - 2, r[2] - 18, r[1], r[2], r[3]].iter().enumerate() {
                b[4 + i * 4..8 + i * 4].copy_from_slice(&v.to_le_bytes());
            }
            b[36..40].copy_from_slice(&u32::from(c.dropped).to_le_bytes());
            b[40..44].copy_from_slice(&h.to_le_bytes());
            store(vm, lparam, &b);
            Ok(1)
        }
        0x1701 => {
            if wparam == 0 {
                return Ok(Some(Ok(0)));
            }
            cx(vm, h)?.min_visible = wparam;
            Ok(1)
        }
        0x1702 => Ok(if c.min_visible == 0 { 30 } else { c.min_visible }),
        0x1703 => {
            let t = if null(lparam) { String::new() } else { text(vm, lparam, true).unwrap_or_default() };
            cx(vm, h)?.cue = t;
            Ok(1)
        }
        0x1704 => {
            let cap = wparam as usize;
            let mut u: Vec<u16> = c.cue.encode_utf16().collect();
            u.truncate(cap.saturating_sub(1));
            u.push(0);
            let b: Vec<u8> = u.iter().flat_map(|w| w.to_le_bytes()).collect();
            store(vm, lparam, &b);
            Ok(1)
        }
        0x87 => Ok(0x4 | 0x80), // DLGC_WANTARROWS|DLGC_WANTCHARS
        _ => return Ok(None),
    }))
}

fn scroll_bar(vm: &mut Vm, h: u32, msg: u32, wparam: u32, lparam: Value) -> Result<Option<R<u32>>> {
    let lp = super::dword(lparam).unwrap_or(0);
    let user = &mut state(vm)?.win32_ui.user;
    let Ok(w) = user.window_mut(h) else { return Ok(None) };
    let s = &mut w.ext.scroll[2];
    Ok(Some(match msg {
        0xe0 => {
            let old = s.pos;
            s.pos = wparam as i32;
            s.clamp();
            Ok(old as u32)
        }
        0xe1 => Ok(s.pos as u32),
        0xe2 | 0xe6 => {
            let old = s.pos;
            s.min = wparam as i32;
            s.max = lp as i32;
            s.clamp();
            Ok(old as u32)
        }
        0xe3 => {
            let (min, max) = (s.min, s.max);
            put32(vm, Value::Int(wparam.into()), min as u32).ok();
            put32(vm, lparam, max as u32).ok();
            Ok(1)
        }
        0xe4 => {
            s.disabled = wparam & 3;
            Ok(1)
        }
        0xe9 => {
            let info = *s;
            return Ok(Some(super::user_ext::set_scroll_info(vm, h, 2, lparam, info, true)));
        }
        0xea => {
            let info = *s;
            return Ok(Some(super::user_ext::get_scroll_info(vm, lparam, info)));
        }
        0xeb => return Ok(Some(super::user_ext::scroll_bar_info(vm, h, -4, lparam))),
        _ => return Ok(None),
    }))
}

/// MDIClient: child creation, activation, arrangement and the window menu.
fn mdi_client(vm: &mut Vm, h: u32, msg: u32, wparam: u32, lparam: Value, wide: bool) -> Result<Option<R<u32>>> {
    let lp = super::dword(lparam).unwrap_or(0);
    let children = |vm: &mut Vm| -> Vec<u32> {
        state(vm).map(|b| b.win32_ui.user.z_order(h)).unwrap_or_default()
    };
    Ok(Some(match msg {
        0x220 => {
            // WM_MDICREATE: MDICREATESTRUCT
            let b = match read_bytes(vm, lparam, 36) {
                Ok(b) => b,
                Err(e) => return Ok(Some(Err(e))),
            };
            let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
            return Ok(Some(super::user_ext::mdi_create(vm, h, w(0), w(1), w(2), [w(3) as i32, w(4) as i32, w(5) as i32, w(6) as i32], w(7), w(8), wide)?));
        }
        0x221 => {
            let child = wparam;
            super::window::destroy_messages(vm, child)?;
            let gone = state(vm)?.win32_ui.user.destroy_window(child).unwrap_or_default();
            for g in gone {
                state(vm)?.win32_ui.gdi.drop_window(g);
            }
            if ctl(vm, h).is_ok_and(|c| c.mdi_active == child) {
                let next = children(vm).first().copied().unwrap_or(0);
                cx(vm, h)?.mdi_active = next;
            }
            Ok(0)
        }
        0x222 => {
            let child = wparam;
            if state(vm)?.win32_ui.user.window(child).is_ok_and(|w| w.parent == h) {
                let old = std::mem::replace(&mut cx(vm, h)?.mdi_active, child);
                state(vm)?.win32_ui.user.raise(child);
                if old != child {
                    // WM_MDIACTIVATE to the old and new child
                    if old != 0 {
                        send(vm, old, 0x222, old, Value::Int(child.into()), wide)?.ok();
                    }
                    send(vm, child, 0x222, old, Value::Int(child.into()), wide)?.ok();
                }
            }
            Ok(0)
        }
        0x223 => {
            state(vm)?.win32_ui.user.show(wparam, 9).ok();
            if let Ok(c) = ctl(vm, h) {
                c.mdi_maximized = false;
            }
            Ok(0)
        }
        0x224 => {
            let list = children(vm);
            if list.len() > 1 {
                let target = if lp == 0 { *list.last().unwrap() } else { list[1] };
                state(vm)?.win32_ui.user.raise(target);
                cx(vm, h)?.mdi_active = target;
            }
            Ok(0)
        }
        0x225 => {
            state(vm)?.win32_ui.user.show(wparam, 3).ok();
            if let Ok(c) = ctl(vm, h) {
                c.mdi_maximized = true;
            }
            Ok(0)
        }
        0x226 | 0x227 | 0x228 => {
            let kind = match msg { 0x226 => if wparam & 1 != 0 { 2 } else { 1 }, 0x227 => 0, _ => 3 };
            let list = children(vm);
            Ok(super::user_ext::arrange(vm, h, &list, kind, None))
        }
        0x229 => {
            let c = ctl(vm, h).map(|c| (c.mdi_active, c.mdi_maximized)).unwrap_or((0, false));
            put32(vm, lparam, u32::from(c.1)).ok();
            Ok(c.0)
        }
        0x230 | 0x234 => {
            if msg == 0x230 {
                let old = ctl(vm, h).map(|c| c.mdi_menu.0).unwrap_or(0);
                if lp != 0 {
                    cx(vm, h)?.mdi_menu.0 = lp;
                }
                Ok(old)
            } else {
                Ok(ctl(vm, h).map(|c| c.mdi_menu.0).unwrap_or(0))
            }
        }
        _ => return Ok(None),
    }))
}

/// WM_CREATE for system classes: MDIClient reads CLIENTCREATESTRUCT
/// (window menu, first child id) from lpCreateParams; scroll bars start with
/// a 0..100 range.
pub(super) fn created(vm: &mut Vm, h: u32, param: u32) -> Result<()> {
    let k = kind(&state(vm)?.win32_ui.user, h);
    match k {
        Some(Kind::MdiClient) if param != 0 => {
            let mut b = [0u8; 8];
            if state(vm)?.win32_memory.read(param, &mut b).is_ok() {
                let menu = u32::from_le_bytes(b[..4].try_into().unwrap());
                let first = u32::from_le_bytes(b[4..].try_into().unwrap());
                if let Ok(c) = ctl(vm, h) {
                    c.mdi_menu = (menu, first);
                }
            }
        }
        Some(Kind::ScrollBar) => {
            if let Ok(w) = state(vm)?.win32_ui.user.window_mut(h) {
                w.ext.scroll[2] = ScrollInfo { min: 0, max: 100, shown: true, ..Default::default() };
            }
        }
        Some(Kind::ListBox | Kind::ComboBox) => {
            if let Ok(c) = ctl(vm, h) {
                c.cur = -1;
                c.anchor = -1;
            }
        }
        _ => {}
    }
    Ok(())
}
