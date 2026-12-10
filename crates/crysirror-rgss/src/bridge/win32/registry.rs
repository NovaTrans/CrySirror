// SPDX-License-Identifier: MPL-2.0
//! Registry functions return LSTATUS directly, preserving thread last error.
use super::{dword, memory, null, state};
use anyhow::Result;
use crysirror_ruby::{Value, Vm};
use crysirror_win32::registry::{self as reg, INVALID_PARAMETER, MAX_DATA, MORE_DATA, UNSUPPORTED};

fn ansi_data(data: &[u8]) -> Vec<u8> {
    let words: Vec<_> = data
        .chunks(2)
        .map(|p| u16::from_le_bytes([p[0], p.get(1).copied().unwrap_or(0)]))
        .collect();
    crysirror_win32::nls::cp932::encode(&words)
}
fn unterminated(data: &[u8], width: usize) -> bool {
    data.len() >= width
        && data.len() % width == 0
        && data[data.len() - width..].iter().any(|&b| b != 0)
}

fn out_ok(vm: &mut Vm, v: Value) -> bool {
    memory::can_write(vm, v, 4)
}
fn word_out(vm: &mut Vm, v: Value, n: u32) -> Result<(), u32> {
    if null(v) || memory::store(vm, v, &n.to_le_bytes()) {
        Ok(())
    } else {
        Err(INVALID_PARAMETER)
    }
}

