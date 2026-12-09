use super::*;

fn stream_bytes(vm: &mut Runtime, stream: &Value) -> VmResult<Vec<u8>> {
    if matches!(stream, Value::Null) {
        return Err(managed("System.ArgumentNullException", "utf8Json").into());
    }
    let mut slots = Vec::new();
    reserve(&mut slots, 4096)?;
    slots.resize(4096, Value::I32(0));
    let buffer = Value::Object(vm.make_array(TypeHandle::builtin(5), slots)?);
    vm.transient_roots.push(buffer.clone());
    let ty = vm.builtin_type("System.IO.Stream");
    let mut bytes = Vec::new();
    loop {
        let result = reader::instance_call(
            vm,
            &ty,
            stream.clone(),
            "Read",
            vec![
                TypeSig::SzArray(Box::new(TypeSig::U1)),
                TypeSig::I4,
                TypeSig::I4,
            ],
            TypeSig::I4,
            vec![buffer.clone(), Value::I32(0), Value::I32(4096)],
        )?
        .ok_or_else(|| invalid("JSON stream Read returned void"))?
        .as_i32()?;
        if !(0..=4096).contains(&result) {
            return Err(managed(
                "System.IO.IOException",
                "Stream.Read returned an invalid count",
            )
            .into());
        }
        if result == 0 {
            break;
        }
        charge(vm, result as usize)?;
        let count = bytes
            .len()
            .checked_add(result as usize)
            .ok_or_else(|| invalid("JSON stream length overflow"))?;
        vm.heap.check_array_allocation_for_type(
            &TypeHandle::builtin(5),
            count,
            1,
            &Value::I32(0),
        )?;
        reserve(&mut bytes, result as usize)?;
        let ObjectData::Array { elements, .. } = vm.heap.get(buffer.as_object()?)? else {
            return Err(invalid("JSON stream buffer").into());
        };
        for value in elements.slice_vec(..result as usize)? {
            bytes.push(value.as_i32()? as u8);
        }
    }
    Ok(bytes)
}

fn write_stream(vm: &mut Runtime, stream: Value, bytes: &[u8]) -> VmResult<()> {
    if matches!(stream, Value::Null) {
        return Err(managed("System.ArgumentNullException", "utf8Json").into());
    }
    let ty = vm.builtin_type("System.IO.Stream");
    for bytes in bytes.chunks(4096) {
        let mut values = Vec::new();
        reserve(&mut values, bytes.len())?;
        values.extend(bytes.iter().map(|b| Value::I32(i32::from(*b))));
        let buffer = Value::Object(vm.make_array(TypeHandle::builtin(5), values)?);
        vm.transient_roots.push(buffer.clone());
        reader::instance_call(
            vm,
            &ty,
            stream.clone(),
            "Write",
            vec![
                TypeSig::SzArray(Box::new(TypeSig::U1)),
                TypeSig::I4,
                TypeSig::I4,
            ],
            TypeSig::Void,
            vec![buffer, Value::I32(0), Value::I32(bytes.len() as i32)],
        )?;
    }
    Ok(())
}

