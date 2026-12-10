// SPDX-License-Identifier: MPL-2.0
use super::{dword, fail, memory, null, state};
use anyhow::{Context, Result, bail};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::heap::STATUS_NO_MEMORY;

fn word(v: Value) -> Result<u32> {
    if null(v) {
        Ok(0)
    } else {
        dword(v).context("expected heap DWORD")
    }
}
pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value> {
    if let ("HeapWalk", [h, out]) = (name, args) {
        let Some(prev) = memory::read_fixed(vm, *out).map(u32::from_le_bytes) else {
            return fail(vm, 87);
        };
        let b = state(vm)?;
        let entry = b
            .win32_heaps
            .get(word(*h)?)
            .and_then(|heap| heap.walk(&b.win32_memory, prev));
        let entry = entry.map(|mut row| {
            let ptr = u32::from_le_bytes(row[0..4].try_into().unwrap());
            if row[10] == 4
                && let Some((handle, dde)) = b.win32_global.owner_flags(ptr)
            {
                row[10] |= if dde { 0x30 } else { 0x10 };
                row[12..16].copy_from_slice(&handle.to_le_bytes());
            }
            row
        });
        return match entry {
            Ok(entry) if memory::store(vm, *out, &entry) => Ok(Value::Int(1)),
            Ok(_) => fail(vm, 87),
            Err(e) => fail(vm, e),
        };
    }
    let b = state(vm)?;
    let heaps = &mut b.win32_heaps;
    let mem = &mut b.win32_memory;
    if name.starts_with("Global") || name.starts_with("Local") {
        let h = match heaps.process(mem) {
            Ok(h) => h,
            Err(e) => return fail(vm, e),
        };
        let heap = heaps.get(h).expect("process heap");
        let global = &mut b.win32_global;
        let res = match (name, args) {
            ("GlobalAlloc" | "LocalAlloc", [flags, n]) => {
                global.alloc(heap, mem, word(*flags)?, word(*n)?, name == "GlobalAlloc")
            }
            ("GlobalFree" | "LocalFree", [h]) => {
                let h = word(*h)?;
                if let Err(e) = global.free(heap, h) {
                    b.wininet.set_last_error(e);
                    return Ok(Value::Int(h.into()));
                }
                Ok(0)
            }
            ("GlobalFlags", [h]) => match global.flags(heap, word(*h)?) {
                Ok(f) => Ok(f),
                Err(e) => {
                    b.wininet.set_last_error(e);
                    Ok(0x8000)
                }
            },
            ("GlobalHandle", [p]) => global.handle(heap, word(*p)?),
            ("GlobalSize", [h]) => global.size(heap, word(*h)?),
            ("GlobalLock", [h]) => global.lock(heap, word(*h)?),
            ("GlobalUnlock", [h]) => {
                let res = global.unlock(heap, word(*h)?);
                if res == Ok(0) {
                    b.wininet.set_last_error(0);
                }
                res
            }
            ("GlobalReAlloc", [h, n, f]) => {
                global.realloc(heap, mem, word(*h)?, word(*n)?, word(*f)?)
            }
            _ => Err(87),
        };
        return Ok(Value::Int(b.wininet.result(res).into()));
    }
    let result = match (name, args) {
        ("GetProcessHeap", []) => heaps.process(mem),
        ("HeapCreate", [flags, initial, max]) => {
            heaps.create(mem, word(*flags)?, word(*initial)?, word(*max)?)
        }
        ("HeapDestroy", [h]) => heaps.destroy(mem, word(*h)?).map(|()| 1),
        ("HeapAlloc", [h, flags, n]) | ("HeapReAlloc", [h, flags, _, n]) => {
            let flags = word(*flags)?;
            let Ok(heap) = heaps.get(word(*h)?) else {
                return Ok(Value::Int(0));
            };
            let res = if name == "HeapAlloc" {
                heap.alloc(mem, flags, word(*n)?)
            } else {
                heap.realloc(mem, flags, word(args[2])?, word(*n)?)
            };
            if res == Err(8) && heap.exceptions(flags) {
                bail!("Win32 heap exception STATUS_NO_MEMORY ({STATUS_NO_MEMORY:#010x})");
            }
            // HeapAlloc and HeapReAlloc do not set last error.
            Ok(res.unwrap_or(0))
        }
        ("HeapFree", [h, flags, ptr]) if word(*flags)? & !1 == 0 => {
            let ptr = word(*ptr)?;
            if ptr == 0 {
                Ok(1)
            } else {
                heaps
                    .get(word(*h)?)
                    .and_then(|heap| heap.free(ptr))
                    .map(|()| 1)
            }
        }
        ("HeapSize", [h, flags, ptr]) if word(*flags)? & !1 == 0 => {
            let ptr = word(*ptr)?;
            Ok(heaps
                .get(word(*h)?)
                .and_then(|heap| heap.size(ptr))
                .unwrap_or(u32::MAX))
        }
        ("HeapValidate", [h, flags, ptr]) if word(*flags)? & !1 == 0 => {
            let ptr = word(*ptr)?;
            Ok(u32::from(
                heaps
                    .get(word(*h)?)
                    .is_ok_and(|heap| heap.validate(mem, ptr)),
            ))
        }
        ("HeapCompact", [h, flags]) if word(*flags)? & !1 == 0 => {
            let value = heaps.get(word(*h)?).and_then(|heap| heap.compact(mem));
            if value == Ok(0) {
                b.wininet.set_last_error(0);
            }
            value
        }
        ("malloc", [_]) | ("calloc", [_, _]) | ("free", [_]) => {
            let h = match heaps.process(mem) {
                Ok(h) => h,
                Err(_) => return Ok(Value::Int(0)),
            };
            let heap = heaps.get(h).expect("process heap");
            match name {
                "free" => {
                    heap.free(word(args[0])?)
                        .map_err(|_| anyhow::anyhow!("invalid CRT free pointer"))?;
                    Ok(0)
                }
                "calloc" => Ok(word(args[0])?
                    .checked_mul(word(args[1])?)
                    .and_then(|n| heap.alloc(mem, 8, n).ok())
                    .unwrap_or(0)),
                _ => Ok(heap.alloc(mem, 0, word(args[0])?).unwrap_or(0)),
            }
        }
        _ => Err(87),
    };
    Ok(Value::Int(b.wininet.result(result).into()))
}
