// SPDX-License-Identifier: MPL-2.0
//! UCRT/VCRuntime startup, exit, locale and printf exports, BASS, Beep and
//! the DirectX creation exports. DirectX objects are guest-memory COM
//! records whose methods are reachable only through their vtables, which a
//! Win32API script cannot call. SEH helpers and x87 floating-point returns
//! cannot be expressed through Win32API and end the script.
use super::{
    kernel::{R, encode, exit_process, guest_alloc, interned, put32, text, word},
    memory::{read_bytes, store},
    null, state,
};
use crate::{Event, sound::Action};
use anyhow::{Result, bail};
use crysirror_core::service::{AudioParameters, PcmBus};
use crysirror_ruby::{Value, Vm};
use std::collections::BTreeMap;

pub(super) const EXPORTS: &[&str] = &[
    "__getmainargs", "__p___argc", "__p___argv", "__set_app_type", "_set_app_type", "__setusermatherr", "_cexit",
    "_configthreadlocale", "_configure_narrow_argv", "_controlfp", "_controlfp_s", "_crt_atexit", "atexit", "_onexit",
    "__dllonexit", "_exit", "exit", "abort", "_initterm", "_initterm_e", "_lock", "_unlock", "_set_new_mode",
    "_setmode", "_time64", "time", "rand", "srand", "signal", "printf", "vfprintf", "fwrite", "sprintf",
    "operator_new", "operator_delete", "cos", "sin", "sqrt", "floor", "_EH_prolog", "_XcptFilter",
    "__CxxFrameHandler", "_except_handler3", "terminate", "_CxxThrowException", "Beep", "BASS_Init", "BASS_Free",
    "BASS_Start", "BASS_MusicLoad", "BASS_MusicPlay", "BASS_MusicSetPositionScaler", "BASS_ChannelGetPosition",
    "BASS_ErrorGetCode", "DirectDrawCreate", "DirectDrawCreateEx", "DirectDrawCreateClipper", "DirectInputCreateA",
    "DirectSoundCreate", "DirectSoundEnumerateA", "DirectSoundCreate8", "DirectSoundEnumerateW",
    "DirectSoundCaptureCreate", "DirectSoundCaptureCreate8", "DirectSoundCaptureEnumerateA",
    "DirectSoundCaptureEnumerateW", "DirectSoundFullDuplexCreate", "GetDeviceID", "DirectDrawEnumerateA",
    "DirectDrawEnumerateW", "DirectDrawEnumerateExA", "DirectDrawEnumerateExW", "DirectInputCreateW",
    "DirectInputCreateEx", "DirectInput8Create", "DllCanUnloadNow", "DllGetClassObject", "DllRegisterServer",
    "DllUnregisterServer", "GetdfDIJoystick",
];

