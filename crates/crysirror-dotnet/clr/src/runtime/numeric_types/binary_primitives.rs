//! Endian operations on managed scalar words and checked span slices.
use super::*;

fn width(name: &str) -> Option<usize> {
    Some(match name {
        "System.SByte" | "System.Byte" => 1,
        "System.Int16" | "System.UInt16" | "System.Half" => 2,
        "System.Int32" | "System.UInt32" | "System.Single" => 4,
        "System.Int64" | "System.UInt64" | "System.Double" => 8,
        "System.Int128" | "System.UInt128" => 16,
        "System.IntPtr" | "System.UIntPtr" => (usize::BITS / 8) as usize,
        _ => return None,
    })
}
fn bits(vm: &Runtime, input: &Value, name: &str) -> Result<u128> {
    if let Some(kind) = Kind::from_name(name) {
        return Ok(operand(vm, input, kind)?.bits);
    }
    let input = vm.deref(input)?;
    Ok(match (name, input) {
        (
            "System.SByte" | "System.Byte" | "System.Int16" | "System.UInt16" | "System.Int32"
            | "System.UInt32",
            Value::I32(n),
        ) => n as u32 as u128,
        ("System.Int64" | "System.UInt64", Value::I64(n)) => n as u64 as u128,
        ("System.IntPtr" | "System.UIntPtr", Value::NativeInt(n)) => n as usize as u128,
        ("System.Single", Value::F32(n)) => u128::from(n.to_bits()),
        ("System.Double", Value::F64(n)) => u128::from(n.to_bits()),
        _ => return Err(invalid("BinaryPrimitives scalar payload")),
    })
}
fn scalar(vm: &mut Runtime, name: &str, bits: u128) -> Result<Value> {
    if let Some(kind) = Kind::from_name(name) {
        return Ok(value(vm, Number { kind, bits }));
    }
    Ok(match name {
        "System.SByte" => Value::I32(bits as i8 as i32),
        "System.Byte" => Value::I32(bits as u8 as i32),
        "System.Int16" => Value::I32(bits as i16 as i32),
        "System.UInt16" => Value::I32(bits as u16 as i32),
        "System.Int32" | "System.UInt32" => Value::I32(bits as i32),
        "System.Int64" | "System.UInt64" => Value::I64(bits as i64),
        "System.IntPtr" | "System.UIntPtr" => Value::NativeInt(bits as isize),
        "System.Single" => Value::F32(f32::from_bits(bits as u32)),
        "System.Double" => Value::F64(f64::from_bits(bits as u64)),
        _ => return Err(invalid("BinaryPrimitives output scalar")),
    })
}
fn reverse(bits: u128, width: usize) -> u128 {
    let mut result = 0;
    for index in 0..width {
        result = (result << 8) | ((bits >> (8 * index)) & 255);
    }
    result
}
fn output(vm: &mut Runtime, input: &Value, name: &str) -> Result<ManagedByRef> {
    let Value::ByRef(address) = input else {
        return Err(invalid("BinaryPrimitives output requires byref"));
    };
    let expected = vm.builtin_type(name);
    vm.validate_memory_view_output(address, Some(&expected))?;
    let mut root = address;
    while let ManagedByRef::StructField { parent, .. } = root {
        root = parent;
    }
    if matches!(root, ManagedByRef::StringElement { .. })
        || matches!(root, ManagedByRef::Static(field) if field.owner.is_builtin())
    {
        return Err(invalid("BinaryPrimitives output is readonly"));
    }
    if let ManagedByRef::ArrayElement { array, .. } = address {
        let ObjectData::Array { element_type, .. } = vm.heap.get(*array)? else {
            return Err(invalid("BinaryPrimitives output array"));
        };
        if !element_type.is_builtin()
            || !element_type.generic_args.is_empty()
            || vm.base_type_name(element_type)? != name
        {
            return Err(invalid("BinaryPrimitives output element identity"));
        }
    }
    if let ManagedByRef::Boxed(object) = address {
        let ObjectData::Boxed { ty, .. } = vm.heap.get(*object)? else {
            return Err(invalid("BinaryPrimitives output box"));
        };
        if !ty.is_builtin() || !ty.generic_args.is_empty() || vm.base_type_name(ty)? != name {
            return Err(invalid("BinaryPrimitives output boxed identity"));
        }
    }
    bits(vm, &vm.read_byref(address)?, name)?;
    Ok(address.clone())
}
fn span_reverse(vm: &mut Runtime, args: &[Value], name: &str) -> VmResult<Option<Value>> {
    let width = width(name).ok_or_else(|| invalid("BinaryPrimitives reverse element width"))?;
    let element = vm.builtin_type(name).token;
    let source = text::view(vm, &args[0], element, false)?;
    let destination = text::view(vm, &args[1], element, true)?;
    if destination.length < source.length {
        return Err(vm.completion_parameter_error("System.ArgumentException", "destination"));
    }
    charge(
        vm,
        source
            .length
            .checked_mul(width)
            .ok_or_else(|| Error::ResourceLimit("endian span work overflow".into()))?,
    )?;
    // Snapshot transformed values before writing. Source and destination may
    // overlap through distinct managed views, and validation can fail late.
    let mut values = Vec::new();
    values
        .try_reserve_exact(source.length)
        .map_err(|_| managed("System.OutOfMemoryException", "endian span scratch"))?;
    for index in 0..source.length {
        let address = vm.span_element_address(&source.span, index as i32)?;
        let word = bits(vm, &vm.read_byref(&address)?, name)?;
        values.push(scalar(vm, name, reverse(word, width))?);
    }
    vm.span_write_values(&destination.span, 0, &values)?;
    Ok(None)
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let Some((p, result)) = dev19_schema(vm, e, args)? else {
        return Err(unsupported(e));
    };
    if e.signature.has_this || !e.owner.generic_args.is_empty() || !e.method_args.is_empty() {
        return Err(unsupported(e));
    }
    if e.name == "ReverseEndianness" {
        if p.len() == 1 {
            let count = width(&p[0]).ok_or_else(|| unsupported(e))?;
            charge(vm, count)?;
            let word = reverse(bits(vm, &args[0], &p[0])?, count);
            return Ok(Some(scalar(vm, &result, word)?));
        }
        let name = p[0]
            .strip_prefix("System.ReadOnlySpan`1[")
            .and_then(|p| p.strip_suffix(']'))
            .ok_or_else(|| unsupported(e))?;
        return span_reverse(vm, args, name);
    }
    let trying = e.name.starts_with("Try");
    let reading = e.name.starts_with("Read") || e.name.starts_with("TryRead");
    let big = e.name.ends_with("BigEndian");
    let name = if reading {
        if trying {
            p[1].strip_suffix('&').ok_or_else(|| unsupported(e))?
        } else {
            result.as_str()
        }
    } else {
        p[1].as_str()
    };
    let count = width(name).ok_or_else(|| unsupported(e))?;
    let output = if reading && trying {
        Some(output(vm, &args[1], name)?)
    } else {
        None
    };
    let view = text::view(vm, &args[0], 5, !reading)?;
    charge(vm, count)?;
    if view.length < count {
        if trying {
            if let Some(output) = output {
                let zero = scalar(vm, name, 0)?;
                vm.write_byref(&output, zero)?;
            }
            return Ok(Some(Value::I32(0)));
        }
        return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "length"));
    }
    if reading {
        let mut word = 0u128;
        for index in 0..count {
            let address = vm.span_element_address(&view.span, index as i32)?;
            let byte = vm.read_byref(&address)?.as_i32()? as u8;
            word |= u128::from(byte) << (8 * if big { count - 1 - index } else { index });
        }
        let result = scalar(vm, name, word)?;
        if let Some(output) = output {
            vm.write_byref(&output, result)?;
            Ok(Some(Value::I32(1)))
        } else {
            Ok(Some(result))
        }
    } else {
        let word = bits(vm, &args[1], name)?;
        let mut bytes = [0u16; 16];
        for (index, byte) in bytes[..count].iter_mut().enumerate() {
            *byte = ((word >> (8 * if big { count - 1 - index } else { index })) & 255) as u16;
        }
        text::write(vm, &view, &bytes[..count])?;
        Ok(trying.then_some(Value::I32(1)))
    }
}
