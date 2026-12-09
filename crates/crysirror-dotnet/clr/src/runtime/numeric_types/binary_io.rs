use super::*;

pub(super) fn buffer(
    vm: &mut Runtime,
    input: &Value,
    offset: Option<&Value>,
    writable: bool,
) -> Result<text::View> {
    let length = if matches!(input, Value::Null) {
        0
    } else {
        match vm.heap.get(input.as_object()?)? {
            ObjectData::Array {
                element_type,
                elements,
                lengths,
                lower_bounds,
            } if *element_type == TypeHandle::builtin(5)
                && lengths == &[elements.len()]
                && lower_bounds == &[0] =>
            {
                elements.len()
            }
            _ => return Err(invalid("numeric binary array shape")),
        }
    };
    let start = offset.map(Value::as_i32).transpose()?.unwrap_or(0);
    if start < 0 || start as usize > length {
        return Err(managed("System.ArgumentOutOfRangeException", "start"));
    }
    let mut ty = vm.builtin_type(if writable {
        "System.Span`1"
    } else {
        "System.ReadOnlySpan`1"
    });
    ty.generic_args = (vec![TypeHandle::builtin(5)]).into();
    let span = vm.span_from_array(&ty, input.clone(), start, None)?;
    Ok(text::View {
        span,
        length: length - start as usize,
        element: 5,
    })
}
fn decode(kind: Kind, bytes: &[u8], unsigned: bool, big: bool) -> Option<Number> {
    let top = if big { bytes.first() } else { bytes.last() }
        .copied()
        .unwrap_or(0);
    let negative = !unsigned && top & 128 != 0;
    if kind == Kind::Unsigned && negative {
        return None;
    }
    let mut bits = 0u128;
    for index in 0..bytes.len() {
        let byte = bytes[if big { bytes.len() - index - 1 } else { index }];
        if index < 16 {
            bits |= u128::from(byte) << (index * 8);
        } else if byte != if negative { 255 } else { 0 } {
            return None;
        }
    }
    if negative && bytes.len() < 16 {
        bits |= u128::MAX << (bytes.len() * 8);
    }
    if kind == Kind::Signed && (bits >> 127 != 0) != negative {
        return None;
    }
    Some(Number { kind, bits })
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    kind: Kind,
    p: &[String],
    result: &str,
) -> Option<VmResult<Option<Value>>> {
    if kind == Kind::Half {
        return None;
    }
    let name = e.name.as_str();
    if !matches!(
        name,
        "GetByteCount"
            | "GetShortestBitLength"
            | "ReadBigEndian"
            | "ReadLittleEndian"
            | "TryReadBigEndian"
            | "TryReadLittleEndian"
            | "WriteBigEndian"
            | "WriteLittleEndian"
            | "TryWriteBigEndian"
            | "TryWriteLittleEndian"
    ) {
        return None;
    }
    Some((|| {
        let big = name.ends_with("BigEndian");
        let trying = name.starts_with("Try");
        if e.signature.has_this {
            let number = operand(vm, &args[0], kind)?;
            if p.is_empty() && result == "System.Int32" {
                let count = match name {
                    "GetByteCount" => 16,
                    "GetShortestBitLength" if kind == Kind::Signed && number.signed() < 0 => {
                        129 - (!number.bits).leading_zeros()
                    }
                    "GetShortestBitLength" => 128 - number.bits.leading_zeros(),
                    _ => return Err(unsupported(e)),
                };
                return Ok(Some(Value::I32(count as i32)));
            }
            let destination = if p.first().map(String::as_str) == Some("System.Span`1[System.Byte]")
            {
                text::view(vm, &args[1], 5, true)?
            } else if p.first().map(String::as_str) == Some("System.Byte[]") {
                buffer(vm, &args[1], args.get(2), true)?
            } else {
                return Err(unsupported(e));
            };
            let output = if trying {
                Some(output_ref(vm, &args[2], None)?)
            } else {
                None
            };
            let success = destination.length >= 16;
            if success {
                let mut bytes = [0u16; 16];
                for (index, byte) in bytes.iter_mut().enumerate() {
                    *byte =
                        ((number.bits >> (8 * if big { 15 - index } else { index })) & 255) as u16;
                }
                text::write(vm, &destination, &bytes)?;
            }
            if let Some(output) = output {
                vm.write_byref(&output, Value::I32(if success { 16 } else { 0 }))?;
                return Ok(Some(Value::I32(i32::from(success))));
            }
            if !success {
                return Err(managed("System.ArgumentException", "destination").into());
            }
            return Ok(Some(Value::I32(16)));
        }
        let output = if trying {
            Some(output_ref(vm, args.last().unwrap(), Some(kind))?)
        } else {
            None
        };
        let input = if p.first().map(String::as_str) == Some("System.ReadOnlySpan`1[System.Byte]") {
            text::view(vm, &args[0], 5, false)?
        } else if p.first().map(String::as_str) == Some("System.Byte[]") {
            buffer(
                vm,
                &args[0],
                if p.len() == 3 { args.get(1) } else { None },
                false,
            )?
        } else {
            return Err(unsupported(e));
        };
        let unsigned = args[if trying { 1 } else { args.len() - 1 }].as_i32()? != 0;
        charge(vm, input.length)?;
        let decoded = decode(kind, &text::bytes(vm, &input)?, unsigned, big);
        if let Some(output) = output {
            let number = value(vm, decoded.unwrap_or_else(|| Number::zero(kind)));
            vm.write_byref(&output, number)?;
            Ok(Some(Value::I32(i32::from(decoded.is_some()))))
        } else {
            Ok(Some(value(vm, decoded.ok_or_else(overflow)?)))
        }
    })())
}