/// CRT process state that is not owned by another table.
pub(in crate::bridge) struct CrtState {
    seed: u32,
    control: u32,
    app_type: u32,
    exits: Vec<u32>,
    modes: [u32; 3],
    signals: BTreeMap<u32, u32>,
    argv: Option<(u32, u32)>,
    bass_error: u32,
    bass: bool,
    vtables: BTreeMap<&'static str, u32>,
    /// (interface, first method address) of each created vtable.
    pub(in crate::bridge) com_bases: Vec<(&'static str, u32)>,
}
impl Default for CrtState {
    fn default() -> Self {
        Self {
            seed: 1,
            control: 0x0009_001f,
            app_type: 0,
            exits: Vec::new(),
            modes: [0x4000; 3],
            signals: BTreeMap::new(),
            argv: None,
            bass_error: 0,
            bass: false,
            vtables: BTreeMap::new(),
            com_bases: Vec::new(),
        }
    }
}

impl CrtState {
    pub(in crate::bridge) fn exits_mut(&mut self) -> &mut Vec<u32> {
        &mut self.exits
    }
}

fn crt(vm: &mut Vm) -> R<&mut CrtState> {
    Ok(&mut state(vm).map_err(|_| 8u32)?.win32_crt)
}

/// argc, argv (NULL-terminated) for "C:\Game.exe".
fn argv(vm: &mut Vm) -> R<(u32, u32)> {
    if let Some(a) = crt(vm)?.argv {
        return Ok(a);
    }
    let arg0 = interned(vm, "argv0", "C:\\Game.exe", false)?;
    let table = guest_alloc(vm, &[arg0.to_le_bytes(), [0; 4]].concat())?;
    let argc = guest_alloc(vm, &1u32.to_le_bytes())?;
    let argv_ptr = guest_alloc(vm, &table.to_le_bytes())?;
    crt(vm)?.argv = Some((argc, argv_ptr));
    Ok((argc, argv_ptr))
}

/// CRT printf with integer, string, character and double conversions;
/// a double consumes two 32-bit argument slots.
fn crt_printf(vm: &mut Vm, fmt: &str, args: &[Value]) -> R<String> {
    let mut out = String::new();
    let mut at = 0;
    let mut next = |vm: &mut Vm| -> R<(u32, Option<Value>)> {
        let v = *args.get(at).ok_or(22u32)?;
        at += 1;
        Ok(if vm.str_bytes(v).is_some() { (1, Some(v)) } else { (word(v)?, None) })
    };
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut spec = String::new();
        while let Some(&f) = chars.peek() {
            if "-+ #0".contains(f) {
                spec.push(f);
                chars.next();
            } else {
                break;
            }
        }
        let mut width = 0usize;
        while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
            width = width * 10 + d as usize;
            chars.next();
        }
        let mut precision = None;
        if chars.peek() == Some(&'.') {
            chars.next();
            let mut p = 0usize;
            while let Some(d) = chars.peek().and_then(|c| c.to_digit(10)) {
                p = p * 10 + d as usize;
                chars.next();
            }
            precision = Some(p);
        }
        let mut long_long = false;
        while let Some(&m) = chars.peek() {
            match m {
                'l' | 'h' | 'w' | 'L' | 'z' | 'j' | 't' => {
                    chars.next();
                    if m == 'l' && chars.peek() == Some(&'l') {
                        chars.next();
                        long_long = true;
                    }
                }
                'I' => {
                    chars.next();
                    if chars.peek() == Some(&'6') {
                        chars.next();
                        chars.next();
                        long_long = true;
                    }
                }
                _ => break,
            }
        }
        let Some(conv) = chars.next() else { break };
        let left = spec.contains('-');
        let zero = spec.contains('0') && !left;
        let body = match conv {
            '%' => "%".to_owned(),
            'd' | 'i' => {
                let v = if long_long { let (lo, _) = next(vm)?; let (hi, _) = next(vm)?; (u64::from(hi) << 32 | u64::from(lo)) as i64 } else { i64::from(next(vm)?.0 as i32) };
                let s = v.unsigned_abs().to_string();
                let sign = if v < 0 { "-" } else if spec.contains('+') { "+" } else if spec.contains(' ') { " " } else { "" };
                format!("{sign}{s}")
            }
            'u' | 'x' | 'X' | 'o' => {
                let v = if long_long { let (lo, _) = next(vm)?; let (hi, _) = next(vm)?; u64::from(hi) << 32 | u64::from(lo) } else { u64::from(next(vm)?.0) };
                let s = match conv { 'u' => v.to_string(), 'x' => format!("{v:x}"), 'X' => format!("{v:X}"), _ => format!("{v:o}") };
                if spec.contains('#') && v != 0 && conv != 'u' { format!("{}{s}", match conv { 'x' => "0x", 'X' => "0X", _ => "0" }) } else { s }
            }
            'c' => char::from_u32(next(vm)?.0 & 0xff).unwrap_or('?').to_string(),
            's' => {
                let (v, s) = next(vm)?;
                let t = match s {
                    Some(sv) => text(vm, sv, false)?,
                    None if v == 0 => "(null)".into(),
                    None => text(vm, Value::Int(v.into()), false)?,
                };
                match precision { Some(p) => t.chars().take(p).collect(), None => t }
            }
            'p' => format!("{:08X}", next(vm)?.0),
            'e' | 'E' | 'f' | 'F' | 'g' | 'G' => {
                let (lo, _) = next(vm)?;
                let (hi, _) = next(vm)?;
                let d = f64::from_bits(u64::from(hi) << 32 | u64::from(lo));
                let p = precision.unwrap_or(6);
                let s = match conv {
                    'f' | 'F' => format!("{d:.p$}"),
                    'e' | 'E' => {
                        let s = format!("{d:.p$e}");
                        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
                        let e: i32 = e.parse().unwrap_or(0);
                        let s = format!("{m}e{}{:03}", if e < 0 { '-' } else { '+' }, e.abs());
                        if conv == 'E' { s.to_uppercase() } else { s }
                    }
                    _ => {
                        let p = p.max(1);
                        let exp = if d == 0. { 0 } else { d.abs().log10().floor() as i32 };
                        let s = if exp < -4 || exp >= p as i32 {
                            let s = format!("{:.*e}", p - 1, d);
                            let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
                            let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
                            let e: i32 = e.parse().unwrap_or(0);
                            format!("{m}e{}{:03}", if e < 0 { '-' } else { '+' }, e.abs())
                        } else {
                            let s = format!("{:.*}", (p as i32 - 1 - exp).max(0) as usize, d);
                            if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
                        };
                        if conv == 'G' { s.to_uppercase() } else { s }
                    }
                };
                if spec.contains('+') && d >= 0. { format!("+{s}") } else { s }
            }
            'n' => return Err(22), // %n is disabled by default in the UCRT
            _ => return Err(22),
        };
        let pad = width.saturating_sub(body.chars().count());
        if left {
            out.push_str(&body);
            out.extend(std::iter::repeat_n(' ', pad));
        } else if zero && !matches!(conv, 's' | 'c') {
            let (sign, digits) = body.split_at(usize::from(body.starts_with(['-', '+', ' '])));
            out.push_str(sign);
            out.extend(std::iter::repeat_n('0', pad));
            out.push_str(digits);
        } else {
            out.extend(std::iter::repeat_n(' ', pad));
            out.push_str(&body);
        }
    }
    Ok(out)
}

