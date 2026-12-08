//! `System.IO.BinaryReader` and `BinaryWriter` over intrinsic streams and
//! guest `Stream` subclasses (through their virtual Read/Write), with
//! little-endian primitives and 7-bit length-prefixed strings.
use super::*;

const STREAM: u32 = 0xfb10_0001;
const ENCODING: u32 = 0xfb10_0002;
const LEAVE_OPEN: u32 = 0xfb10_0003;
const CLOSED: u32 = 0xfb10_0004;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

fn owner(vm: &mut Runtime, reader: bool) -> TypeHandle {
    vm.builtin_type(if reader { "System.IO.BinaryReader" } else { "System.IO.BinaryWriter" })
}

fn get(vm: &mut Runtime, object: ObjectRef, reader: bool, token: u32) -> Result<Value> {
    let ty = owner(vm, reader);
    match vm.heap.get(object)? {
        ObjectData::Instance { fields, .. } => Ok(fields.get(&field(&ty, token)).cloned().unwrap_or(Value::Null)),
        _ => Err(invalid("BinaryReader/Writer receiver")),
    }
}

fn put(vm: &mut Runtime, object: ObjectRef, reader: bool, token: u32, v: Value) -> Result<()> {
    let ty = owner(vm, reader);
    match vm.heap.get_mut(object)? {
        ObjectData::Instance { fields, .. } => {
            fields.insert(field(&ty, token), v);
            Ok(())
        }
        _ => Err(invalid("BinaryReader/Writer receiver")),
    }
}

/// UTF-16LE when the encoding object is a UnicodeEncoding, else UTF-8.
fn utf16(vm: &mut Runtime, enc: &Value) -> Result<bool> {
    if enc.is_null() {
        return Ok(false);
    }
    let ty = vm.value_type(enc)?;
    Ok(vm.type_name(&ty)?.contains("Unicode"))
}

fn stream_method(vm: &mut Runtime, stream: &Value, name: &str, arity: usize) -> Result<Option<MethodHandle>> {
    let mut ty = vm.value_type(stream)?;
    for _ in 0..32 {
        if ty.is_builtin() {
            return Ok(None);
        }
        let a = vm.assembly(ty.assembly)?;
        let def = a.type_def(ty.token)?.clone();
        for &t in &def.methods {
            let m = a.method(t)?;
            if m.name == name && m.signature.has_this && m.signature.params.len() == arity && m.body.is_some() {
                let mut h = MethodHandle::new(ty.assembly, t);
                h.type_args = (ty.generic_args.clone()).into();
                return Ok(Some(h));
            }
        }
        let Some(b) = def.extends else { return Ok(None) };
        ty = vm.resolve_type(ty.assembly, b, &ty.generic_args, &[])?;
    }
    Ok(None)
}

fn read_bytes(vm: &mut Runtime, stream: &Value, count: usize) -> Result<Vec<u8>> {
    let object = stream.as_object()?;
    if vm.value_type(stream)?.is_builtin() {
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            let chunk = vm.io_stream_read(object, count - out.len())?;
            if chunk.is_empty() {
                break;
            }
            out.extend(chunk);
        }
        return Ok(out);
    }
    let read = stream_method(vm, stream, "Read", 3)?.ok_or_else(|| Error::Unsupported("stream without Read(byte[], int, int)".into()))?;
    let ty = vm.builtin_type("System.Byte");
    let buf = vm.make_array(ty, vec![Value::I32(0); count])?;
    let root = vm.root(buf)?;
    let mut done = 0;
    while done < count {
        let n = vm
            .invoke(read.clone(), &[stream.clone(), Value::Object(buf), Value::I32(done as i32), Value::I32((count - done) as i32)])?
            .and_then(|v| v.as_i32().ok())
            .unwrap_or(0);
        if n <= 0 {
            break;
        }
        done += n as usize;
    }
    let ObjectData::Array { elements, .. } = vm.heap.get(buf)? else { unreachable!() };
    let out = match elements.bytes() {
        Some(bytes) => bytes[..done].to_vec(),
        None => elements.range_to_vec(0, done)?.iter().map(|v| v.as_i32().unwrap_or(0) as u8).collect(),
    };
    drop(root);
    Ok(out)
}

