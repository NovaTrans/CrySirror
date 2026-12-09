//! ZIP containers and entry streams over real managed Stream callbacks.
//! No file is extracted merely by opening an archive. State and retained
//! endpoints are managed fields; neither entry names nor comments are paths.
use super::*;
mod archive;
mod format;
mod streams;
#[cfg(test)]
mod tests;

const ARCHIVE: &str = "System.IO.Compression.ZipArchive";
const ENTRY: &str = "System.IO.Compression.ZipArchiveEntry";
const ENTRY_STREAM: &str = "UnityClr.ZipEntryStream";
const BOUNDED: &str = "UnityClr.ZipBoundedStream";
const OUTPUT: &str = "UnityClr.ZipOutputStream";
const STREAM: &str = "System.IO.Stream";
const MODE_NAME: &str = "System.IO.Compression.ZipArchiveMode";
const LEVEL_NAME: &str = "System.IO.Compression.CompressionLevel";
const ENCODING_NAME: &str = "System.Text.Encoding";
const SOURCE: u32 = 0xfd60_0001;
const ORIGINAL: u32 = 0xfd60_0002;
const MODE: u32 = 0xfd60_0003;
const LEAVE: u32 = 0xfd60_0004;
const CLOSED: u32 = 0xfd60_0005;
const ENTRIES: u32 = 0xfd60_0006;
const VIEW: u32 = 0xfd60_0007;
const ENCODING: u32 = 0xfd60_0008;
const COMMENT: u32 = 0xfd60_0009;
const COUNT: u32 = 0xfd60_000a;
const DIR_OFFSET: u32 = 0xfd60_000b;
const DIR_SIZE: u32 = 0xfd60_000c;
const FILE_SIZE: u32 = 0xfd60_000d;
const POSITION: u32 = 0xfd60_000e;
const LOADED: u32 = 0xfd60_000f;
const ACTIVE: u32 = 0xfd60_0010;
const BUSY: u32 = 0xfd60_0011;
const FAILED: u32 = 0xfd60_0012;
const E_ARCHIVE: u32 = 0xfd60_0040;
const E_NAME: u32 = 0xfd60_0041;
const E_RAW_NAME: u32 = 0xfd60_0042;
const E_COMMENT: u32 = 0xfd60_0043;
const E_FLAGS: u32 = 0xfd60_0044;
const E_METHOD: u32 = 0xfd60_0045;
const E_CRC: u32 = 0xfd60_0046;
const E_SIZE: u32 = 0xfd60_0047;
const E_COMPRESSED: u32 = 0xfd60_0048;
const E_OFFSET: u32 = 0xfd60_0049;
const E_DATETIME: u32 = 0xfd60_004a;
const E_ATTRIBUTES: u32 = 0xfd60_004b;
const E_MADE_BY: u32 = 0xfd60_004c;
const E_LEVEL: u32 = 0xfd60_004d;
const E_OPENED: u32 = 0xfd60_004e;
const E_FINISHED: u32 = 0xfd60_004f;
const E_STREAM: u32 = 0xfd60_0050;
const E_MEMORY: u32 = 0xfd60_0051;
const E_NEW: u32 = 0xfd60_0052;
const E_STARTED: u32 = 0xfd60_0053;
const E_DATA_START: u32 = 0xfd60_0054;
const S_ENTRY: u32 = 0xfd60_0080;
const S_INNER: u32 = 0xfd60_0081;
const S_POSITION: u32 = 0xfd60_0082;
const S_LIMIT: u32 = 0xfd60_0083;
const S_START: u32 = 0xfd60_0084;
const S_CRC: u32 = 0xfd60_0085;
const S_END: u32 = 0xfd60_0086;

