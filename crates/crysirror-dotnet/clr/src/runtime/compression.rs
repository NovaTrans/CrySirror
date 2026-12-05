//! Selected managed compression profile: RFC 1951 DEFLATE, RFC 1950 zlib,
//! RFC 1952 gzip and RFC 7932 Brotli. DEFLATE state is traced managed bytes;
//! Brotli's typed native state is budgeted and swept with its managed receiver.
//! Stream operations invoke real endpoint virtual methods and guest overrides.
use super::*;
pub(in crate::runtime) mod codec;
mod framing;
mod brotli;
mod brotli_stream;
#[cfg(test)]
mod tests;
use framing::{Format, FrameDecoder, FrameEncoder};
const DEFLATE: &str = "System.IO.Compression.DeflateStream";
const ZLIB: &str = "System.IO.Compression.ZLibStream";
const GZIP: &str = "System.IO.Compression.GZipStream";
const BROTLI: &str = "System.IO.Compression.BrotliStream";
const STREAM: &str = "System.IO.Stream";
const MODE_TYPE: &str = "System.IO.Compression.CompressionMode";
const LEVEL_TYPE: &str = "System.IO.Compression.CompressionLevel";
const INNER: u32 = 0xfcd0_1001;
const STATE: u32 = 0xfcd0_1002;
const MODE: u32 = 0xfcd0_1003;
const LEVEL: u32 = 0xfcd0_1004;
const OPEN: u32 = 0xfcd0_1005;
const LEAVE: u32 = 0xfcd0_1006;
const BUSY: u32 = 0xfcd0_1007;
const FAILED: u32 = 0xfcd0_1008;
const EOF: u32 = 0xfcd0_1009;
const INPUT_SEEN: u32 = 0xfcd0_100a;
const STRICT: u32 = 0xfcd0_100b;
const STRICT_CACHE: u32 = 0xfcd0_10fe;
const FAILED_OUTPUT: u32 = 0xfcd0_100c;
const KIND: u32 = 0xfcd0_100d;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamFormat { Frame(Format), Brotli }
pub(crate) use brotli_stream::CompressionState;
fn format(name: &str) -> Option<StreamFormat> {
    match name {
        DEFLATE => Some(StreamFormat::Frame(Format::Raw)),
        ZLIB => Some(StreamFormat::Frame(Format::Zlib)),
        GZIP => Some(StreamFormat::Frame(Format::Gzip)),
        BROTLI => Some(StreamFormat::Brotli),
        _ => None,
    }
}
pub(in crate::runtime) fn is_compression_stream(name: &str) -> bool {
    format(name).is_some()
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "compression member/signature {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn codec_error(error: codec::CodecError) -> Trap {
    match error {
        codec::CodecError::InvalidData(message) => {
            managed("System.IO.InvalidDataException", message).into()
        }
        codec::CodecError::NeedInput => managed(
            "System.IO.InvalidDataException",
            "Truncated compressed data.",
        )
        .into(),
        codec::CodecError::OutputLimit => {
            Error::ResourceLimit("compression expansion/output budget".into()).into()
        }
        codec::CodecError::WorkLimit => {
            Error::ResourceLimit("compression work budget".into()).into()
        }
        codec::CodecError::Allocation => {
            Error::ResourceLimit("compression allocation failed".into()).into()
        }
    }
}
fn ns() -> Trap {
    managed(
        "System.NotSupportedException",
        "Compression stream does not support this operation.",
    )
    .into()
}
fn arg(vm: &mut Runtime, kind: &str, param: &str) -> Trap {
    vm.completion_parameter_error(kind, param)
}
fn strict_switch(vm: &mut Runtime) -> Result<bool> {
    let owner = vm.builtin_type(DEFLATE);
    let key = field(&owner, STRICT_CACHE);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.as_i32()? != 0);
    }
    let enabled = app_context::get_switch(
        vm,
        &"System.IO.Compression.UseStrictValidation"
            .encode_utf16()
            .collect::<Vec<_>>(),
    )?
    .unwrap_or(false);
    vm.statics.insert(key, Value::I32(i32::from(enabled)));
    Ok(enabled)
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn get(vm: &Runtime, r: &Value, token: u32) -> Result<Value> {
    let o = vm.deref(r)?.as_object()?;
    match vm.heap.get(o)? {
        ObjectData::Instance { ty, fields } => Ok(fields
            .get(&field(ty, token))
            .cloned()
            .unwrap_or(Value::Null)),
        _ => Err(invalid("compression stream instance required")),
    }
}
fn number(vm: &Runtime, r: &Value, token: u32) -> Result<i32> {
    match get(vm, r, token)? {
        Value::Null => Ok(0),
        v => v.as_i32(),
    }
}
fn put(vm: &mut Runtime, r: &Value, entries: &[(u32, Value)]) -> Result<()> {
    let o = vm.deref(r)?.as_object()?;
    let mut data = vm.heap.get(o)?.clone();
    let ObjectData::Instance { ty, fields } = &mut data else {
        return Err(invalid("compression stream instance required"));
    };
    for (token, value) in entries {
        fields.insert(field(ty, *token), value.clone());
    }
    vm.heap.replace_data(o, data)
}
fn bytes(vm: &mut Runtime, data: &[u8]) -> Result<Value> {
    vm.heap.check_array_allocation_for_type(
        &TypeHandle::builtin(5),
        data.len(),
        1,
        &Value::I32(0),
    )?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(data.len())
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    values.extend(data.iter().map(|&b| Value::I32(i32::from(b))));
    Ok(Value::Object(
        vm.make_array(TypeHandle::builtin(5), values)?,
    ))
}
fn save(vm: &mut Runtime, r: &Value, state: &[u8]) -> VmResult<()> {
    charge(vm, state.len() as u64)?;
    let value = bytes(vm, state)?;
    put(vm, r, &[(STATE, value)])?;
    Ok(())
}
fn load(vm: &mut Runtime, r: &Value) -> VmResult<Vec<u8>> {
    let value = get(vm, r, STATE)?;
    let size = match vm.heap.get(value.as_object()?)? {
        ObjectData::Array { elements, .. } => elements.len(),
        _ => return Err(invalid("compression state is not an array").into()),
    };
    charge(vm, size as u64)?;
    Ok(vm.io_bytes(&value)?)
}
fn limits(vm: &Runtime, prior: u64, decode: bool) -> codec::Limits {
    codec::Limits {
        max_output: if decode {
            vm.resource_limits()
                .max_decompressed_bytes_per_stream
                .unwrap_or(usize::MAX)
        } else {
            usize::MAX
        },
        max_work: prior.saturating_add(
            vm.config
                .max_steps
                .map(|n| n.saturating_sub(vm.steps))
                .unwrap_or(u64::MAX),
        ),
    }
}
fn charge(vm: &mut Runtime, work: u64) -> VmResult<()> {
    vm.steps = vm
        .steps
        .checked_add(work)
        .ok_or_else(|| Error::ResourceLimit("compression work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|n| vm.steps > n) {
        return Err(Error::ResourceLimit("compression work budget".into()).into());
    }
    vm.thread_safepoint()?;
    Ok(())
}
fn stream_call(
    vm: &mut Runtime,
    endpoint: Value,
    method: &str,
    params: &[TypeHandle],
    result: TypeHandle,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let owner = vm.builtin_type(STREAM);
    vm.async_interface_call(endpoint, owner, method, params, result, args)
}
fn array_type(vm: &mut Runtime) -> Result<TypeHandle> {
    vm.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)
}
fn write_endpoint(vm: &mut Runtime, r: &Value, data: &[u8]) -> VmResult<()> {
    if data.is_empty() {
        return Ok(());
    }
    let array = bytes(vm, data)?;
    let _root = vm.heap.root(array.as_object()?)?;
    let endpoint = get(vm, r, INNER)?;
    let ty = array_type(vm)?;
    stream_call(
        vm,
        endpoint,
        "Write",
        &[ty, TypeHandle::builtin(8), TypeHandle::builtin(8)],
        TypeHandle::builtin(1),
        &[array, Value::I32(0), Value::I32(data.len() as i32)],
    )?;
    Ok(())
}
fn ensure(vm: &Runtime, r: &Value, mode: Option<i32>) -> VmResult<()> {
    if number(vm, r, KIND)? == 1 {
        return brotli_stream::ensure(vm, r, mode);
    }
    if number(vm, r, OPEN)? == 0 {
        return Err(managed(
            "System.ObjectDisposedException",
            "Cannot access a closed stream.",
        )
        .into());
    }
    if number(vm, r, FAILED)? != 0 {
        return Err(managed(
            "System.IO.InvalidDataException",
            "Compression stream is in a failed state.",
        )
        .into());
    }
    if mode.is_some_and(|m| number(vm, r, MODE).ok() != Some(m)) {
        return Err(managed(
            "System.InvalidOperationException",
            "The compression mode does not permit this operation.",
        )
        .into());
    }
    Ok(())
}
fn enter(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    if number(vm, r, BUSY)? != 0 {
        return Err(managed(
            "System.InvalidOperationException",
            "An operation is already active on this stream.",
        )
        .into());
    }
    put(vm, r, &[(BUSY, Value::I32(1))])?;
    Ok(())
}
fn leave<T>(vm: &mut Runtime, r: &Value, result: VmResult<T>) -> VmResult<T> {
    // A throwing endpoint may already have advanced. Never replay or publish
    // uncertain output on the next call; disposal still closes owned endpoints.
    put(
        vm,
        r,
        &[
            (BUSY, Value::I32(0)),
            (FAILED, Value::I32(i32::from(result.is_err()))),
        ],
    )?;
    result
}
fn construct(
    vm: &mut Runtime,
    r: &Value,
    endpoint: Value,
    format: StreamFormat,
    compress: bool,
    level: u8,
    leave_open: bool,
) -> VmResult<()> {
    if matches!(endpoint, Value::Null) {
        return Err(arg(vm, "System.ArgumentNullException", "stream"));
    }
    let capability = if compress {
        "get_CanWrite"
    } else {
        "get_CanRead"
    };
    if stream_call(
        vm,
        endpoint.clone(),
        capability,
        &[],
        TypeHandle::builtin(2),
        &[],
    )?
    .ok_or_else(|| invalid("Stream capability returned void"))?
    .as_i32()?
        == 0
    {
        return Err(arg(vm, "System.ArgumentException", "stream"));
    }
    if format == StreamFormat::Brotli {
        return brotli_stream::construct(vm, r, endpoint, compress, level, leave_open);
    }
    let StreamFormat::Frame(format) = format else { unreachable!() };
    let state = if compress {
        FrameEncoder::new(format).save()
    } else {
        FrameDecoder::new(format).save()
    }
    .map_err(codec_error)?;
    let state = bytes(vm, &state)?;
    put(
        vm,
        r,
        &[
            (INNER, endpoint),
            (STATE, state),
            (MODE, Value::I32(i32::from(compress))),
            (LEVEL, Value::I32(i32::from(level))),
            (LEAVE, Value::I32(i32::from(leave_open))),
            (OPEN, Value::I32(1)),
            (BUSY, Value::I32(0)),
            (FAILED, Value::I32(0)),
            (EOF, Value::I32(0)),
            (INPUT_SEEN, Value::I32(0)),
            (STRICT, Value::I32(0)),
            (KIND, Value::I32(0)),
        ],
    )?;
    Ok(())
}
fn level(vm: &mut Runtime, n: i32) -> VmResult<u8> {
    match n {
        0 => Ok(2),
        1 => Ok(1),
        2 => Ok(0),
        3 => Ok(3),
        _ => Err(arg(
            vm,
            "System.ArgumentOutOfRangeException",
            "compressionLevel",
        )),
    }
}
pub(in crate::runtime) fn zip_deflate_stream(
    vm: &mut Runtime,
    endpoint: Value,
    compress: bool,
    compression_level: i32,
    leave_open: bool,
) -> VmResult<Value> {
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(endpoint.clone());
    let result = (|| {
        let level = level(vm, compression_level)?;
        let ty = vm.builtin_type(DEFLATE);
        let r = Value::Object(vm.heap.allocate(ObjectData::Instance {
            ty,
            fields: crate::value::FieldMap::new(),
        })?);
        vm.transient_roots.push(r.clone());
        construct(vm, &r, endpoint, StreamFormat::Frame(Format::Raw), compress, level, leave_open)?;
        put(vm, &r, &[(STRICT, Value::I32(1))])?;
        Ok(r)
    })();
    vm.transient_roots.truncate(mark);
    result
}
/// ZIP's bounded endpoint may have supplied a whole compressed chunk. This
/// reports the exact RFC1951 terminator position, rather than endpoint reads.
pub(in crate::runtime) fn zip_decode_status(
    vm: &Runtime,
    stream: &Value,
) -> VmResult<(bool, usize, usize)> {
    let state =
        FrameDecoder::restore(&vm.io_bytes(&get(vm, stream, STATE)?)?).map_err(codec_error)?;
    Ok((state.is_done(), state.consumed, state.total))
}
fn read_more(vm: &mut Runtime, r: &Value, state: &mut FrameDecoder) -> VmResult<()> {
    // A compact input buffer is reused within this operation. Each
    // callback's array is rooted independently of decoder host state.
    let capacity = 8192.min(vm.heap.resource_limits().max_array_elements.unwrap_or(8192));
    if capacity == 0 {
        return Err(Error::ResourceLimit(
            "compression input buffer requires positive capacity".into(),
        )
        .into());
    }
    vm.heap.check_array_allocation_for_type(
        &TypeHandle::builtin(5),
        capacity,
        1,
        &Value::I32(0),
    )?;
    let array = bytes(vm, &vec![0; capacity])?;
    let _root = vm.heap.root(array.as_object()?)?;
    let ty = array_type(vm)?;
    let n = stream_call(
        vm,
        get(vm, r, INNER)?,
        "Read",
        &[ty, TypeHandle::builtin(8), TypeHandle::builtin(8)],
        TypeHandle::builtin(8),
        &[array.clone(), Value::I32(0), Value::I32(capacity as i32)],
    )?
    .ok_or_else(|| invalid("Stream.Read returned void"))?
    .as_i32()?;
    if n < 0 || n as usize > capacity {
        return Err(managed(
            "System.IO.InvalidDataException",
            "Stream.Read returned an invalid count.",
        )
        .into());
    }
    if n == 0 {
        put(vm, r, &[(EOF, Value::I32(1))])?;
    } else {
        put(vm, r, &[(INPUT_SEEN, Value::I32(1))])?;
        state
            .feed(&vm.io_bytes(&array)?[..n as usize])
            .map_err(codec_error)?;
    }
    Ok(())
}
fn read(vm: &mut Runtime, r: &Value, max: usize) -> VmResult<Vec<u8>> {
    if number(vm, r, KIND)? == 1 { return brotli_stream::read(vm, r, max); }
    put(vm, r, &[(FAILED_OUTPUT, Value::Null)])?;
    ensure(vm, r, Some(0))?;
    enter(vm, r)?;
    let result = (|| {
        let max = max.min(8192);
        vm.heap
            .check_array_allocation_for_type(&TypeHandle::builtin(5), max, 1, &Value::I32(0))?;
        let mut state = FrameDecoder::restore(&load(vm, r)?).map_err(codec_error)?;
        if max == 0 {
            if state.wants_input() && number(vm, r, EOF)? == 0 {
                read_more(vm, r, &mut state)?;
            }
            if number(vm, r, EOF)? != 0 && number(vm, r, STRICT)? == 0 {
                let _ = strict_switch(vm)?;
            }
            save(vm, r, &state.save().map_err(codec_error)?)?;
            return Ok(Vec::new());
        }
        loop {
            // CLR permits a never-written compression stream to be empty. ZIP
            // opts into strict termination and cannot use this exception.
            if number(vm, r, EOF)? != 0
                && number(vm, r, INPUT_SEEN)? == 0
                && number(vm, r, STRICT)? == 0
            {
                let _ = strict_switch(vm)?;
                return Ok(Vec::new());
            }
            let prior = state.work;
            let l = limits(vm, prior, true);
            let chunk = state.read_policy(
                max,
                number(vm, r, EOF)? != 0,
                l,
                number(vm, r, STRICT)? != 0,
            );
            charge(vm, state.work - prior)?;
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(error) => {
                    if matches!(error, codec::CodecError::InvalidData(_))
                        && number(vm, r, STRICT)? == 0
                        && !state.failed_output.is_empty()
                    {
                        let output = bytes(vm, &state.failed_output)?;
                        put(vm, r, &[(FAILED_OUTPUT, output)])?;
                    }
                    return Err(codec_error(error));
                }
            };
            if state.is_truncated() && strict_switch(vm)? && number(vm, r, INPUT_SEEN)? != 0 {
                return Err(managed(
                    "System.IO.InvalidDataException",
                    "Truncated compressed data.",
                )
                .into());
            }
            if !chunk.bytes.is_empty() || chunk.done {
                save(vm, r, &state.save().map_err(codec_error)?)?;
                return Ok(chunk.bytes);
            }
            if !chunk.need_input {
                return Err(invalid("compression decoder made no progress").into());
            }
            read_more(vm, r, &mut state)?;
        }
    })();
    leave(vm, r, result)
}
fn read_buffered_byte(vm: &mut Runtime, r: &Value) -> VmResult<Option<u8>> {
    if number(vm, r, KIND)? == 1 { return brotli_stream::read(vm, r, 1).map(|v| v.first().copied()); }
    ensure(vm, r, Some(0))?;
    enter(vm, r)?;
    let result = (|| {
        let mut state = FrameDecoder::restore(&load(vm, r)?).map_err(codec_error)?;
        let prior = state.work;
        let l = limits(vm, prior, true);
        let chunk = state.read_policy(1, false, l, number(vm, r, STRICT)? != 0);
        charge(vm, state.work - prior)?;
        let chunk = chunk.map_err(codec_error)?;
        save(vm, r, &state.save().map_err(codec_error)?)?;
        Ok(chunk.bytes.first().copied())
    })();
    leave(vm, r, result)
}
fn write(vm: &mut Runtime, r: &Value, input: &[u8]) -> VmResult<()> {
    if number(vm, r, KIND)? == 1 { return brotli_stream::write(vm, r, input); }
    ensure(vm, r, Some(1))?;
    enter(vm, r)?;
    let result = (|| {
        let mut state = FrameEncoder::restore(&load(vm, r)?).map_err(codec_error)?;
        let level = number(vm, r, LEVEL)? as u8;
        if input.is_empty() {
            let prior = state.work;
            let l = limits(vm, prior, false);
            let output = state.write(input, level, l);
            charge(vm, state.work - prior)?;
            write_endpoint(vm, r, &output.map_err(codec_error)?)?;
        }
        for chunk in input.chunks(8192) {
            let prior = state.work;
            let l = limits(vm, prior, false);
            let output = state.write(chunk, level, l);
            charge(vm, state.work - prior)?;
            let output = output.map_err(codec_error)?;
            write_endpoint(vm, r, &output)?;
        }
        save(vm, r, &state.save().map_err(codec_error)?)?;
        Ok(())
    })();
    leave(vm, r, result)
}
fn flush(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    if number(vm, r, KIND)? == 1 { return brotli_stream::flush(vm, r); }
    ensure(vm, r, None)?;
    if number(vm, r, MODE)? == 0 {
        return Ok(());
    }
    enter(vm, r)?;
    let result = (|| {
        let mut state = FrameEncoder::restore(&load(vm, r)?).map_err(codec_error)?;
        let prior = state.work;
        let l = limits(vm, prior, false);
        let output = state.flush(l);
        charge(vm, state.work - prior)?;
        write_endpoint(vm, r, &output.map_err(codec_error)?)?;
        save(vm, r, &state.save().map_err(codec_error)?)?;
        stream_call(
            vm,
            get(vm, r, INNER)?,
            "Flush",
            &[],
            TypeHandle::builtin(1),
            &[],
        )?;
        Ok(())
    })();
    leave(vm, r, result)
}
fn dispose(vm: &mut Runtime, r: &Value, disposing: bool) -> VmResult<()> {
    if number(vm, r, KIND)? == 1 { return brotli_stream::dispose(vm, r, disposing); }
    if number(vm, r, OPEN)? == 0 {
        return Ok(());
    }
    enter(vm, r)?;
    let result = (|| {
        let result = if disposing && number(vm, r, MODE)? == 1 && number(vm, r, FAILED)? == 0 {
            (|| {
                let mut state = FrameEncoder::restore(&load(vm, r)?).map_err(codec_error)?;
                let prior = state.work;
                let l = limits(vm, prior, false);
                let output = state.finish(l);
                charge(vm, state.work - prior)?;
                write_endpoint(vm, r, &output.map_err(codec_error)?)?;
                Ok(())
            })()
        } else {
            Ok(())
        };
        let _exception_root = match &result {
            Err(Trap::Exception(error)) => Some(vm.heap.root(*error)?),
            _ => None,
        };
        if disposing && number(vm, r, LEAVE)? == 0 {
            stream_call(
                vm,
                get(vm, r, INNER)?,
                "Dispose",
                &[],
                TypeHandle::builtin(1),
                &[],
            )?;
        }
        result
    })();
    put(
        vm,
        r,
        &[
            (OPEN, Value::I32(0)),
            (BUSY, Value::I32(0)),
            (INNER, Value::Null),
            (STATE, Value::Null),
            (FAILED_OUTPUT, Value::Null),
        ],
    )?;
    result
}
fn shape(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<(Vec<String>, String)> {
    if !e.signature.has_this
        || e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.generic_arity != 0
        || args.len() != e.signature.params.len() + 1
        || !e.owner.generic_args.is_empty()
    {
        return Err(unsupported(e));
    }
    let private = e.assembly == usize::MAX
        && e.method_token.is_none()
        && e.method_args.len() == e.signature.params.len() + 1
        && e.signature
            .params
            .iter()
            .enumerate()
            .all(|(i, p)| *p == TypeSig::MVar(i as u32))
        && e.signature.return_type == TypeSig::MVar(e.signature.params.len() as u32);
    if !private
        && (!e.method_args.is_empty()
            || !e
                .signature
                .params
                .iter()
                .chain(std::iter::once(&e.signature.return_type))
                .all(|s| vm.linq_signature_type_kind(e, s, 0)))
    {
        return Err(unsupported(e));
    }
    fn canonical(vm: &Runtime, ty: &TypeHandle) -> bool {
        if let Some((element, _)) = vm.array_types.get(ty) {
            return canonical(vm, element);
        }
        if let Some((element, _)) = vm.compound_elements.get(ty) {
            return canonical(vm, element);
        }
        ty.is_builtin() && ty.generic_args.iter().all(|ty| canonical(vm, ty))
    }
    let mut names = Vec::new();
    for sig in e
        .signature
        .params
        .iter()
        .chain(std::iter::once(&e.signature.return_type))
    {
        let ty = vm.resolve_sig(e.assembly, sig, &[], &e.method_args)?;
        if !canonical(vm, &ty) {
            return Err(unsupported(e));
        }
        names.push(vm.type_name(&ty)?);
    }
    let result = names.pop().unwrap();
    Ok((names, result))
}
fn range(vm: &mut Runtime, array: &Value, off: &Value, count: &Value) -> VmResult<(usize, usize)> {
    if matches!(array, Value::Null) {
        return Err(arg(vm, "System.ArgumentNullException", "buffer"));
    }
    let offset = off.as_i32()?;
    let count = count.as_i32()?;
    if offset < 0 {
        return Err(arg(vm, "System.ArgumentOutOfRangeException", "offset"));
    }
    if count < 0 {
        return Err(arg(vm, "System.ArgumentOutOfRangeException", "count"));
    }
    let size = match vm.heap.get(array.as_object()?)? {
        ObjectData::Array {
            element_type,
            elements,
            lengths,
            lower_bounds,
        } if *element_type == TypeHandle::builtin(5)
            && lengths.len() == 1
            && lower_bounds == &[0] =>
        {
            elements.len()
        }
        _ => return Err(invalid("compression buffer must be byte[]").into()),
    };
    let offset = offset as usize;
    let count = count as usize;
    if offset > size || count > size - offset {
        return Err(arg(vm, "System.ArgumentOutOfRangeException", "count"));
    }
    Ok((offset, count))
}
fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    format: StreamFormat,
) -> VmResult<Option<Value>> {
    let (p, ret) = shape(vm, e, args)?;
    let r = &args[0];
    let actual = vm.value_type(r)?;
    let base = vm.collection_native_base(&actual)?;
    if self::format(&vm.base_type_name(&base)?) != Some(format) {
        return Err(invalid("compression receiver type does not match owner").into());
    }
    let p: Vec<&str> = p.iter().map(String::as_str).collect();
    match (e.name.as_str(), p.as_slice(), ret.as_str()) {
        (".ctor", [STREAM, MODE_TYPE] | [STREAM, MODE_TYPE, "System.Boolean"], "System.Void") => {
            if format == StreamFormat::Brotli && matches!(args[1], Value::Null) {
                return Err(arg(vm, "System.ArgumentNullException", "stream"));
            }
            let mode = args[2].as_i32()?;
            if mode != 0 && mode != 1 {
                return Err(arg(vm, "System.ArgumentException", "mode"));
            }
            construct(
                vm,
                r,
                args[1].clone(),
                format,
                mode == 1,
                2,
                args.get(3).is_some_and(|v| v.as_i32().ok() != Some(0)),
            )?;
            Ok(None)
        }
        (".ctor", [STREAM, LEVEL_TYPE] | [STREAM, LEVEL_TYPE, "System.Boolean"], "System.Void") => {
            if format == StreamFormat::Brotli && !(0..=3).contains(&args[2].as_i32()?) {
                if matches!(args[1], Value::Null) { return Err(arg(vm, "System.ArgumentNullException", "stream")); }
                let can_write = stream_call(vm, args[1].clone(), "get_CanWrite", &[], TypeHandle::builtin(2), &[])?
                    .ok_or_else(|| invalid("Stream.CanWrite returned void"))?.as_i32()?;
                return Err(arg(vm, "System.ArgumentException", if can_write == 0 { "stream" } else { "compressionLevel" }));
            }
            let level = level(vm, args[2].as_i32()?)?;
            construct(
                vm,
                r,
                args[1].clone(),
                format,
                true,
                level,
                args.get(3).is_some_and(|v| v.as_i32().ok() != Some(0)),
            )?;
            Ok(None)
        }
        ("get_CanRead" | "get_CanWrite", [], "System.Boolean") => {
            let mode = if e.name == "get_CanRead" { 0 } else { 1 };
            let active = number(vm, r, OPEN)? != 0 && number(vm, r, MODE)? == mode;
            let capable = if active {
                stream_call(
                    vm,
                    get(vm, r, INNER)?,
                    &e.name,
                    &[],
                    TypeHandle::builtin(2),
                    &[],
                )?
                .ok_or_else(|| invalid("Stream capability returned void"))?
                .as_i32()?
                    != 0
            } else {
                false
            };
            Ok(Some(Value::I32(i32::from(capable))))
        }
        ("get_CanSeek" | "get_CanTimeout", [], "System.Boolean") => Ok(Some(Value::I32(0))),
        ("get_BaseStream", [], STREAM) => Ok(Some(get(vm, r, INNER)?)),
        ("get_Length" | "get_Position", [], "System.Int64")
        | ("set_Position" | "SetLength", ["System.Int64"], "System.Void")
        | ("Seek", ["System.Int64", "System.IO.SeekOrigin"], "System.Int64") => Err(ns()),
        ("get_ReadTimeout" | "get_WriteTimeout", [], "System.Int32")
        | ("set_ReadTimeout" | "set_WriteTimeout", ["System.Int32"], "System.Void") => {
            Err(managed(
                "System.InvalidOperationException",
                "Timeouts are not supported.",
            )
            .into())
        }
        ("Dispose" | "Close", [], "System.Void") => {
            dispose(vm, r, true)?;
            Ok(None)
        }
        ("Dispose", ["System.Boolean"], "System.Void") => {
            dispose(vm, r, args[1].as_i32()? != 0)?;
            Ok(None)
        }
        ("Flush", [], "System.Void") => {
            flush(vm, r)?;
            Ok(None)
        }
        ("Read", ["System.Byte[]", "System.Int32", "System.Int32"], "System.Int32") => {
            let (offset, count) = range(vm, &args[1], &args[2], &args[3])?;
            let result = read(vm, r, count);
            let data = match &result {
                Ok(data) => data.clone(),
                Err(_) => match get(vm, r, FAILED_OUTPUT)? {
                    Value::Null => Vec::new(),
                    v => vm.io_bytes(&v)?,
                },
            };
            let ObjectData::Array { elements, .. } = vm.heap.get_mut(args[1].as_object()?)? else {
                unreachable!()
            };
            for (k, &byte) in data.iter().enumerate() {
                elements.set(offset + k, Value::I32(i32::from(byte)))?;
            }
            result.map(|data| Some(Value::I32(data.len() as i32)))
        }
        ("Write", ["System.Byte[]", "System.Int32", "System.Int32"], "System.Void") => {
            let (offset, count) = range(vm, &args[1], &args[2], &args[3])?;
            if count == 0 {
                write(vm, r, &[])?;
            }
            for start in (offset..offset + count).step_by(8192) {
                let end = (start + 8192).min(offset + count);
                let ObjectData::Array { elements, .. } = vm.heap.get(args[1].as_object()?)? else {
                    unreachable!()
                };
                let data = elements.slice_vec(start..end)?.into_iter()
                    .map(|v| v.as_i32().map(|b| b as u8))
                    .collect::<Result<Vec<_>>>()?;
                write(vm, r, &data)?;
            }
            Ok(None)
        }
        ("Read", ["System.Span`1[System.Byte]"], "System.Int32") => {
            vm.span_validate(&args[1])?;
            let _root = vm.span_root(&args[1])?;
            let (_, _, _, count) = vm.span_parts(&args[1])?;
            if vm.value_type(r)?.is_builtin() {
                let result = read(vm, r, count as usize);
                let data = match &result {
                    Ok(data) => data.clone(),
                    Err(_) => match get(vm, r, FAILED_OUTPUT)? {
                        Value::Null => Vec::new(),
                        v => vm.io_bytes(&v)?,
                    },
                };
                let values = data
                    .iter()
                    .map(|&b| Value::I32(i32::from(b)))
                    .collect::<Vec<_>>();
                vm.span_write_values(&args[1], 0, &values)?;
                return result.map(|data| Some(Value::I32(data.len() as i32)));
            }
            let count = (count as usize).min(8192);
            vm.heap.check_array_allocation_for_type(
                &TypeHandle::builtin(5),
                count,
                1,
                &Value::I32(0),
            )?;
            let array = bytes(vm, &vec![0; count])?;
            let _array = vm.heap.root(array.as_object()?)?;
            let ty = array_type(vm)?;
            let n = stream_call(
                vm,
                r.clone(),
                "Read",
                &[ty, TypeHandle::builtin(8), TypeHandle::builtin(8)],
                TypeHandle::builtin(8),
                &[array.clone(), Value::I32(0), Value::I32(count as i32)],
            )?
            .ok_or_else(|| invalid("Stream.Read returned void"))?
            .as_i32()?;
            if n < 0 || n as usize > count {
                return Err(managed(
                    "System.IO.IOException",
                    "Stream.Read returned an invalid count.",
                )
                .into());
            }
            let values = vm.array_elements(&array)?;
            vm.span_write_values(&args[1], 0, &values[..n as usize])?;
            Ok(Some(Value::I32(n)))
        }
        ("Write", ["System.ReadOnlySpan`1[System.Byte]"], "System.Void") => {
            vm.span_validate(&args[1])?;
            let _root = vm.span_root(&args[1])?;
            let (_, _, _, count) = vm.span_parts(&args[1])?;
            let builtin = vm.value_type(r)?.is_builtin();
            let mut start = 0i32;
            loop {
                let end = start.saturating_add(8192).min(count);
                let mut data = Vec::new();
                data.try_reserve_exact((end - start) as usize)
                    .map_err(|e| Error::ResourceLimit(e.to_string()))?;
                for index in start..end {
                    data.push(
                        vm.read_byref(&vm.span_element_address(&args[1], index)?)?
                            .as_i32()? as u8,
                    );
                }
                if builtin {
                    write(vm, r, &data)?;
                } else {
                    let array = bytes(vm, &data)?;
                    let _array = vm.heap.root(array.as_object()?)?;
                    let ty = array_type(vm)?;
                    stream_call(
                        vm,
                        r.clone(),
                        "Write",
                        &[ty, TypeHandle::builtin(8), TypeHandle::builtin(8)],
                        TypeHandle::builtin(1),
                        &[array, Value::I32(0), Value::I32(data.len() as i32)],
                    )?;
                }
                if end == count {
                    break;
                }
                start = end;
            }
            Ok(None)
        }
        ("ReadByte", [], "System.Int32") => {
            if format == StreamFormat::Brotli {
                let data = read(vm, r, 1)?;
                return Ok(Some(Value::I32(data.first().map_or(-1, |v| i32::from(*v)))));
            }
            if let Some(byte) = read_buffered_byte(vm, r)? {
                return Ok(Some(Value::I32(i32::from(byte))));
            }
            let array = bytes(vm, &[0])?;
            let _array = vm.heap.root(array.as_object()?)?;
            let ty = array_type(vm)?;
            let n = stream_call(
                vm,
                r.clone(),
                "Read",
                &[ty, TypeHandle::builtin(8), TypeHandle::builtin(8)],
                TypeHandle::builtin(8),
                &[array.clone(), Value::I32(0), Value::I32(1)],
            )?
            .ok_or_else(|| invalid("Stream.Read returned void"))?
            .as_i32()?;
            if n < 0 || n > 1 {
                return Err(managed(
                    "System.IO.IOException",
                    "Stream.Read returned an invalid count.",
                )
                .into());
            }
            Ok(Some(Value::I32(if n == 0 {
                -1
            } else {
                i32::from(vm.io_bytes(&array)?[0])
            })))
        }
        ("WriteByte", ["System.Byte"], "System.Void") => {
            let array = bytes(vm, &[args[1].as_i32()? as u8])?;
            let _array = vm.heap.root(array.as_object()?)?;
            let ty = array_type(vm)?;
            stream_call(
                vm,
                r.clone(),
                "Write",
                &[ty, TypeHandle::builtin(8), TypeHandle::builtin(8)],
                TypeHandle::builtin(1),
                &[array, Value::I32(0), Value::I32(1)],
            )?;
            Ok(None)
        }
        ("CopyTo", [STREAM] | [STREAM, "System.Int32"], "System.Void") => {
            if matches!(args[1], Value::Null) {
                return Err(arg(vm, "System.ArgumentNullException", "destination"));
            }
            let capacity = if args.len() == 3 {
                args[2].as_i32()?
            } else {
                81920
            };
            if capacity <= 0 {
                return Err(arg(vm, "System.ArgumentOutOfRangeException", "bufferSize"));
            }
            ensure(vm, r, None)?;
            if number(vm, r, MODE)? != 0 {
                return Err(ns());
            }
            let writable = stream_call(
                vm,
                args[1].clone(),
                "get_CanWrite",
                &[],
                TypeHandle::builtin(2),
                &[],
            )?
            .ok_or_else(|| invalid("Stream.CanWrite returned void"))?
            .as_i32()?;
            if writable == 0 {
                return Err(arg(vm, "System.ArgumentException", "destination"));
            }
            loop {
                // DeflateStream.CopyTo uses its inflater directly, including
                // on guest-derived streams; only the destination is virtual.
                let data = read(vm, r, capacity as usize)?;
                if data.is_empty() {
                    break;
                }
                let array = bytes(vm, &data)?;
                let _array = vm.heap.root(array.as_object()?)?;
                let ty = array_type(vm)?;
                stream_call(
                    vm,
                    args[1].clone(),
                    "Write",
                    &[ty, TypeHandle::builtin(8), TypeHandle::builtin(8)],
                    TypeHandle::builtin(1),
                    &[array, Value::I32(0), Value::I32(data.len() as i32)],
                )?;
            }
            if format != StreamFormat::Brotli && strict_switch(vm)? {
                let state = FrameDecoder::restore(&vm.io_bytes(&get(vm, r, STATE)?)?)
                    .map_err(codec_error)?;
                if !state.is_done() {
                    return Err(managed(
                        "System.IO.InvalidDataException",
                        "Truncated compressed data.",
                    )
                    .into());
                }
            }
            Ok(None)
        }
        _ => Err(unsupported(e)),
    }
}
impl Runtime {
    pub(in crate::runtime) fn compression_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let name = self.base_type_name(&e.owner).ok()?;
        let selected = if let Some(format) = format(&name) {
            format
        } else if matches!(name.as_str(), STREAM | "System.IDisposable")
            && e.signature.has_this
            && !args.is_empty()
        {
            let ty = self.value_type(&args[0]).ok()?;
            let base = self.collection_native_base(&ty).ok()?;
            format(&self.base_type_name(&base).ok()?)?
        } else {
            return None;
        };
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = call(self, e, args, selected);
        self.transient_roots.truncate(mark);
        Some(result)
    }
}
