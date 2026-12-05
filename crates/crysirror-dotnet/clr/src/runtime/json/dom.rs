use super::*;

pub(super) fn document(
    vm: &mut Runtime,
    input: &[u16],
    options: parser::ParseOptions,
) -> Result<Value> {
    charge(vm, input.len().saturating_add(1))?;
    let nodes = parser::parse(input, options)?;
    let source = string(vm, input)?;
    vm.transient_roots.push(source.clone());
    let node_ty = vm.builtin_type(NODE);
    let mut values = Vec::new();
    reserve(&mut values, nodes.len())?;
    for node in nodes {
        charge(vm, 1)?;
        let text = if node.kind == 3 {
            string(vm, &node.text)?
        } else {
            Value::Null
        };
        vm.transient_roots.push(text.clone());
        let name = if let Some(name) = node.name {
            string(vm, &name)?
        } else {
            Value::Null
        };
        vm.transient_roots.push(name.clone());
        let mut indexes = Vec::new();
        reserve(&mut indexes, node.children.len())?;
        for index in node.children {
            indexes.push(Value::I32(
                i32::try_from(index).map_err(|_| range_error("JSON node count"))?,
            ));
        }
        let children = Value::Object(vm.make_array(TypeHandle::builtin(8), indexes)?);
        vm.transient_roots.push(children.clone());
        let value = record(
            &node_ty,
            &[
                (KIND, Value::I32(node.kind)),
                (
                    START,
                    Value::I32(
                        i32::try_from(node.start).map_err(|_| range_error("JSON input length"))?,
                    ),
                ),
                (
                    END,
                    Value::I32(
                        i32::try_from(node.end).map_err(|_| range_error("JSON input length"))?,
                    ),
                ),
                (
                    NAME_START,
                    Value::I32(
                        i32::try_from(node.name_start)
                            .map_err(|_| range_error("JSON input length"))?,
                    ),
                ),
                (TEXT, text),
                (NAME, name),
                (CHILDREN, children),
            ],
        );
        vm.transient_roots.push(value.clone());
        values.push(value);
    }
    let data = Value::Object(vm.make_array(node_ty, values)?);
    vm.transient_roots.push(data.clone());
    let ty = vm.builtin_type(DOCUMENT);
    Ok(Value::Object(
        vm.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: [(SOURCE, source), (DATA, data), (DISPOSED, Value::I32(0))]
                .into_iter()
                .map(|(k, v)| (field(&ty, k), v))
                .collect(),
        })?,
    ))
}

pub(super) fn element(vm: &mut Runtime, owner: Value, index: i32) -> Value {
    let ty = vm.builtin_type(ELEMENT);
    record(&ty, &[(OWNER, owner), (INDEX, Value::I32(index))])
}

pub(super) fn clone_document(vm: &mut Runtime, value: &Value) -> Result<Value> {
    let (owner, _, data) = node(vm, value)?;
    let text = raw(vm, &owner, &data, false)?;
    document(
        vm,
        &text,
        parser::ParseOptions {
            max_depth: usize::MAX,
            trailing: true,
            comments: true,
        },
    )
}

pub(super) fn active(vm: &Runtime, owner: &Value) -> Result<()> {
    if matches!(owner, Value::Null) {
        return Err(managed(
            "System.InvalidOperationException",
            "undefined JSON element",
        ));
    }
    if int(vm, owner, DISPOSED)? != 0 {
        return Err(managed("System.ObjectDisposedException", "JsonDocument"));
    }
    Ok(())
}

pub(super) fn node(vm: &Runtime, element: &Value) -> Result<(Value, i32, Value)> {
    let owner = get(vm, element, OWNER)?;
    active(vm, &owner)?;
    let index = int(vm, element, INDEX)?;
    let data = get(vm, &owner, DATA)?.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get(data)? else {
        return Err(invalid("JSON document node storage"));
    };
    let value = usize::try_from(index)
        .ok()
        .and_then(|i| elements.get(i))
        
        .ok_or_else(|| invalid("JSON element index"))?;
    Ok((owner, index, value))
}

