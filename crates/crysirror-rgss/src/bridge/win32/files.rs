// SPDX-License-Identifier: MPL-2.0
use super::{dword, memory, null, state};
use anyhow::{Context, Result, bail};
use crysirror_ruby::{Value, Vm};

fn disk_transfer(
    vm: &mut Vm,
    writing: bool,
    h: u32,
    buffer: Value,
    count: u32,
    offset: Option<u64>,
) -> Result<Result<u32, u32>> {
    let b = state(vm)?;
    let storage = b.assets.storage.clone();
    let mut files = std::mem::take(&mut b.win32_files);
    let result = if writing {
        files.write_positioned(storage.as_ref(), h, offset, count, |bytes| {
            memory::copy_counted(vm, buffer, bytes)
        })
    } else {
        files.read_positioned(h, offset, count, |length, i, data| {
            if i == 0 && !memory::can_write(vm, buffer, length as u32) {
                return Err(998);
            }
            memory::store_at(vm, buffer, i, data)
        })
    };
    state(vm)?.win32_files = files;
    Ok(result)
}

fn complete(vm: &mut Vm, result: Result<u32, u32>, iosb_ptr: Value, event: u32) -> Result<()> {
    if !null(iosb_ptr) && (result.is_ok() || result == Err(38)) {
        let status: u32 = if result.is_ok() { 0 } else { 0xc0000011 };
        let mut iosb = [0; 8];
        iosb[..4].copy_from_slice(&status.to_le_bytes());
        iosb[4..].copy_from_slice(&result.unwrap_or(0).to_le_bytes());
        memory::store(vm, iosb_ptr, &iosb);
        if event != 0 {
            state(vm)?
                .win32_events
                .set(event)
                .expect("validated completion event");
        }
    }
    Ok(())
}

fn nt_read(vm: &mut Vm, args: &[Value]) -> Result<u32> {
    let [h, event, apc, _context, iosb, buf, count, offset, key] = args else {
        bail!("NtReadFile argument count");
    };
    if !null(*apc) || !null(*key) {
        return Ok(0xc00000bb);
    }
    if !memory::can_write(vm, *iosb, 8) {
        return Ok(0xc0000005);
    }
    let event = if null(*event) {
        0
    } else {
        dword(*event).context("invalid NT event handle")? & !1
    };
    if event != 0 && !state(vm)?.win32_events.handles(event) {
        return Ok(0xc0000008);
    }
    let offset = if null(*offset) {
        None
    } else if let Some(bytes) = memory::read_fixed(vm, *offset) {
        Some(u64::from_le_bytes(bytes))
    } else {
        return Ok(0xc0000005);
    };
    let count = dword(*count).context("invalid NT byte count")?;
    let result = match disk_transfer(vm, false, dword(*h).unwrap_or(0), *buf, count, offset)? {
        Ok(0) if count != 0 => Err(38),
        other => other,
    };
    complete(vm, result, *iosb, event)?;
    Ok(match result {
        Ok(_) => 0,
        Err(5) => 0xc0000022,
        Err(6) => 0xc0000008,
        Err(38) => 0xc0000011,
        Err(87) => 0xc000000d,
        Err(998) => 0xc0000005,
        Err(8) => 0xc0000017,
        Err(_) => 0xc0000185,
    })
}