/// A COM object {vtable, reference count, kind-specific fields} whose
/// vtable entries are trap addresses identifying (interface, slot).
pub(in crate::bridge) fn com_object(vm: &mut Vm, dll: &'static str, interface: &'static str, slots: u32) -> R<u32> {
    let slots = slots.max(crysirror_win32::dll::com_slots(interface));
    let vtable = match crt(vm)?.vtables.get(interface) {
        Some(&v) => v,
        None => {
            let module = state(vm).map_err(|_| 8u32)?.kernel.process().module_handle(Some(dll)).unwrap_or(0x1000_0000);
            let base = module + 0x8_0000 + (crt(vm)?.vtables.len() as u32) * 0x1000;
            let entries: Vec<u8> = (0..slots).flat_map(|i| (base + i * 16).to_le_bytes()).collect();
            let v = guest_alloc(vm, &entries)?;
            crt(vm)?.vtables.insert(interface, v);
            crt(vm)?.com_bases.push((interface, base));
            v
        }
    };
    // {vtable, refcount} followed by 56 bytes of object-specific state.
    let mut object = vec![0u8; 64];
    object[..4].copy_from_slice(&vtable.to_le_bytes());
    object[4..8].copy_from_slice(&1u32.to_le_bytes());
    guest_alloc(vm, &object)
}

fn beep(vm: &mut Vm, freq: u32, ms: u32) -> Result<R<u32>> {
    if !(37..=32767).contains(&freq) {
        return Ok(Err(87));
    }
    let rate = 44_100u32;
    let n = (u64::from(rate) * u64::from(ms.min(60_000)) / 1000) as usize;
    let pcm: Vec<u8> = (0..n)
        .flat_map(|i| {
            let phase = (i as u64 * u64::from(freq) * 2 / u64::from(rate)) % 2;
            (if phase == 0 { 6000i16 } else { -6000 }).to_le_bytes()
        })
        .collect();
    let format: [u8; 16] = [1, 0, 1, 0, 0x44, 0xac, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0];
    let bytes = crysirror_win32::winmm::wav(&format, &pcm);
    let params = AudioParameters { gain: 1., rate: 1., bus: PcmBus::Sfx, ..Default::default() };
    state(vm)?.exchange(Event::Sound(Action::PlayEncoded { channel: 0x3d00, bytes: bytes.into(), params }))?;
    // Beep is synchronous: the caller waits for the tone's duration.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms.into());
    loop {
        state(vm)?.check_open()?;
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(std::time::Duration::from_millis(10)));
    }
    Ok(Ok(1))
}