fn write_bytes(vm: &mut Runtime, stream: &Value, bytes: &[u8]) -> Result<()> {
    let object = stream.as_object()?;
    if vm.value_type(stream)?.is_builtin() {
        return vm.io_stream_write(object, bytes);
    }
    let write = stream_method(vm, stream, "Write", 3)?.ok_or_else(|| Error::Unsupported("stream without Write(byte[], int, int)".into()))?;
    let ty = vm.builtin_type("System.Byte");
    let buf = vm.make_array(ty, bytes.iter().map(|&b| Value::I32(i32::from(b))).collect())?;
    vm.invoke(write, &[stream.clone(), Value::Object(buf), Value::I32(0), Value::I32(bytes.len() as i32)])?;
    Ok(())
}

fn end_of_stream() -> Error {
    managed("System.IO.EndOfStreamException", "Unable to read beyond the end of the stream.")
}

fn exact(vm: &mut Runtime, stream: &Value, n: usize) -> Result<Vec<u8>> {
    let b = read_bytes(vm, stream, n)?;
    if b.len() < n {
        return Err(end_of_stream());
    }
    Ok(b)
}

fn read_7bit(vm: &mut Runtime, stream: &Value) -> Result<i32> {
    let mut value: u32 = 0;
    for shift in (0..35).step_by(7) {
        let b = exact(vm, stream, 1)?[0];
        value |= u32::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(value as i32);
        }
    }
    Err(managed("System.FormatException", "Too many bytes in what should have been a 7 bit encoded Int32."))
}

