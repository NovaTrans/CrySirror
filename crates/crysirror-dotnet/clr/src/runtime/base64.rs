//! Convert's .NET 8 Base64 family. The scalar UTF-16 decoder and its
//! whitespace continuation preserve the CLR's observable partial writes.
//! MIT-licensed reference sources are retained in validation/dev28/base64-source.
use super::*;
pub(super) mod buffers;
const STRING: &str = "System.String";
const INT: &str = "System.Int32";
const BOOL: &str = "System.Boolean";
const BYTES: &str = "System.Byte[]";
const CHARS: &str = "System.Char[]";
const READ_BYTES: &str = "System.ReadOnlySpan`1[System.Byte]";
const READ_CHARS: &str = "System.ReadOnlySpan`1[System.Char]";
const WRITE_BYTES: &str = "System.Span`1[System.Byte]";
const WRITE_CHARS: &str = "System.Span`1[System.Char]";
const OPTIONS: &str = "System.Base64FormattingOptions";
const INT_REF: &str = "System.Int32&";
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn work(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(
            u64::try_from(count)
                .map_err(|_| Error::ResourceLimit("Base64 work overflow".into()))?,
        )
        .ok_or_else(|| Error::ResourceLimit("Base64 work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit("Base64 execution budget".into()));
    }
    Ok(())
}
fn argument(vm: &mut Runtime, kind: &str, param: &str) -> Trap {
    vm.completion_parameter_error(kind, param)
}
fn format_error() -> Trap {
    managed("System.FormatException","The input is not a valid Base-64 string as it contains a non-base 64 character, more than two padding characters, or an illegal character among the padding characters.").into()
}
fn missing() -> Trap {
    managed(
        "System.MissingMethodException",
        "Convert Base64 member signature differs from its declaration.",
    )
    .into()
}
fn whitespace(value: u16) -> bool {
    matches!(value, 9 | 10 | 13 | 32)
}
fn digit(value: u16) -> Option<u32> {
    Some(match value {
        65..=90 => u32::from(value - 65),
        97..=122 => u32::from(value - 71),
        48..=57 => u32::from(value + 4),
        43 => 62,
        47 => 63,
        _ => return None,
    })
}
fn output(vm: &mut Runtime, destination: &Value, value: i32) -> Result<()> {
    let Value::ByRef(address) = destination else {
        return Err(invalid("Base64 output count requires a managed reference"));
    };
    vm.write_byref(address, Value::I32(value))
}
fn span_type(vm: &mut Runtime, element: u32, readonly: bool) -> TypeHandle {
    let mut ty = vm.builtin_type(if readonly {
        "System.ReadOnlySpan`1"
    } else {
        "System.Span`1"
    });
    ty.generic_args = (vec![TypeHandle::builtin(element)]).into();
    ty
}
fn array_length(vm: &mut Runtime, value: &Value, element: u32, param: &str) -> VmResult<usize> {
    if matches!(value, Value::Null) {
        return Err(argument(vm, "System.ArgumentNullException", param));
    }
    match vm.heap.get(value.as_object()?)? {
        ObjectData::Array {
            element_type,
            lengths,
            lower_bounds,
            elements,
        } if *element_type == TypeHandle::builtin(element)
            && lengths.len() == 1
            && lower_bounds == &[0] =>
        {
            Ok(elements.len())
        }
        _ => Err(invalid("Base64 requires the declared vector array").into()),
    }
}
fn array_span(
    vm: &mut Runtime,
    value: &Value,
    element: u32,
    offset: usize,
    length: usize,
    readonly: bool,
) -> Result<Value> {
    let ty = span_type(vm, element, readonly);
    vm.span_from_array(&ty, value.clone(), offset as i32, Some(length as i32))
}
fn checked_span(
    vm: &mut Runtime,
    value: &Value,
    element: u32,
    readonly: bool,
) -> Result<(Value, usize)> {
    let value = vm.deref(value)?;
    vm.span_validate(&value)?;
    let (ty, _, _, length) = vm.span_parts(&value)?;
    if ty != span_type(vm, element, readonly) || length < 0 {
        return Err(invalid("Base64 span identity differs"));
    }
    Ok((value, length as usize))
}
fn range(
    vm: &mut Runtime,
    offset: &Value,
    length: &Value,
    total: usize,
    offset_name: &str,
) -> VmResult<(usize, usize)> {
    let n = length.as_i32()?;
    let o = offset.as_i32()?;
    if n < 0 {
        return Err(argument(vm, "System.ArgumentOutOfRangeException", "length"));
    }
    if o < 0 || n as usize > total || o as usize > total - n as usize {
        return Err(argument(
            vm,
            "System.ArgumentOutOfRangeException",
            offset_name,
        ));
    }
    Ok((o as usize, n as usize))
}
fn options(vm: &mut Runtime, value: Option<&Value>) -> VmResult<bool> {
    let n = value.map(Value::as_i32).transpose()?.unwrap_or(0);
    if !(0..=1).contains(&n) {
        return Err(argument(vm, "System.ArgumentException", "options"));
    }
    Ok(n == 1)
}
fn encoded_length(count: usize, lines: bool) -> Result<usize> {
    let plain = count
        .checked_add(2)
        .and_then(|n| n.checked_div(3))
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| {
            managed(
                "System.OutOfMemoryException",
                "Base64 output length overflow",
            )
        })?;
    let result = plain
        .checked_add(if lines && plain > 0 {
            ((plain - 1) / 76) * 2
        } else {
            0
        })
        .filter(|n| *n <= i32::MAX as usize)
        .ok_or_else(|| {
            managed(
                "System.OutOfMemoryException",
                "Base64 output length overflow",
            )
        })?;
    Ok(result)
}
fn encode(vm: &mut Runtime, span: &Value, lines: bool) -> VmResult<Vec<u16>> {
    let count = vm.span_parts(span)?.3 as usize;
    work(vm, count)?;
    let length = encoded_length(count, lines)?;
    work(vm, length)?;
    let (_, values) = vm.span_elements(span)?;
    let mut out = Vec::new();
    out.try_reserve_exact(length)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    let mut column = 0;
    for chunk in values.chunks(3) {
        if lines && column == 76 {
            out.extend([13, 10]);
            column = 0;
        }
        let a = chunk[0].as_i32()? as u8;
        let b = chunk.get(1).map(Value::as_i32).transpose()?.unwrap_or(0) as u8;
        let c = chunk.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) as u8;
        out.extend([
            u16::from(ALPHABET[(a >> 2) as usize]),
            u16::from(ALPHABET[(((a & 3) << 4) | (b >> 4)) as usize]),
            if chunk.len() > 1 {
                u16::from(ALPHABET[(((b & 15) << 2) | (c >> 6)) as usize])
            } else {
                61
            },
            if chunk.len() > 2 {
                u16::from(ALPHABET[(c & 63) as usize])
            } else {
                61
            },
        ]);
        column += 4;
    }
    Ok(out)
}

