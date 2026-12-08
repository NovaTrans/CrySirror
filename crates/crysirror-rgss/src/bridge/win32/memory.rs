// SPDX-License-Identifier: MPL-2.0
use super::{dword, fail, null, state, writable};
use anyhow::{Context, Result, bail, ensure};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::{
    crt_memory::{self, Buffers},
    nls::{ANSI, CodePage},
    strings,
    virtual_memory::{ACCESS_FAULT, AddressSpace, PAGE_SIZE},
};

fn guest(vm: &mut Vm) -> Result<&mut AddressSpace> {
    Ok(&mut state(vm)?.win32_memory)
}
fn number(v: Value) -> Result<u32> {
    if null(v) {
        Ok(0)
    } else {
        dword(v).context("expected Win32 DWORD")
    }
}
fn addr(v: Value) -> Option<u32> {
    if null(v) { Some(0) } else { dword(v) }
}

struct Arguments<'a>(&'a mut Vm);
impl Buffers for Arguments<'_> {
    type Pointer = Value;
    type Error = u32;
    fn check(&mut self, p: Value, len: u32, write: bool) -> Result<(), u32> {
        if len == 0 {
            return Ok(());
        }
        if let Some(ptr) = addr(p) {
            return guest(self.0)
                .map_err(|_| ACCESS_FAULT)?
                .check(ptr, len, write);
        }
        let ok = if write {
            writable(self.0, p, len as usize).is_some()
        } else {
            self.0
                .str_bytes(p)
                .is_some_and(|b| len as u64 <= b.len() as u64 + 1)
        };
        ok.then_some(()).ok_or(ACCESS_FAULT)
    }
    fn read(&mut self, p: Value, off: u32, dst: &mut [u8]) -> Result<(), u32> {
        if let Some(ptr) = addr(p) {
            return guest(self.0)
                .map_err(|_| ACCESS_FAULT)?
                .read(ptr.checked_add(off).ok_or(ACCESS_FAULT)?, dst);
        }
        let bytes = self
            .0
            .str_bytes(p)
            .ok_or(ACCESS_FAULT)?
            .get(off as usize..)
            .ok_or(ACCESS_FAULT)?;
        let n = dst.len().min(bytes.len());
        if dst.len() - n > 1 {
            return Err(ACCESS_FAULT);
        }
        dst[..n].copy_from_slice(&bytes[..n]);
        dst[n..].fill(0);
        Ok(())
    }
    fn write(&mut self, p: Value, off: u32, src: &[u8]) -> Result<(), u32> {
        if let Some(ptr) = addr(p) {
            return guest(self.0)
                .map_err(|_| ACCESS_FAULT)?
                .write(ptr.checked_add(off).ok_or(ACCESS_FAULT)?, src);
        }
        let end = (off as usize).checked_add(src.len()).ok_or(ACCESS_FAULT)?;
        writable(self.0, p, end).ok_or(ACCESS_FAULT)?[off as usize..].copy_from_slice(src);
        Ok(())
    }
}
pub(super) fn units(vm: &mut Vm, v: Value, wide: bool) -> Option<Vec<u16>> {
    if null(v) {
        return Some(Vec::new());
    }
    let guest_bytes;
    let bytes = if vm.str_bytes(v).is_some() {
        vm.str_bytes(v)?
    } else {
        let width = if wide { 2 } else { 1 };
        let max = if wide { 32767 } else { 65534 };
        let n = length_bounded(vm, v, wide, max).ok()? as usize;
        guest_bytes = read_bytes(vm, v, n * width).ok()?;
        &guest_bytes
    };
    if wide {
        let mut words = Vec::new();
        for p in bytes.chunks(2) {
            let w = u16::from_le_bytes([p[0], p.get(1).copied().unwrap_or(0)]);
            if w == 0 {
                break;
            }
            if words.len() == 32767 {
                return None;
            }
            words.push(w)
        }
        Some(words)
    } else {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        if end > 65534 {
            return None;
        }
        Some(crysirror_win32::nls::cp932::decode(&bytes[..end]))
    }
}

