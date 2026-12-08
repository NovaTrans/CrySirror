// SPDX-License-Identifier: MPL-2.0
//! Marshal RGSS's 32-bit integers and Ruby-owned String buffers. Guest
//! pointer arguments never become host addresses.
mod directories;
mod environment;
mod files;
mod events;
pub(super) use environment::{EnvironmentSource,initial_environment};
mod heap;
mod memory;
mod nls;
mod kernel;
mod gdi;
mod window;
mod winmm;
mod crt;
mod guest;
mod native;
mod midi;
mod eh;
mod com;
mod directx;
mod dsound;
mod dinput;
mod screen;
mod controls;
mod user_ext;
mod user_draw;
mod region;
mod dde;
mod dialog;
mod route;
pub(super) use guest::GuestState;
pub(super) use directx::DirectX;
pub(super) use screen::{Screen, rgss_frame as screen_frame, sync_after_frame as screen_sync};
pub(super) use crt::CrtState;
pub(super) use window::UiState;
pub(super) use kernel::KernelState;
mod registry;
mod profile;
mod system;
use super::{state, string};
use crate::Event;
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::HttpRequestState;
use crysirror_ruby::{Value, Vm, object::ObjKind};
use crysirror_win32::process;
use crysirror_win32::wininet::{INSUFFICIENT_BUFFER, INVALID_PARAMETER, NOT_SUPPORTED};

fn null(v: Value) -> bool {
    matches!(v, Value::Nil | Value::Int(0))
}

fn dword(v: Value) -> Option<u32> {
    match v {
        Value::Int(n) if (i32::MIN as i64..=u32::MAX as i64).contains(&n) => Some(n as u32),
        _ => None,
    }
}

fn text(vm: &mut Vm, v: Value, count: Option<u32>) -> Option<String> {
    let count = match count {
        None | Some(u32::MAX) if null(v) => 0,
        None | Some(u32::MAX) => memory::length_bounded(vm, v, false, 8192).ok()?,
        Some(n) if n <= 8192 => n,
        _ => return None,
    };
    let bytes = memory::read_bytes(vm, v, count as usize).ok()?;
    let bytes = bytes.as_slice();
    if bytes.contains(&0) {
        return None;
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Some(s.to_owned());
    }
    let (s, invalid) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes);
    (!invalid).then(|| s.into_owned())
}

fn writable(vm: &mut Vm, v: Value, n: usize) -> Option<&mut [u8]> {
    let obj = vm.heap.get_mut(v.obj()?);
    if !obj.frozen
        && let ObjKind::String(bytes) = &mut obj.kind
    {
        bytes.get_mut(..n)
    } else {
        None
    }
}

fn fail(vm: &mut Vm, error: u32) -> Result<Value> {
    Ok(Value::Int(state(vm)?.wininet.result(Err(error)).into()))
}

fn http_error(e: crysirror_core::Error) -> u32 {
    match e {
        crysirror_core::Error::Unsupported("HTTP origin is not authorized") => 5,
        crysirror_core::Error::Unsupported(_) => NOT_SUPPORTED,
        crysirror_core::Error::Invalid(_) => 12005,
        crysirror_core::Error::Limit(_) => 8,
        _ => 12029,
    }
}

/// Per presented frame: multimedia devices (wave queues, MIDI streams,
/// timers) advance on their own clock, and guest threads get a slice.
pub(super) fn run_guest_threads(vm: &mut Vm) -> Result<()> {
    winmm::poll_waves(vm)?;
    guest::run_threads(vm)
}

/// CloseHandle over every kernel object table of the guest process.
pub(super) fn close_handle(b: &mut super::Bridge, h: u32) -> std::result::Result<(), u32> {
    if b.win32_events.handles(h) {
        b.win32_events.close(h)
    } else if b.kernel.handles(h) {
        b.kernel.close(h)
    } else {
        b.win32_files.close(h)
    }
}

