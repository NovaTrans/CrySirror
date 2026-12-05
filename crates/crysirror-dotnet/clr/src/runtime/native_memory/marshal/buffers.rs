//! Primitive-array and string marshaling through bounded native owners.
//! Every potentially failing check precedes publication of copied bytes/slots.
use super::*;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    match e.name.as_str() {
        "Copy" => Some(copy(vm, e, args)),
        "StringToHGlobalUni"
        | "StringToHGlobalAnsi"
        | "StringToCoTaskMemUni"
        | "StringToCoTaskMemUTF8"
        | "StringToCoTaskMemAnsi" => Some(string_to_native(vm, e, args)),
        "PtrToStringUni" | "PtrToStringUTF8" | "PtrToStringAnsi" => {
            Some(string_from_native(vm, e, args))
        }
        _ => None,
    }
}

fn copy(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let mut selected = None;
    for (array, scalar) in [
        ("System.Byte[]", NativeScalar::U8),
        ("System.Char[]", NativeScalar::U16),
        ("System.Int16[]", NativeScalar::I16),
        ("System.Int32[]", NativeScalar::I32),
        ("System.Int64[]", NativeScalar::I64),
        ("System.Single[]", NativeScalar::F32),
        ("System.Double[]", NativeScalar::F64),
        ("System.IntPtr[]", NativeScalar::NativeInt),
    ] {
        let to_native = shape(
            vm,
            e,
            args,
            &[array, "System.Int32", "System.IntPtr", "System.Int32"],
            "System.Void",
        );
        if to_native
            || shape(
                vm,
                e,
                args,
                &["System.IntPtr", array, "System.Int32", "System.Int32"],
                "System.Void",
            )
        {
            selected = Some((to_native, array, scalar));
            break;
        }
    }
    let (to_native, array_name, scalar) = selected.ok_or_else(|| unsupported(e))?;
    let array_index = if to_native { 0 } else { 1 };
    let pointer_index = if to_native { 2 } else { 0 };
    let start_index = if to_native { 1 } else { 2 };
    let array = match args[array_index] {
        Value::Null => {
            return Err(vm.completion_parameter_error(
                "System.ArgumentNullException",
                if to_native { "source" } else { "destination" },
            ))
        }
        Value::Object(object) => object,
        _ => return Err(invalid("Marshal.Copy array operand").into()),
    };
    let address = pointer(&args[pointer_index])?;
    if address == 0 {
        return Err(vm.completion_parameter_error(
            "System.ArgumentNullException",
            if to_native { "destination" } else { "source" },
        ));
    }
    let start = args[start_index].as_i32()?;
    let length = args[3].as_i32()?;
    if !to_native {
        if start < 0 {
            return Err(
                vm.completion_parameter_error("System.ArgumentOutOfRangeException", "startIndex")
            );
        }
        if length < 0 {
            return Err(
                vm.completion_parameter_error("System.ArgumentOutOfRangeException", "length")
            );
        }
    }
    let (element, count) = match vm.heap.get(array)? {
        ObjectData::Array {
            element_type,
            elements,
            ..
        } => (element_type.clone(), elements.len()),
        _ => return Err(invalid("Marshal.Copy requires an array").into()),
    };
    if element != vm.builtin_type(array_name.trim_end_matches("[]")) {
        return Err(invalid("Marshal.Copy element identity").into());
    }
    if start < 0
        || length < 0
        || (start as usize)
            .checked_add(length as usize)
            .is_none_or(|end| end > count)
    {
        return Err(managed(
            "System.ArgumentOutOfRangeException",
            "array slice exceeds bounds",
        )
        .into());
    }
    let start = start as usize;
    let length = length as usize;
    let layout = scalar.layout();
    let size = length
        .checked_mul(layout.size)
        .ok_or_else(|| invalid("Marshal.Copy byte count overflow"))?;
    vm.native_memory_validate(address, size)?;
    if to_native {
        let mut bytes = buffer(size)?;
        let ObjectData::Array { elements, .. } = vm.heap.get(array)? else {
            unreachable!()
        };
        for (value, raw) in elements.range_to_vec(start, length)?
            .iter()
            .zip(bytes.chunks_exact_mut(layout.size))
        {
            encode_native_value(&layout, value, raw)?;
        }
        // A snapshot also gives memmove behavior when an array's own pin is
        // the destination. No borrowed heap slot spans native publication.
        vm.native_memory_write(address, &bytes)?;
    } else {
        let bytes = vm.native_memory_read(address, size)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(length)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for raw in bytes.chunks_exact(layout.size) {
            let mut value = Value::Null;
            decode_native_value(&layout, raw, &mut value)?;
            values.push(value);
        }
        vm.heap.admit_array_value_update(array, start, &values)?;
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(array)? else {
            unreachable!()
        };
        elements.write_range(start, &values)?;

    }
    Ok(None)
}

