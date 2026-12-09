// SPDX-License-Identifier: MPL-2.0
use super::{
    dword, fail,
    memory::{can_write, length, read_fixed, store},
    null, state,
};
use anyhow::{Result, bail};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::wininet::INVALID_PARAMETER;
use crysirror_win32::{nls, rect::Rect, time};

fn read_rect(vm: &mut Vm, arg: Value) -> Option<Rect> {
    Rect::from_bytes(&read_fixed::<16>(vm, arg)?)
}
fn read_ticks(vm: &mut Vm, arg: Value) -> Option<u64> {
    Some(u64::from_le_bytes(read_fixed(vm, arg)?))
}

fn words_bytes(words: [u16; 8]) -> [u8; 16] {
    words
        .map(u16::to_le_bytes)
        .as_flattened()
        .try_into()
        .unwrap()
}

pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value> {
    let signed = |v: Value| -> Result<i32> {
        dword(v)
            .map(|word| word as i32)
            .ok_or_else(|| anyhow::anyhow!("expected Win32 LONG"))
    };
    let ok = match (name, args) {
        ("GetACP", []) => return Ok(Value::Int(nls::ANSI.into())),
        ("GetOEMCP", []) => return Ok(Value::Int(nls::OEM.into())),
        ("GetCPInfo", [cp, out]) => {
            let Some(page) = nls::CodePage::get(signed(*cp)? as u32) else {
                return fail(vm, INVALID_PARAMETER);
            };
            if !store(vm, *out, &page.fields()) {
                return fail(vm, INVALID_PARAMETER);
            }
            true
        }
        ("IsValidCodePage", [cp]) => {
            let n = signed(*cp)? as u32;
            if n < 4 {
                false
            } else if nls::CodePage::get(n).is_some() {
                true
            } else {
                return fail(vm, INVALID_PARAMETER);
            }
        }
        ("IsDBCSLeadByte", [byte]) => nls::CodePage::get(nls::ANSI)
            .unwrap()
            .lead_byte(signed(*byte)? as u8),
        ("IsDBCSLeadByteEx", [cp, byte]) => {
            let Some(page) = nls::CodePage::get(signed(*cp)? as u32) else {
                return fail(vm, INVALID_PARAMETER);
            };
            page.lead_byte(signed(*byte)? as u8)
        }
        ("SetRect", [out, left, top, right, bottom]) => {
            let rect = Rect {
                left: signed(*left)?,
                top: signed(*top)?,
                right: signed(*right)?,
                bottom: signed(*bottom)?,
            };
            store(vm, *out, &rect.to_bytes())
        }
        ("SetRectEmpty", [out]) => store(vm, *out, &[0; 16]),
        ("CopyRect", [out, src]) => {
            read_rect(vm, *src).is_some_and(|r| store(vm, *out, &r.to_bytes()))
        }
        ("IsRectEmpty", [src]) => null(*src) || read_rect(vm, *src).is_some_and(Rect::empty),
        ("PtInRect", [src, x, y]) => {
            let (x, y) = (signed(*x)?, signed(*y)?);
            read_rect(vm, *src).is_some_and(|r| r.contains(x, y))
        }
        ("InflateRect", [src, dx, dy]) => {
            let (dx, dy) = (signed(*dx)?, signed(*dy)?);
            read_rect(vm, *src).is_some_and(|r| store(vm, *src, &r.inflate(dx, dy).to_bytes()))
        }
        ("IntersectRect", [out, a, b]) => {
            let (Some(a), Some(b)) = (read_rect(vm, *a), read_rect(vm, *b)) else {
                return Ok(Value::Int(0));
            };
            let r = a.intersection(b);
            store(vm, *out, &r.unwrap_or_default().to_bytes()) && r.is_some()
        }
        ("MulDiv", [a, b, c]) => {
            return Ok(Value::Int(
                crysirror_win32::kernel::mul_div(signed(*a)?, signed(*b)?, signed(*c)?).into(),
            ));
        }
        ("InterlockedIncrement" | "InterlockedDecrement", [out]) => {
            // The owning VM executes this complete read-modify-write without yielding.
            let Some(bytes) = read_fixed(vm, *out) else {
                return fail(vm, INVALID_PARAMETER);
            };
            let value = i32::from_le_bytes(bytes);
            let next = if name == "InterlockedIncrement" {
                value.wrapping_add(1)
            } else {
                value.wrapping_sub(1)
            };
            if !store(vm, *out, &next.to_le_bytes()) {
                return fail(vm, INVALID_PARAMETER);
            }
            return Ok(Value::Int(next.into()));
        }
        ("TlsAlloc", []) => {
            let b = state(vm)?;
            let index = b.tls.alloc().unwrap_or_else(|code| {
                b.wininet.set_last_error(code);
                u32::MAX
            });
            return Ok(Value::Int(index.into()));
        }
        ("TlsFree", [index]) => {
            let index = signed(*index)? as u32;
            if let Err(code) = state(vm)?.tls.free(index) {
                return fail(vm, code);
            }
            true
        }
        ("TlsSetValue", [index, value]) => {
            let index = signed(*index)? as u32;
            let value = if null(*value) {
                0
            } else {
                signed(*value)? as u32
            };
            if let Err(code) = state(vm)?.tls.set(0, index, value) {
                return fail(vm, code);
            }
            true
        }
        ("TlsGetValue", [index]) => {
            let index = signed(*index)? as u32;
            let b = state(vm)?;
            match b.tls.get(0, index) {
                Ok(value) => {
                    b.wininet.set_last_error(0);
                    return Ok(Value::Int(value.into()));
                }
                Err(code) => return fail(vm, code),
            }
        }
        ("SetLastError", [value]) => {
            let Some(code) = dword(*value) else {
                return fail(vm, INVALID_PARAMETER);
            };
            state(vm)?.wininet.set_last_error(code);
            return Ok(Value::Int(0));
        }
        ("QueryPerformanceFrequency", [out]) => {
            store(vm, *out, &time::COUNTS_PER_SECOND.to_le_bytes())
        }
        ("QueryPerformanceCounter", [out]) => {
            let ticks = state(vm)?.win32_clock.counter();
            store(vm, *out, &ticks.to_le_bytes())
        }
        ("GetTickCount" | "timeGetTime", []) => {
            let millis = state(vm)?.win32_clock.counter() / (time::COUNTS_PER_SECOND / 1000);
            return Ok(Value::Int(i64::from(millis as u32)));
        }
        ("lstrlenA" | "lstrlenW", [input]) => {
            if null(*input) {
                return Ok(Value::Int(0));
            }
            return match length(vm, *input, name == "lstrlenW") {
                Ok(len) => Ok(Value::Int(len.into())),
                Err(_) => fail(vm, INVALID_PARAMETER),
            };
        }
        ("FileTimeToLocalFileTime" | "LocalFileTimeToFileTime", [input, out]) => {
            let Some(ticks) = read_ticks(vm, *input) else {
                return fail(vm, INVALID_PARAMETER);
            };
            let offset = time::current_utc_offset();
            let shifted = time::shift_ticks(
                ticks,
                if name == "FileTimeToLocalFileTime" {
                    offset
                } else {
                    -offset
                },
            );
            if !shifted.is_some_and(|v| store(vm, *out, &v.to_le_bytes())) {
                return fail(vm, INVALID_PARAMETER);
            }
            true
        }
        ("FileTimeToDosDateTime", [input, date, clock]) => {
            let result = read_ticks(vm, *input).and_then(time::to_dos_time);
            let Some((day, hms)) = result else {
                return fail(vm, INVALID_PARAMETER);
            };
            if !can_write(vm, *date, 2) || !can_write(vm, *clock, 2) {
                return fail(vm, INVALID_PARAMETER);
            }
            store(vm, *date, &day.to_le_bytes());
            store(vm, *clock, &hms.to_le_bytes());
            true
        }
        ("GetSystemTimeAsFileTime" | "GetSystemTime" | "GetLocalTime", [out]) => {
            let Some(ticks) = time::now_file_time() else {
                return fail(vm, INVALID_PARAMETER);
            };
            let wrote = if name == "GetLocalTime" {
                time::shift_ticks(ticks, time::current_utc_offset())
                    .and_then(time::to_system_time)
                    .is_some_and(|w| store(vm, *out, &words_bytes(w)))
            } else if name == "GetSystemTime" {
                time::to_system_time(ticks).is_some_and(|w| store(vm, *out, &words_bytes(w)))
            } else {
                store(vm, *out, &ticks.to_le_bytes())
            };
            if !wrote {
                return fail(vm, INVALID_PARAMETER);
            }
            return Ok(Value::Int(0));
        }
        ("FileTimeToSystemTime", [input, out]) => {
            let words = read_ticks(vm, *input).and_then(time::to_system_time);
            if !words.is_some_and(|w| store(vm, *out, &words_bytes(w))) {
                return fail(vm, INVALID_PARAMETER);
            }
            true
        }
        ("SystemTimeToFileTime", [input, out]) => {
            let ticks = read_fixed::<16>(vm, *input).and_then(|b| {
                time::from_system_time(std::array::from_fn(|i| {
                    u16::from_le_bytes([b[i * 2], b[i * 2 + 1]])
                }))
            });
            if !ticks.is_some_and(|v| store(vm, *out, &v.to_le_bytes())) {
                return fail(vm, INVALID_PARAMETER);
            }
            true
        }
        _ => bail!("invalid Win32 system function or argument count: {name}"),
    };
    Ok(Value::Int(i64::from(ok)))
}