fn crt<T>(r: Result<T, u32>) -> Result<T> {
    r.map_err(|s| anyhow::anyhow!("Win32 CRT guest memory fault {s:#010x}"))
}

pub(super) fn copy_counted(vm: &mut Vm, ptr: Value, bytes: &mut [u8]) -> Result<(), u32> {
    if bytes.is_empty() { return Ok(()); }
    if let Some(src) = vm.str_bytes(ptr) {
        bytes.copy_from_slice(src.get(..bytes.len()).ok_or(998u32)?);
        return Ok(());
    }
    Arguments(vm).read(ptr, 0, bytes).map_err(|_| 998)
}

pub(super) fn read_fixed<const N: usize>(vm: &mut Vm, ptr: Value) -> Option<[u8; N]> {
    if let Some(bytes) = vm.str_bytes(ptr) {
        return bytes.get(..N)?.try_into().ok();
    }
    let mut out = [0; N];
    Arguments(vm).read(ptr, 0, &mut out).ok()?;
    Some(out)
}
/// Copy explicitly counted bytes. Ruby storage must have the requested
/// physical length; an implicit string terminator is only used by ASCIIZ APIs.
pub(super) fn read_bytes(vm: &mut Vm, p: Value, n: usize) -> Result<Vec<u8>, u32> {
    if n == 0 {
        return Ok(Vec::new());
    }
    let mut bytes = Vec::new();
    if let Some(src) = vm.str_bytes(p) {
        let chunk = src.get(..n).ok_or(87u32)?;
        bytes.try_reserve_exact(n).map_err(|_| 8u32)?;
        bytes.extend_from_slice(chunk);
    } else {
        let mut b = Arguments(vm);
        b.check(p, n.try_into().map_err(|_| 87u32)?, false)
            .map_err(|_| 87u32)?;
        bytes.try_reserve_exact(n).map_err(|_| 8u32)?;
        bytes.resize(n, 0);
        b.read(p, 0, &mut bytes).map_err(|_| 87u32)?;
    }
    Ok(bytes)
}
pub(super) fn nul_after(vm: &mut Vm, p: Value, n: usize, width: usize) -> bool {
    if let Some(src) = vm.str_bytes(p) {
        return (width == 1 && n == src.len())
            || src
                .get(n..n + width)
                .is_some_and(|s| s.iter().all(|&b| b == 0));
    }
    let mut unit = [0; 2];
    Arguments(vm).read(p, n as u32, &mut unit[..width]).is_ok() && unit == [0; 2]
}
pub(super) fn store(vm: &mut Vm, ptr: Value, bytes: &[u8]) -> bool {
    Arguments(vm).write(ptr, 0, bytes).is_ok()
}
pub(super) fn store_at(vm: &mut Vm, ptr: Value, offset: u32, bytes: &[u8]) -> Result<(), u32> {
    Arguments(vm).write(ptr, offset, bytes).map_err(|_| 998)
}
pub(super) fn can_write(vm: &mut Vm, ptr: Value, len: u32) -> bool {
    Arguments(vm).check(ptr, len, true).is_ok()
}