fn bad(message: &str) -> Error {
    managed("System.IO.InvalidDataException", message)
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("ZIP method/signature {} {:?}", e.name, e.signature)).into()
}
fn not_supported(message: &str) -> Trap {
    managed("System.NotSupportedException", message).into()
}
fn disposed() -> Trap {
    managed(
        "System.ObjectDisposedException",
        "Cannot access a disposed ZIP archive or stream.",
    )
    .into()
}
fn state(message: &str) -> Trap {
    managed("System.InvalidOperationException", message).into()
}
fn argument(vm: &mut Runtime, kind: &str, name: &str, message: &str) -> Trap {
    vm.reflection_instantiation_error(kind, message, Some(name))
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn get(vm: &Runtime, r: &Value, token: u32) -> Result<Value> {
    let object = vm.deref(r)?.as_object()?;
    match vm.heap.get(object)? {
        ObjectData::Instance { ty, fields } => Ok(fields
            .get(&field(ty, token))
            .cloned()
            .unwrap_or(Value::Null)),
        _ => Err(invalid("ZIP state requires an instance")),
    }
}
fn set(vm: &mut Runtime, r: &Value, token: u32, value: Value) -> Result<()> {
    let object = vm.deref(r)?.as_object()?;
    match vm.heap.get_mut(object)? {
        ObjectData::Instance { ty, fields } => {
            fields.insert(field(ty, token), value);
            Ok(())
        }
        _ => Err(invalid("ZIP state requires an instance")),
    }
}
fn int(vm: &Runtime, r: &Value, token: u32) -> Result<i32> {
    match get(vm, r, token)? {
        Value::Null => Ok(0),
        v => v.as_i32(),
    }
}
fn number(vm: &Runtime, r: &Value, token: u32) -> Result<u64> {
    match get(vm, r, token)? {
        Value::Null => Ok(0),
        Value::I32(v) => Ok(v as u32 as u64),
        v => u64::try_from(v.as_i64()?).map_err(|_| invalid("Negative ZIP counter")),
    }
}
fn set_number(vm: &mut Runtime, r: &Value, token: u32, n: u64) -> Result<()> {
    set(
        vm,
        r,
        token,
        Value::I64(
            i64::try_from(n)
                .map_err(|_| Error::ResourceLimit("ZIP length exceeds Int64".into()))?,
        ),
    )
}
fn object(vm: &mut Runtime, name: &str, fields: &[(u32, Value)]) -> Result<Value> {
    let ty = vm.builtin_type(name);
    let value = Value::Object(
        vm.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: fields
                .iter()
                .map(|(k, v)| (field(&ty, *k), v.clone()))
                .collect(),
        })?,
    );
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn root(vm: &mut Runtime, value: Value) -> Value {
    vm.transient_roots.push(value.clone());
    value
}
fn bytes(vm: &mut Runtime, data: &[u8]) -> Result<Value> {
    vm.heap
        .check_array_allocation(data.len(), 1, &Value::I32(0))?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(data.len())
        .map_err(|_| Error::ResourceLimit("ZIP byte-array staging".into()))?;
    values.extend(data.iter().map(|x| Value::I32(i32::from(*x))));
    let value = Value::Object(vm.make_array(TypeHandle::builtin(5), values)?);
    Ok(root(vm, value))
}
fn byte_slice(vm: &Runtime, array: &Value, start: usize, count: usize) -> Result<Vec<u8>> {
    let ObjectData::Array {
        element_type,
        elements,
        ..
    } = vm.heap.get(array.as_object()?)?
    else {
        return Err(invalid("ZIP buffer requires byte[]"));
    };
    if *element_type != TypeHandle::builtin(5) {
        return Err(invalid("ZIP buffer requires byte[]"));
    }
    let values = elements
        .get_range(
            start
                ..start
                    .checked_add(count)
                    .ok_or_else(|| invalid("ZIP buffer overflow"))?,
        )
        .ok_or_else(|| invalid("ZIP buffer bounds"))?;
    let mut data = Vec::new();
    data.try_reserve_exact(count)
        .map_err(|_| Error::ResourceLimit("ZIP byte staging".into()))?;
    for value in values {
        data.push(value.as_i32()? as u8);
    }
    Ok(data)
}
fn text(vm: &Runtime, value: &Value) -> Result<String> {
    Ok(String::from_utf16_lossy(&vm.string_value(value)?))
}
fn string(vm: &mut Runtime, value: &str) -> Result<Value> {
    let r = Value::Object(vm.string(value)?);
    Ok(root(vm, r))
}
fn work(vm: &mut Runtime, amount: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(amount as u64)
        .ok_or_else(|| Error::ResourceLimit("ZIP work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|n| vm.steps > n) {
        return Err(Error::ResourceLimit(
            "ZIP execution budget exhausted".into(),
        ));
    }
    Ok(())
}
fn safepoint(vm: &mut Runtime) -> Result<()> {
    if vm.config.gc_stress
        || vm.config.gc_threshold > 0 && vm.heap.stats().live_objects >= vm.config.gc_threshold
    {
        vm.collect_garbage_automatic()?;
    }
    Ok(())
}
fn virtual_call(
    vm: &mut Runtime,
    r: &Value,
    name: &str,
    p: Vec<TypeSig>,
    ret: TypeSig,
    args: &[Value],
) -> VmResult<Option<Value>> {
    work(vm, 1)?;
    vm.linq_interface(r.clone(), STREAM, vec![], name, p, ret, args)
}
fn property(vm: &mut Runtime, r: &Value, name: &str, ret: TypeSig) -> VmResult<Value> {
    virtual_call(vm, r, name, vec![], ret, &[])?
        .ok_or_else(|| invalid("Stream property returned void").into())
}
fn bool_property(vm: &mut Runtime, r: &Value, name: &str) -> VmResult<bool> {
    Ok(property(vm, r, name, TypeSig::Bool)?.as_i32()? != 0)
}
fn stream_read(
    vm: &mut Runtime,
    r: &Value,
    array: &Value,
    start: usize,
    count: usize,
) -> VmResult<usize> {
    let value = virtual_call(
        vm,
        r,
        "Read",
        vec![
            TypeSig::SzArray(Box::new(TypeSig::U1)),
            TypeSig::I4,
            TypeSig::I4,
        ],
        TypeSig::I4,
        &[
            array.clone(),
            Value::I32(start as i32),
            Value::I32(count as i32),
        ],
    )?
    .ok_or_else(|| invalid("Stream.Read returned void"))?;
    let result = usize::try_from(value.as_i32()?)
        .map_err(|_| invalid("Stream.Read returned a negative count"))?;
    if result > count {
        return Err(invalid("Stream.Read exceeded requested count").into());
    }
    Ok(result)
}
fn stream_write(
    vm: &mut Runtime,
    r: &Value,
    array: &Value,
    start: usize,
    count: usize,
) -> VmResult<()> {
    virtual_call(
        vm,
        r,
        "Write",
        vec![
            TypeSig::SzArray(Box::new(TypeSig::U1)),
            TypeSig::I4,
            TypeSig::I4,
        ],
        TypeSig::Void,
        &[
            array.clone(),
            Value::I32(start as i32),
            Value::I32(count as i32),
        ],
    )?;
    Ok(())
}
fn stream_seek(vm: &mut Runtime, r: &Value, position: u64) -> VmResult<()> {
    let n = i64::try_from(position).map_err(|_| bad("ZIP offset exceeds Int64"))?;
    // Position avoids forging a SeekOrigin metadata token in this private bridge.
    virtual_call(
        vm,
        r,
        "set_Position",
        vec![TypeSig::I8],
        TypeSig::Void,
        &[Value::I64(n)],
    )?;
    Ok(())
}
fn stream_close(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    virtual_call(vm, r, "Dispose", vec![], TypeSig::Void, &[])?;
    Ok(())
}
fn stream_write_bytes(vm: &mut Runtime, r: &Value, data: &[u8]) -> VmResult<()> {
    let mark = vm.transient_roots.len();
    let result = (|| {
        let buffer = bytes(vm, data)?;
        stream_write(vm, r, &buffer, 0, data.len())
    })();
    vm.transient_roots.truncate(mark);
    result
}
fn read_at(vm: &mut Runtime, r: &Value, at: u64, count: usize) -> VmResult<Vec<u8>> {
    vm.heap.check_array_allocation(count, 1, &Value::I32(0))?;
    work(vm, count)?;
    let mut output = Vec::new();
    output
        .try_reserve_exact(count)
        .map_err(|_| Error::ResourceLimit("ZIP input staging".into()))?;
    let mark = vm.transient_roots.len();
    let result = (|| {
        stream_seek(vm, r, at)?;
        let buffer = bytes(vm, &vec![0; count.min(8192)])?;
        while output.len() < count {
            let wanted = (count - output.len()).min(8192);
            let n = stream_read(vm, r, &buffer, 0, wanted)?;
            if n == 0 {
                return Err(bad("Unexpected end of ZIP stream.").into());
            }
            let data = vm.io_bytes(&buffer)?;
            output.extend_from_slice(&data[..n]);
        }
        Ok(output)
    })();
    vm.transient_roots.truncate(mark);
    result
}
fn memory_stream(vm: &mut Runtime) -> VmResult<Value> {
    let value = object(vm, "System.IO.MemoryStream", &[])?;
    vm.linq_interface(
        value.clone(),
        "System.IO.MemoryStream",
        vec![],
        ".ctor",
        vec![],
        TypeSig::Void,
        &[],
    )?;
    Ok(value)
}
fn archive_open(vm: &Runtime, r: &Value) -> VmResult<()> {
    if int(vm, r, CLOSED)? != 0 {
        return Err(disposed());
    }
    if int(vm, r, FAILED)? != 0 {
        return Err(state("The ZIP archive is faulted."));
    }
    Ok(())
}
fn encoding(vm: &mut Runtime, r: &Value, utf8: bool) -> Result<Value> {
    let selected = get(vm, r, ENCODING)?;
    if utf8 || matches!(selected, Value::Null) {
        let value = Value::Object(vm.xml_default_encoding(false)?);
        Ok(root(vm, value))
    } else {
        Ok(selected)
    }
}
fn encode(vm: &mut Runtime, archive: &Value, value: &Value) -> VmResult<Vec<u8>> {
    let enc = encoding(vm, archive, false)?;
    let out = vm
        .linq_interface(
            enc,
            ENCODING_NAME,
            vec![],
            "GetBytes",
            vec![TypeSig::String],
            TypeSig::SzArray(Box::new(TypeSig::U1)),
            &[value.clone()],
        )?
        .ok_or_else(|| invalid("Encoding.GetBytes returned void"))?;
    vm.io_bytes(&out).map_err(Into::into)
}
fn decode(vm: &mut Runtime, archive: &Value, data: &[u8], utf8: bool) -> VmResult<Value> {
    let enc = encoding(vm, archive, utf8)?;
    let input = bytes(vm, data)?;
    let out = vm
        .linq_interface(
            enc,
            ENCODING_NAME,
            vec![],
            "GetString",
            vec![TypeSig::SzArray(Box::new(TypeSig::U1))],
            TypeSig::String,
            &[input],
        )?
        .ok_or_else(|| invalid("Encoding.GetString returned void"))?;
    Ok(root(vm, out))
}
fn comment(vm: &mut Runtime, archive: &Value, value: &Value) -> VmResult<Value> {
    if matches!(value, Value::Null) {
        return string(vm, "").map_err(Into::into);
    }
    let enc = encoding(vm, archive, false)?;
    let cp = vm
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
        .as_i32()?;
    let mut raw = encode(vm, archive, value)?;
    if raw.len() > u16::MAX as usize {
        let mut end = u16::MAX as usize;
        if cp == 65001 {
            while end > 0 && raw[end] & 0xc0 == 0x80 {
                end -= 1;
            }
        }
        raw.truncate(end);
    }
    decode(vm, archive, &raw, false)
}
fn list_values(vm: &Runtime, archive: &Value) -> Result<Vec<Value>> {
    let list = get(vm, archive, ENTRIES)?.as_object()?;
    let (data, size) = vm.list_storage(list)?;
    match vm.heap.get(data)? {
        ObjectData::Array { elements, .. } => Ok(elements.slice_vec(..size)?),
        _ => Err(invalid("ZIP entry list backing array")),
    }
}
fn list_change(vm: &mut Runtime, archive: &Value, name: &str, value: &Value) -> VmResult<()> {
    let list = get(vm, archive, ENTRIES)?;
    let entry = vm.builtin_type(ENTRY);
    vm.linq_interface(
        list,
        "System.Collections.Generic.List`1",
        vec![entry],
        name,
        vec![TypeSig::Var(0)],
        if name == "Remove" {
            TypeSig::Bool
        } else {
            TypeSig::Void
        },
        &[value.clone()],
    )?;
    Ok(())
}
fn crc_update(mut crc: u32, data: &[u8]) -> u32 {
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320u32 & 0u32.wrapping_sub(crc & 1));
        }
    }
    crc
}