pub(super) fn invoke(vm: &mut Vm, name: &str, form: Value, args: &[Value]) -> Result<Value> {
    match (name, args) {
        ("exit" | "_exit" | "abort", rest) => {
            let code = rest.first().and_then(|v| word(*v).ok()).unwrap_or(3);
            if name == "exit" {
                let handlers = std::mem::take(&mut crt(vm).map_err(|e| anyhow::anyhow!("CRT {e}"))?.exits);
                for f in handlers.into_iter().rev() {
                    super::guest::call(vm, f, &[])?;
                }
            }
            return exit_process(vm, code);
        }
        ("_initterm" | "_initterm_e", [start, end]) => {
            let (start, end) = (word(*start).unwrap_or(0), word(*end).unwrap_or(0));
            let mut result = 0;
            if end > start {
                let table = read_bytes(vm, Value::Int(start.into()), (end - start) as usize).map_err(|e| anyhow::anyhow!("_initterm table ({e})"))?;
                for f in table.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).filter(|&f| f != 0) {
                    let r = super::guest::call(vm, f, &[])?;
                    if name == "_initterm_e" && r != 0 {
                        result = r;
                        break;
                    }
                }
            }
            return Ok(Value::Int(result.into()));
        }
        ("_EH_prolog" | "_XcptFilter" | "__CxxFrameHandler" | "_except_handler3" | "_CxxThrowException", _) => {
            bail!("{name} works on the calling guest frame; it is not callable from a script");
        }
        ("terminate", _) => return exit_process(vm, 3),
        ("cos" | "sin" | "sqrt" | "floor", [lo, hi]) => {
            // The result is returned in ST0, which a Win32API caller does not
            // receive; EAX carries no value (0 here).
            let x = f64::from_bits(u64::from(super::kernel::word(*hi).unwrap_or(0)) << 32 | u64::from(super::kernel::word(*lo).unwrap_or(0)));
            let r = match name { "cos" => x.cos(), "sin" => x.sin(), "sqrt" => x.sqrt(), _ => x.floor() };
            if super::guest::active(vm) {
                super::guest::fpu_push(vm, r)?;
            }
            return Ok(Value::Int(0));
        }
        ("DirectSoundEnumerateA" | "DirectSoundEnumerateW" | "DirectSoundCaptureEnumerateA" | "DirectSoundCaptureEnumerateW", [callback, context]) => {
            // One device: the primary driver (NULL GUID). A capture driver exists
            // only when the host granted an audio input.
            let (callback, context) = (word(*callback).unwrap_or(0), word(*context).unwrap_or(0));
            if callback == 0 {
                return Ok(Value::Int(0x8007_0057));
            }
            let capture = name.contains("Capture");
            if capture && !super::dsound::capture_available(vm)? {
                return Ok(Value::Int(0));
            }
            let wide = name.ends_with('W');
            let (key_d, key_m, text) = match (capture, wide) {
                (false, false) => ("ds-desc", "ds-module", "Primary Sound Driver"),
                (false, true) => ("ds-desc-w", "ds-module-w", "Primary Sound Driver"),
                (true, false) => ("dsc-desc", "dsc-module", "Primary Sound Capture Driver"),
                (true, true) => ("dsc-desc-w", "dsc-module-w", "Primary Sound Capture Driver"),
            };
            let desc = super::kernel::interned(vm, key_d, text, wide).map_err(|e| anyhow::anyhow!("{e}"))?;
            let module = super::kernel::interned(vm, key_m, "", wide).map_err(|e| anyhow::anyhow!("{e}"))?;
            super::guest::call(vm, callback, &[0, desc, module, context])?;
            return Ok(Value::Int(0));
        }
        ("DirectDrawEnumerateA" | "DirectDrawEnumerateW" | "DirectDrawEnumerateExA" | "DirectDrawEnumerateExW", rest) => {
            // One display driver: the primary display (NULL GUID, no monitor handle)
            let callback = rest.first().and_then(|v| word(*v).ok()).unwrap_or(0);
            let context = rest.get(1).and_then(|v| word(*v).ok()).unwrap_or(0);
            if callback == 0 {
                return Ok(Value::Int(0x8007_0057));
            }
            let wide = name.ends_with('W');
            let desc = super::kernel::interned(vm, if wide { "dd-desc-w" } else { "dd-desc" }, "Primary Display Driver", wide).map_err(|e| anyhow::anyhow!("{e}"))?;
            let driver = super::kernel::interned(vm, if wide { "dd-name-w" } else { "dd-name" }, "display", wide).map_err(|e| anyhow::anyhow!("{e}"))?;
            let args: Vec<u32> = if name.contains("Ex") { vec![0, desc, driver, context, 0] } else { vec![0, desc, driver, context] };
            super::guest::call(vm, callback, &args)?;
            return Ok(Value::Int(0));
        }
        ("DirectInputCreateA" | "DirectInputCreateW" | "DirectInputCreateEx" | "DirectInput8Create", _) => {
            let w_ = |i: usize| args.get(i).and_then(|v| word(*v).ok()).unwrap_or(0);
            let (version, iid, out, outer) = if args.len() == 5 {
                let iid = read_bytes(vm, args[2], 16).map_err(|e| anyhow::anyhow!("IID ({e})"))?;
                (w_(1), Some(<[u8; 16]>::try_from(iid.as_slice()).unwrap()), args[3], w_(4))
            } else {
                (w_(1), None, args[2], w_(3))
            };
            // the interface pointer goes through a guest slot (the caller's
            // pointer may be a Ruby buffer)
            let slot = if null(out) { 0 } else { super::kernel::guest_alloc(vm, &[0; 4]).map_err(|e| anyhow::anyhow!("{e}"))? };
            let r = super::dinput::create(vm, name, version, iid, slot, outer)?;
            if slot != 0 {
                let o = super::guest::read(vm, slot)?;
                put32(vm, out, o).map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            return Ok(Value::Int(r.into()));
        }
        ("DllCanUnloadNow", []) => return Ok(Value::Int(1)), // S_FALSE: objects may be live
        ("DllRegisterServer" | "DllUnregisterServer", []) => return Ok(Value::Int(0x8007_0005)), // E_ACCESSDENIED: no registry writes
        ("DllGetClassObject", [clsid, iid, out]) => {
            let c = read_bytes(vm, *clsid, 16).map_err(|e| anyhow::anyhow!("CLSID ({e})"))?;
            let i = read_bytes(vm, *iid, 16).map_err(|e| anyhow::anyhow!("IID ({e})"))?;
            let slot = if null(*out) { 0 } else { guest_alloc(vm, &[0; 4]).map_err(|e| anyhow::anyhow!("{e}"))? };
            let r = super::dinput::class_object(vm, c.try_into().unwrap(), i.try_into().unwrap(), slot)?;
            if slot != 0 {
                let o = super::guest::read(vm, slot)?;
                put32(vm, *out, o).map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            return Ok(Value::Int(r.into()));
        }
        ("GetdfDIJoystick", []) => return Ok(Value::Int(super::dinput::joystick_format(vm)?.into())),
        ("DirectSoundCreate8", [_guid, out, outer]) | ("DirectSoundCaptureCreate" | "DirectSoundCaptureCreate8", [_guid, out, outer]) => {
            let (out, outer) = (word(*out).unwrap_or(0), word(*outer).unwrap_or(0));
            if outer != 0 {
                return Ok(Value::Int(0x8004_0110));
            }
            if out == 0 {
                return Ok(Value::Int(0x8007_0057));
            }
            let created = if name == "DirectSoundCreate8" {
                Ok(super::dsound::create_device(vm, true)?)
            } else {
                super::dsound::create_capture(vm, name.ends_with('8'))?
            };
            let (object, code) = match created {
                Ok(o) => (o, 0),
                Err(e) => (0, e),
            };
            state(vm)?.win32_memory.write(out, &object.to_le_bytes()).map_err(|e| anyhow::anyhow!("{e}"))?;
            return Ok(Value::Int(code.into()));
        }
        ("GetDeviceID", [src, dest]) => {
            let r = super::dsound::device_id(vm, word(*src).unwrap_or(0), word(*dest).unwrap_or(0))?;
            return Ok(Value::Int(r.into()));
        }
        ("DirectSoundFullDuplexCreate", rest) if rest.len() == 10 => {
            let a: [u32; 10] = std::array::from_fn(|i| word(rest[i]).unwrap_or(0));
            let r = super::dsound::full_duplex(vm, a)?;
            return Ok(Value::Int(r.into()));
        }
        ("Beep", [f, ms]) => {
            let r = beep(vm, word(*f).unwrap_or(0), word(*ms).unwrap_or(0))?;
            return Ok(Value::Int(match r {
                Ok(n) => n.into(),
                Err(e) => {
                    state(vm)?.wininet.set_last_error(e);
                    0
                }
            }));
        }
        ("printf" | "vfprintf", _) => {
            // A GUI process has no stdout stream: EBADF.
            return Ok(Value::Int(-1));
        }
        ("sprintf", [buf, fmt, rest @ ..]) => {
            let fmt = text(vm, *fmt, false).map_err(|e| anyhow::anyhow!("sprintf format ({e})"))?;
            let out = crt_printf(vm, &fmt, rest).map_err(|e| anyhow::anyhow!("sprintf argument ({e})"))?;
            let mut bytes = encode(&out, false);
            let n = bytes.len();
            bytes.push(0);
            if !store(vm, *buf, &bytes) {
                bail!("sprintf output buffer");
            }
            return Ok(Value::Int(n as i64));
        }
        ("operator_new" | "operator_delete", [v]) => {
            let op = if name == "operator_new" { "malloc" } else { "free" };
            return super::heap::invoke(vm, op, &[*v]);
        }
        _ => {}
    }
    let run = |vm: &mut Vm| -> R<u32> {
        match (name, args) {
            ("__p___argc" | "__p___argv", []) => argv(vm).map(|(c, v)| if name == "__p___argc" { c } else { v }),
            ("__getmainargs", [argc, argvp, envp, _wild, _info]) => {
                let (c, v) = argv(vm)?;
                let mut n = [0u8; 4];
                state(vm).map_err(|_| 8u32)?.win32_memory.read(c, &mut n).map_err(|_| 998u32)?;
                let mut table = [0u8; 4];
                state(vm).map_err(|_| 8u32)?.win32_memory.read(v, &mut table).map_err(|_| 998u32)?;
                put32(vm, *argc, u32::from_le_bytes(n))?;
                put32(vm, *argvp, u32::from_le_bytes(table))?;
                // The narrow environment table the UCRT attached for this process.
                let cell = super::environment::invoke(vm, "__p__environ", &[]).ok().and_then(|v| super::dword(v)).unwrap_or(0);
                let mut env = [0u8; 4];
                if cell != 0 {
                    let _ = state(vm).map_err(|_| 8u32)?.win32_memory.read(cell, &mut env);
                }
                put32(vm, *envp, u32::from_le_bytes(env))?;
                Ok(0)
            }
            ("_configure_narrow_argv", [mode]) => {
                let mode = word(*mode)?;
                if mode > 2 { return Ok(22) }
                argv(vm)?;
                Ok(0)
            }
            ("__set_app_type" | "_set_app_type", [t]) => {
                crt(vm)?.app_type = word(*t)?;
                Ok(0)
            }
            ("__setusermatherr", [_]) => Ok(0),
            ("_cexit", []) => Ok(0),
            ("_configthreadlocale", [t]) => {
                // Per-thread locales are always disabled for the single guest thread.
                match word(*t)? as i32 {
                    -1 | 0 | 1 | 2 => Ok(2),
                    _ => Ok(u32::MAX),
                }
            }
            ("_controlfp" | "_controlfp_s", rest) => {
                let (current, new, mask) = match rest {
                    [n, m] => (None, word(*n)?, word(*m)?),
                    [c, n, m] => (Some(*c), word(*n)?, word(*m)?),
                    _ => return Err(22),
                };
                let mask = mask & !0x0008_0000; // _EM_DENORMAL is read-only
                let s = crt(vm)?;
                s.control = s.control & !mask | new & mask;
                let value = s.control;
                if let Some(c) = current {
                    put32(vm, c, value)?;
                    return Ok(0);
                }
                Ok(value)
            }
            ("_crt_atexit" | "atexit" | "_onexit" | "__dllonexit", [f, ..]) => {
                let f = word(*f)?;
                crt(vm)?.exits.push(f);
                Ok(if name == "_onexit" || name == "__dllonexit" { f } else { 0 })
            }
            ("_lock" | "_unlock", [_]) => Ok(0),
            ("_set_new_mode", [m]) => {
                let m = word(*m)?;
                if m > 1 { return Ok(u32::MAX) }
                Ok(0)
            }
            ("_setmode", [fd, mode]) => {
                let (fd, mode) = (word(*fd)? as usize, word(*mode)?);
                if fd > 2 || !matches!(mode, 0x4000 | 0x8000 | 0x10000 | 0x20000 | 0x40000) {
                    return Ok(u32::MAX);
                }
                Ok(std::mem::replace(&mut crt(vm)?.modes[fd], mode))
            }
            ("time" | "_time64", [out]) => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                if !null(*out) {
                    let bytes = if name == "time" { (now as u32).to_le_bytes().to_vec() } else { now.to_le_bytes().to_vec() };
                    if !store(vm, *out, &bytes) {
                        return Err(998);
                    }
                }
                Ok(now as u32)
            }
            ("rand", []) => {
                let s = crt(vm)?;
                s.seed = s.seed.wrapping_mul(214_013).wrapping_add(2_531_011);
                Ok(s.seed >> 16 & 0x7fff)
            }
            ("srand", [seed]) => {
                crt(vm)?.seed = word(*seed)?;
                Ok(0)
            }
            ("signal", [sig, f]) => {
                let (sig, f) = (word(*sig)?, word(*f)?);
                if !matches!(sig, 2 | 4 | 8 | 11 | 15 | 21 | 22) {
                    return Ok(u32::MAX); // SIG_ERR
                }
                Ok(crt(vm)?.signals.insert(sig, f).unwrap_or(0))
            }
            ("fwrite", [_ptr, _size, _count, ..]) => Ok(0),
            ("fwrite", _) => Ok(0),
            ("BASS_Init", [_device, _freq, _flags, _win, ..]) => {
                let s = crt(vm)?;
                if s.bass {
                    s.bass_error = 14; // BASS_ERROR_ALREADY
                    return Ok(0);
                }
                s.bass = true;
                s.bass_error = 0;
                Ok(1)
            }
            ("BASS_Free", _) | ("BASS_Start", _) => {
                let s = crt(vm)?;
                if !s.bass {
                    s.bass_error = 8; // BASS_ERROR_INIT
                    return Ok(0);
                }
                if name == "BASS_Free" {
                    s.bass = false;
                }
                s.bass_error = 0;
                Ok(1)
            }
            ("BASS_MusicLoad", _) => {
                // Tracker modules (MOD/XM/IT/S3M/MTM) have no host decoder.
                let s = crt(vm)?;
                s.bass_error = if s.bass { 41 } else { 8 };
                Ok(0)
            }
            ("BASS_MusicPlay" | "BASS_MusicSetPositionScaler", _) => {
                crt(vm)?.bass_error = 5; // BASS_ERROR_HANDLE
                Ok(0)
            }
            ("BASS_ChannelGetPosition", _) => {
                crt(vm)?.bass_error = 5;
                Ok(u32::MAX)
            }
            ("BASS_ErrorGetCode", []) => Ok(crt(vm)?.bass_error),
            ("DirectDrawCreate" | "DirectDrawCreateEx" | "DirectDrawCreateClipper" | "DirectSoundCreate", rest) => {
                let (out, outer, interface, dll, slots) = match (name, rest) {
                    ("DirectDrawCreate", [_guid, out, outer]) => (*out, *outer, "IDirectDraw", "ddraw.dll", 23),
                    ("DirectDrawCreateEx", [_guid, out, iid, outer]) => {
                        let id = read_bytes(vm, *iid, 16).map_err(|_| 0x8007_0057u32)?;
                        // IID_IDirectDraw7 {15e65ec0-3b9c-11d2-b92f-00609797ea5b}
                        if id != [0xc0, 0x5e, 0xe6, 0x15, 0x9c, 0x3b, 0xd2, 0x11, 0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b] {
                            return Ok(0x8007_0057);
                        }
                        (*out, *outer, "IDirectDraw7", "ddraw.dll", 30)
                    }
                    ("DirectDrawCreateClipper", [_flags, out, outer]) => (*out, *outer, "IDirectDrawClipper", "ddraw.dll", 9),
                    ("DirectSoundCreate", [_guid, out, outer]) => (*out, *outer, "IDirectSound", "dsound.dll", 11),
                    _ => return Ok(0x8007_0057),
                };
                if !null(outer) {
                    return Ok(0x8004_0110); // CLASS_E_NOAGGREGATION
                }
                if null(out) {
                    return Ok(0x8007_0057);
                }
                let object = com_object(vm, dll, interface, slots)?;
                super::directx::adopt(vm, object, interface).map_err(|_| 8u32)?;
                put32(vm, out, object)?;
                Ok(0)
            }
            _ => Err(87),
        }
    };
    let n = match run(vm) {
        Ok(n) => n,
        Err(e) => {
            state(vm)?.wininet.set_last_error(e);
            0
        }
    };
    let signed_form = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    Ok(Value::Int(if signed_form { i64::from(n as i32) } else { i64::from(n) }))
}
