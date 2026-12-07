// SPDX-License-Identifier: MPL-2.0
use super::{dword, memory, null, state};
use crate::Event;
use anyhow::{Context, Result, bail};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::events::WaitStart;

fn wait(vm: &mut Vm, handles: &[u32], all: bool, timeout: u32) -> Result<Result<u32, u32>> {
    let b = state(vm)?;
    let ticket = match b.win32_events.wait(handles, all, timeout) {
        Ok(WaitStart::Pending(ticket)) => ticket,
        Ok(WaitStart::Ready(n)) => return Ok(Ok(n)),
        Err(code) => return Ok(Err(code)),
    };
    loop {
        b.exchange(Event::Slice)?;
        match b.win32_events.poll(ticket) {
            Ok(Some(n)) => return Ok(Ok(n)),
            Ok(None) => {}
            Err(e) => return Ok(Err(e)),
        }
    }
}

pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value> {
    let (ret, args) = args.split_first().context("event result form")?;
    let signed = vm
        .str_bytes(*ret)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"i"));
    let word = |v| dword(v).context("expected Win32 event DWORD");
    let result = match (name, args) {
        ("CreateEventA", [security, manual, initial, name]) => {
            if !null(*security) {
                Err(50)
            } else if let Some(name) = memory::units(vm, *name, false) {
                let b = state(vm)?;
                b.win32_events
                    .create(&name, word(*manual)? != 0, word(*initial)? != 0)
                    .map(|(h, existed)| {
                        b.wininet.set_last_error(if existed { 183 } else { 0 });
                        h
                    })
            } else {
                Err(87)
            }
        }
        ("SetEvent", [h]) => state(vm)?.win32_events.set(word(*h)?).map(|()| 1),
        ("ResetEvent", [h]) => state(vm)?.win32_events.reset(word(*h)?).map(|()| 1),
        ("PulseEvent", [h]) => state(vm)?.win32_events.pulse(word(*h)?).map(|()| 1),
        ("WaitForSingleObject", [h, ms]) => wait(vm, &[word(*h)?], false, word(*ms)?)?,
        ("WaitForMultipleObjects", [count, ptr, all, ms]) => {
            let count = word(*count)?;
            if !(1..=64).contains(&count) {
                Err(87)
            } else if let Ok(bytes) = memory::read_bytes(vm, *ptr, (4 * count) as usize) {
                let handles = bytes
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                    .collect::<Vec<_>>();
                wait(vm, &handles, word(*all)? != 0, word(*ms)?)?
            } else {
                Err(998)
            }
        }
        _ => bail!("invalid event operation or argument count: {name}"),
    };
    let n = result.unwrap_or_else(|_| {
        if name.starts_with("WaitFor") {
            u32::MAX
        } else {
            0
        }
    });
    if let Err(e) = result {
        state(vm)?.wininet.set_last_error(e);
    }
    Ok(Value::Int(if signed {
        i64::from(n as i32)
    } else {
        i64::from(n)
    }))
}
