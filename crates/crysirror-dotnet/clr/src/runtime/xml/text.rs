//! Managed StringReader/StringWriter endpoints. Calls made through TextReader,
//! TextWriter and IDisposable use the same state and observe the same closing.
use super::*;
fn closed() -> Error {
    managed(
        "System.ObjectDisposedException",
        "Cannot access a closed reader or writer.",
    )
}
fn validate_buffer(vm: &Runtime, args: &[Value]) -> Result<(ObjectRef, usize, usize)> {
    if matches!(args[1], Value::Null) {
        return Err(null("buffer"));
    }
    let o = args[1].as_object()?;
    let ObjectData::Array {
        element_type,
        elements,
        ..
    } = vm.heap.get(o)?
    else {
        return Err(argument("buffer"));
    };
    if *element_type != TypeHandle::builtin(3) {
        return Err(argument("buffer"));
    }
    let start = usize::try_from(args[2].as_i32()?).map_err(|_| range("index"))?;
    let count = usize::try_from(args[3].as_i32()?).map_err(|_| range("count"))?;
    if start > elements.len() || count > elements.len() - start {
        return Err(argument("Offset and length exceed the buffer."));
    }
    Ok((o, start, count))
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    family: &str,
    p: &[String],
) -> VmResult<Option<Value>> {
    let r = &args[0];
    let writing = family == STRING_WRITER;
    if e.name == ".ctor" {
        set(vm, r, CLOSED, Value::I32(0))?;
        if !writing {
            if p != ["System.String"] {
                return Err(unsupported(e));
            }
            if matches!(args[1], Value::Null) {
                return Err(null("s").into());
            }
            vm.string_value(&args[1])?;
            set(vm, r, DATA, args[1].clone())?;
            set(vm, r, POSITION, Value::I32(0))?;
        } else {
            let builder = if p.first().is_some_and(|s| s == "System.Text.StringBuilder") {
                if matches!(args[1], Value::Null) {
                    return Err(null("sb").into());
                }
                args[1].clone()
            } else if p.is_empty() || p == ["System.IFormatProvider"] {
                let ty = vm.builtin_type("System.Text.StringBuilder");
                let b = Value::Object(vm.new_object(&ty)?);
                vm.transient_roots.push(b.clone());
                virtual_call(
                    vm,
                    &b,
                    "System.Text.StringBuilder",
                    ".ctor",
                    vec![],
                    TypeSig::Void,
                    &[],
                )?;
                b
            } else {
                return Err(unsupported(e));
            };
            set(vm, r, DATA, builder)?;
            let nl = string(vm, if cfg!(windows) { "\r\n" } else { "\n" })?;
            set(vm, r, NEWLINE, nl)?;
        }
        return Ok(None);
    }
    if matches!(e.name.as_str(), "Close" | "Dispose") && (p.is_empty() || p == ["System.Boolean"]) {
        set(vm, r, CLOSED, Value::I32(1))?;
        return Ok(None);
    }
    if writing {
        if e.name == "GetStringBuilder" && p.is_empty() {
            return Ok(Some(get(vm, r, DATA)?));
        }
        if e.name == "ToString" && p.is_empty() {
            let b = get(vm, r, DATA)?.as_object()?;
            let result = vm.string_builder_text(b)?;
            return Ok(Some(units(vm, result)?));
        }
        if e.name == "get_NewLine" && p.is_empty() {
            return Ok(Some(get(vm, r, NEWLINE)?));
        }
        if e.name == "set_NewLine" && p == ["System.String"] {
            let v = if matches!(args[1], Value::Null) {
                string(vm, if cfg!(windows) { "\r\n" } else { "\n" })?
            } else {
                args[1].clone()
            };
            set(vm, r, NEWLINE, v)?;
            return Ok(None);
        }
        if e.name == "Flush" && p.is_empty() {
            return Ok(None);
        }
        if e.name == "get_Encoding" && p.is_empty() {
            return Ok(Some(writer::encoding(vm, true)?));
        }
        if int(vm, r, CLOSED)? != 0 {
            return Err(closed().into());
        }
        if matches!(e.name.as_str(), "Write" | "WriteLine") {
            let mut output = match p {
                [] if e.name == "WriteLine" => vec![],
                [s] if s == "System.String" => {
                    if matches!(args[1], Value::Null) {
                        vec![]
                    } else {
                        vm.string_value(&args[1])?
                    }
                }
                [s] if s == "System.Char" => vec![args[1].as_i32()? as u16],
                [a, b, c] if a == "System.Char[]" && b == "System.Int32" && c == "System.Int32" => {
                    let (o, start, count) = validate_buffer(vm, args)?;
                    let ObjectData::Array { elements, .. } = vm.heap.get(o)? else {
                        unreachable!()
                    };
                    elements.slice_vec(start..start + count)?.into_iter()
                        .map(|v| v.as_i32().map(|i| i as u16))
                        .collect::<Result<Vec<_>>>()?
                }
                _ => return Err(unsupported(e)),
            };
            if e.name == "WriteLine" {
                output.extend(vm.string_value(&get(vm, r, NEWLINE)?)?);
            }
            let b = get(vm, r, DATA)?.as_object()?;
            let mut contents = vm.string_builder_text(b)?;
            work(vm, output.len())?;
            contents
                .try_reserve(output.len())
                .map_err(|_| Error::ResourceLimit("StringWriter capacity".into()))?;
            contents.extend(output);
            vm.set_string_builder_text(b, contents)?;
            return Ok(None);
        }
    } else {
        if int(vm, r, CLOSED)? != 0 {
            return Err(closed().into());
        }
        let input = vm.string_value(&get(vm, r, DATA)?)?;
        let mut pos = int(vm, r, POSITION)? as usize;
        match (e.name.as_str(), p.len()) {
            ("Read" | "Peek", 0) => {
                let result = input.get(pos).map_or(-1, |c| *c as i32);
                if e.name == "Read" && result >= 0 {
                    set(vm, r, POSITION, Value::I32((pos + 1) as i32))?;
                }
                return Ok(Some(Value::I32(result)));
            }
            ("ReadToEnd", 0) => {
                let result = units(vm, input[pos..].to_vec())?;
                set(vm, r, POSITION, Value::I32(input.len() as i32))?;
                return Ok(Some(result));
            }
            ("ReadLine", 0) => {
                if pos == input.len() {
                    return Ok(Some(Value::Null));
                }
                let start = pos;
                while pos < input.len() && !matches!(input[pos], 10 | 13) {
                    pos += 1;
                }
                let result = units(vm, input[start..pos].to_vec())?;
                if pos < input.len() {
                    let c = input[pos];
                    pos += 1;
                    if c == 13 && input.get(pos) == Some(&10) {
                        pos += 1;
                    }
                }
                set(vm, r, POSITION, Value::I32(pos as i32))?;
                return Ok(Some(result));
            }
            ("Read" | "ReadBlock", 3) if p == ["System.Char[]", "System.Int32", "System.Int32"] => {
                let (o, start, count) = validate_buffer(vm, args)?;
                let n = count.min(input.len() - pos);
                if let ObjectData::Array { elements, .. } = vm.heap.get_mut(o)? {
                    for (i, c) in input[pos..pos + n].iter().enumerate() {
                        elements.set(start + i, Value::I32(*c as i32))?;
                    }
                }
                set(vm, r, POSITION, Value::I32((pos + n) as i32))?;
                return Ok(Some(Value::I32(n as i32)));
            }
            _ => {}
        }
    }
    Err(unsupported(e))
}