fn transfer(
    vm: &mut Vm,
    writing: bool,
    h: u32,
    buffer: Value,
    count: u32,
    actual: Value,
    ov: Value,
) -> Result<Result<u32, u32>> {
    if !null(actual) && !memory::store(vm, actual, &0u32.to_le_bytes()) {
        return Ok(Err(998));
    }
    let mut event = 0;
    let offset = if null(ov) {
        if null(actual) {
            return Ok(Err(87));
        }
        None
    } else {
        let Some(record) = memory::read_fixed::<20>(vm, ov) else {
            return Ok(Err(998));
        };
        if !memory::can_write(vm, ov, 8) {
            return Ok(Err(998));
        }
        memory::store(vm, ov, &0x103u32.to_le_bytes());
        event = u32::from_le_bytes(record[16..20].try_into().unwrap()) & !1;
        if event != 0 && !state(vm)?.win32_events.handles(event) {
            return Ok(Err(6));
        }
        Some(u64::from_le_bytes(record[8..16].try_into().unwrap()))
    };
    let result = disk_transfer(vm, writing, h, buffer, count, offset)?;
    complete(vm, result, ov, event)?;
    if let Ok(n) = result
        && !null(actual)
    {
        memory::store(vm, actual, &n.to_le_bytes());
    }
    Ok(result.map(|_| 1))
}

/// ReadFile/WriteFile on an anonymous pipe end.
fn pipe_transfer(vm: &mut Vm, write: bool, h: u32, buf: Value, n: u32, actual: Value, ov: Value) -> Result<Result<u32, u32>> {
    if !null(ov) {
        return Ok(Err(87));
    }
    if !null(actual) && !memory::store(vm, actual, &0u32.to_le_bytes()) {
        return Ok(Err(998));
    }
    let done = if write {
        let bytes = match memory::read_bytes(vm, buf, n as usize) {
            Ok(b) => b,
            Err(e) => return Ok(Err(e)),
        };
        state(vm)?.kernel.pipes.write(h, &bytes)
    } else {
        if !memory::can_write(vm, buf, n) {
            return Ok(Err(998));
        }
        state(vm)?.kernel.pipes.read(h, n as usize).and_then(|bytes| {
            if !bytes.is_empty() && !memory::store(vm, buf, &bytes) {
                return Err(998);
            }
            Ok(bytes.len() as u32)
        })
    };
    match done {
        Ok(count) => {
            if !null(actual) {
                memory::store(vm, actual, &count.to_le_bytes());
            }
            Ok(Ok(1))
        }
        Err(crysirror_win32::files::pipes::DEADLOCK) => {
            bail!("pipe {} would wait forever on the only guest thread", if write { "write" } else { "read" })
        }
        Err(e) => Ok(Err(e)),
    }
}