fn string_to_native(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    if !shape(vm, e, args, &["System.String"], "System.IntPtr") {
        return Err(unsupported(e));
    }
    if args[0].is_null() {
        return Ok(Some(Value::NativeInt(0)));
    }
    let ansi = e.name.ends_with("Ansi");
    if ansi && !cfg!(unix) {
        return Err(Error::Unsupported(
            "ANSI marshaling requires a supported platform code page; UTF-8/UTF-16 are available"
                .into(),
        )
        .into());
    }
    let unicode = e.name.ends_with("Uni");
    let text = vm.string_value(&args[0])?;
    let kind = if e.name.contains("HGlobal") {
        AllocationKind::HGlobal
    } else {
        AllocationKind::CoTask
    };
    let mut bytes = if unicode {
        let length = text
            .len()
            .checked_add(1)
            .and_then(|n| n.checked_mul(2))
            .filter(|n| *n <= i32::MAX as usize)
            .ok_or_else(|| {
                vm.completion_parameter_error("System.ArgumentOutOfRangeException", "s")
            })?;
        let mut bytes = buffer(length)?;
        for (unit, raw) in text.iter().zip(bytes.chunks_exact_mut(2)) {
            raw.copy_from_slice(&unit.to_ne_bytes());
        }
        bytes
    } else {
        let mut encoded = String::from_utf16_lossy(&text).into_bytes();
        encoded
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        encoded.push(0);
        encoded
    };
    // CLR reserves an upper bound for UTF-8/ANSI. Preserve that valid native
    // range while publishing only the encoded bytes and explicit terminator.
    let capacity = if unicode {
        bytes.len()
    } else {
        text.len()
            .checked_add(1)
            .and_then(|n| n.checked_mul(3))
            .and_then(|n| n.checked_add(usize::from(!ansi)))
            .filter(|n| *n <= i32::MAX as usize)
            .ok_or_else(|| {
                vm.completion_parameter_error("System.ArgumentOutOfRangeException", "s")
            })?
    };
    let address = vm.allocate_native_memory(capacity, default_alignment(), kind)?;
    // The freshly owned allocation and immutable byte count have already been
    // admitted; this copy cannot fail after the allocation becomes live.
    vm.native_memory
        .allocations
        .get_mut(&address)
        .unwrap()
        .bytes_mut()[..bytes.len()]
        .copy_from_slice(&bytes);
    bytes.clear();
    Ok(Some(Value::NativeInt(address as isize)))
}

fn string_from_native(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let has_length = if shape(
        vm,
        e,
        args,
        &["System.IntPtr", "System.Int32"],
        "System.String",
    ) {
        true
    } else if shape(vm, e, args, &["System.IntPtr"], "System.String") {
        false
    } else {
        return Err(unsupported(e));
    };
    let address = pointer(&args[0])?;
    if address == 0 {
        if has_length {
            return Err(vm.completion_parameter_error("System.ArgumentNullException", "ptr"));
        }
        return Ok(Some(Value::Null));
    }
    let unicode = e.name.ends_with("Uni");
    if e.name.ends_with("Ansi") && !cfg!(unix) {
        return Err(Error::Unsupported(
            "ANSI marshaling requires a supported platform code page; UTF-8/UTF-16 are available"
                .into(),
        )
        .into());
    }
    let unit = if unicode { 2 } else { 1 };
    let bytes = if has_length {
        let length = args[1].as_i32()?;
        if length < 0 {
            return Err(vm.completion_parameter_error(
                "System.ArgumentOutOfRangeException",
                if e.name.ends_with("UTF8") {
                    "byteLen"
                } else {
                    "len"
                },
            ));
        }
        let length = length as usize;
        let bytes = length
            .checked_mul(unit)
            .ok_or_else(|| invalid("native string length overflow"))?;
        // UTF-8 needs at most one UTF-16 unit per byte. Admission of the exact
        // decoded length follows decoding, before publishing a managed object.
        if unicode {
            vm.heap.check_string_allocation(length)?;
        }
        vm.native_memory_read(address, bytes)?
    } else {
        vm.heap.check_string_allocation(0)?;
        // One UTF-16 code unit has at most three UTF-8 bytes (a supplementary
        // scalar uses four bytes for two units); malformed fallback obeys this
        // upper bound too. Exact decoded admission follows below.
        let maximum = vm
            .heap
            .resource_limits()
            .max_string_code_units
            .map(|count| count.saturating_mul(if unicode { 2 } else { 3 }));
        vm.native_terminated_memory(address, unit, maximum)?
    };
    let units = if unicode {
        bytes
            .chunks_exact(2)
            .map(|raw| u16::from_ne_bytes([raw[0], raw[1]]))
            .collect()
    } else {
        String::from_utf8_lossy(&bytes).encode_utf16().collect()
    };
    Ok(Some(Value::Object(vm.string_utf16(units)?)))
}