fn write_7bit(out: &mut Vec<u8>, v: i32) {
    let mut v = v as u32;
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn byte_array(vm: &mut Runtime, bytes: &[u8]) -> Result<Value> {
    let ty = vm.builtin_type("System.Byte");
    Ok(Value::Object(vm.make_array(ty, bytes.iter().map(|&b| Value::I32(i32::from(b))).collect())?))
}

fn array_bytes(vm: &Runtime, v: &Value) -> Result<Vec<u8>> {
    let ObjectData::Array { elements, .. } = vm.heap.get(v.as_object()?)? else { return Err(invalid("byte array")) };
    Ok(elements.iter().map(|x| x.as_i32().unwrap_or(0) as u8).collect())
}

pub(crate) fn call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() || !e.signature.has_this {
        return None;
    }
    let mut owner_name = vm.base_type_name(&e.owner).ok()?;
    if owner_name == "System.IDisposable" && e.name == "Dispose" {
        let actual = vm.value_type(args.first()?).ok()?;
        if !actual.is_builtin() {
            return None;
        }
        owner_name = vm.base_type_name(&actual).ok()?;
    }
    let reader = match owner_name.as_str() {
        "System.IO.BinaryReader" => true,
        "System.IO.BinaryWriter" => false,
        _ => return None,
    };
    let key = vm.external_key(e).ok()?;
    let params: Vec<String> = key.parameter_types.clone();
    Some((|| -> VmResult<Option<Value>> {
        let this = args[0].as_object()?;
        if e.name == ".ctor" {
            let stream = args.get(1).cloned().unwrap_or(Value::Null);
            if params.is_empty() {
                return Ok(None);
            }
            if stream.is_null() {
                return Err(managed("System.ArgumentNullException", "input").into());
            }
            put(vm, this, reader, STREAM, stream)?;
            put(vm, this, reader, ENCODING, args.get(2).cloned().unwrap_or(Value::Null))?;
            put(vm, this, reader, LEAVE_OPEN, args.get(3).cloned().unwrap_or(Value::I32(0)))?;
            return Ok(None);
        }
        let stream = get(vm, this, reader, STREAM)?;
        let closed = matches!(get(vm, this, reader, CLOSED)?, Value::I32(1));
        match e.name.as_str() {
            "get_BaseStream" => return Ok(Some(if closed { Value::Null } else { stream })),
            "Close" | "Dispose" => {
                if !closed {
                    put(vm, this, reader, CLOSED, Value::I32(1))?;
                    let leave = matches!(get(vm, this, reader, LEAVE_OPEN)?, Value::I32(1));
                    if !leave && !stream.is_null() && vm.value_type(&stream)?.is_builtin() {
                        vm.io_close_stream(stream.as_object()?)?;
                    }
                }
                return Ok(None);
            }
            _ => {}
        }
        if closed || stream.is_null() {
            return Err(managed("System.ObjectDisposedException", "Cannot access a closed stream.").into());
        }
        if reader {
            let enc = get(vm, this, true, ENCODING)?;
            let fixed = |vm: &mut Runtime, n: usize| exact(vm, &stream, n);
            let v = match (e.name.as_str(), params.as_slice()) {
                ("ReadBoolean", []) => Value::I32(i32::from(fixed(vm, 1)?[0] != 0)),
                ("ReadByte", []) => Value::I32(i32::from(fixed(vm, 1)?[0])),
                ("ReadSByte", []) => Value::I32(i32::from(fixed(vm, 1)?[0] as i8)),
                ("ReadInt16", []) => Value::I32(i32::from(i16::from_le_bytes(fixed(vm, 2)?.try_into().unwrap()))),
                ("ReadUInt16", []) => Value::I32(i32::from(u16::from_le_bytes(fixed(vm, 2)?.try_into().unwrap()))),
                ("ReadInt32" | "ReadUInt32", []) => Value::I32(i32::from_le_bytes(fixed(vm, 4)?.try_into().unwrap())),
                ("ReadInt64" | "ReadUInt64", []) => Value::I64(i64::from_le_bytes(fixed(vm, 8)?.try_into().unwrap())),
                ("ReadSingle", []) => Value::F32(f32::from_le_bytes(fixed(vm, 4)?.try_into().unwrap())),
                ("ReadDouble", []) => Value::F64(f64::from_le_bytes(fixed(vm, 8)?.try_into().unwrap())),
                ("Read7BitEncodedInt", []) => Value::I32(read_7bit(vm, &stream)?),
                ("ReadBytes", [_]) => {
                    let n = args[1].as_i32()?;
                    if n < 0 {
                        return Err(managed("System.ArgumentOutOfRangeException", "count").into());
                    }
                    let b = read_bytes(vm, &stream, n as usize)?;
                    byte_array(vm, &b)?
                }
                ("ReadString", []) => {
                    let n = read_7bit(vm, &stream)?;
                    if n < 0 {
                        return Err(managed("System.IO.IOException", "Invalid string length").into());
                    }
                    let b = fixed(vm, n as usize)?;
                    if utf16(vm, &enc)? {
                        let units: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                        Value::Object(vm.string_utf16(units)?)
                    } else {
                        Value::Object(vm.string(&String::from_utf8_lossy(&b))?)
                    }
                }
                ("ReadChar", []) => {
                    if utf16(vm, &enc)? {
                        Value::I32(i32::from(u16::from_le_bytes(fixed(vm, 2)?.try_into().unwrap())))
                    } else {
                        let first = fixed(vm, 1)?[0];
                        let extra = match first {
                            0..=0x7f => 0,
                            0xc0..=0xdf => 1,
                            0xe0..=0xef => 2,
                            _ => 3,
                        };
                        let mut b = vec![first];
                        b.extend(fixed(vm, extra)?);
                        let c = String::from_utf8_lossy(&b).chars().next().unwrap_or('\u{fffd}');
                        Value::I32(c as i32)
                    }
                }
                ("Read", [_, _, _]) if params[0] == "System.Byte[]" => {
                    let (off, n) = (args[2].as_i32()?.max(0) as usize, args[3].as_i32()?.max(0) as usize);
                    let b = read_bytes(vm, &stream, n)?;
                    let ObjectData::Array { elements, .. } = vm.heap.get_mut(args[1].as_object()?)? else { return Err(invalid("byte array").into()) };
                    if off + b.len() > elements.len() {
                        return Err(managed("System.ArgumentException", "offset and count exceed the buffer").into());
                    }
                    for (i, x) in b.iter().enumerate() {
                        elements.set(off + i, Value::I32(i32::from(*x)))?;
                    }
                    Value::I32(b.len() as i32)
                }
                ("PeekChar", []) => {
                    let s = stream.as_object()?;
                    if !vm.value_type(&stream)?.is_builtin() {
                        return Err(Error::Unsupported("PeekChar on a guest stream".into()).into());
                    }
                    let pos = vm.io_stream_position(s)?;
                    let b = vm.io_stream_read(s, 1)?;
                    vm.io_stream_seek_to(s, pos)?;
                    Value::I32(b.first().map_or(-1, |&x| i32::from(x)))
                }
                _ => return Err(Error::Unsupported(format!("game host denies CLR method System.IO.BinaryReader::{}({})", e.name, params.join(","))).into()),
            };
            return Ok(Some(v));
        }
        let mut out = Vec::new();
        let enc = get(vm, this, false, ENCODING)?;
        let v = args.get(1).cloned().unwrap_or(Value::Null);
        match (e.name.as_str(), params.first().map(String::as_str), params.len()) {
            ("Write", Some("System.Boolean"), 1) => out.push(u8::from(v.as_i32()? != 0)),
            ("Write", Some("System.Byte" | "System.SByte"), 1) => out.push(v.as_i32()? as u8),
            ("Write", Some("System.Int16" | "System.UInt16"), 1) => out.extend((v.as_i32()? as u16).to_le_bytes()),
            ("Write", Some("System.Int32" | "System.UInt32"), 1) => out.extend(v.as_i32()?.to_le_bytes()),
            ("Write", Some("System.Int64" | "System.UInt64"), 1) => out.extend(v.as_i64()?.to_le_bytes()),
            ("Write", Some("System.Single"), 1) => match v {
                Value::F32(f) => out.extend(f.to_le_bytes()),
                Value::F64(f) => out.extend((f as f32).to_le_bytes()),
                _ => return Err(invalid("Write(float)").into()),
            },
            ("Write", Some("System.Double"), 1) => match v {
                Value::F64(f) => out.extend(f.to_le_bytes()),
                Value::F32(f) => out.extend(f64::from(f).to_le_bytes()),
                _ => return Err(invalid("Write(double)").into()),
            },
            ("Write", Some("System.Char"), 1) => {
                let c = char::from_u32(v.as_i32()? as u32).unwrap_or('\u{fffd}');
                if utf16(vm, &enc)? {
                    out.extend((c as u16).to_le_bytes());
                } else {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
            }
            ("Write", Some("System.String"), 1) => {
                if v.is_null() {
                    return Err(managed("System.ArgumentNullException", "value").into());
                }
                let units = vm.string_value(&v)?;
                let b: Vec<u8> = if utf16(vm, &enc)? {
                    units.iter().flat_map(|u| u.to_le_bytes()).collect()
                } else {
                    String::from_utf16_lossy(&units).into_bytes()
                };
                write_7bit(&mut out, b.len() as i32);
                out.extend(b);
            }
            ("Write", Some("System.Byte[]"), 1) => {
                if v.is_null() {
                    return Err(managed("System.ArgumentNullException", "buffer").into());
                }
                out = array_bytes(vm, &v)?;
            }
            ("Write", Some("System.Byte[]"), 3) => {
                let b = array_bytes(vm, &v)?;
                let (off, n) = (args[2].as_i32()?.max(0) as usize, args[3].as_i32()?.max(0) as usize);
                if off + n > b.len() {
                    return Err(managed("System.ArgumentException", "offset and count exceed the buffer").into());
                }
                out.extend_from_slice(&b[off..off + n]);
            }
            ("Write7BitEncodedInt", _, 1) => write_7bit(&mut out, v.as_i32()?),
            ("Flush", _, 0) => {
                if vm.value_type(&stream)?.is_builtin() {
                    vm.io_flush_stream(stream.as_object()?)?;
                }
                return Ok(None);
            }
            ("Seek", _, 2) => {
                let s = stream.as_object()?;
                let (off, origin) = (args[1].as_i32()?, args[2].as_i32()?);
                let base = match origin {
                    0 => 0i64,
                    1 => vm.io_stream_position(s)? as i64,
                    _ => vm.io_stream_length(s)? as i64,
                };
                let to = base + i64::from(off);
                vm.io_stream_seek_to(s, to.max(0) as usize)?;
                return Ok(Some(Value::I64(to)));
            }
            _ => return Err(Error::Unsupported(format!("game host denies CLR method System.IO.BinaryWriter::{}({})", e.name, params.join(","))).into()),
        }
        write_bytes(vm, &stream, &out)?;
        Ok(None)
    })())
}