pub(super) fn invoke(vm: &mut Vm, op: &str, a: &[Value]) -> Result<Value> {
    if op == "win32_resolve" {
        ensure!(a.len() == 4, "Win32 binding arguments");
        let library = string(vm, a, 0)?;
        let (function, args, result) = (string(vm, a, 1)?, string(vm, a, 2)?, string(vm, a, 3)?);
        // Visual C++ runtime and API-set names bind to the built-in CRT/kernel.
        let targets = crysirror_win32::dll::import_targets(&library);
        let binding = crysirror_win32::dll::resolve(&library, &function, &args, &result).or_else(|| {
            targets.iter().find_map(|t| crysirror_win32::dll::resolve(t, crysirror_win32::dll::canonical_export(&function), &args, &result))
        });
        // A full CRT (not vcruntime) snapshots the environment on attach.
        let full_crt = targets.first() == Some(&"ucrtbase.dll") && !library.to_ascii_lowercase().starts_with("vcruntime");
        if binding.is_some() && full_crt {
            let b = state(vm)?;
            let attached = b.win32_heaps.process(&mut b.win32_memory).and_then(|h|
                b.crt_environment.attach(&b.environment, b.win32_heaps.get(h)?, &mut b.win32_memory)
            );
            if let Err(code) = attached { bail!("guest UCRT process attach failed ({code})"); }
        }
        if let Some(s) = binding {
            return Ok(vm.str_new(s.name.as_bytes()));
        }
        // A game DLL: the binding is its export address. A DLL Windows
        // ships but this runtime lacks stays an unimplemented binding.
        if process::Process::is_builtin(&library) || crysirror_win32::dll::is_system_dll(&library) {
            return Ok(Value::Nil);
        }
        return match native::resolve(vm, &library, &function) {
            Ok(address) => Ok(Value::Int(address.into())),
            Err(message) => bail!("{message}"),
        };
    }
    if op == "win32_call" && let Some(&Value::Int(address)) = a.first() {
        // [address, result form, arguments...]: a game DLL export.
        let void = vm.str_bytes(a[1]).is_some_and(|r| r.eq_ignore_ascii_case(b"v"));
        let result = guest::call_from_ruby(vm, Value::Int(address), a.get(2..).unwrap_or(&[]))?;
        return Ok(if void { Value::Nil } else { Value::Int(result.into()) });
    }
    let name = string(vm, a, 0)?;
    let args = a.get(1..).context("Win32 argument list")?;
    if op == "win32_environment" { return environment::invoke(vm,&name,args); }
    if op == "win32_events" { return events::invoke(vm,&name,args); }
    if op == "win32_profile" { return profile::invoke(vm,&name,args); }
    if op == "win32_directories" { return directories::invoke(vm, &name, args); }
    if op == "win32_files" { return files::invoke(vm, &name, args); }
    if op == "win32_heap" {
        return heap::invoke(vm, &name, args);
    }
    if op == "win32_memory" {
        return memory::invoke(vm, &name, args);
    }
    if op == "win32_registry" {
        return registry::invoke(vm, &name, args);
    }
    if op == "win32_system" {
        return system::invoke(vm, &name, args);
    }
    if op == "win32_call" {
        // [result form, arguments...] for the generic guest-call route.
        let args = args.get(1..).context("Win32 result form")?;
        if nls::EXPORTS.contains(&name.as_str()) {
            return nls::invoke(vm, &name, args);
        }
        if kernel::EXPORTS.contains(&name.as_str()) {
            return kernel::invoke(vm, &name, a[1], args);
        }
        if window::EXPORTS.contains(&name.as_str()) {
            return window::invoke(vm, &name, a[1], args);
        }
        if gdi::EXPORTS.contains(&name.as_str()) {
            return gdi::invoke(vm, &name, a[1], args);
        }
        if region::EXPORTS.contains(&name.as_str()) {
            return region::invoke(vm, &name, a[1], args);
        }
        if dde::EXPORTS.contains(&name.as_str()) {
            return dde::invoke(vm, &name, a[1], args);
        }
        if user_ext::is_export(&name) {
            return user_ext::invoke(vm, &name, a[1], args);
        }
        if midi::EXPORTS.contains(&name.as_str()) {
            return Ok(Value::Int(midi::invoke(vm, &name, args)?.into()));
        }
        if winmm::EXPORTS.contains(&name.as_str()) {
            return winmm::invoke(vm, &name, a[1], args);
        }
        if crt::EXPORTS.contains(&name.as_str()) {
            return crt::invoke(vm, &name, a[1], args);
        }
        return system::invoke(vm, &name, args);
    }
    // The host seam is callable from Ruby as well as through Win32API#call.
    macro_rules! param {
        ($e:expr) => {
            match $e {
                Some(v) => v,
                None => return fail(vm, INVALID_PARAMETER),
            }
        };
    }
    let result = match (name.as_str(), args) {
        ("GetLastError", []) => return Ok(Value::Int(state(vm)?.wininet.last_error().into())),
        ("InternetOpenA", [agent, access, proxy, bypass, flags]) => {
            let agent = param!(text(vm, *agent, None));
            let proxy = param!(text(vm, *proxy, None));
            let bypass = param!(text(vm, *bypass, None));
            state(vm)?.wininet.open(
                &agent,
                param!(dword(*access)),
                &proxy,
                &bypass,
                param!(dword(*flags)),
            )
        }
        ("InternetConnectA", [id, server, port, user, password, service, flags, context]) => {
            let server = param!(text(vm, *server, None));
            let port = param!(dword(*port));
            if port > 65535 {
                return fail(vm, INVALID_PARAMETER);
            }
            if !param!(text(vm, *user, None)).is_empty()
                || !param!(text(vm, *password, None)).is_empty()
            {
                return fail(vm, NOT_SUPPORTED);
            }
            state(vm)?.wininet.connect(
                param!(dword(*id)),
                &server,
                port as u16,
                param!(dword(*service)),
                param!(dword(*flags)),
                param!(dword(*context)),
            )
        }
        ("InternetOpenUrlA", [id, url, headers, len, flags, context]) => {
            if !null(*context) {
                return fail(vm, NOT_SUPPORTED);
            }
            let parent = param!(dword(*id));
            let url = param!(text(vm, *url, None));
            let headers = param!(text(vm, *headers, Some(param!(dword(*len)))));
            let b = state(vm)?;
            let request = match b
                .wininet
                .prepare_url(parent, url, &headers, param!(dword(*flags)))
            {
                Ok(request) => request,
                Err(e) => return fail(vm, e),
            };
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            b.exchange(Event::Http(request, tx))?;
            let mut job = match rx.recv()? {
                Ok(job) => job,
                Err(e) => return fail(vm, http_error(e)),
            };
            loop {
                match job.poll() {
                    Ok(HttpRequestState::Ready(response)) => {
                        break b.wininet.attach(parent, response);
                    }
                    Ok(HttpRequestState::Pending) => b.exchange(Event::Slice)?,
                    Ok(HttpRequestState::Failed(_)) => break Err(12029),
                    Err(e) => break Err(http_error(e)),
                }
            }
        }
        ("HttpQueryInfoA", [id, level, output, length, index]) => {
            let mut size = u32::from_le_bytes(param!(memory::read_fixed(vm, *length)));
            let mut nth = if null(*index) {
                0
            } else {
                u32::from_le_bytes(param!(memory::read_fixed(vm, *index)))
            };
            if !memory::can_write(vm, *length, 4)
                || (!null(*index) && !memory::can_write(vm, *index, 4))
                || (!null(*output) || size != 0) && !memory::can_write(vm, *output, size)
            {
                return fail(vm, INVALID_PARAMETER);
            }
            let result = state(vm)?.wininet.query(
                param!(dword(*id)),
                param!(dword(*level)),
                &mut size,
                &mut nth,
            );
            if (result.is_ok() || result == Err(INSUFFICIENT_BUFFER))
                && !memory::store(vm, *length, &size.to_le_bytes())
            {
                return fail(vm, INVALID_PARAMETER);
            }
            result.and_then(|bytes| {
                if !memory::store(vm, *output, &bytes)
                    || !null(*index) && !memory::store(vm, *index, &nth.to_le_bytes())
                {
                    return Err(INVALID_PARAMETER);
                }
                Ok(1)
            })
        }
        ("InternetReadFile", [id, output, count, nread]) => {
            if !memory::store(vm, *nread, &0u32.to_le_bytes()) {
                return fail(vm, INVALID_PARAMETER);
            }
            let count = param!(dword(*count));
            if !memory::can_write(vm, *output, count) {
                return fail(vm, INVALID_PARAMETER);
            }
            let id = param!(dword(*id));
            // Detach the handle table for the synchronous copy: output may be
            // either a Ruby object or an address in this same VM's guest heap.
            let mut internet = std::mem::take(&mut state(vm)?.wininet);
            let result = internet
                .read_checked(id, count as usize, |bytes| {
                    if (!bytes.is_empty() && !memory::store(vm, *output, bytes))
                        || !memory::store(vm, *nread, &(bytes.len() as u32).to_le_bytes())
                    {
                        return Err(INVALID_PARAMETER);
                    }
                    Ok(())
                })
                .map(|_| 1);
            state(vm)?.wininet = internet;
            result
        }
        ("InternetCloseHandle", [id]) => state(vm)?.wininet.close(param!(dword(*id))),
        _ => bail!("invalid Win32 export or argument count: {name}"),
    };
    Ok(Value::Int(state(vm)?.wininet.result(result).into()))
}
