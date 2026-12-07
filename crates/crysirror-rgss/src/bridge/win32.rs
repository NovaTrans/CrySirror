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
mod registry;
mod profile;
mod system;
use super::{state, string};
use crate::Event;
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::HttpRequestState;
use crysirror_ruby::{Value, Vm, object::ObjKind};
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

pub(super) fn invoke(vm: &mut Vm, op: &str, a: &[Value]) -> Result<Value> {
    if op == "win32_resolve" {
        ensure!(a.len() == 4, "Win32 binding arguments");
        let library = string(vm, a, 0)?;
        let binding = crysirror_win32::dll::resolve(
            &library,
            &string(vm, a, 1)?,
            &string(vm, a, 2)?,
            &string(vm, a, 3)?,
        );
        if binding.is_some() && (library.eq_ignore_ascii_case("ucrtbase") || library.eq_ignore_ascii_case("ucrtbase.dll")) {
            let b = state(vm)?;
            let attached = b.win32_heaps.process(&mut b.win32_memory).and_then(|h|
                b.crt_environment.attach(&b.environment, b.win32_heaps.get(h)?, &mut b.win32_memory)
            );
            if let Err(code) = attached { bail!("guest UCRT process attach failed ({code})"); }
        }
        return Ok(binding.map_or(Value::Nil, |s| vm.str_new(s.name.as_bytes())));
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