pub(super) fn children(vm: &Runtime, node: &Value) -> Result<Vec<i32>> {
    let values = get(vm, node, CHILDREN)?.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get(values)? else {
        return Err(invalid("JSON children storage"));
    };
    let mut out = Vec::new();
    reserve(&mut out, elements.len())?;
    for value in elements.iter() {
        out.push(value.as_i32()?);
    }
    Ok(out)
}

fn children_len(vm: &Runtime, node: &Value) -> Result<usize> {
    let storage = get(vm, node, CHILDREN)?.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get(storage)? else {
        return Err(invalid("JSON children storage"));
    };
    Ok(elements.len())
}

fn child_at(vm: &Runtime, node: &Value, at: usize) -> Result<Option<i32>> {
    let storage = get(vm, node, CHILDREN)?.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get(storage)? else {
        return Err(invalid("JSON children storage"));
    };
    elements.get(at).map(|v| v.as_i32()).transpose()
}

pub(super) fn raw(vm: &Runtime, owner: &Value, node: &Value, property: bool) -> Result<Vec<u16>> {
    let source = get(vm, owner, SOURCE)?.as_object()?;
    let ObjectData::String(source) = vm.heap.get(source)? else {
        return Err(invalid("JSON source storage"));
    };
    let start = int(vm, node, if property { NAME_START } else { START })? as usize;
    let end = int(vm, node, END)? as usize;
    let slice = source
        .get(start..end)
        .ok_or_else(|| invalid("JSON source bounds"))?;
    let mut out = Vec::new();
    reserve(&mut out, slice.len())?;
    out.extend_from_slice(slice);
    Ok(out)
}

pub(super) fn require_kind(vm: &Runtime, node: &Value, kind: i32) -> Result<()> {
    if int(vm, node, KIND)? == kind {
        Ok(())
    } else {
        Err(managed(
            "System.InvalidOperationException",
            "JSON value kind does not support this operation",
        ))
    }
}

fn options(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[&str],
    result: &str,
) -> VmResult<Option<Value>> {
    if !e.signature.has_this || !e.method_args.is_empty() {
        return Err(unsupported(e));
    }
    let (token, ty) = match e.name.trim_start_matches("get_").trim_start_matches("set_") {
        "MaxDepth" => (MAX_DEPTH, "System.Int32"),
        "AllowTrailingCommas" => (TRAILING, "System.Boolean"),
        "CommentHandling" => (COMMENTS, "System.Text.Json.JsonCommentHandling"),
        _ => return Err(unsupported(e)),
    };
    if e.name.starts_with("get_") && params.is_empty() && result == ty {
        return Ok(Some(Value::I32(int(vm, &args[0], token)?)));
    }
    if e.name.starts_with("set_") && params == [ty] && result == "System.Void" {
        let value = args[1].as_i32()?;
        if token == MAX_DEPTH && value < 0 || token == COMMENTS && !(0..=1).contains(&value) {
            return Err(range_error("JSON document option value").into());
        }
        set(vm, &args[0], token, Value::I32(value))?;
        return Ok(None);
    }
    Err(unsupported(e))
}

pub(super) fn input(vm: &Runtime, value: &Value, kind: &str) -> Result<Vec<u16>> {
    if matches!(value, Value::Null) {
        return Err(managed("System.ArgumentNullException", "json"));
    }
    if kind == "System.String" {
        let text = vm.string_value(value)?;
        if char::decode_utf16(text.iter().copied()).any(|unit| unit.is_err()) {
            return Err(managed(
                "System.ArgumentException",
                "JSON input contains invalid UTF16",
            ));
        }
        return Ok(text);
    }
    let values = if kind == "System.Byte[]" {
        let values = vm.array_elements(value)?;
        if !values.is_empty() {
            let ObjectData::Array { element_type, .. } = vm.heap.get(value.as_object()?)? else {
                return Err(invalid("JSON UTF8 source"));
            };
            if *element_type != TypeHandle::builtin(5) {
                return Err(invalid("JSON UTF8 array element"));
            }
        }
        values
    } else if kind == "System.ReadOnlySpan`1[System.Byte]" {
        let (element, values) = vm.span_elements(value)?;
        if element != TypeHandle::builtin(5) {
            return Err(invalid("JSON input span element"));
        }
        values
    } else {
        return Err(Error::Unsupported(format!("JSON input {kind}")));
    };
    let mut bytes = Vec::new();
    reserve(&mut bytes, values.len())?;
    for value in values {
        bytes.push(value.as_i32()? as u8);
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| managed("System.Text.Json.JsonReaderException", "invalid JSON UTF8"))?;
    let mut units = Vec::new();
    reserve(&mut units, bytes.len())?;
    units.extend(text.encode_utf16());
    Ok(units)
}