fn input(vm: &mut Runtime, value: &Value, kind: &str) -> VmResult<Vec<u16>> {
    if kind == "System.IO.Stream" {
        let bytes = stream_bytes(vm, value)?;
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| managed("System.Text.Json.JsonException", "invalid JSON UTF8"))?;
        let mut units = Vec::new();
        reserve(&mut units, text.len())?;
        units.extend(text.encode_utf16());
        return Ok(units);
    }
    if kind == "System.ReadOnlySpan`1[System.Char]" {
        let (ty, _, _, _) = vm.span_parts(value)?;
        if ty.generic_args != [TypeHandle::builtin(3)] {
            return Err(invalid("JSON input Char span").into());
        }
        let units = vm.span_char_text(value)?;
        if char::decode_utf16(units.iter().copied()).any(|c| c.is_err()) {
            return Err(managed(
                "System.ArgumentException",
                "JSON input contains invalid UTF16",
            )
            .into());
        }
        return Ok(units);
    }
    Ok(dom::input(vm, value, kind).map_err(|error| match error {
        Error::Managed { type_name, .. } if type_name == "System.Text.Json.JsonReaderException" => {
            managed("System.Text.Json.JsonException", "invalid JSON UTF8")
        }
        other => other,
    })?)
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[&str],
    result: &str,
) -> VmResult<Option<Value>> {
    if e.signature.has_this || e.method_args.len() > 1 {
        return Err(unsupported(e));
    }
    let generic = e.method_args.len() == 1;
    if matches!(
        e.name.as_str(),
        "Serialize" | "SerializeToUtf8Bytes" | "SerializeToElement" | "SerializeToDocument"
    ) {
        let stream = params.first() == Some(&"System.IO.Stream");
        let offset = usize::from(stream);
        if stream && (e.name != "Serialize" || result != "System.Void") {
            return Err(unsupported(e));
        }
        let expected = match e.name.as_str() {
            "Serialize" => {
                if stream {
                    "System.Void"
                } else {
                    "System.String"
                }
            }
            "SerializeToUtf8Bytes" => "System.Byte[]",
            "SerializeToElement" => ELEMENT,
            _ => DOCUMENT,
        };
        if result != expected {
            return Err(unsupported(e));
        }
        let (ty, options_value) = if generic {
            if params.len() != offset + 2
                || params[offset + 1] != OPTIONS
                || e.signature.params[offset] != TypeSig::MVar(0)
            {
                return Err(unsupported(e));
            }
            (e.method_args[0].clone(), args[offset + 1].clone())
        } else {
            if params.len() != offset + 3
                || params[offset..] != ["System.Object", "System.Type", OPTIONS]
            {
                return Err(unsupported(e));
            }
            if matches!(args[offset + 1], Value::Null) {
                return Err(managed("System.ArgumentNullException", "inputType").into());
            }
            (
                vm.reflected_type(&args[offset + 1])?,
                args[offset + 2].clone(),
            )
        };
        if stream && matches!(args[0], Value::Null) {
            return Err(managed("System.ArgumentNullException", "utf8Json").into());
        }
        if !generic && !matches!(args[offset], Value::Null) {
            let actual = vm.value_type(&args[offset])?;
            let target = vm.nullable_inner(&ty)?.unwrap_or_else(|| ty.clone());
            if !vm.type_assignable(&actual, &target)? {
                return Err(managed(
                    "System.ArgumentException",
                    "inputType is not compatible with the supplied value",
                )
                .into());
            }
        }
        if !generic
            && matches!(args[offset], Value::Null)
            && vm.is_value_type(&ty)?
            && vm.nullable_inner(&ty)?.is_none()
        {
            return Err(managed(
                "System.Text.Json.JsonException",
                "A null object cannot be serialized as the requested non-nullable value type",
            )
            .into());
        }
        let value = if !generic && vm.is_value_type(&ty)? {
            vm.unbox_for_type(args[offset].clone(), &ty)?
        } else {
            args[offset].clone()
        };
        if !vm.value_fits(&value, &ty)? {
            return Err(managed(
                "System.ArgumentException",
                "inputType is not compatible with the supplied value",
            )
            .into());
        }
        let options = options::read(vm, &options_value, true)?;
        let text = writer::encode(vm, value, ty, options)?;
        return match e.name.as_str() {
            "Serialize" if stream => {
                write_stream(vm, args[0].clone(), text.as_bytes())?;
                Ok(None)
            }
            "Serialize" => Ok(Some(ascii(vm, &text)?)),
            "SerializeToUtf8Bytes" => {
                let mut bytes = Vec::new();
                reserve(&mut bytes, text.len())?;
                bytes.extend(text.bytes().map(|b| Value::I32(i32::from(b))));
                Ok(Some(Value::Object(
                    vm.make_array(TypeHandle::builtin(5), bytes)?,
                )))
            }
            _ => {
                let units: Vec<_> = text.encode_utf16().collect();
                let doc = dom::document(
                    vm,
                    &units,
                    parser::ParseOptions {
                        max_depth: usize::MAX,
                        ..Default::default()
                    },
                )?;
                Ok(Some(if e.name == "SerializeToElement" {
                    dom::element(vm, doc, 0)
                } else {
                    doc
                }))
            }
        };
    }
    if e.name != "Deserialize" {
        return Err(unsupported(e));
    }
    let input_kind = params.first().copied().ok_or_else(|| unsupported(e))?;
    if !matches!(
        input_kind,
        "System.String"
            | "System.ReadOnlySpan`1[System.Char]"
            | "System.ReadOnlySpan`1[System.Byte]"
            | "System.IO.Stream"
            | ELEMENT
            | DOCUMENT
    ) {
        return Err(unsupported(e));
    }
    let (ty, options_value) = if generic {
        if params.len() != 2 || params[1] != OPTIONS || e.signature.return_type != TypeSig::MVar(0)
        {
            return Err(unsupported(e));
        }
        (e.method_args[0].clone(), args[1].clone())
    } else {
        if params.len() != 3 || params[1..] != ["System.Type", OPTIONS] || result != "System.Object"
        {
            return Err(unsupported(e));
        }
        if matches!(args[1], Value::Null) {
            return Err(managed("System.ArgumentNullException", "returnType").into());
        }
        (vm.reflected_type(&args[1])?, args[2].clone())
    };
    if matches!(args[0], Value::Null) {
        return Err(managed("System.ArgumentNullException", "json").into());
    }
    let options = options::read(vm, &options_value, true)?;
    let text = if input_kind == ELEMENT || input_kind == DOCUMENT {
        let element = if input_kind == DOCUMENT {
            dom::active(vm, &args[0])?;
            dom::element(vm, args[0].clone(), 0)
        } else {
            args[0].clone()
        };
        let (owner, _, node) = dom::node(vm, &element)?;
        dom::raw(vm, &owner, &node, false)?
    } else {
        input(vm, &args[0], input_kind)?
    };
    let document = dom::document(vm, &text, options.parse).map_err(|error| match error {
        Error::Managed { type_name, .. } if type_name == "System.Text.Json.JsonReaderException" => {
            managed("System.Text.Json.JsonException", "invalid JSON input")
        }
        other => other,
    })?;
    let element = dom::element(vm, document, 0);
    vm.transient_roots.push(element.clone());
    let value = reader::decode(vm, element, ty.clone(), options)?;
    Ok(Some(if generic {
        value
    } else {
        vm.box_for_type(value, &ty)?
    }))
}
