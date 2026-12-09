use super::*;

fn date_ticks(year: i32, month: i32, day: i32) -> Option<i64> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if day < 1 || day > months[(month - 1) as usize] {
        return None;
    }
    let y = i64::from(year - 1);
    let days = y * 365 + y / 4 - y / 100
        + y / 400
        + months[..(month - 1) as usize]
            .iter()
            .map(|x| i64::from(*x))
            .sum::<i64>()
        + i64::from(day - 1);
    Some(days * 864_000_000_000)
}
fn from_dos(vm: &mut Runtime, date: u16, time: u16) -> Value {
    let ticks = date_ticks(
        i32::from(date >> 9) + 1980,
        i32::from((date >> 5) & 15),
        i32::from(date & 31),
    );
    let h = (time >> 11) & 31;
    let m = (time >> 5) & 63;
    let sec = (time & 31) * 2;
    let ticks = if h < 24 && m < 60 && sec < 60 {
        ticks.map(|t| t + (i64::from(h) * 3600 + i64::from(m) * 60 + i64::from(sec)) * 10_000_000)
    } else {
        None
    };
    vm.time_value(
        "System.DateTimeOffset",
        ticks.unwrap_or(624_511_296_000_000_000),
        0,
        0,
    )
}
fn time_component(vm: &mut Runtime, value: &Value, name: &str) -> VmResult<i32> {
    vm.linq_interface(
        value.clone(),
        "System.DateTimeOffset",
        vec![],
        name,
        vec![],
        TypeSig::I4,
        &[],
    )?
    .ok_or_else(|| invalid("DateTimeOffset property returned void"))?
    .as_i32()
    .map_err(Into::into)
}
fn to_dos(vm: &mut Runtime, value: &Value) -> VmResult<(u16, u16)> {
    let y = time_component(vm, value, "get_Year")?;
    let m = time_component(vm, value, "get_Month")?;
    let d = time_component(vm, value, "get_Day")?;
    let h = time_component(vm, value, "get_Hour")?;
    let minute = time_component(vm, value, "get_Minute")?;
    let second = time_component(vm, value, "get_Second")?;
    if !(1980..=2107).contains(&y) {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            "value",
            "The ZIP timestamp must be between 1980 and 2107.",
        ));
    }
    Ok((
        ((y - 1980) as u16) << 9 | (m as u16) << 5 | d as u16,
        (h as u16) << 11 | (minute as u16) << 5 | second as u16 / 2,
    ))
}
fn now(vm: &mut Runtime) -> VmResult<Value> {
    if !crate::platform::HostPlatform::current().clock_backend {
        return Err(Error::Unsupported(
            "ZIP creation requires the selected host clock backend".into(),
        )
        .into());
    }
    let duration = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid("Host clock precedes Unix epoch"))?;
    let ticks = 621_355_968_000_000_000i64
        .checked_add(
            i64::try_from(duration.as_secs())
                .map_err(|_| invalid("Host clock overflow"))?
                .checked_mul(10_000_000)
                .ok_or_else(|| invalid("Host clock overflow"))?,
        )
        .and_then(|n| n.checked_add(i64::from(duration.subsec_nanos() / 100)))
        .ok_or_else(|| invalid("Host clock overflow"))?;
    Ok(vm.time_value("System.DateTimeOffset", ticks, 0, 0))
}
fn make_entry(vm: &mut Runtime, archive: &Value, row: &format::Record) -> VmResult<Value> {
    let name = decode(vm, archive, &row.name, row.flags & 0x800 != 0)?;
    let comment = decode(vm, archive, &row.comment, row.flags & 0x800 != 0)?;
    let raw_name = bytes(vm, &row.name)?;
    let time = from_dos(vm, row.date, row.time);
    let entry = object(
        vm,
        ENTRY,
        &[
            (E_ARCHIVE, archive.clone()),
            (E_NAME, name),
            (E_RAW_NAME, raw_name),
            (E_COMMENT, comment),
            (E_FLAGS, Value::I32(i32::from(row.flags))),
            (E_METHOD, Value::I32(i32::from(row.method))),
            (E_CRC, Value::I32(row.crc as i32)),
            (E_DATETIME, time),
            (E_ATTRIBUTES, Value::I32(row.attributes as i32)),
            (E_MADE_BY, Value::I32(i32::from(row.made_by))),
        ],
    )?;
    for (key, n) in [
        (E_SIZE, row.size),
        (E_COMPRESSED, row.compressed),
        (E_OFFSET, row.offset),
    ] {
        set_number(vm, &entry, key, n)?;
    }
    Ok(entry)
}
pub(super) fn record(vm: &mut Runtime, entry: &Value) -> VmResult<format::Record> {
    let mark = vm.transient_roots.len();
    let result = (|| {
        let a = get(vm, entry, E_ARCHIVE)?;
        let (date, time) = to_dos(vm, &get(vm, entry, E_DATETIME)?)?;
        let comment = encode(vm, &a, &get(vm, entry, E_COMMENT)?)?;
        Ok(format::Record {
            name: vm.io_bytes(&get(vm, entry, E_RAW_NAME)?)?,
            comment,
            flags: int(vm, entry, E_FLAGS)? as u16,
            method: int(vm, entry, E_METHOD)? as u16,
            crc: int(vm, entry, E_CRC)? as u32,
            compressed: number(vm, entry, E_COMPRESSED)?,
            size: number(vm, entry, E_SIZE)?,
            offset: number(vm, entry, E_OFFSET)?,
            time,
            date,
            attributes: int(vm, entry, E_ATTRIBUTES)? as u32,
            made_by: int(vm, entry, E_MADE_BY)? as u16,
        })
    })();
    vm.transient_roots.truncate(mark);
    result
}
pub(super) fn ensure_entries(vm: &mut Runtime, archive: &Value) -> VmResult<()> {
    archive_open(vm, archive)?;
    if int(vm, archive, LOADED)? != 0 {
        return Ok(());
    }
    let count = usize::try_from(number(vm, archive, COUNT)?)
        .map_err(|_| Error::ResourceLimit("ZIP entry count exceeds native address space".into()))?;
    crate::resource_limits::check_limit(
        "ZIP archive entries",
        vm.resource_limits().max_archive_entries,
        count,
    )?;
    vm.heap.check_array_allocation(count, 1, &Value::Null)?;
    let size = usize::try_from(number(vm, archive, DIR_SIZE)?).map_err(|_| {
        Error::ResourceLimit("ZIP central directory exceeds native address space".into())
    })?;
    let source = get(vm, archive, SOURCE)?;
    let raw = read_at(vm, &source, number(vm, archive, DIR_OFFSET)?, size)?;
    let rows = format::directory(&raw, count, number(vm, archive, FILE_SIZE)?)?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| Error::ResourceLimit("ZIP entry staging".into()))?;
    for row in rows {
        work(vm, 1)?;
        values.push(make_entry(vm, archive, &row)?);
    }
    // Publish the complete validated directory in one operation.
    let mut list_ty = vm.builtin_type("System.Collections.Generic.List`1");
    let item = vm.builtin_type(ENTRY);
    list_ty.generic_args = (vec![item.clone()]).into();
    let list = vm.list_new_values(&list_ty, values, count)?;
    root(vm, Value::Object(list));
    let view = vm.list_readonly_view(list, &item)?;
    root(vm, view.clone());
    set(vm, archive, ENTRIES, Value::Object(list))?;
    set(vm, archive, VIEW, view)?;
    set(vm, archive, LOADED, Value::I32(1))?;
    Ok(())
}
fn initialize(vm: &mut Runtime, args: &[Value]) -> VmResult<()> {
    let archive = &args[0];
    let stream = &args[1];
    if matches!(stream, Value::Null) {
        return Err(argument(
            vm,
            "System.ArgumentNullException",
            "stream",
            "stream",
        ));
    }
    let mode = if args.len() > 2 { args[2].as_i32()? } else { 0 };
    if !(0..=2).contains(&mode) {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            "mode",
            "mode",
        ));
    }
    let leave = args.len() > 3 && args[3].as_i32()? != 0;
    let encoding = if args.len() > 4 {
        args[4].clone()
    } else {
        Value::Null
    };
    if !matches!(encoding, Value::Null) {
        let cp = vm
            .linq_interface(
                encoding.clone(),
                ENCODING_NAME,
                vec![],
                "get_CodePage",
                vec![],
                TypeSig::I4,
                &[],
            )?
            .ok_or_else(|| invalid("Encoding.CodePage returned void"))?
            .as_i32()?;
        if matches!(cp, 1200 | 1201) {
            return Err(argument(
                vm,
                "System.ArgumentException",
                "EntryNameAndCommentEncoding",
                "The entry name encoding is not supported.",
            ));
        }
    }
    let readable = bool_property(vm, stream, "get_CanRead")?;
    let writable = bool_property(vm, stream, "get_CanWrite")?;
    let seekable = bool_property(vm, stream, "get_CanSeek")?;
    if mode == 0 && !readable
        || mode == 1 && !writable
        || mode == 2 && !(readable && writable && seekable)
    {
        return Err(managed(
            "System.ArgumentException",
            "Stream capabilities do not support the requested ZIP mode.",
        )
        .into());
    }
    for (key, value) in [
        (SOURCE, stream.clone()),
        (ORIGINAL, stream.clone()),
        (MODE, Value::I32(mode)),
        (LEAVE, Value::I32(leave as i32)),
        (ENCODING, encoding),
        (CLOSED, Value::I32(0)),
    ] {
        set(vm, archive, key, value)?;
    }
    let empty = string(vm, "")?;
    set(vm, archive, COMMENT, empty)?;
    if mode == 1 {
        let position = if seekable {
            property(vm, stream, "get_Position", TypeSig::I8)?.as_i64()?
        } else {
            0
        };
        if position < 0 {
            return Err(invalid("Stream returned a negative position").into());
        }
        set_number(vm, archive, POSITION, position as u64)?;
        let item = vm.builtin_type(ENTRY);
        let mut ty = vm.builtin_type("System.Collections.Generic.List`1");
        ty.generic_args = (vec![item.clone()]).into();
        let list = vm.list_new_values(&ty, Vec::new(), 0)?;
        root(vm, Value::Object(list));
        let view = vm.list_readonly_view(list, &item)?;
        root(vm, view.clone());
        set(vm, archive, ENTRIES, Value::Object(list))?;
        set(vm, archive, VIEW, view)?;
        set(vm, archive, LOADED, Value::I32(1))?;
        return Ok(());
    }
    let source = if seekable {
        stream.clone()
    } else {
        let source = memory_stream(vm)?;
        let buffer = bytes(vm, &vec![0; 8192])?;
        loop {
            let n = stream_read(vm, stream, &buffer, 0, 8192)?;
            if n == 0 {
                break;
            }
            work(vm, n)?;
            stream_write(vm, &source, &buffer, 0, n)?;
        }
        stream_seek(vm, &source, 0)?;
        set(vm, archive, SOURCE, source.clone())?;
        source
    };
    let length = property(vm, &source, "get_Length", TypeSig::I8)?.as_i64()?;
    if length < 0 {
        return Err(invalid("Stream returned negative length").into());
    }
    let length = length as u64;
    set_number(vm, archive, FILE_SIZE, length)?;
    if length == 0 && mode == 2 {
        set(vm, archive, DIR_OFFSET, Value::I64(0))?;
        set(vm, archive, DIR_SIZE, Value::I64(0))?;
        set(vm, archive, COUNT, Value::I64(0))?;
        return ensure_entries(vm, archive);
    }
    let amount = length.min(65_577) as usize;
    let tail = read_at(vm, &source, length - amount as u64, amount)?;
    let end = format::end_record(&tail)?;
    let eocd = length - amount as u64 + end as u64;
    if format::u16_at(&tail, end + 4)? != 0
        || format::u16_at(&tail, end + 6)? != 0
        || format::u16_at(&tail, end + 8)? != format::u16_at(&tail, end + 10)?
    {
        return Err(bad("Split ZIP archives are not supported.").into());
    }
    let mut count = u64::from(format::u16_at(&tail, end + 10)?);
    let mut size = u64::from(format::u32_at(&tail, end + 12)?);
    let mut offset = u64::from(format::u32_at(&tail, end + 16)?);
    if count == u16::MAX as u64 || size == u32::MAX as u64 || offset == u32::MAX as u64 {
        let loc = read_at(
            vm,
            &source,
            eocd.checked_sub(20)
                .ok_or_else(|| bad("ZIP64 locator is missing"))?,
            20,
        )?;
        if format::u32_at(&loc, 0)? != format::ZIP64_LOCATOR
            || format::u32_at(&loc, 4)? != 0
            || format::u32_at(&loc, 16)? != 1
        {
            return Err(bad("Invalid ZIP64 locator").into());
        }
        let at = format::u64_at(&loc, 8)?;
        let row = read_at(vm, &source, at, 56)?;
        if format::u32_at(&row, 0)? != format::ZIP64_END
            || format::u64_at(&row, 4)? < 44
            || at
                .checked_add(12)
                .and_then(|n| n.checked_add(format::u64_at(&row, 4).ok()?))
                .is_none_or(|n| n > eocd - 20)
            || format::u32_at(&row, 16)? != 0
            || format::u32_at(&row, 20)? != 0
            || format::u64_at(&row, 24)? != format::u64_at(&row, 32)?
        {
            return Err(bad("Invalid ZIP64 end record").into());
        }
        count = format::u64_at(&row, 32)?;
        size = format::u64_at(&row, 40)?;
        offset = format::u64_at(&row, 48)?;
    }
    if offset.checked_add(size).is_none_or(|n| n > eocd) {
        return Err(bad("Central directory is outside the archive.").into());
    }
    for (key, value) in [(COUNT, count), (DIR_SIZE, size), (DIR_OFFSET, offset)] {
        set_number(vm, archive, key, value)?;
    }
    let n = usize::from(format::u16_at(&tail, end + 20)?);
    let comment = decode(vm, archive, &tail[end + 22..end + 22 + n], false)?;
    set(vm, archive, COMMENT, comment)?;
    if mode == 2 {
        ensure_entries(vm, archive)?;
    }
    Ok(())
}
pub(super) fn append(vm: &mut Runtime, archive: &Value, data: &[u8]) -> VmResult<()> {
    let old = number(vm, archive, POSITION)?;
    let new = old
        .checked_add(data.len() as u64)
        .ok_or_else(|| bad("ZIP output length overflow"))?;
    work(vm, data.len())?;
    let source = get(vm, archive, SOURCE)?;
    if let Err(error) = stream_write_bytes(vm, &source, data) {
        set(vm, archive, FAILED, Value::I32(1))?;
        return Err(error);
    }
    set_number(vm, archive, POSITION, new)?;
    Ok(())
}
pub(super) fn finish_empty(vm: &mut Runtime, entry: &Value) -> VmResult<()> {
    let archive = get(vm, entry, E_ARCHIVE)?;
    let offset = number(vm, &archive, POSITION)?;
    set(vm, entry, E_METHOD, Value::I32(0))?;
    set(
        vm,
        entry,
        E_FLAGS,
        Value::I32(int(vm, entry, E_FLAGS)? & !8),
    )?;
    set_number(vm, entry, E_OFFSET, offset)?;
    let row = record(vm, entry)?;
    append(vm, &archive, &format::local_header(&row, false)?)?;
    set(vm, entry, E_FINISHED, Value::I32(1))?;
    set(vm, entry, E_OPENED, Value::I32(1))?;
    set(vm, &archive, ACTIVE, Value::Null)?;
    Ok(())
}
fn create_entry(vm: &mut Runtime, archive: &Value, args: &[Value]) -> VmResult<Value> {
    archive_open(vm, archive)?;
    let mode = int(vm, archive, MODE)?;
    if mode == 0 {
        return Err(not_supported("Cannot create entries in Read mode."));
    }
    if matches!(args[1], Value::Null) {
        return Err(argument(
            vm,
            "System.ArgumentNullException",
            "entryName",
            "entryName",
        ));
    }
    if vm.string_value(&args[1])?.is_empty() {
        return Err(argument(
            vm,
            "System.ArgumentException",
            "entryName",
            "Entry names cannot be empty.",
        ));
    }
    let level = if args.len() > 2 { args[2].as_i32()? } else { 0 };
    let raw = encode(vm, archive, &args[1])?;
    if raw.len() > u16::MAX as usize {
        return Err(argument(
            vm,
            "System.ArgumentException",
            "entryName",
            "Encoded entry name exceeds ZIP limits.",
        ));
    }
    ensure_entries(vm, archive)?;
    let count = list_values(vm, archive)?
        .len()
        .checked_add(1)
        .ok_or_else(|| Error::ResourceLimit("ZIP entry count overflow".into()))?;
    crate::resource_limits::check_limit(
        "ZIP archive entries",
        vm.resource_limits().max_archive_entries,
        count,
    )?;
    if mode == 1 {
        let active = get(vm, archive, ACTIVE)?;
        if !matches!(active, Value::Null) {
            if !matches!(get(vm, &active, E_STREAM)?, Value::Null) {
                return Err(managed(
                    "System.IO.IOException",
                    "Entries cannot be created while another entry is open.",
                )
                .into());
            }
            finish_empty(vm, &active)?;
        }
    }
    let time = now(vm)?;
    let (date, time_bits) = to_dos(vm, &time)?;
    let enc = get(vm, archive, ENCODING)?;
    let utf8 = matches!(enc, Value::Null)
        || vm
            .linq_interface(
                enc,
                ENCODING_NAME,
                vec![],
                "get_CodePage",
                vec![],
                TypeSig::I4,
                &[],
            )?
            .ok_or_else(|| invalid("Encoding.CodePage returned void"))?
            .as_i32()?
            == 65001;
    let directory = text(vm, &args[1])?.ends_with('/');
    let row = format::Record {
        name: raw,
        comment: Vec::new(),
        flags: if utf8 { 0x800 } else { 0 },
        method: if level == 2 { 0 } else { 8 },
        crc: 0,
        compressed: 0,
        size: 0,
        offset: 0,
        time: time_bits,
        date,
        attributes: if cfg!(unix) {
            if directory {
                0x41ed0000
            } else {
                0x81a40000
            }
        } else {
            0
        },
        made_by: if cfg!(unix) { 0x0314 } else { 20 },
    };
    let entry = make_entry(vm, archive, &row)?;
    set(vm, &entry, E_DATETIME, time)?;
    set(vm, &entry, E_LEVEL, Value::I32(level))?;
    set(vm, &entry, E_NEW, Value::I32(1))?;
    list_change(vm, archive, "Add", &entry)?;
    if mode == 1 {
        set(vm, archive, ACTIVE, entry.clone())?;
    }
    Ok(entry)
}
fn update_records(vm: &mut Runtime, archive: &Value) -> VmResult<Vec<(Value, Vec<u8>)>> {
    let entries = list_values(vm, archive)?;
    let mut prepared = Vec::new();
    prepared
        .try_reserve_exact(entries.len())
        .map_err(|_| Error::ResourceLimit("ZIP update staging".into()))?;
    let mut total = 0usize;
    for entry in entries {
        let mark = vm.transient_roots.len();
        let active = get(vm, &entry, E_STREAM)?;
        if !matches!(active, Value::Null) {
            streams::close(vm, &active)?;
        }
        let memory = get(vm, &entry, E_MEMORY)?;
        let compressed = if !matches!(memory, Value::Null) {
            let array = vm
                .linq_interface(
                    memory,
                    "System.IO.MemoryStream",
                    vec![],
                    "ToArray",
                    vec![],
                    TypeSig::SzArray(Box::new(TypeSig::U1)),
                    &[],
                )?
                .ok_or_else(|| invalid("MemoryStream.ToArray returned void"))?;
            root(vm, array.clone());
            let raw = vm.io_bytes(&array)?;
            work(vm, raw.len())?;
            set_number(vm, &entry, E_SIZE, raw.len() as u64)?;
            set(
                vm,
                &entry,
                E_CRC,
                Value::I32(super::compression::codec::crc32(&raw) as i32),
            )?;
            if raw.is_empty() {
                set(vm, &entry, E_METHOD, Value::I32(0))?;
                Vec::new()
            } else if int(vm, &entry, E_METHOD)? == 0 {
                raw
            } else {
                let max_output = raw
                    .len()
                    .checked_mul(2)
                    .and_then(|n| n.checked_add(1024))
                    .ok_or_else(|| Error::ResourceLimit("ZIP compression bound".into()))?;
                vm.heap
                    .check_array_allocation(max_output, 1, &Value::I32(0))?;
                let left = vm
                    .config
                    .max_steps
                    .map(|n| n.saturating_sub(vm.steps))
                    .unwrap_or(u64::MAX);
                let result = super::compression::codec::deflate_raw(
                    &raw,
                    2,
                    super::compression::codec::Limits {
                        max_output,
                        max_work: left,
                    },
                )
                .map_err(|error| {
                    Error::ResourceLimit(format!("ZIP compression failed: {error:?}"))
                })?;
                work(
                    vm,
                    usize::try_from(result.work)
                        .map_err(|_| Error::ResourceLimit("ZIP work overflow".into()))?,
                )?;
                result.bytes
            }
        } else if int(vm, &entry, E_NEW)? != 0 {
            set(vm, &entry, E_METHOD, Value::I32(0))?;
            Vec::new()
        } else {
            let at = streams::data_start(vm, &entry)?;
            let source = get(vm, archive, SOURCE)?;
            let count = usize::try_from(number(vm, &entry, E_COMPRESSED)?).map_err(|_| {
                Error::ResourceLimit("ZIP entry exceeds native address space".into())
            })?;
            read_at(vm, &source, at, count)?
        };
        total = total
            .checked_add(compressed.len())
            .ok_or_else(|| Error::ResourceLimit("ZIP update staging overflow".into()))?;
        vm.heap.check_array_allocation(total, 1, &Value::I32(0))?;
        prepared.push((entry, compressed));
        vm.transient_roots.truncate(mark);
        safepoint(vm)?;
    }
    Ok(prepared)
}
fn close_archive(vm: &mut Runtime, archive: &Value) -> VmResult<()> {
    if int(vm, archive, CLOSED)? != 0 {
        return Ok(());
    }
    if int(vm, archive, BUSY)? != 0 {
        return Err(state("The ZIP archive is already being closed."));
    }
    set(vm, archive, BUSY, Value::I32(1))?;
    let mode = int(vm, archive, MODE)?;
    let result = (|| {
        if int(vm, archive, FAILED)? != 0 {
            return Err(state("The ZIP archive is faulted."));
        }
        if mode == 0 {
            return Ok(());
        }
        if mode == 1 {
            let active = get(vm, archive, ACTIVE)?;
            if !matches!(active, Value::Null) {
                let stream = get(vm, &active, E_STREAM)?;
                if matches!(stream, Value::Null) {
                    finish_empty(vm, &active)?;
                } else {
                    root(vm, stream.clone());
                    streams::close(vm, &stream)?;
                    set(vm, &stream, CLOSED, Value::I32(2))?;
                }
            }
        }
        if mode == 2 {
            let staged = update_records(vm, archive)?;
            let source = get(vm, archive, SOURCE)?;
            stream_seek(vm, &source, 0)?;
            set_number(vm, archive, POSITION, 0)?;
            for (entry, data) in staged {
                let mark = vm.transient_roots.len();
                set_number(vm, &entry, E_OFFSET, number(vm, archive, POSITION)?)?;
                set_number(vm, &entry, E_COMPRESSED, data.len() as u64)?;
                set(
                    vm,
                    &entry,
                    E_FLAGS,
                    Value::I32(int(vm, &entry, E_FLAGS)? & !8),
                )?;
                let row = record(vm, &entry)?;
                append(vm, archive, &format::local_header(&row, false)?)?;
                append(vm, archive, &data)?;
                vm.transient_roots.truncate(mark);
                safepoint(vm)?;
            }
        }
        let offset = number(vm, archive, POSITION)?;
        let entries = list_values(vm, archive)?;
        let count = entries.len() as u64;
        for entry in entries {
            let mark = vm.transient_roots.len();
            let row = record(vm, &entry)?;
            append(vm, archive, &format::central_header(&row)?)?;
            vm.transient_roots.truncate(mark);
            safepoint(vm)?;
        }
        let size = number(vm, archive, POSITION)? - offset;
        let comment = encode(vm, archive, &get(vm, archive, COMMENT)?)?;
        let end = format::end_headers(
            count,
            offset,
            size,
            number(vm, archive, POSITION)?,
            &comment,
        )?;
        append(vm, archive, &end)?;
        if mode == 2 {
            let source = get(vm, archive, SOURCE)?;
            let len = number(vm, archive, POSITION)?;
            virtual_call(
                vm,
                &source,
                "SetLength",
                vec![TypeSig::I8],
                TypeSig::Void,
                &[Value::I64(len as i64)],
            )?;
        }
        Ok(())
    })();
    set(vm, archive, CLOSED, Value::I32(1))?;
    set(vm, archive, BUSY, Value::I32(0))?;
    // An original guest exception must survive a user-defined Dispose that
    // allocates and triggers collection before this operation rethrows it.
    if let Err(Trap::Exception(exception)) = &result {
        root(vm, Value::Object(*exception));
    }
    let close = if int(vm, archive, LEAVE)? == 0 {
        stream_close(vm, &get(vm, archive, ORIGINAL)?)
    } else {
        Ok(())
    };
    close?;
    result
}
pub(super) fn archive_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    _p: &[String],
) -> VmResult<Option<Value>> {
    let archive = &args[0];
    let name = e.name.as_str();
    if name == ".ctor" {
        initialize(vm, args)?;
        return Ok(None);
    }
    if name == "Dispose" {
        close_archive(vm, archive)?;
        return Ok(None);
    }
    if name == "get_Mode" {
        return Ok(Some(get(vm, archive, MODE)?));
    }
    if name == "get_Comment" {
        return Ok(Some(get(vm, archive, COMMENT)?));
    }
    if name == "set_Comment" {
        let value = comment(vm, archive, &args[1])?;
        set(vm, archive, COMMENT, value)?;
        return Ok(None);
    }
    archive_open(vm, archive)?;
    match name {
        "get_Entries" => {
            if int(vm, archive, MODE)? == 1 {
                return Err(not_supported("Entries cannot be read in Create mode."));
            }
            ensure_entries(vm, archive)?;
            Ok(Some(get(vm, archive, VIEW)?))
        }
        "GetEntry" => {
            if matches!(args[1], Value::Null) {
                return Err(argument(
                    vm,
                    "System.ArgumentNullException",
                    "entryName",
                    "entryName",
                ));
            }
            if int(vm, archive, MODE)? == 1 {
                return Err(not_supported("Entries cannot be read in Create mode."));
            }
            ensure_entries(vm, archive)?;
            let wanted = vm.string_value(&args[1])?;
            for entry in list_values(vm, archive)? {
                if vm.string_value(&get(vm, &entry, E_NAME)?)? == wanted {
                    return Ok(Some(entry));
                }
            }
            Ok(Some(Value::Null))
        }
        "CreateEntry" => Ok(Some(create_entry(vm, archive, args)?)),
        _ => Err(unsupported(e)),
    }
}
pub(super) fn entry_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    _p: &[String],
) -> VmResult<Option<Value>> {
    let entry = &args[0];
    let archive = get(vm, entry, E_ARCHIVE)?;
    match e.name.as_str() {
        "get_Archive" => Ok(Some(archive)),
        "get_FullName" | "ToString" => Ok(Some(get(vm, entry, E_NAME)?)),
        "get_Name" => {
            let full = text(vm, &get(vm, entry, E_NAME)?)?;
            let platform = (int(vm, entry, E_MADE_BY)? as u16) >> 8;
            let name = if platform == 0 || platform != 3 && cfg!(windows) {
                full.rsplit(['/', '\\', ':']).next().unwrap_or("")
            } else {
                full.rsplit('/').next().unwrap_or("")
            };
            Ok(Some(string(vm, name)?))
        }
        "get_Comment" => Ok(Some(get(vm, entry, E_COMMENT)?)),
        "get_LastWriteTime" => Ok(Some(get(vm, entry, E_DATETIME)?)),
        "get_ExternalAttributes" => Ok(Some(get(vm, entry, E_ATTRIBUTES)?)),
        "get_Crc32" => Ok(Some(get(vm, entry, E_CRC)?)),
        "get_Length" | "get_CompressedLength" => {
            if !matches!(archive, Value::Null)
                && int(vm, &archive, MODE)? == 1
                && int(vm, entry, E_OPENED)? != 0
            {
                return Err(state(
                    "Length is not available after the entry was opened for writing.",
                ));
            }
            if !matches!(get(vm, entry, E_MEMORY)?, Value::Null) {
                return Err(state("Length is unavailable while an entry is modified."));
            }
            Ok(Some(Value::I64(number(
                vm,
                entry,
                if e.name == "get_Length" {
                    E_SIZE
                } else {
                    E_COMPRESSED
                },
            )? as i64)))
        }
        "Open" => Ok(Some(streams::open(vm, entry)?)),
        "Delete" => {
            if matches!(archive, Value::Null) {
                return Ok(None);
            }
            archive_open(vm, &archive)?;
            if int(vm, &archive, MODE)? != 2 {
                return Err(not_supported("Delete requires Update mode."));
            }
            if !matches!(get(vm, entry, E_STREAM)?, Value::Null) {
                return Err(managed("System.IO.IOException", "The entry is open.").into());
            }
            list_change(vm, &archive, "Remove", entry)?;
            set(vm, entry, E_ARCHIVE, Value::Null)?;
            Ok(None)
        }
        "set_Comment" => {
            if matches!(archive, Value::Null) {
                return Err(
                    managed("System.NullReferenceException", "The entry has no archive.").into(),
                );
            }
            let value = comment(vm, &archive, &args[1])?;
            set(vm, entry, E_COMMENT, value)?;
            Ok(None)
        }
        "set_LastWriteTime" | "set_ExternalAttributes" => {
            if matches!(archive, Value::Null) {
                return Err(state("The entry has been deleted."));
            }
            archive_open(vm, &archive)?;
            if e.name == "set_LastWriteTime" && int(vm, &archive, MODE)? == 0 {
                return Err(not_supported(
                    "The entry timestamp cannot be modified in Read mode.",
                ));
            }
            let key = match e.name.as_str() {
                "set_LastWriteTime" => {
                    if int(vm, &archive, MODE)? == 1 && int(vm, entry, E_OPENED)? != 0 {
                        return Err(managed(
                            "System.IO.IOException",
                            "The entry has already been opened.",
                        )
                        .into());
                    }
                    to_dos(vm, &args[1])?;
                    E_DATETIME
                }
                _ => E_ATTRIBUTES,
            };
            set(vm, entry, key, args[1].clone())?;
            Ok(None)
        }
        _ => Err(unsupported(e)),
    }
}