fn byte_at(vm: &mut Runtime, span: &Value, index: usize) -> Result<u8> {
    vm.read_byref(&vm.span_element_address(span, index as i32)?)
        .and_then(|value| value.as_i32())
        .map(|value| value as u8)
}

fn put_char(vm: &mut Runtime, destination: &Value, index: usize, value: u16) -> Result<()> {
    vm.span_write_values(destination, index, &[Value::I32(i32::from(value))])
}

fn encode_into(vm: &mut Runtime, input: &Value, destination: &Value, lines: bool) -> VmResult<()> {
    let count = vm.span_parts(input)?.3 as usize;
    work(vm, count)?;
    let length = encoded_length(count, lines)?;
    work(vm, length)?;
    if !lines && count >= 16 {
        return encode_packed_then_widen(vm, input, destination, count, length);
    }
    let mut target = 0;
    let mut column = 0;
    for source in (0..count).step_by(3) {
        if lines && column == 76 {
            put_char(vm, destination, target, 13)?;
            put_char(vm, destination, target + 1, 10)?;
            target += 2;
            column = 0;
        }
        // The scalar CLR loop rereads the actual input between char writes.
        // A MemoryMarshal byte/char alias can observe even this intra-group order.
        let first = byte_at(vm, input, source)? >> 2;
        put_char(vm, destination, target, u16::from(ALPHABET[first as usize]))?;
        let second = ((byte_at(vm, input, source)? & 3) << 4)
            | if source + 1 < count {
                byte_at(vm, input, source + 1)? >> 4
            } else {
                0
            };
        put_char(
            vm,
            destination,
            target + 1,
            u16::from(ALPHABET[second as usize]),
        )?;
        let third = if source + 1 < count {
            let index = ((byte_at(vm, input, source + 1)? & 15) << 2)
                | if source + 2 < count {
                    byte_at(vm, input, source + 2)? >> 6
                } else {
                    0
                };
            u16::from(ALPHABET[index as usize])
        } else {
            61
        };
        put_char(vm, destination, target + 2, third)?;
        let fourth = if source + 2 < count {
            u16::from(ALPHABET[(byte_at(vm, input, source + 2)? & 63) as usize])
        } else {
            61
        };
        put_char(vm, destination, target + 3, fourth)?;
        target += 4;
        column += 4;
    }
    Ok(())
}