pub(super) fn invoke(vm: &mut Vm, name: &str, a: &[Value]) -> Result<Value> {
    let status = call(vm, name, a).err().unwrap_or(0);
    Ok(Value::Int(status.into()))
}
fn call(vm: &mut Vm, name: &str, a: &[Value]) -> std::result::Result<(), u32> {
    let wide = name.ends_with('W');
    let number = |v: Value| dword(v).ok_or(INVALID_PARAMETER);
    let Some((parent, rest)) = a.split_first() else {
        return Err(INVALID_PARAMETER);
    };
    let h = number(*parent)?;
    // All mutations and reads use the worker's own capability root.
    match (name, rest) {
        ("RegCloseKey", []) => state(vm)
            .map_err(|_| reg::INVALID_HANDLE)?
            .registry
            .close(h),
        ("RegCreateKeyA" | "RegOpenKeyA", [sub, out]) => {
            if !out_ok(vm, *out) {
                return Err(INVALID_PARAMETER);
            }
            let sub = memory::units(vm, *sub, false).ok_or(INVALID_PARAMETER)?;
            let create = (name == "RegCreateKeyA").then_some((false, &[][..]));
            let b = state(vm).map_err(|_| reg::INVALID_HANDLE)?;
            let (id, _) =
                b.registry
                    .open(b.assets.storage.as_ref(), h, &sub, 0x02000000, create)?;
            word_out(vm, *out, id)?;
            Ok(())
        }
        ("RegOpenKeyExA", [sub, options, rights, out]) => {
            if !out_ok(vm, *out) || !matches!(number(*options)?, 0 | 8) {
                return Err(INVALID_PARAMETER);
            }
            let sub = memory::units(vm, *sub, false).ok_or(INVALID_PARAMETER)?;
            let b = state(vm).map_err(|_| reg::INVALID_HANDLE)?;
            let (id, _) =
                b.registry
                    .open(b.assets.storage.as_ref(), h, &sub, number(*rights)?, None)?;
            word_out(vm, *out, id)?;
            Ok(())
        }
        (
            "RegCreateKeyExA" | "RegCreateKeyExW",
            [
                sub,
                reserved,
                class,
                options,
                rights,
                security,
                out,
                disposition,
            ],
        ) => {
            if number(*reserved)? != 0
                || !out_ok(vm, *out)
                || (!null(*disposition) && !out_ok(vm, *disposition))
            {
                return Err(INVALID_PARAMETER);
            }
            let opt = number(*options)?;
            if !null(*security) {
                let sa = memory::read_fixed::<12>(vm, *security).ok_or(INVALID_PARAMETER)?;
                if u32::from_le_bytes(sa[0..4].try_into().unwrap()) != 12 {
                    return Err(INVALID_PARAMETER);
                }
                // This single-process guest has no child process inheriting HKEYs.
                if sa[4..8] != [0; 4] || sa[8..12] != [0; 4] {
                    return Err(UNSUPPORTED);
                }
            }
            if opt > 1 {
                return Err(UNSUPPORTED);
            }
            let sub = memory::units(vm, *sub, wide).ok_or(INVALID_PARAMETER)?;
            let class = memory::units(vm, *class, wide).ok_or(INVALID_PARAMETER)?;
            let b = state(vm).map_err(|_| reg::INVALID_HANDLE)?;
            let (id, action) = b.registry.open(
                b.assets.storage.as_ref(),
                h,
                &sub,
                number(*rights)?,
                Some((opt == 1, &class)),
            )?;
            word_out(vm, *out, id)?;
            word_out(vm, *disposition, action)?;
            Ok(())
        }
        ("RegSetValueExA" | "RegSetValueExW", [key, reserved, ty, ptr, size]) => {
            if number(*reserved)? != 0 {
                return Err(INVALID_PARAMETER);
            }
            let key = memory::units(vm, *key, wide).ok_or(INVALID_PARAMETER)?;
            let len = number(*size)? as usize;
            if len > MAX_DATA {
                return Err(reg::NO_MEMORY);
            }
            let input = memory::read_bytes(vm, *ptr, len)?;
            let ty = number(*ty)?;
            let width = if wide { 2 } else { 1 };
            let append_nul = matches!(ty, 1 | 2 | 7)
                && unterminated(&input, width)
                && memory::nul_after(vm, *ptr, len, width);
            let mut data = if !wide && matches!(ty, 1 | 2 | 7) {
                crysirror_win32::nls::cp932::decode(&input)
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect()
            } else {
                input
            };
            if append_nul {
                data.extend_from_slice(&[0, 0]);
            }
            let b = state(vm).map_err(|_| reg::INVALID_HANDLE)?;
            b.registry
                .set(b.assets.storage.as_ref(), h, &key, reg::Value { ty, data })
        }
        ("RegQueryValueExA" | "RegQueryValueExW", [key, reserved, ty, ptr, size]) => {
            if !null(*reserved)
                || (!null(*ty) && !out_ok(vm, *ty))
                || (!null(*size) && !out_ok(vm, *size))
                || (!null(*ptr) && null(*size))
            {
                return Err(INVALID_PARAMETER);
            }
            let key = memory::units(vm, *key, wide).ok_or(INVALID_PARAMETER)?;
            let cap = if null(*size) {
                0
            } else {
                u32::from_le_bytes(memory::read_fixed(vm, *size).ok_or(INVALID_PARAMETER)?) as usize
            };
            let b = state(vm).map_err(|_| reg::INVALID_HANDLE)?;
            let v = b.registry.query(b.assets.storage.as_ref(), h, &key)?;
            let mut bytes = if !wide && matches!(v.ty, 1 | 2 | 7) {
                ansi_data(&v.data)
            } else {
                v.data
            };
            let width = if wide { 2 } else { 1 };
            let append_nul = matches!(v.ty, 1 | 2 | 7)
                && unterminated(&bytes, width)
                && cap >= bytes.len() + width;
            let written = bytes.len() + if append_nul { width } else { 0 };
            if !null(*ptr) && cap >= bytes.len() && !memory::can_write(vm, *ptr, written as u32) {
                return Err(INVALID_PARAMETER);
            }
            word_out(vm, *ty, v.ty)?;
            word_out(vm, *size, bytes.len() as u32)?;
            if !null(*ptr) {
                if cap < bytes.len() {
                    return Err(MORE_DATA);
                }
                bytes.resize(written, 0);
                if !memory::store(vm, *ptr, &bytes) {
                    return Err(INVALID_PARAMETER);
                }
            }
            Ok(())
        }
        _ => Err(INVALID_PARAMETER),
    }
}