fn signature(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    family: &str,
) -> VmResult<(Vec<String>, String)> {
    let private = e.assembly == usize::MAX
        && e.method_token.is_none()
        && e.method_args.len() == e.signature.params.len() + 1
        && e.signature
            .params
            .iter()
            .enumerate()
            .all(|(i, p)| *p == TypeSig::MVar(i as u32))
        && e.signature.return_type == TypeSig::MVar(e.signature.params.len() as u32);
    if e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.generic_arity != 0
        || !private
            && (!e.method_args.is_empty()
                || !e
                    .signature
                    .params
                    .iter()
                    .chain(std::iter::once(&e.signature.return_type))
                    .all(|t| vm.linq_signature_type_kind(e, t, 0)))
    {
        return Err(unsupported(e));
    }
    if args.len() != e.signature.params.len() + usize::from(e.signature.has_this) {
        return Err(unsupported(e));
    }
    let p = vm.external_key(e)?.parameter_types.clone();
    let ret_type = vm.resolve_sig(
        e.assembly,
        &e.signature.return_type,
        &e.owner.generic_args,
        &e.method_args,
    )?;
    let ret = vm.type_name(&ret_type)?;
    let name = e.name.as_str();
    let (is_instance, expected, valid) = if family == ARCHIVE {
        (true,match name{".ctor"|"Dispose"|"set_Comment"=>"System.Void","get_Mode"=>MODE_NAME,"get_Entries"=>"System.Collections.ObjectModel.ReadOnlyCollection`1[System.IO.Compression.ZipArchiveEntry]","GetEntry"|"CreateEntry"=>ENTRY,"get_Comment"=>"System.String",_=>return Err(unsupported(e))},match name{".ctor"=>(1..=4).contains(&p.len()) && p[0]==STREAM && (p.len()<2||p[1]==MODE_NAME) && (p.len()<3||p[2]=="System.Boolean") && (p.len()<4||p[3]==ENCODING_NAME),"GetEntry"|"set_Comment"=>p==["System.String"],"CreateEntry"=>p==["System.String"]||p==["System.String",LEVEL_NAME],_=>p.is_empty()})
    } else if family == ENTRY {
        (
            true,
            match name {
                "get_Archive" => ARCHIVE,
                "get_FullName" | "get_Name" | "get_Comment" | "ToString" => "System.String",
                "get_Length" | "get_CompressedLength" => "System.Int64",
                "get_ExternalAttributes" => "System.Int32",
                "get_LastWriteTime" => "System.DateTimeOffset",
                "get_Crc32" => "System.UInt32",
                "Delete" | "set_ExternalAttributes" | "set_LastWriteTime" | "set_Comment" => {
                    "System.Void"
                }
                "Open" => STREAM,
                _ => return Err(unsupported(e)),
            },
            match name {
                "set_ExternalAttributes" => p == ["System.Int32"],
                "set_LastWriteTime" => p == ["System.DateTimeOffset"],
                "set_Comment" => p == ["System.String"],
                _ => p.is_empty(),
            },
        )
    } else {
        (
            true,
            match name {
                "get_CanRead" | "get_CanWrite" | "get_CanSeek" | "get_CanTimeout" => {
                    "System.Boolean"
                }
                "get_Length" | "get_Position" | "Seek" => "System.Int64",
                "Read" | "ReadByte" | "get_ReadTimeout" | "get_WriteTimeout" => "System.Int32",
                "Write" | "WriteByte" | "Flush" | "Dispose" | "Close" | "set_Position"
                | "SetLength" | "CopyTo" | "set_ReadTimeout" | "set_WriteTimeout" => "System.Void",
                _ => return Err(unsupported(e)),
            },
            match name {
                "Read" | "Write" => {
                    p == ["System.Byte[]", "System.Int32", "System.Int32"]
                        || p == [if name == "Read" {
                            "System.Span`1[System.Byte]"
                        } else {
                            "System.ReadOnlySpan`1[System.Byte]"
                        }]
                }
                "WriteByte" => p == ["System.Byte"],
                "set_Position" | "SetLength" => p == ["System.Int64"],
                "Seek" => p == ["System.Int64", "System.IO.SeekOrigin"],
                "CopyTo" => p == [STREAM] || p == [STREAM, "System.Int32"],
                "Dispose" => p.is_empty() || p == ["System.Boolean"],
                "set_ReadTimeout" | "set_WriteTimeout" => p == ["System.Int32"],
                _ => p.is_empty(),
            },
        )
    };
    if e.signature.has_this != is_instance || ret != expected || !valid {
        return Err(unsupported(e));
    }
    Ok((p, ret))
}