fn encode_packed_then_widen(
    vm: &mut Runtime,
    input: &Value,
    destination: &Value,
    count: usize,
    length: usize,
) -> VmResult<()> {
    let bytes_type = span_type(vm, 5, false);
    let bytes = vm.memory_view_cast(
        destination,
        &TypeHandle::builtin(3),
        &TypeHandle::builtin(5),
        &bytes_type,
    )?;
    let mut source = 0;
    let mut target = 0;
    // The pinned .NET 8.0.22 default CoreLib ReadyToRun profile uses the
    // SSSE3 12-input/16-output block here, including on this AVX2 host.
    // Independent default/R2R-disabled probes and the MIT source snapshot
    // are retained in validation/dev28/base64-alias-source. No SIMD or JIT
    // is needed to preserve this observable batch-read/write ordering.
    while count - source >= 16 {
        let mut input_block = [0u8; 12];
        for (index, byte) in input_block.iter_mut().enumerate() {
            *byte = byte_at(vm, input, source + index)?;
        }
        let mut output_block = [0u8; 16];
        for (chunk, encoded) in input_block.chunks(3).zip(output_block.chunks_mut(4)) {
            encoded.copy_from_slice(&[
                ALPHABET[(chunk[0] >> 2) as usize],
                ALPHABET[(((chunk[0] & 3) << 4) | (chunk[1] >> 4)) as usize],
                ALPHABET[(((chunk[1] & 15) << 2) | (chunk[2] >> 6)) as usize],
                ALPHABET[(chunk[2] & 63) as usize],
            ]);
        }
        write_bytes(vm, &bytes, target, &output_block)?;
        source += 12;
        target += 16;
    }
    while source < count {
        let available = (count - source).min(3);
        let mut chunk = [0u8; 3];
        for (index, byte) in chunk[..available].iter_mut().enumerate() {
            *byte = byte_at(vm, input, source + index)?;
        }
        let encoded = [
            ALPHABET[(chunk[0] >> 2) as usize],
            ALPHABET[(((chunk[0] & 3) << 4) | (chunk[1] >> 4)) as usize],
            if available > 1 {
                ALPHABET[(((chunk[1] & 15) << 2) | (chunk[2] >> 6)) as usize]
            } else {
                b'='
            },
            if available > 2 {
                ALPHABET[(chunk[2] & 63) as usize]
            } else {
                b'='
            },
        ];
        write_bytes(vm, &bytes, target, &encoded)?;
        source += available;
        target += 4;
    }
    for index in (0..length).rev() {
        let byte = byte_at(vm, &bytes, index)?;
        put_char(vm, destination, index, u16::from(byte))?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum DecodeInput<'a> {
    Text(&'a [u16]),
    View {
        span: &'a Value,
        offset: usize,
        length: usize,
    },
}

impl<'a> DecodeInput<'a> {
    fn len(self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::View { length, .. } => length,
        }
    }
    fn at(self, vm: &mut Runtime, index: usize) -> Result<u16> {
        if index >= self.len() {
            return Err(invalid("Base64 input cursor outside its span"));
        }
        match self {
            Self::Text(text) => Ok(text[index]),
            Self::View { span, offset, .. } => Ok(vm
                .read_byref(&vm.span_element_address(span, (offset + index) as i32)?)?
                .as_i32()? as u16),
        }
    }
    fn advance(self, count: usize) -> Result<Self> {
        if count > self.len() {
            return Err(invalid("Base64 input consumption outside its span"));
        }
        Ok(match self {
            Self::Text(text) => Self::Text(&text[count..]),
            Self::View {
                span,
                offset,
                length,
            } => Self::View {
                span,
                offset: offset + count,
                length: length - count,
            },
        })
    }
    fn group(self, vm: &mut Runtime, offset: usize) -> Result<[u16; 4]> {
        Ok([
            self.at(vm, offset)?,
            self.at(vm, offset + 1)?,
            self.at(vm, offset + 2)?,
            self.at(vm, offset + 3)?,
        ])
    }
    fn only_whitespace(self, vm: &mut Runtime) -> Result<bool> {
        for index in 0..self.len() {
            if !whitespace(self.at(vm, index)?) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn quartet(input: &[u16], padding: bool) -> Option<([u8; 3], usize)> {
    let a = digit(input[0])?;
    let b = digit(input[1])?;
    let (c, d, n) = if padding && input[3] == 61 {
        if input[2] == 61 {
            (0, 0, 1)
        } else {
            (digit(input[2])?, 0, 2)
        }
    } else {
        (digit(input[2])?, digit(input[3])?, 3)
    };
    let bits = (a << 18) | (b << 12) | (c << 6) | d;
    Some(([(bits >> 16) as u8, (bits >> 8) as u8, bits as u8], n))
}
fn write_bytes(vm: &mut Runtime, destination: &Value, offset: usize, bytes: &[u8]) -> Result<()> {
    let values: Vec<_> = bytes.iter().map(|b| Value::I32(i32::from(*b))).collect();
    vm.span_write_values(destination, offset, &values)
}
fn decode_run(
    vm: &mut Runtime,
    input: DecodeInput<'_>,
    destination: &Value,
    offset: usize,
    capacity: usize,
) -> VmResult<(bool, usize, usize)> {
    if input.len() == 0 {
        return Ok((true, 0, 0));
    }
    let source_len = input.len() & !3;
    if source_len == 0 {
        return Ok((false, 0, 0));
    }
    let last = source_len - 4;
    let maximum = if capacity >= source_len / 4 * 3 {
        last
    } else {
        capacity / 3 * 4
    };
    let mut source = 0;
    let mut written = 0;
    while source < maximum {
        let Some((bytes, 3)) = quartet(&input.group(vm, source)?, false) else {
            return Ok((false, source, written));
        };
        write_bytes(vm, destination, offset + written, &bytes)?;
        written += 3;
        source += 4;
    }
    if maximum != last {
        return Ok((false, source, written));
    }
    let Some((bytes, count)) = quartet(&input.group(vm, last)?, true) else {
        return Ok((false, source, written));
    };
    if count > capacity - written {
        return Ok((false, source, written));
    }
    write_bytes(vm, destination, offset + written, &bytes[..count])?;
    written += count;
    source += 4;
    Ok((source_len == input.len(), source, written))
}
fn decode(
    vm: &mut Runtime,
    mut input: DecodeInput<'_>,
    destination: &Value,
    capacity: usize,
    out_count: Option<&Value>,
) -> VmResult<(bool, i32)> {
    let mut written = 0;
    let mut reported = 0;
    while input.len() != 0 {
        let (complete, consumed, count) =
            decode_run(vm, input, destination, written, capacity - written)?;
        written += count;
        reported = publish_decoded_count(vm, out_count, reported, count)?;
        if complete {
            return Ok((true, reported));
        }
        input = input.advance(consumed)?;
        if whitespace(input.at(vm, 0)?) {
            let mut skip = 0;
            while skip < input.len() && whitespace(input.at(vm, skip)?) {
                skip += 1;
            }
            input = input.advance(skip)?;
            if count % 3 != 0 && input.len() != 0 {
                return Ok((false, 0));
            }
        } else {
            let mut temporary = [0u16; 4];
            let mut count = 0;
            let mut consumed = 0;
            while consumed < input.len() {
                let unit = input.at(vm, consumed)?;
                consumed += 1;
                if !whitespace(unit) {
                    temporary[count] = unit;
                    count += 1;
                    if count == 4 {
                        break;
                    }
                }
            }
            if count % 4 != 0 {
                return Ok((false, 0));
            }
            let (complete, _, decoded) = decode_run(
                vm,
                DecodeInput::Text(&temporary[..count]),
                destination,
                written,
                capacity - written,
            )?;
            if !complete {
                return Ok((false, 0));
            }
            written += decoded;
            reported = publish_decoded_count(vm, out_count, reported, decoded)?;
            input = input.advance(consumed)?;
            if decoded % 3 != 0 {
                return Ok(if input.only_whitespace(vm)? {
                    (true, reported)
                } else {
                    (false, 0)
                });
            }
        }
    }
    Ok((true, reported))
}

fn publish_decoded_count(
    vm: &mut Runtime,
    destination: Option<&Value>,
    previous: i32,
    increment: usize,
) -> Result<i32> {
    // The public out parameter can itself alias the byte or char storage.
    // CLR updates it after each fast or whitespace-filtered segment, while
    // slicing the output by that segment's local count, not this public value.
    let previous = if let Some(destination) = destination {
        vm.deref(destination)?.as_i32()?
    } else {
        previous
    };
    let total = previous.wrapping_add(increment as i32);
    if let Some(destination) = destination {
        output(vm, destination, total)?;
    }
    Ok(total)
}
fn input_chars(vm: &mut Runtime, value: &Value, span: bool) -> VmResult<Vec<u16>> {
    if span {
        let (value, count) = checked_span(vm, value, 3, true)?;
        work(vm, count)?;
        return Ok(vm.span_char_text(&value)?);
    }
    if matches!(value, Value::Null) {
        return Err(argument(vm, "System.ArgumentNullException", "s"));
    }
    let count = match vm.heap.get(value.as_object()?)? {
        ObjectData::String(s) => s.len(),
        _ => return Err(invalid("Base64 requires a string").into()),
    };
    work(vm, count)?;
    Ok(vm.string_value(value)?)
}
fn decoded_length(input: &[u16]) -> VmResult<usize> {
    let useful = input.iter().filter(|c| **c > 32 && **c != 61).count();
    let padding = input.iter().filter(|c| **c == 61).count();
    if padding > 2 {
        return Err(format_error());
    }
    Ok(useful / 4 * 3
        + match padding {
            1 => 2,
            2 => 1,
            _ => 0,
        })
}
fn decode_array(vm: &mut Runtime, input: &[u16]) -> VmResult<Value> {
    let length = decoded_length(input)?;
    work(vm, length)?;
    let element = TypeHandle::builtin(5);
    vm.heap
        .check_array_allocation_for_type(&element, length, 1, &Value::I32(0))?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(length)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    values.resize(length, Value::I32(0));
    let object = vm.make_array(element, values)?;
    let _root = vm.heap.root(object)?;
    let value = Value::Object(object);
    let span = array_span(vm, &value, 5, 0, length, false)?;
    if !decode(vm, DecodeInput::Text(input), &span, length, None)?.0 {
        return Err(format_error());
    }
    Ok(value)
}
fn encoded_string(vm: &mut Runtime, span: &Value, lines: bool) -> VmResult<Value> {
    let count = vm.span_parts(span)?.3 as usize;
    let length = encoded_length(count, lines)?;
    work(vm, count)?;
    vm.heap.check_string_allocation(length)?;
    if count == 0 {
        if let Some(object) = vm.interned.get(&Vec::<u16>::new()) {
            return Ok(Value::Object(*object));
        }
        let object = vm.string_utf16(vec![])?;
        vm.interned.insert(vec![], object);
        return Ok(Value::Object(object));
    }
    let text = encode(vm, span, lines)?;
    Ok(Value::Object(vm.string_utf16(text)?))
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if vm.base_type_name(&e.owner).ok().as_deref() != Some("System.Convert")
        || !matches!(
            e.name.as_str(),
            "ToBase64String"
                | "ToBase64CharArray"
                | "TryToBase64Chars"
                | "FromBase64String"
                | "FromBase64CharArray"
                | "TryFromBase64String"
                | "TryFromBase64Chars"
        )
    {
        return None;
    }
    Some((|| {
        if e.signature.has_this
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 0
            || !e.method_args.is_empty()
            || !e.owner.generic_args.is_empty()
        {
            return Err(missing());
        }
        for sig in e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
        {
            if !super::random::signature_encoding(vm, e, sig)? {
                return Err(missing());
            }
        }
        let p = vm.external_key(e)?.parameter_types.clone();
        let result = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
        let ret = vm.type_name(&result)?;
        if e.name == "FromBase64String" && p == [STRING] && ret == BYTES {
            let input = input_chars(vm, &args[0], false)?;
            return Ok(Some(decode_array(vm, &input)?));
        }
        if e.name == "FromBase64CharArray" && p == [CHARS, INT, INT] && ret == BYTES {
            let total = array_length(vm, &args[0], 3, "inArray")?;
            let (offset, count) = range(vm, &args[1], &args[2], total, "offset")?;
            if total == 0 {
                return Ok(Some(vm.arr_empty(&TypeHandle::builtin(5))?));
            }
            work(vm, count)?;
            let span = array_span(vm, &args[0], 3, offset, count, true)?;
            let chars = vm.span_char_text(&span)?;
            return Ok(Some(decode_array(vm, &chars)?));
        }
        if matches!(
            e.name.as_str(),
            "TryFromBase64String" | "TryFromBase64Chars"
        ) && ret == BOOL
            && p == [
                if e.name == "TryFromBase64String" {
                    STRING
                } else {
                    READ_CHARS
                },
                WRITE_BYTES,
                INT_REF,
            ]
        {
            let text;
            let view;
            let input = if e.name == "TryFromBase64Chars" {
                let (span, length) = checked_span(vm, &args[0], 3, true)?;
                work(vm, length)?;
                view = span;
                DecodeInput::View {
                    span: &view,
                    offset: 0,
                    length,
                }
            } else {
                text = input_chars(vm, &args[0], false)?;
                DecodeInput::Text(&text)
            };
            let (destination, count) = checked_span(vm, &args[1], 5, false)?;
            output(vm, &args[2], 0)?;
            let (success, written) = decode(vm, input, &destination, count, Some(&args[2]))?;
            output(vm, &args[2], written)?;
            return Ok(Some(Value::I32(i32::from(success))));
        }
        if e.name == "ToBase64String" && ret == STRING {
            let (span, lines) = if p == [READ_BYTES, OPTIONS] {
                let (span, _) = checked_span(vm, &args[0], 5, true)?;
                (span, options(vm, Some(&args[1]))?)
            } else if p == [BYTES] || p == [BYTES, OPTIONS] {
                let length = array_length(vm, &args[0], 5, "inArray")?;
                let lines = options(vm, args.get(1))?;
                (array_span(vm, &args[0], 5, 0, length, true)?, lines)
            } else if p == [BYTES, INT, INT] || p == [BYTES, INT, INT, OPTIONS] {
                let total = array_length(vm, &args[0], 5, "inArray")?;
                let (offset, count) = range(vm, &args[1], &args[2], total, "offset")?;
                let lines = options(vm, args.get(3))?;
                (array_span(vm, &args[0], 5, offset, count, true)?, lines)
            } else {
                return Err(missing());
            };
            return Ok(Some(encoded_string(vm, &span, lines)?));
        }
        if e.name == "TryToBase64Chars"
            && p == [READ_BYTES, WRITE_CHARS, INT_REF, OPTIONS]
            && ret == BOOL
        {
            let lines = options(vm, Some(&args[3]))?;
            let (input, count) = checked_span(vm, &args[0], 5, true)?;
            let (destination, capacity) = checked_span(vm, &args[1], 3, false)?;
            let length = encoded_length(count, lines)?;
            if length > capacity {
                output(vm, &args[2], 0)?;
                return Ok(Some(Value::I32(0)));
            }
            encode_into(vm, &input, &destination, lines)?;
            output(vm, &args[2], length as i32)?;
            return Ok(Some(Value::I32(1)));
        }
        if e.name == "ToBase64CharArray"
            && ret == INT
            && (p == [BYTES, INT, INT, CHARS, INT] || p == [BYTES, INT, INT, CHARS, INT, OPTIONS])
        {
            let total = array_length(vm, &args[0], 5, "inArray")?;
            let capacity = array_length(vm, &args[3], 3, "outArray")?;
            let count = args[2].as_i32()?;
            let offset = args[1].as_i32()?;
            let dest = args[4].as_i32()?;
            for (n, param) in [(count, "length"), (offset, "offsetIn"), (dest, "offsetOut")] {
                if n < 0 {
                    return Err(argument(vm, "System.ArgumentOutOfRangeException", param));
                }
            }
            let lines = options(vm, args.get(5))?;
            if count as usize > total || offset as usize > total - count as usize {
                return Err(argument(
                    vm,
                    "System.ArgumentOutOfRangeException",
                    "offsetIn",
                ));
            }
            if total == 0 {
                return Ok(Some(Value::I32(0)));
            }
            let length = encoded_length(count as usize, lines)?;
            if length > capacity || dest as usize > capacity - length {
                return Err(argument(
                    vm,
                    "System.ArgumentOutOfRangeException",
                    "offsetOut",
                ));
            }
            if dest as usize == capacity {
                return Err(managed(
                    "System.IndexOutOfRangeException",
                    "Index was outside the bounds of the array.",
                )
                .into());
            }
            let input = array_span(vm, &args[0], 5, offset as usize, count as usize, true)?;
            let destination = array_span(vm, &args[3], 3, dest as usize, length, false)?;
            encode_into(vm, &input, &destination, lines)?;
            return Ok(Some(Value::I32(length as i32)));
        }
        Err(missing())
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource_limits::HeapResourceLimits;
    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/Dev28Base64Fixture.dll");

    #[test]
    fn base64_large_guest_calls_obey_work_budget_and_release_roots() {
        for stress in [false, true] {
            for method in ["ResourceEncode", "ResourceDecode"] {
                let mut vm = Runtime::with_config(RuntimeConfig {
                    gc_stress: stress,
                    max_steps: Some(5000),
                    ..Default::default()
                });
                let assembly = vm.load_assembly(FIXTURE).unwrap();
                let error = vm
                    .invoke_static(assembly, "Dev28Base64Fixtures.Cases", method, &[])
                    .unwrap_err();
                assert!(
                    matches!(error, Error::ResourceLimit(_)),
                    "{method}: {error:?}"
                );
                assert!(vm.frames.is_empty() && vm.transient_roots.is_empty());
                assert_eq!(vm.heap.stats().root_registrations, 0);
                let value = vm
                    .invoke_static(assembly, "Dev28Base64Fixtures.Cases", "NullString", &[])
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    vm.get_string(value.as_object().unwrap()).unwrap(),
                    "System.ArgumentNullException:s"
                );
            }
        }
    }

    #[test]
    fn base64_result_admission_precedes_managed_output_allocation() {
        let mut vm = Runtime::new();
        let source = vm
            .make_array(TypeHandle::builtin(5), vec![Value::I32(0); 32])
            .unwrap();
        let source_root = vm.heap.root(source).unwrap();
        let input = array_span(&mut vm, &Value::Object(source), 5, 0, 32, true).unwrap();
        vm.heap
            .set_resource_limits(HeapResourceLimits {
                max_array_elements: Some(32),
                max_string_code_units: Some(31),
                ..Default::default()
            })
            .unwrap();
        let before = vm.heap.resource_usage().unwrap();
        assert!(matches!(
            encoded_string(&mut vm, &input, false),
            Err(Trap::Error(Error::ResourceLimit(_)))
        ));
        assert_eq!(vm.heap.resource_usage().unwrap(), before);
        assert!(matches!(
            decode_array(&mut vm, &[65; 48]),
            Err(Trap::Error(Error::ResourceLimit(_)))
        ));
        assert_eq!(vm.heap.resource_usage().unwrap(), before);
        drop(source_root);
    }
}