pub(super) fn base_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    writing: bool,
) -> VmResult<Option<Value>> {
    let p = vm.external_key(e)?.parameter_types.clone();
    let owner = if writing {
        "System.IO.TextWriter"
    } else {
        "System.IO.TextReader"
    };
    valid_signature(vm, e, owner, &p)?;
    let r = &args[0];
    if e.name == ".ctor" && (p.is_empty() || writing && p == ["System.IFormatProvider"]) {
        if writing {
            let n = string(vm, if cfg!(windows) { "\r\n" } else { "\n" })?;
            set(vm, r, NEWLINE, n)?;
        }
        return Ok(None);
    }
    if e.name == "Dispose" && p == ["System.Boolean"] {
        return Ok(None);
    }
    if matches!(e.name.as_str(), "Close" | "Dispose") && p.is_empty() {
        virtual_call(
            vm,
            r,
            owner,
            "Dispose",
            vec![TypeSig::Bool],
            TypeSig::Void,
            &[Value::I32(1)],
        )?;
        return Ok(None);
    }
    if writing {
        if e.name == "Flush" && p.is_empty() {
            return Ok(None);
        }
        if e.name == "get_NewLine" && p.is_empty() {
            return Ok(Some(get(vm, r, NEWLINE)?));
        }
        if e.name == "set_NewLine" && p == ["System.String"] {
            let v = if matches!(args[1], Value::Null) {
                string(vm, if cfg!(windows) { "\r\n" } else { "\n" })?
            } else {
                args[1].clone()
            };
            set(vm, r, NEWLINE, v)?;
            return Ok(None);
        }
        if e.name == "Write" && p == ["System.Char"] {
            return Ok(None);
        }
        if matches!(e.name.as_str(), "Write" | "WriteLine") {
            let mut chars = match p.as_slice() {
                [] if e.name == "WriteLine" => vec![],
                [s] if s == "System.String" => {
                    if matches!(args[1], Value::Null) {
                        vec![]
                    } else {
                        vm.string_value(&args[1])?
                    }
                }
                [a, b, c] if a == "System.Char[]" && b == "System.Int32" && c == "System.Int32" => {
                    let (o, i, n) = validate_buffer(vm, args)?;
                    let ObjectData::Array { elements, .. } = vm.heap.get(o)? else {
                        unreachable!()
                    };
                    elements.slice_vec(i..i + n)?.into_iter()
                        .map(|v| v.as_i32().map(|i| i as u16))
                        .collect::<Result<Vec<_>>>()?
                }
                _ => return Err(unsupported(e)),
            };
            if e.name == "WriteLine" {
                chars.extend(vm.string_value(&get(vm, r, NEWLINE)?)?);
            }
            for c in chars {
                virtual_call(
                    vm,
                    r,
                    owner,
                    "Write",
                    vec![TypeSig::Char],
                    TypeSig::Void,
                    &[Value::I32(c as i32)],
                )?;
            }
            return Ok(None);
        }
    } else {
        if matches!(e.name.as_str(), "Read" | "Peek") && p.is_empty() {
            return Ok(Some(Value::I32(-1)));
        }
        if matches!(e.name.as_str(), "Read" | "ReadBlock")
            && p == ["System.Char[]", "System.Int32", "System.Int32"]
        {
            let (o, start, count) = validate_buffer(vm, args)?;
            let mut read = 0;
            while read < count {
                let ch = virtual_call(vm, r, owner, "Read", vec![], TypeSig::I4, &[])?
                    .ok_or_else(|| invalid("TextReader.Read returned void"))?
                    .as_i32()?;
                if ch < 0 {
                    break;
                }
                if let ObjectData::Array { elements, .. } = vm.heap.get_mut(o)? {
                    elements.set(start + read, Value::I32(ch))?;
                }
                read += 1;
            }
            return Ok(Some(Value::I32(read as i32)));
        }
        if e.name == "ReadToEnd" && p.is_empty() {
            let buffer =
                Value::Object(vm.make_array(TypeHandle::builtin(3), vec![Value::I32(0); 1024])?);
            vm.transient_roots.push(buffer.clone());
            let mut all = Vec::new();
            loop {
                let n = virtual_call(
                    vm,
                    r,
                    owner,
                    "Read",
                    vec![
                        TypeSig::SzArray(Box::new(TypeSig::Char)),
                        TypeSig::I4,
                        TypeSig::I4,
                    ],
                    TypeSig::I4,
                    &[buffer.clone(), Value::I32(0), Value::I32(1024)],
                )?
                .ok_or_else(|| invalid("TextReader.Read returned void"))?
                .as_i32()?;
                if !(0..=1024).contains(&n) {
                    return Err(invalid("TextReader returned an invalid count").into());
                }
                if n == 0 {
                    break;
                }
                work(vm, n as usize)?;
                if let ObjectData::Array { elements, .. } = vm.heap.get(buffer.as_object()?)? {
                    for c in elements.slice_vec(..n as usize)? {
                        all.push(c.as_i32()? as u16);
                    }
                }
            }
            return Ok(Some(units(vm, all)?));
        }
    }
    Err(unsupported(e))
}
