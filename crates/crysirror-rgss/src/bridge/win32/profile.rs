// SPDX-License-Identifier: MPL-2.0
use super::{dword, memory, null, state};
use anyhow::{Context, Result, bail};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::profile;

fn input(vm: &mut Vm, value: Value, wide: bool) -> Result<Option<Vec<u16>>, u32> {
    if null(value) {
        Ok(None)
    } else {
        memory::units(vm, value, wide).map(Some).ok_or(998)
    }
}
pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value> {
    let (ret, args) = args.split_first().context("profile return type")?;
    let signed = vm
        .str_bytes(*ret)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"i"));
    let wide = name.ends_with('W');
    let (args, file) = if name.contains("Private") {
        let (last, rest) = args.split_last().context("profile filename")?;
        (rest, *last)
    } else {
        (args, Value::Nil)
    };
    let run = |vm: &mut Vm| -> Result<u32, u32> {
        let raw = input(vm, file, wide)?;
        let path = raw
            .as_deref()
            .map(String::from_utf16)
            .transpose()
            .map_err(|_| 123u32)?;
        let path = match path {
            Some(p) if p.eq_ignore_ascii_case("game.ini") => format!("C:/{p}"),
            other => profile::filename(other.as_deref())?,
        };
        let [section, key, rest @ ..] = args else {
            return Err(87);
        };
        let sec = input(vm, *section, wide)?;
        let key = input(vm, *key, wide)?;
        let section = sec.as_deref();
        let key = key.as_deref();
        match (name, rest) {
            ("WritePrivateProfileStringA" | "WriteProfileStringW", [val]) => {
                let val = input(vm, *val, wide)?;
                let b = state(vm).map_err(|_| 87u32)?;
                profile::write(
                    &mut b.win32_files,
                    &mut b.registry,
                    b.assets.storage.as_ref(),
                    &path,
                    section,
                    key,
                    val.as_deref(),
                )
                .map(u32::from)
            }
            ("GetPrivateProfileIntA" | "GetPrivateProfileIntW" | "GetProfileIntW", [default]) => {
                let default = dword(*default).ok_or(87u32)?;
                let b = state(vm).map_err(|_| 87u32)?;
                let (value, last) = profile::get(
                    &b.win32_files,
                    &mut b.registry,
                    b.assets.storage.as_ref(),
                    &path,
                    section,
                    key,
                    &[],
                )?;
                if let Some(error) = last {
                    b.wininet.set_last_error(error);
                }
                Ok(value.integer(default))
            }
            (
                "GetPrivateProfileStringA" | "GetPrivateProfileStringW" | "GetProfileStringW",
                [default, out, size],
            ) => {
                let size = dword(*size).ok_or(87u32)?;
                if size == 0 || null(*out) {
                    return Ok(0);
                }
                let default = input(vm, *default, wide)?.unwrap_or_default();
                let b = state(vm).map_err(|_| 87u32)?;
                let (value, last) = profile::get(
                    &b.win32_files,
                    &mut b.registry,
                    b.assets.storage.as_ref(),
                    &path,
                    section,
                    key,
                    &default,
                )?;
                if let Some(error) = last {
                    b.wininet.set_last_error(error);
                }
                let (count, bytes) = value.buffer(wide, size);
                if !memory::store(vm, *out, &bytes) {
                    return Err(998);
                }
                Ok(count)
            }
            _ => Err(87),
        }
    };
    if !name.ends_with(['W', 'A']) {
        bail!("invalid profile import");
    }
    let result = run(vm);
    let n = state(vm)?.wininet.result(result);
    Ok(Value::Int(if signed {
        i64::from(n as i32)
    } else {
        n.into()
    }))
}