/// Read through the first terminator only. A UTF-16 unit can straddle pages
/// when callers pass an odd address.
pub(super) fn length(vm: &mut Vm, p: Value, wide: bool) -> Result<u32> {
    length_bounded(vm, p, wide, u32::MAX)
}
pub(super) fn length_bounded(vm: &mut Vm, p: Value, wide: bool, max_units: u32) -> Result<u32> {
    if let Some(s) = vm.str_bytes(p) {
        let n = if wide {
            s.chunks(2)
                .take_while(|w| w.iter().any(|&b| b != 0))
                .count()
        } else {
            s.iter().position(|&b| b == 0).unwrap_or(s.len())
        };
        let n = u32::try_from(n)?;
        ensure!(n <= max_units, "Win32 string exceeds limit");
        return Ok(n);
    }
    let start = number(p)?;
    let mut cursor = start;
    let mut low = 0;
    let mut data = [0; PAGE_SIZE as usize];
    loop {
        let consumed = u64::from(cursor - start);
        let remaining = (u64::from(max_units) + 1) * if wide { 2 } else { 1 } - consumed;
        ensure!(remaining != 0, "Win32 string exceeds limit");
        let n = u64::from(PAGE_SIZE - cursor % PAGE_SIZE).min(remaining) as u32;
        let buf = &mut data[..n as usize];
        crt(guest(vm)?.read(cursor, buf))?;
        if wide {
            for (i, &byte) in buf.iter().enumerate() {
                let offset = cursor - start + i as u32;
                if offset % 2 == 0 {
                    low = byte;
                } else if low == 0 && byte == 0 {
                    return Ok(offset / 2);
                }
            }
        } else if let Some(i) = buf.iter().position(|&b| b == 0) {
            return Ok(cursor - start + i as u32);
        }
        cursor = cursor
            .checked_add(n)
            .context("Win32 guest string address overflow")?;
    }
}

pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value> {
    let (returns, args) = args.split_first().context("Win32 memory result type")?;
    let discard = vm
        .str_bytes(*returns)
        .is_some_and(|s| s.is_empty() || s.eq_ignore_ascii_case(b"v"));
    let result = match (name, args) {
        ("PathRemoveFileSpecA", [path]) => {
            if null(*path) {
                return Ok(Value::Int(0));
            }
            let cp = CodePage::get(ANSI).expect("guest ANSI page");
            let mut b = Arguments(vm);
            match strings::file_spec_offset(&mut b, *path, &cp) {
                Ok(Some(at)) => b.write(*path, at, &[0]).map(|()| 1),
                Ok(None) => Ok(0),
                Err(e) => Err(e),
            }
        }
        ("lstrcpyA" | "lstrcatA" | "lstrcpyW", [dst, src]) | ("lstrcpynA", [dst, src, _]) => {
            let string_result = vm
                .str_bytes(*returns)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"p"));
            ensure!(
                discard || string_result || addr(*dst).is_some(),
                "integer pointer result requires guest-address destination"
            );
            let copied = match name {
                "lstrcpynA" => {
                    strings::copy_bounded(&mut Arguments(vm), *dst, *src, number(args[2])?)
                }
                "lstrcpyW" => strings::copy_wide(&mut Arguments(vm), *dst, *src),
                _ => {
                    let source = length(vm, *src, false);
                    let prefix = if name == "lstrcatA" {
                        length(vm, *dst, false)
                    } else {
                        Ok(0)
                    };
                    match (source, prefix) {
                        (Ok(n), Ok(start)) => {
                            let backwards = matches!((addr(*dst),addr(*src)), (Some(d),Some(s)) if d>s && d-s<=n);
                            strings::copy_ansi(&mut Arguments(vm), *dst, start, *src, n, backwards)
                        }
                        _ => Err(87),
                    }
                }
            };
            if copied.is_err() {
                fail(vm, 87)?;
                return Ok(if string_result {
                    Value::Nil
                } else {
                    Value::Int(0)
                });
            }
            if string_result {
                if null(*dst) {
                    return Ok(Value::Nil);
                }
                let n = usize::try_from(length(vm, *dst, false)?)?;
                let bytes = crt(read_bytes(vm, *dst, n))?;
                return Ok(Value::Obj(vm.heap.alloc(
                    vm.core.string,
                    crysirror_ruby::object::ObjKind::String(bytes),
                )));
            }
            Ok(if discard { 0 } else { number(*dst)? })
        }
        ("IsBadReadPtr" | "IsBadWritePtr", [ptr, len]) => Ok(u32::from(
            Arguments(vm)
                .check(*ptr, number(*len)?, name == "IsBadWritePtr")
                .is_err(),
        )),
        ("IsBadCodePtr", [ptr]) => Ok(u32::from(Arguments(vm).check(*ptr, 1, false).is_err())),
        ("VirtualAlloc", [ptr, size, how, prot]) => {
            guest(vm)?.alloc(number(*ptr)?, number(*size)?, number(*how)?, number(*prot)?)
        }
        ("VirtualLock", [ptr, size]) => guest(vm)?.lock(number(*ptr)?, number(*size)?).map(|()| 1),
        ("VirtualUnlock", [ptr, size]) => guest(vm)?.unlock(number(*ptr)?, number(*size)?).map(|()| 1),
        ("VirtualFree", [ptr, size, how]) => guest(vm)?
            .free(number(*ptr)?, number(*size)?, number(*how)?)
            .map(|()| 1),
        ("VirtualProtect", [ptr, size, new, out]) => {
            let mut b = Arguments(vm);
            if let Err(e) = b.check(*out, 4, true) {
                return fail(b.0, e);
            }
            match guest(b.0)?.protect(number(*ptr)?, number(*size)?, number(*new)?) {
                Ok(old) => b.write(*out, 0, &old.to_le_bytes()).map(|()| 1),
                Err(e) => Err(e),
            }
        }
        ("VirtualQuery", [ptr, out, size]) => {
            if number(*size)? < 28 {
                return fail(vm, 24);
            }
            match guest(vm)?.query(number(*ptr)?) {
                Ok(words) => Arguments(vm)
                    .write(*out, 0, words.map(u32::to_le_bytes).as_flattened())
                    .map(|()| 28),
                Err(e) => Err(e),
            }
        }
        ("memcmp", [a, b, len]) => {
            return Ok(Value::Int(
                crt(crt_memory::compare(
                    &mut Arguments(vm),
                    *a,
                    *b,
                    number(*len)?,
                ))?
                .into(),
            ));
        }
        ("strlen", [p]) => Ok(length(vm, *p, false)?),
        // KERNEL32/NTDLL byte operations (VOID results; RtlMoveMemory overlaps).
        ("RtlMoveMemory", [dst, src, len]) => {
            crt(crt_memory::move_bytes(&mut Arguments(vm), *dst, *src, number(*len)?))?;
            Ok(0)
        }
        ("RtlZeroMemory", [dst, len]) => {
            crt(crt_memory::fill(&mut Arguments(vm), *dst, 0, number(*len)?))?;
            Ok(0)
        }
        ("RtlFillMemory", [dst, len, fill]) => {
            crt(crt_memory::fill(&mut Arguments(vm), *dst, number(*fill)? as u8, number(*len)?))?;
            Ok(0)
        }
        ("RtlCompareMemory", [a, b, len]) => {
            return Ok(Value::Int(crt(crt_memory::matching(&mut Arguments(vm), *a, *b, number(*len)?))?.into()));
        }
        ("memcpy" | "memset", [dst, arg, len]) => {
            // Returning an integer address is meaningful only for a guest allocation.
            // Ruby-owned output buffers can use the discard-return spelling.
            ensure!(
                discard || addr(*dst).is_some(),
                "integer pointer result requires guest-address destination"
            );
            if name == "memcpy" {
                crt(crt_memory::copy(
                    &mut Arguments(vm),
                    *dst,
                    *arg,
                    number(*len)?,
                ))?;
            } else {
                crt(crt_memory::fill(
                    &mut Arguments(vm),
                    *dst,
                    number(*arg)? as u8,
                    number(*len)?,
                ))?;
            }
            Ok(if discard { 0 } else { number(*dst)? })
        }
        _ => bail!("invalid Win32 memory function or argument count: {name}"),
    };
    match result {
        Ok(n) => Ok(Value::Int(n.into())),
        Err(e) => fail(vm, e),
    }
}
