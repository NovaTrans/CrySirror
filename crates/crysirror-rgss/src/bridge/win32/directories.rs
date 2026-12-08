// SPDX-License-Identifier: MPL-2.0
use super::{dword, memory, null, state};
use anyhow::{Context, Result};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::{files::FullPath, nls::cp932};

fn write_path(
    vm: &mut Vm,
    path: FullPath,
    wide: bool,
    capacity: u32,
    out: Value,
    part: Value,
) -> Result<u32, u32> {
    let mut bytes = if wide {
        path.words.iter().flat_map(|w| w.to_le_bytes()).collect()
    } else {
        cp932::encode(&path.words)
    };
    let width = if wide { 2 } else { 1 };
    let used = (bytes.len() / width) as u32;
    if capacity <= used {
        if wide && !null(part) && !memory::store(vm, part, &0u32.to_le_bytes()) {
            return Err(998);
        }
        return Ok(used + 1);
    }
    bytes.resize(bytes.len() + width, 0);
    let address = if !null(part) {
        if !memory::can_write(vm, part, 4) {
            return Err(998);
        }
        if let Some(offset) = path.file_part {
            let offset = if wide {
                offset * 2
            } else {
                cp932::encode(&path.words[..offset]).len()
            };
            Some(
                dword(out)
                    .ok_or(50u32)?
                    .checked_add(offset as u32)
                    .ok_or(998u32)?,
            )
        } else {
            Some(0)
        }
    } else {
        None
    };
    if !memory::store(vm, out, &bytes) {
        return Err(998);
    }
    if let Some(address) = address {
        if !memory::store(vm, part, &address.to_le_bytes()) {
            return Err(998);
        }
    }
    Ok(used)
}

pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value> {
    let (ret, args) = args.split_first().context("directory result form")?;
    let signed = vm
        .str_bytes(*ret)
        .is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    let wide = name.ends_with('W');
    let run = |vm: &mut Vm| -> Result<u32, u32> {
        let read_name = |vm: &mut Vm, arg| {
            let units = memory::units(vm, arg, wide).ok_or(998u32)?;
            String::from_utf16(&units).map_err(|_| 123u32)
        };
        match (name, args) {
            ("GetFileAttributesA" | "GetFileAttributesW", [path]) => {
                let path = read_name(vm, *path)?;
                let b = state(vm).map_err(|_| 87u32)?;
                b.win32_files
                    .file_attributes(b.assets.storage.as_ref(), &path)
            }
            ("FindClose", [handle]) => {
                state(vm)
                    .map_err(|_| 87u32)?
                    .win32_files
                    .find_close(dword(*handle).ok_or(6u32)?)?;
                Ok(1)
            }
            (
                "FindFirstFileA" | "FindFirstFileW" | "FindNextFileA" | "FindNextFileW",
                [arg, out],
            ) => {
                if !memory::can_write(
                    vm,
                    *out,
                    crysirror_win32::files::find::record_size(wide) as u32,
                ) {
                    return Err(998);
                }
                let (value, record) = if name.starts_with("FindFirst") {
                    let pattern = read_name(vm, *arg)?;
                    let b = state(vm).map_err(|_| 87u32)?;
                    b.win32_files
                        .find_first(b.assets.storage.as_ref(), &pattern, wide)?
                } else {
                    let b = state(vm).map_err(|_| 87u32)?;
                    (
                        1,
                        b.win32_files.find_next(
                            b.assets.storage.as_ref(),
                            dword(*arg).ok_or(6u32)?,
                            wide,
                        )?,
                    )
                };
                if !memory::store(vm, *out, &record) {
                    return Err(998);
                }
                Ok(value)
            }
            ("GetLogicalDrives", []) => Ok(1 << 2),
            ("GetDriveTypeA" | "GetDriveTypeW", [path]) => {
                let path = if null(*path) {
                    None
                } else {
                    Some(read_name(vm, *path)?)
                };
                let b = state(vm).map_err(|_| 87u32)?;
                Ok(b.win32_files
                    .drive_type(b.assets.storage.as_ref(), path.as_deref()))
            }
            (
                "SetCurrentDirectoryA"
                | "SetCurrentDirectoryW"
                | "RemoveDirectoryA"
                | "RemoveDirectoryW",
                [path],
            ) => {
                let path = read_name(vm, *path)?;
                let b = state(vm).map_err(|_| 87u32)?;
                if name.starts_with("Set") {
                    b.win32_files
                        .change_directory(b.assets.storage.as_ref(), &path)?;
                } else {
                    b.win32_files
                        .remove_directory(b.assets.storage.as_ref(), &path)?;
                }
                Ok(1)
            }
            ("CreateDirectoryA" | "CreateDirectoryW", [path, security]) => {
                if !null(*security) {
                    return Err(50);
                }
                let path = read_name(vm, *path)?;
                let b = state(vm).map_err(|_| 87u32)?;
                b.win32_files
                    .create_directory(b.assets.storage.as_ref(), &path)?;
                Ok(1)
            }
            ("GetFullPathNameA" | "GetFullPathNameW", [path, size, out, part]) => {
                let units = memory::units(vm, *path, wide).ok_or(998u32)?;
                let path = state(vm)
                    .map_err(|_| 87u32)?
                    .win32_files
                    .full_path(&units)?;
                write_path(vm, path, wide, dword(*size).ok_or(87u32)?, *out, *part)
            }
            (
                "GetCurrentDirectoryA"
                | "GetCurrentDirectoryW"
                | "GetWindowsDirectoryA"
                | "GetSystemDirectoryA",
                [first, second],
            ) => {
                let (dir, size, out) = match name {
                    "GetWindowsDirectoryA" => ("C:\\Windows".to_owned(), second, first),
                    "GetSystemDirectoryA" => ("C:\\Windows\\System32".to_owned(), second, first),
                    _ => (
                        state(vm)
                            .map_err(|_| 87u32)?
                            .win32_files
                            .current_directory(),
                        first,
                        second,
                    ),
                };
                write_path(
                    vm,
                    FullPath {
                        words: dir.encode_utf16().collect(),
                        file_part: None,
                    },
                    wide,
                    dword(*size).ok_or(87u32)?,
                    *out,
                    Value::Nil,
                )
            }
            _ => Err(87),
        }
    };
    let result = run(vm);
    let n = match result {
        Err(code) if name.starts_with("FindFirst") || name.starts_with("GetFileAttributes") => {
            state(vm)?.wininet.set_last_error(code);
            u32::MAX
        }
        other => state(vm)?.wininet.result(other),
    };
    Ok(Value::Int(if signed {
        i64::from(n as i32)
    } else {
        i64::from(n)
    }))
}