pub(crate) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() {
        return None;
    }
    let owner = vm.base_type_name(&e.owner).ok()?;
    let family = if matches!(owner.as_str(), ARCHIVE | ENTRY) {
        owner.clone()
    } else if e.signature.has_this
        && matches!(
            owner.as_str(),
            STREAM | "System.IDisposable" | "System.Object" | ENTRY_STREAM | BOUNDED | OUTPUT
        )
    {
        let actual = args
            .first()
            .and_then(|v| vm.value_type(v).ok())
            .and_then(|ty| vm.base_type_name(&ty).ok())?;
        if actual == ENTRY && e.name == "ToString"
            || actual == ARCHIVE && owner == "System.IDisposable"
        {
            actual
        } else if owner != "System.Object"
            && matches!(actual.as_str(), ENTRY_STREAM | BOUNDED | OUTPUT)
        {
            actual
        } else {
            return None;
        }
    } else {
        return None;
    };
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = (|| {
        let (p, _) = signature(vm, e, args, &family)?;
        if family == ARCHIVE
            && int(vm, &args[0], BUSY)? != 0
            && !matches!(e.name.as_str(), "get_Mode" | "get_Comment")
        {
            return Err(state("The ZIP archive is being closed."));
        }
        if family == ENTRY && (e.name == "Open" || e.name == "Delete" || e.name.starts_with("set_"))
        {
            let archive = get(vm, &args[0], E_ARCHIVE)?;
            if !matches!(archive, Value::Null) && int(vm, &archive, BUSY)? != 0 {
                return Err(state("The ZIP archive is being closed."));
            }
        }
        if family == ARCHIVE {
            archive::archive_call(vm, e, args, &p)
        } else if family == ENTRY {
            archive::entry_call(vm, e, args, &p)
        } else {
            streams::call(vm, e, args, &p, &family)
        }
    })();
    vm.transient_roots.truncate(mark);
    Some(result)
}