pub(super) fn invoke(vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value> {
    let (ret, args) = args.split_first().context("file result form")?;
    let signed = vm
        .str_bytes(*ret)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"i"));
    if name == "NtReadFile" {
        let status = nt_read(vm, args)?;
        return Ok(Value::Int(if signed {
            i64::from(status as i32)
        } else {
            i64::from(status)
        }));
    }
    let word = |v| dword(v).context("expected Win32 file DWORD");
    let invalid = if matches!(
        name,
        "GetFileType"
            | "SetEndOfFile"
            | "ReadFile"
            | "WriteFile"
            | "FlushFileBuffers"
            | "CloseHandle"
    ) {
        0
    } else {
        u32::MAX
    };
    let result = match (name, args) {
        ("ReadFile" | "WriteFile", [h, buf, n, actual, ov]) if state(vm)?.kernel.pipes.handles(word(*h)?) => {
            pipe_transfer(vm, name == "WriteFile", word(*h)?, *buf, word(*n)?, *actual, *ov)?
        }
        ("ReadFile" | "WriteFile", [h, buf, n, actual, ov]) => transfer(
            vm,
            name == "WriteFile",
            word(*h)?,
            *buf,
            word(*n)?,
            *actual,
            *ov,
        )?,
        ("CloseHandle", [h]) => {
            let h = word(*h)?;
            super::close_handle(state(vm)?, h).map(|()| 1)
        }
        ("FlushFileBuffers", [h]) => {
            let b = state(vm)?;
            b.win32_files
                .flush(b.assets.storage.as_ref(), word(*h)?)
                .map(|()| 1)
        }
        (
            "CreateFileA" | "CreateFileW",
            [path, access, share, security, disposition, flags, template],
        ) => {
            let path = memory::units(vm, *path, name.ends_with('W'))
                .and_then(|p| String::from_utf16(&p).ok());
            if !null(*security) || !null(*template) {
                Err(50)
            } else if let Some(path) = path {
                let b = state(vm)?;
                b.win32_files
                    .create_file(
                        b.assets.storage.as_ref(),
                        &path,
                        word(*access)?,
                        word(*share)?,
                        word(*disposition)?,
                        word(*flags)?,
                    )
                    .map(|(h, last)| {
                        b.wininet.set_last_error(last.unwrap_or(0));
                        h
                    })
            } else {
                Err(87)
            }
        }
        ("_lopen", [name, mode]) => {
            let path = memory::units(vm, *name, false).and_then(|v| String::from_utf16(&v).ok());
            match path {
                Some(path) => {
                    let b = state(vm)?;
                    b.win32_files
                        .open_existing(b.assets.storage.as_ref(), &path, word(*mode)?)
                }
                None => Err(87),
            }
        }
        ("_lclose", [h]) => state(vm)?.win32_files.close(word(*h)?).map(|()| 0),
        ("_hread" | "_lread", [h, out, n]) => {
            let h = word(*h)?;
            let n = word(*n)?;
            match state(vm)?.win32_files.available(h, n) {
                Ok(len) if memory::can_write(vm, *out, len as u32) => {
                    // The transfer below is synchronous and does not invoke Ruby.
                    let mut files = std::mem::take(&mut state(vm)?.win32_files);
                    let result = files.read(h, n, |i, data| memory::store_at(vm, *out, i, data));
                    state(vm)?.win32_files = files;
                    result
                }
                Ok(_) => Err(998),
                Err(code) => Err(code),
            }
        }
        ("GetFileType", [h]) => state(vm)?.win32_files.disk_type(word(*h)?),
        ("SetEndOfFile", [h]) => {
            let b = state(vm)?;
            b.win32_files
                .set_end(b.assets.storage.as_ref(), word(*h)?)
                .map(|()| 1)
        }
        ("_llseek", [h, offset, origin]) => state(vm)?
            .win32_files
            .seek(word(*h)?, i64::from(word(*offset)? as i32), word(*origin)?)
            .map(|n| n as u32),
        ("SetFilePointer", [h, offset, high, origin]) => {
            let offset = word(*offset)?;
            if null(*high) {
                state(vm)?
                    .win32_files
                    .seek(word(*h)?, i64::from(offset as i32), word(*origin)?)
                    .map(|n| n as u32)
            } else if let Some(hi) = memory::read_fixed(vm, *high).map(i32::from_le_bytes)
                && memory::can_write(vm, *high, 4)
            {
                let distance = (i64::from(hi) << 32) | i64::from(offset);
                state(vm)?
                    .win32_files
                    .seek(word(*h)?, distance, word(*origin)?)
                    .map(|n| {
                        memory::store(vm, *high, &((n >> 32) as u32).to_le_bytes());
                        n as u32
                    })
            } else {
                Err(998)
            }
        }
        ("GetFileSize", [h, high]) => state(vm)?.win32_files.size(word(*h)?).and_then(|size| {
            if null(*high) || memory::store(vm, *high, &((size >> 32) as u32).to_le_bytes()) {
                Ok(size as u32)
            } else {
                Err(998)
            }
        }),
        _ => bail!("invalid file operation or argument count: {name}"),
    };
    let value = match result {
        Ok(n) => {
            if n == u32::MAX && matches!(name, "_llseek" | "SetFilePointer" | "GetFileSize") {
                state(vm)?.wininet.set_last_error(0);
            }
            n
        }
        Err(code) => {
            state(vm)?.wininet.set_last_error(code);
            invalid
        }
    };
    Ok(Value::Int(if signed {
        i64::from(value as i32)
    } else {
        i64::from(value)
    }))
}