pub(super) fn numeric(
    vm: &mut Runtime,
    element_value: &Value,
    name: &str,
) -> Result<Option<Value>> {
    let (owner, _, value) = node(vm, element_value)?;
    require_kind(vm, &value, 4)?;
    let text = String::from_utf16(&raw(vm, &owner, &value, false)?)
        .map_err(|_| invalid("JSON number is not ASCII"))?;
    numeric_text(vm, &text, name)
}

pub(super) fn numeric_text(vm: &mut Runtime, text: &str, name: &str) -> Result<Option<Value>> {
    charge(vm, text.len().saturating_add(1))?;
    Ok(match name {
        "Byte" => text.parse::<u8>().ok().map(|n| Value::I32(i32::from(n))),
        "SByte" => text.parse::<i8>().ok().map(|n| Value::I32(i32::from(n))),
        "Int16" => text.parse::<i16>().ok().map(|n| Value::I32(i32::from(n))),
        "UInt16" => text.parse::<u16>().ok().map(|n| Value::I32(i32::from(n))),
        "Int32" => text.parse::<i32>().ok().map(Value::I32),
        "UInt32" => text.parse::<u32>().ok().map(|n| Value::I32(n as i32)),
        "Int64" => text.parse::<i64>().ok().map(Value::I64),
        "UInt64" => text.parse::<u64>().ok().map(|n| Value::I64(n as i64)),
        "Single" => text.parse::<f32>().ok().map(Value::F32),
        "Double" => text.parse::<f64>().ok().map(Value::F64),
        "Decimal" => match vm.decimal_from_json_number(&text) {
            Ok(value) => Some(value),
            Err(Error::Managed { type_name, .. })
                if type_name == "System.OverflowException"
                    || type_name == "System.FormatException" =>
            {
                None
            }
            Err(error) => return Err(error),
        },
        _ => {
            return Err(Error::Unsupported(format!(
                "JSON numeric conversion {name}"
            )))
        }
    })
}

pub(super) fn display(vm: &Runtime, input: &Value) -> Result<Vec<u16>> {
    if matches!(get(vm, input, OWNER)?, Value::Null) {
        return Ok(Vec::new());
    }
    let (owner, _, value) = node(vm, input)?;
    Ok(match int(vm, &value, KIND)? {
        3 => {
            let text = vm.string_value(&get(vm, &value, TEXT)?)?;
            valid_utf16(&text)?;
            text
        }
        5 => "True".encode_utf16().collect(),
        6 => "False".encode_utf16().collect(),
        7 => Vec::new(),
        _ => raw(vm, &owner, &value, false)?,
    })
}

fn property_name(vm: &Runtime, value: &Value, kind: &str) -> Result<Vec<u16>> {
    match kind {
        "System.String" => {
            if matches!(value, Value::Null) {
                return Err(managed("System.ArgumentNullException", "propertyName"));
            }
            vm.string_value(value)
        }
        "System.ReadOnlySpan`1[System.Char]" => {
            let (ty, _, _, _) = vm.span_parts(value)?;
            if ty.generic_args != [TypeHandle::builtin(3)] {
                return Err(invalid("JSON Char span element"));
            }
            vm.span_char_text(value)
        }
        "System.ReadOnlySpan`1[System.Byte]" => input(vm, value, kind),
        _ => Err(Error::Unsupported(format!("JSON property text {kind}"))),
    }
}

fn element_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[&str],
    result: &str,
) -> VmResult<Option<Value>> {
    if !e.signature.has_this || !e.method_args.is_empty() {
        return Err(unsupported(e));
    }
    if e.name == "ToString" && params.is_empty() && result == "System.String" {
        return Ok(Some(string(vm, &display(vm, &args[0])?)?));
    }
    if e.name == "get_ValueKind" && params.is_empty() && result == "System.Text.Json.JsonValueKind"
    {
        if matches!(get(vm, &args[0], OWNER)?, Value::Null) {
            return Ok(Some(Value::I32(0)));
        }
        return Ok(Some(Value::I32(int(vm, &node(vm, &args[0])?.2, KIND)?)));
    }
    if e.name == "Clone" && params.is_empty() && result == ELEMENT {
        let (owner, _, value) = node(vm, &args[0])?;
        let text = raw(vm, &owner, &value, false)?;
        let cloned = document(
            vm,
            &text,
            parser::ParseOptions {
                max_depth: usize::MAX,
                trailing: true,
                comments: true,
            },
        )?;
        return Ok(Some(element(vm, cloned, 0)));
    }
    if let Some(suffix) = e
        .name
        .strip_prefix("Get")
        .or_else(|| e.name.strip_prefix("TryGet"))
    {
        if matches!(suffix, "DateTime" | "DateTimeOffset") {
            let target = format!("System.{suffix}");
            let try_get = e.name.starts_with("Try");
            if (!try_get && (!params.is_empty() || result != target))
                || (try_get && (params != [format!("{target}&")] || result != "System.Boolean"))
            {
                return Err(unsupported(e));
            }
            let address = if try_get {
                Some(out_ref(vm, &args[1], &target)?)
            } else {
                None
            };
            let (_, _, node) = node(vm, &args[0])?;
            require_kind(vm, &node, 3)?;
            let text = vm.string_value(&get(vm, &node, TEXT)?)?;
            charge(vm, text.len().saturating_add(1))?;
            let value = vm.json_time_parse(&target, &text)?;
            if let Some(address) = address {
                let success = value.is_some();
                let value = match value {
                    Some(value) => value,
                    None => {
                        let ty = vm.builtin_type(&target);
                        vm.default_value(&ty)?
                    }
                };
                vm.write_byref(&address, value)?;
                return Ok(Some(Value::I32(i32::from(success))));
            }
            return value.map(Some).ok_or_else(|| {
                managed(
                    "System.FormatException",
                    "JSON string cannot be represented by the requested date type",
                )
                .into()
            });
        }
        if matches!(
            suffix,
            "Byte"
                | "SByte"
                | "Int16"
                | "UInt16"
                | "Int32"
                | "UInt32"
                | "Int64"
                | "UInt64"
                | "Single"
                | "Double"
                | "Decimal"
        ) {
            let target = format!("System.{suffix}");
            let try_get = e.name.starts_with("Try");
            if (!try_get && (params.len() != 0 || result != target))
                || (try_get && (params != [format!("{target}&")] || result != "System.Boolean"))
            {
                return Err(unsupported(e));
            }
            let address = if try_get {
                Some(out_ref(vm, &args[1], &target)?)
            } else {
                None
            };
            let value = numeric(vm, &args[0], suffix)?;
            if try_get {
                let success = value.is_some();
                let value = match value {
                    Some(value) => value,
                    None => {
                        let ty = vm.builtin_type(&target);
                        vm.default_value(&ty)?
                    }
                };
                vm.write_byref(address.as_ref().unwrap(), value)?;
                return Ok(Some(Value::I32(i32::from(success))));
            }
            return value.map(Some).ok_or_else(|| {
                managed(
                    "System.FormatException",
                    "JSON number cannot be represented by the requested type",
                )
                .into()
            });
        }
    }
    let (owner, index, value) = node(vm, &args[0])?;
    let kind = int(vm, &value, KIND)?;
    match (e.name.as_str(), params, result) {
        ("GetBytesFromBase64", [], "System.Byte[]")
        | ("TryGetBytesFromBase64", ["System.Byte[]&"], "System.Boolean") => {
            let address = if e.name.starts_with("Try") {
                Some(out_ref(vm, &args[1], "System.Byte[]")?)
            } else {
                None
            };
            require_kind(vm, &value, 3)?;
            let decoded = writer::base64_decode(&vm.string_value(&get(vm, &value, TEXT)?)?)?;
            let success = decoded.is_some();
            let result = if let Some(bytes) = decoded {
                charge(vm, bytes.len())?;
                let mut values = Vec::new();
                reserve(&mut values, bytes.len())?;
                values.extend(bytes.into_iter().map(|byte| Value::I32(i32::from(byte))));
                Value::Object(vm.make_array(TypeHandle::builtin(5), values)?)
            } else {
                Value::Null
            };
            if e.name.starts_with("Try") {
                vm.write_byref(address.as_ref().unwrap(), result)?;
                Ok(Some(Value::I32(i32::from(success))))
            } else if success {
                Ok(Some(result))
            } else {
                Err(managed("System.FormatException", "JSON string is not valid Base64").into())
            }
        }
        ("GetRawText", [], "System.String") => {
            Ok(Some(string(vm, &raw(vm, &owner, &value, false)?)?))
        }
        ("GetString", [], "System.String") => {
            if kind == 7 {
                return Ok(Some(Value::Null));
            }
            require_kind(vm, &value, 3)?;
            let text = get(vm, &value, TEXT)?;
            valid_utf16(&vm.string_value(&text)?)?;
            Ok(Some(text))
        }
        ("ToString", [], "System.String") => {
            let text = match kind {
                3 => {
                    let text = get(vm, &value, TEXT)?;
                    valid_utf16(&vm.string_value(&text)?)?;
                    return Ok(Some(text));
                }
                5 => "True".encode_utf16().collect(),
                6 => "False".encode_utf16().collect(),
                7 => Vec::new(),
                _ => raw(vm, &owner, &value, false)?,
            };
            Ok(Some(string(vm, &text)?))
        }
        ("GetBoolean", [], "System.Boolean") if kind == 5 || kind == 6 => {
            Ok(Some(Value::I32(i32::from(kind == 5))))
        }
        ("GetBoolean", [], "System.Boolean") => Err(managed(
            "System.InvalidOperationException",
            "JSON value is not Boolean",
        )
        .into()),
        ("GetArrayLength", [], "System.Int32") => {
            require_kind(vm, &value, 2)?;
            Ok(Some(Value::I32(children_len(vm, &value)? as i32)))
        }
        ("get_Item", ["System.Int32"], ELEMENT) => {
            require_kind(vm, &value, 2)?;
            let at = usize::try_from(args[1].as_i32()?).ok();
            let at = match at {
                Some(at) => child_at(vm, &value, at)?,
                None => None,
            }
            .ok_or_else(|| managed("System.IndexOutOfRangeException", "JSON array index"))?;
            Ok(Some(element(vm, owner, at)))
        }
        ("EnumerateArray", [], ARRAY_ENUM) | ("EnumerateObject", [], OBJECT_ENUM) => {
            require_kind(vm, &value, if e.name == "EnumerateArray" { 2 } else { 1 })?;
            let ty = vm.builtin_type(result);
            Ok(Some(record(
                &ty,
                &[
                    (OWNER, owner),
                    (INDEX, Value::I32(index)),
                    (POSITION, Value::I32(-1)),
                ],
            )))
        }
        ("GetProperty" | "TryGetProperty", [input_kind, rest @ ..], _)
            if matches!(
                *input_kind,
                "System.String"
                    | "System.ReadOnlySpan`1[System.Char]"
                    | "System.ReadOnlySpan`1[System.Byte]"
            ) =>
        {
            let try_get = e.name == "TryGetProperty";
            if !try_get && (!rest.is_empty() || result != ELEMENT)
                || try_get
                    && (rest != &["System.Text.Json.JsonElement&"] || result != "System.Boolean")
            {
                return Err(unsupported(e));
            }
            let address = if try_get {
                Some(out_ref(vm, &args[2], ELEMENT)?)
            } else {
                None
            };
            let name = property_name(vm, &args[1], input_kind)?;
            require_kind(vm, &value, 1)?;
            let mut found = None;
            for position in (0..children_len(vm, &value)?).rev() {
                charge(vm, 1)?;
                let at = child_at(vm, &value, position)?
                    .ok_or_else(|| invalid("JSON property index"))?;
                let item = element(vm, owner.clone(), at);
                let (_, _, data) = node(vm, &item)?;
                let candidate = vm.string_value(&get(vm, &data, NAME)?)?;
                charge(vm, candidate.len())?;
                if candidate == name {
                    found = Some(item);
                    break;
                }
            }
            if try_get {
                let success = found.is_some();
                let ty = vm.builtin_type(ELEMENT);
                vm.write_byref(
                    address.as_ref().unwrap(),
                    found.unwrap_or_else(|| record(&ty, &[])),
                )?;
                Ok(Some(Value::I32(i32::from(success))))
            } else {
                found.map(Some).ok_or_else(|| {
                    managed(
                        "System.Collections.Generic.KeyNotFoundException",
                        "JSON property not found",
                    )
                    .into()
                })
            }
        }
        ("ValueEquals", [input_kind], "System.Boolean")
            if matches!(
                *input_kind,
                "System.String"
                    | "System.ReadOnlySpan`1[System.Char]"
                    | "System.ReadOnlySpan`1[System.Byte]"
            ) =>
        {
            if kind == 7 && matches!(args[1], Value::Null) {
                return Ok(Some(Value::I32(1)));
            }
            require_kind(vm, &value, 3)?;
            if matches!(args[1], Value::Null) {
                return Ok(Some(Value::I32(0)));
            }
            let text = property_name(vm, &args[1], input_kind)?;
            Ok(Some(Value::I32(i32::from(
                vm.string_value(&get(vm, &value, TEXT)?)? == text,
            ))))
        }
        _ => Err(unsupported(e)),
    }
}

fn enumerator(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner_name: &str,
    params: &[&str],
    result: &str,
) -> VmResult<Option<Value>> {
    if !e.signature.has_this || !e.method_args.is_empty() || !params.is_empty() {
        return Err(unsupported(e));
    }
    let owner = get(vm, &args[0], OWNER)?;
    let index = int(vm, &args[0], INDEX)?;
    let pos = int(vm, &args[0], POSITION)?;
    let ty = vm.builtin_type(owner_name);
    let element_ty = vm.builtin_type(if owner_name == ARRAY_ENUM {
        ELEMENT
    } else {
        PROPERTY
    });
    let element_name = if owner_name == ARRAY_ENUM {
        ELEMENT
    } else {
        PROPERTY
    };
    let generic_enumerator = format!("System.Collections.Generic.IEnumerator`1[{element_name}]");
    let declared = vm.base_type_name(&e.owner)?;
    let valid_slot = match e.name.as_str() {
        "GetEnumerator" => match declared.as_str() {
            name if name == owner_name => result == owner_name,
            "System.Collections.IEnumerable" => result == "System.Collections.IEnumerator",
            "System.Collections.Generic.IEnumerable`1" => result == generic_enumerator,
            _ => false,
        },
        "get_Current" => match declared.as_str() {
            name if name == owner_name => result == element_name,
            "System.Collections.IEnumerator" => result == "System.Object",
            "System.Collections.Generic.IEnumerator`1" => result == element_name,
            _ => false,
        },
        "MoveNext" | "Reset" => {
            declared == owner_name || declared == "System.Collections.IEnumerator"
        }
        "Dispose" => declared == owner_name || declared == "System.IDisposable",
        _ => false,
    };
    if !valid_slot {
        return Err(unsupported(e));
    }
    match (e.name.as_str(), result) {
        ("GetEnumerator", _)
            if result == owner_name
                || result == "System.Collections.IEnumerator"
                || result == generic_enumerator =>
        {
            let value = record(
                &ty,
                &[
                    (OWNER, owner),
                    (INDEX, Value::I32(index)),
                    (POSITION, Value::I32(-1)),
                ],
            );
            if result == owner_name {
                Ok(Some(value))
            } else {
                Ok(Some(Value::Object(
                    vm.heap.allocate(ObjectData::Boxed { ty, value })?,
                )))
            }
        }
        ("Dispose", "System.Void") => {
            set(vm, &args[0], OWNER, Value::Null)?;
            set(vm, &args[0], POSITION, Value::I32(-1))?;
            Ok(None)
        }
        ("Reset", "System.Void") => {
            set(vm, &args[0], POSITION, Value::I32(-1))?;
            Ok(None)
        }
        ("MoveNext", "System.Boolean") => {
            if matches!(owner, Value::Null) {
                return Ok(Some(Value::I32(0)));
            }
            let parent = element(vm, owner, index);
            let (_, _, data) = node(vm, &parent)?;
            let count = children_len(vm, &data)? as i32;
            let next = pos.saturating_add(1).min(count);
            set(vm, &args[0], POSITION, Value::I32(next))?;
            Ok(Some(Value::I32(i32::from(next < count))))
        }
        ("get_Current", _) if result == element_name || result == "System.Object" => {
            let current = if matches!(owner, Value::Null) {
                record(&element_ty, &[])
            } else {
                let parent = element(vm, owner.clone(), index);
                let (_, _, data) = node(vm, &parent)?;
                let child = match usize::try_from(pos).ok() {
                    Some(pos) => child_at(vm, &data, pos)?,
                    None => None,
                };
                if let Some(index) = child {
                    record(&element_ty, &[(OWNER, owner), (INDEX, Value::I32(index))])
                } else {
                    record(&element_ty, &[])
                }
            };
            if result == "System.Object" {
                Ok(Some(Value::Object(vm.heap.allocate(
                    ObjectData::Boxed {
                        ty: element_ty,
                        value: current,
                    },
                )?)))
            } else {
                Ok(Some(current))
            }
        }
        _ => Err(unsupported(e)),
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
    params: &[&str],
    result: &str,
) -> VmResult<Option<Value>> {
    match owner {
        DOCUMENT_OPTIONS => options(vm, e, args, params, result),
        DOCUMENT if e.method_args.is_empty() => {
            match (e.name.as_str(), e.signature.has_this, params, result) {
                ("Parse", false, ["System.String", DOCUMENT_OPTIONS], DOCUMENT) => {
                    let text = input(vm, &args[0], "System.String")?;
                    let options = parse_options(vm, &args[1])?;
                    Ok(Some(document(vm, &text, options)?))
                }
                ("get_RootElement", true, [], ELEMENT) => Ok(Some(element(vm, args[0].clone(), 0))),
                ("Dispose", true, [], "System.Void") => {
                    set(vm, &args[0], DISPOSED, Value::I32(1))?;
                    set(vm, &args[0], DATA, Value::Null)?;
                    set(vm, &args[0], SOURCE, Value::Null)?;
                    Ok(None)
                }
                _ => Err(unsupported(e)),
            }
        }
        ELEMENT => element_call(vm, e, args, params, result),
        ARRAY_ENUM | OBJECT_ENUM => enumerator(vm, e, args, owner, params, result),
        PROPERTY if e.signature.has_this && e.method_args.is_empty() => {
            let (owner, index, value) = node(vm, &args[0])?;
            match (e.name.as_str(), params, result) {
                ("get_Name", [], "System.String") => {
                    let name = get(vm, &value, NAME)?;
                    valid_utf16(&vm.string_value(&name)?)?;
                    Ok(Some(name))
                }
                ("get_Value", [], ELEMENT) => Ok(Some(element(vm, owner, index))),
                ("ToString", [], "System.String") => {
                    Ok(Some(string(vm, &raw(vm, &owner, &value, true)?)?))
                }
                ("NameEquals", [kind], "System.Boolean")
                    if matches!(
                        *kind,
                        "System.String"
                            | "System.ReadOnlySpan`1[System.Char]"
                            | "System.ReadOnlySpan`1[System.Byte]"
                    ) =>
                {
                    if matches!(args[1], Value::Null) {
                        return Ok(Some(Value::I32(0)));
                    }
                    let name = property_name(vm, &args[1], kind)?;
                    Ok(Some(Value::I32(i32::from(
                        vm.string_value(&get(vm, &value, NAME)?)? == name,
                    ))))
                }
                _ => Err(unsupported(e)),
            }
        }
        _ => Err(unsupported(e)),
    }
}
