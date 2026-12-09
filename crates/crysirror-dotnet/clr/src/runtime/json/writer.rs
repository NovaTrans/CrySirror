use super::*;

fn append(vm: &mut Runtime, output: &mut String, text: &str) -> Result<()> {
    charge(vm, text.len().saturating_add(1))?;
    let size = output
        .len()
        .checked_add(text.len())
        .ok_or_else(|| Error::ResourceLimit("JSON output length overflow".into()))?;
    vm.heap.check_string_allocation(size)?;
    output
        .try_reserve(text.len())
        .map_err(|_| managed("System.OutOfMemoryException", "JSON output buffer"))?;
    output.push_str(text);
    Ok(())
}

fn quoted(vm: &mut Runtime, output: &mut String, text: &[u16]) -> Result<()> {
    append(vm, output, "\"")?;
    for point in char::decode_utf16(text.iter().copied()) {
        let point = point.unwrap_or(char::REPLACEMENT_CHARACTER);
        match point {
            '\\' => append(vm, output, "\\\\")?,
            '\n' => append(vm, output, "\\n")?,
            '\r' => append(vm, output, "\\r")?,
            '\t' => append(vm, output, "\\t")?,
            '\u{8}' => append(vm, output, "\\b")?,
            '\u{c}' => append(vm, output, "\\f")?,
            c if (' '..='~').contains(&c)
                && !matches!(c, '"' | '\'' | '&' | '+' | '<' | '>' | '`') =>
            {
                let mut bytes = [0; 4];
                append(vm, output, c.encode_utf8(&mut bytes))?;
            }
            c => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    append(vm, output, &format!("\\u{unit:04X}"))?;
                }
            }
        }
    }
    append(vm, output, "\"")
}

fn line(vm: &mut Runtime, output: &mut String, depth: usize, indent: bool) -> Result<()> {
    if indent {
        append(vm, output, "\n")?;
        for _ in 0..depth {
            append(vm, output, "  ")?;
        }
    }
    Ok(())
}

pub(super) fn float_text(text: String, precision: i32) -> String {
    let negative = text.starts_with('-');
    let unsigned = text.trim_start_matches('-');
    let decimal = unsigned.find('.').unwrap_or(unsigned.len()) as i32;
    let digits: String = unsigned.chars().filter(|c| *c != '.').collect();
    let leading = digits.bytes().take_while(|c| *c == b'0').count();
    if leading == digits.len() {
        return if negative { "-0".into() } else { "0".into() };
    }
    let exponent = decimal - leading as i32 - 1;
    if (-4..precision).contains(&exponent) {
        return text;
    }
    let significant = digits[leading..].trim_end_matches('0');
    let mut output = if negative {
        "-".to_owned()
    } else {
        String::new()
    };
    output.push(significant.as_bytes()[0] as char);
    if significant.len() > 1 {
        output.push('.');
        output.push_str(&significant[1..]);
    }
    output.push('E');
    output.push(if exponent < 0 { '-' } else { '+' });
    output.push_str(&format!("{:02}", exponent.abs()));
    output
}

pub(super) fn base64_encode(bytes: &[u8]) -> Result<String> {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    out.try_reserve(
        bytes
            .len()
            .checked_add(2)
            .and_then(|n| n.checked_div(3))
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| invalid("base64 length overflow"))?,
    )
    .map_err(|_| managed("System.OutOfMemoryException", "JSON base64 buffer"))?;
    for chunk in bytes.chunks(3) {
        let word = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(DIGITS[(word >> 18) as usize] as char);
        out.push(DIGITS[((word >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            DIGITS[((word >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            DIGITS[(word & 63) as usize] as char
        } else {
            '='
        });
    }
    Ok(out)
}

pub(super) fn base64_decode(text: &[u16]) -> Result<Option<Vec<u8>>> {
    let mut units = Vec::new();
    reserve(&mut units, text.len())?;
    for &unit in text {
        if !matches!(unit, 9 | 10 | 13 | 32) {
            units.push(unit);
        }
    }
    if units.len() % 4 != 0 {
        return Ok(None);
    }
    let mut out = Vec::new();
    reserve(&mut out, units.len() / 4 * 3)?;
    for (index, chunk) in units.chunks(4).enumerate() {
        let mut bits = 0u32;
        let mut padding = 0;
        for (at, &unit) in chunk.iter().enumerate() {
            let value = match unit {
                65..=90 => unit - 65,
                97..=122 => unit - 71,
                48..=57 => unit + 4,
                43 => 62,
                47 => 63,
                61 if at >= 2 && index + 1 == units.len() / 4 => {
                    padding += 1;
                    0
                }
                _ => return Ok(None),
            };
            if padding != 0 && unit != 61 {
                return Ok(None);
            }
            bits = (bits << 6) | u32::from(value);
        }
        out.push((bits >> 16) as u8);
        if padding < 2 {
            out.push((bits >> 8) as u8);
        }
        if padding == 0 {
            out.push(bits as u8);
        }
    }
    Ok(Some(out))
}

enum Job {
    Value(Value, TypeHandle, usize, options::Options),
    LeaveReference(ObjectRef),
    CloseWrapper(usize, bool),
    Members {
        source: Value,
        members: Vec<metadata::Member>,
        at: usize,
        written: usize,
        depth: usize,
        options: options::Options,
    },
    Array {
        source: Value,
        element: TypeHandle,
        at: usize,
        count: usize,
        depth: usize,
        options: options::Options,
    },
    Enumerable {
        enumerator: Value,
        element: TypeHandle,
        pair: bool,
        cleanup: usize,
        written: usize,
        depth: usize,
        options: options::Options,
    },
    Dom(Value, usize, options::Options),
    DomItems {
        owner: Value,
        items: Vec<i32>,
        at: usize,
        object: bool,
        depth: usize,
        options: options::Options,
    },
}

fn depth(options: &options::Options, current: usize) -> Result<()> {
    let limit = if options.parse.max_depth == 0 {
        64
    } else {
        options.parse.max_depth
    };
    if current >= limit {
        Err(managed(
            "System.Text.Json.JsonException",
            "A possible object cycle was detected, or maximum JSON depth was exceeded",
        ))
    } else {
        Ok(())
    }
}

fn root(vm: &mut Runtime, value: &Value) {
    vm.transient_roots.push(value.clone());
}

fn key_text(vm: &mut Runtime, value: &Value, ty: &TypeHandle) -> VmResult<String> {
    if *ty == TypeHandle::builtin(14) {
        return Ok(String::from_utf16_lossy(&vm.string_value(value)?));
    }
    Err(Error::Unsupported("JSON dictionary keys currently require System.String".into()).into())
}

fn metadata_property(
    vm: &mut Runtime,
    output: &mut String,
    name: &str,
    id: &[u16],
    level: usize,
    indent: bool,
) -> Result<()> {
    line(vm, output, level + 1, indent)?;
    quoted(vm, output, &name.encode_utf16().collect::<Vec<_>>())?;
    append(vm, output, if indent { ": " } else { ":" })?;
    quoted(vm, output, id)
}

fn begin_reference(
    vm: &mut Runtime,
    state: &mut references::State,
    output: &mut String,
    jobs: &mut Vec<Job>,
    identity: Option<ObjectRef>,
    value: &Value,
    can_preserve: bool,
    level: usize,
    options: &options::Options,
) -> VmResult<Option<Option<Vec<u16>>>> {
    match state.begin(vm, identity, value, can_preserve)? {
        references::Begin::Cycle => {
            append(vm, output, "null")?;
            Ok(None)
        }
        references::Begin::Existing(id) => {
            append(vm, output, "{")?;
            if let Some(id) = id {
                metadata_property(vm, output, "$ref", &id, level, options.indent)?;
            } else {
                line(vm, output, level + 1, options.indent)?;
                append(
                    vm,
                    output,
                    if options.indent {
                        "\"$ref\": null"
                    } else {
                        "\"$ref\":null"
                    },
                )?;
            }
            line(vm, output, level, options.indent)?;
            append(vm, output, "}")?;
            Ok(None)
        }
        references::Begin::New { id, path } => {
            if let Some(identity) = path {
                reserve(jobs, 1)?;
                jobs.push(Job::LeaveReference(identity));
            }
            Ok(Some(id))
        }
    }
}

pub(super) fn encode(
    vm: &mut Runtime,
    value: Value,
    ty: TypeHandle,
    options: options::Options,
) -> VmResult<String> {
    let mut references = references::State::new(vm, &options.references, true)?;
    let mut jobs = Vec::new();
    reserve(&mut jobs, 1)?;
    jobs.push(Job::Value(value, ty, 0, options));
    let mut output = String::new();
    let mut cleanup = Vec::<Option<Value>>::new();
    let run: VmResult<()> = (|| {
        while let Some(job) = jobs.pop() {
            charge(vm, 1)?;
            reserve(&mut jobs, 2)?;
            match job {
                Job::LeaveReference(identity) => {
                    references.leave(identity);
                }
                Job::CloseWrapper(level, indent) => {
                    line(vm, &mut output, level, indent)?;
                    append(vm, &mut output, "}")?;
                }
                Job::Value(mut value, mut ty, level, options) => {
                    root(vm, &value);
                    validate_value_policy(vm, &ty)?;
                    if let Some(inner) = vm.nullable_inner(&ty)? {
                        let (has, inner_value) = vm.nullable_parts(&value)?;
                        if !has {
                            append(vm, &mut output, "null")?;
                            continue;
                        }
                        jobs.push(Job::Value(inner_value, inner, level, options));
                        continue;
                    }
                    if matches!(value, Value::Null) {
                        append(vm, &mut output, "null")?;
                        continue;
                    }
                    if ty == TypeHandle::builtin(28) {
                        ty = vm.value_type(&value)?;
                        validate_value_policy(vm, &ty)?;
                    }
                    let identity = if let Value::Object(object) = &value {
                        Some(*object)
                    } else {
                        None
                    };
                    if let Value::Object(object) = value {
                        if let ObjectData::Boxed { value: unboxed, .. } = vm.heap.get(object)? {
                            value = unboxed.clone();
                        }
                    }
                    let name = vm.base_type_name(&ty)?;
                    let enum_storage = vm.enum_storage_type(&ty)?;
                    let is_enum = enum_storage.is_some();
                    if let Some(storage) = enum_storage {
                        ty = storage;
                    }
                    let number = if ty.is_builtin() {
                        match ty.token {
                            2 => Some(if value.as_i32()? == 0 {
                                "false".into()
                            } else {
                                "true".into()
                            }),
                            3 => {
                                quoted(vm, &mut output, &[value.as_i32()? as u16])?;
                                continue;
                            }
                            4 => Some((value.as_i32()? as i8).to_string()),
                            5 => Some((value.as_i32()? as u8).to_string()),
                            6 => Some((value.as_i32()? as i16).to_string()),
                            7 => Some((value.as_i32()? as u16).to_string()),
                            8 => Some(value.as_i32()?.to_string()),
                            9 => Some((value.as_i32()? as u32).to_string()),
                            10 => Some(value.as_i64()?.to_string()),
                            11 => Some((value.as_i64()? as u64).to_string()),
                            12 | 13 => {
                                let (finite, text) = match value {
                                    Value::F32(v) => (
                                        v.is_finite(),
                                        if v.is_finite() {
                                            float_text(v.to_string(), 9)
                                        } else if v.is_nan() {
                                            "NaN".into()
                                        } else if v.is_sign_negative() {
                                            "-Infinity".into()
                                        } else {
                                            "Infinity".into()
                                        },
                                    ),
                                    Value::F64(v) => (
                                        v.is_finite(),
                                        if v.is_finite() {
                                            float_text(v.to_string(), 17)
                                        } else if v.is_nan() {
                                            "NaN".into()
                                        } else if v.is_sign_negative() {
                                            "-Infinity".into()
                                        } else {
                                            "Infinity".into()
                                        },
                                    ),
                                    _ => return Err(invalid("JSON floating storage").into()),
                                };
                                if !finite {
                                    if options.numbers & 4 == 0 {
                                        return Err(managed(
                                            "System.ArgumentException",
                                            "JSON cannot write nonfinite numbers",
                                        )
                                        .into());
                                    }
                                    quoted(
                                        vm,
                                        &mut output,
                                        &text.encode_utf16().collect::<Vec<_>>(),
                                    )?;
                                    continue;
                                }
                                Some(text)
                            }
                            14 => {
                                quoted(vm, &mut output, &vm.string_value(&value)?)?;
                                continue;
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(number) = number {
                        if options.numbers & 2 != 0 && ty.token != 2 && !is_enum {
                            quoted(vm, &mut output, &number.encode_utf16().collect::<Vec<_>>())?;
                        } else {
                            append(vm, &mut output, &number)?;
                        }
                        continue;
                    }
                    if name == "System.Decimal" {
                        let number = vm
                            .decimal_text(&value)?
                            .ok_or_else(|| invalid("JSON Decimal storage"))?;
                        if options.numbers & 2 != 0 {
                            quoted(vm, &mut output, &number.encode_utf16().collect::<Vec<_>>())?;
                        } else {
                            append(vm, &mut output, &number)?;
                        }
                        continue;
                    }
                    if name == ELEMENT {
                        jobs.push(Job::Dom(value, level, options));
                        continue;
                    }
                    if let Some(text) = vm.json_time_text(&value)? {
                        append(vm, &mut output, "\"")?;
                        append(vm, &mut output, &text)?;
                        append(vm, &mut output, "\"")?;
                        continue;
                    }
                    if name == DOCUMENT {
                        dom::active(vm, &value)?;
                        let element = dom::element(vm, value, 0);
                        jobs.push(Job::Dom(element, level, options));
                        continue;
                    }
                    if let Some((element, rank)) = vm.array_types.get(&ty).cloned() {
                        if rank != 1 {
                            return Err(
                                Error::Unsupported("JSON multidimensional arrays".into()).into()
                            );
                        }
                        let ObjectData::Array { elements, .. } = vm.heap.get(value.as_object()?)?
                        else {
                            return Err(invalid("JSON array storage").into());
                        };
                        if element == TypeHandle::builtin(5) {
                            let mut bytes = Vec::new();
                            reserve(&mut bytes, elements.len())?;
                            for item in elements.iter() {
                                bytes.push(item.as_i32()? as u8);
                            }
                            // The byte-array converter writes the Base64 alphabet
                            // directly; the general string encoder would escape '+'.
                            append(vm, &mut output, "\"")?;
                            append(vm, &mut output, &base64_encode(&bytes)?)?;
                            append(vm, &mut output, "\"")?;
                            continue;
                        }
                        let count = elements.len();
                        depth(&options, level)?;
                        if begin_reference(
                            vm,
                            &mut references,
                            &mut output,
                            &mut jobs,
                            identity,
                            &value,
                            false,
                            level,
                            &options,
                        )?
                        .is_none()
                        {
                            continue;
                        }
                        append(vm, &mut output, "[")?;
                        jobs.push(Job::Array {
                            source: value,
                            element,
                            at: 0,
                            count,
                            depth: level,
                            options,
                        });
                        continue;
                    }
                    let dictionary = matches!(
                        name.as_str(),
                        "System.Collections.Generic.Dictionary`2"
                            | "System.Collections.Generic.IDictionary`2"
                            | "System.Collections.Generic.IReadOnlyDictionary`2"
                    );
                    let sequence = matches!(
                        name.as_str(),
                        "System.Collections.Generic.List`1"
                            | "System.Collections.Generic.IList`1"
                            | "System.Collections.Generic.ICollection`1"
                            | "System.Collections.Generic.IEnumerable`1"
                            | "System.Collections.Generic.IReadOnlyList`1"
                            | "System.Collections.Generic.IReadOnlyCollection`1"
                    );
                    if dictionary || sequence {
                        depth(&options, level)?;
                        let element = if dictionary {
                            if ty.generic_args.len() != 2
                                || ty.generic_args[0] != TypeHandle::builtin(14)
                            {
                                return Err(Error::Unsupported(
                                    "JSON dictionary keys currently require System.String".into(),
                                )
                                .into());
                            }
                            let mut pair =
                                vm.builtin_type("System.Collections.Generic.KeyValuePair`2");
                            pair.generic_args = ty.generic_args.clone();
                            pair
                        } else {
                            ty.generic_args
                                .first()
                                .cloned()
                                .ok_or_else(|| invalid("JSON collection element"))?
                        };
                        let Some(id) = begin_reference(
                            vm,
                            &mut references,
                            &mut output,
                            &mut jobs,
                            identity,
                            &value,
                            true,
                            level,
                            &options,
                        )?
                        else {
                            continue;
                        };
                        let enumerator = vm.linq_enumerator(value, &element)?;
                        root(vm, &enumerator);
                        let cleanup_index = cleanup.len();
                        reserve(&mut cleanup, 1)?;
                        cleanup.push(Some(enumerator.clone()));
                        let mut container_level = level;
                        let mut written = 0;
                        if let Some(id) = id {
                            append(vm, &mut output, "{")?;
                            metadata_property(vm, &mut output, "$id", &id, level, options.indent)?;
                            if dictionary {
                                written = 1;
                            } else {
                                append(vm, &mut output, ",")?;
                                line(vm, &mut output, level + 1, options.indent)?;
                                append(
                                    vm,
                                    &mut output,
                                    if options.indent {
                                        "\"$values\": "
                                    } else {
                                        "\"$values\":"
                                    },
                                )?;
                                container_level += 1;
                                depth(&options, container_level)?;
                                append(vm, &mut output, "[")?;
                                jobs.push(Job::CloseWrapper(level, options.indent));
                            }
                        } else {
                            append(vm, &mut output, if dictionary { "{" } else { "[" })?;
                        }
                        jobs.push(Job::Enumerable {
                            enumerator,
                            element,
                            pair: dictionary,
                            cleanup: cleanup_index,
                            written,
                            depth: container_level,
                            options,
                        });
                        continue;
                    }
                    if ty.is_builtin() {
                        return Err(Error::Unsupported(format!(
                            "JSON serialization for intrinsic {name}"
                        ))
                        .into());
                    }
                    let enumerable = vm.builtin_type("System.Collections.IEnumerable");
                    if vm.type_assignable(&ty, &enumerable)? {
                        return Err(Error::Unsupported(format!(
                            "JSON concrete collection type {name}"
                        ))
                        .into());
                    }
                    depth(&options, level)?;
                    let members = metadata::members(vm, &ty, &options)?;
                    let can_preserve = !vm.is_value_type(&ty)?;
                    let Some(id) = begin_reference(
                        vm,
                        &mut references,
                        &mut output,
                        &mut jobs,
                        identity,
                        &value,
                        can_preserve,
                        level,
                        &options,
                    )?
                    else {
                        continue;
                    };
                    let source = if let Value::Struct(_) = value {
                        let object = vm.heap.allocate(ObjectData::Boxed { ty, value })?;
                        Value::Object(object)
                    } else {
                        value
                    };
                    root(vm, &source);
                    append(vm, &mut output, "{")?;
                    let mut written = 0;
                    if let Some(id) = id {
                        metadata_property(vm, &mut output, "$id", &id, level, options.indent)?;
                        written = 1;
                    }
                    jobs.push(Job::Members {
                        source,
                        members,
                        at: 0,
                        written,
                        depth: level,
                        options,
                    });
                }
                Job::Members {
                    source,
                    members,
                    mut at,
                    mut written,
                    depth,
                    options,
                } => {
                    let mut selected = None;
                    while at < members.len() {
                        let member = &members[at];
                        at += 1;
                        if !member.serialize {
                            continue;
                        }
                        let mut value = metadata::read_value(vm, &source, member)?;
                        root(vm, &value);
                        let ignore = member.ignore.unwrap_or(options.ignore);
                        if matches!(ignore, 2 | 3) && references.cycle(&value) {
                            value = Value::Null;
                        }
                        if ignore == 3
                            && (matches!(value, Value::Null)
                                || vm.nullable_inner(&member.ty)?.is_some()
                                    && !vm.nullable_parts(&value)?.0)
                        {
                            continue;
                        }
                        if ignore == 2 {
                            let default = vm.default_value(&member.ty)?;
                            if vm.linq_equal(&member.ty, &default, &value, &Value::Null)? {
                                continue;
                            }
                        }
                        selected = Some((member.clone(), value));
                        break;
                    }
                    if let Some((member, value)) = selected {
                        if written != 0 {
                            append(vm, &mut output, ",")?;
                        }
                        line(vm, &mut output, depth + 1, options.indent)?;
                        quoted(
                            vm,
                            &mut output,
                            &member.name.encode_utf16().collect::<Vec<_>>(),
                        )?;
                        append(vm, &mut output, if options.indent { ": " } else { ":" })?;
                        written += 1;
                        let mut child_options = options.clone();
                        if let Some(flags) = member.numbers {
                            child_options.numbers = flags;
                        }
                        jobs.push(Job::Members {
                            source,
                            members,
                            at,
                            written,
                            depth,
                            options,
                        });
                        jobs.push(Job::Value(value, member.ty, depth + 1, child_options));
                    } else {
                        if written != 0 {
                            line(vm, &mut output, depth, options.indent)?;
                        }
                        append(vm, &mut output, "}")?;
                    }
                }
                Job::Array {
                    source,
                    element,
                    at,
                    count,
                    depth,
                    options,
                } => {
                    if at == count {
                        if count != 0 {
                            line(vm, &mut output, depth, options.indent)?;
                        }
                        append(vm, &mut output, "]")?;
                        continue;
                    }
                    let ObjectData::Array { elements, .. } = vm.heap.get(source.as_object()?)?
                    else {
                        return Err(invalid("JSON array storage").into());
                    };
                    let value = elements
                        .get(at)
                        
                        .ok_or_else(|| invalid("JSON array changed length"))?;
                    root(vm, &value);
                    if at != 0 {
                        append(vm, &mut output, ",")?;
                    }
                    line(vm, &mut output, depth + 1, options.indent)?;
                    jobs.push(Job::Array {
                        source,
                        element: element.clone(),
                        at: at + 1,
                        count,
                        depth,
                        options: options.clone(),
                    });
                    jobs.push(Job::Value(value, element, depth + 1, options));
                }
                Job::Enumerable {
                    enumerator,
                    element,
                    pair,
                    cleanup: cleanup_index,
                    written,
                    depth,
                    options,
                } => {
                    if !vm.linq_next(&enumerator)? {
                        if let Some(value) = cleanup[cleanup_index].take() {
                            vm.linq_dispose(value)?;
                        }
                        if written != 0 {
                            line(vm, &mut output, depth, options.indent)?;
                        }
                        append(vm, &mut output, if pair { "}" } else { "]" })?;
                        continue;
                    }
                    let value = vm.linq_current(&enumerator, &element)?;
                    root(vm, &value);
                    if written != 0 {
                        append(vm, &mut output, ",")?;
                    }
                    line(vm, &mut output, depth + 1, options.indent)?;
                    let (value, value_type) = if pair {
                        let (key, value) = vm.ordered_pair_parts(&value, &element)?;
                        root(vm, &value);
                        let name = key_text(vm, &key, &element.generic_args[0])?;
                        let name = options::convert_name(vm, &options.dictionary_naming, &name)?;
                        quoted(vm, &mut output, &name.encode_utf16().collect::<Vec<_>>())?;
                        append(vm, &mut output, if options.indent { ": " } else { ":" })?;
                        (value, element.generic_args[1].clone())
                    } else {
                        (value, element.clone())
                    };
                    jobs.push(Job::Enumerable {
                        enumerator,
                        element,
                        pair,
                        cleanup: cleanup_index,
                        written: written + 1,
                        depth,
                        options: options.clone(),
                    });
                    jobs.push(Job::Value(value, value_type, depth + 1, options));
                }
                Job::Dom(value, level, options) => {
                    let (owner, _, node) = dom::node(vm, &value)?;
                    match int(vm, &node, KIND)? {
                        1 | 2 => {
                            depth(&options, level)?;
                            let object = int(vm, &node, KIND)? == 1;
                            append(vm, &mut output, if object { "{" } else { "[" })?;
                            jobs.push(Job::DomItems {
                                owner,
                                items: dom::children(vm, &node)?,
                                at: 0,
                                object,
                                depth: level,
                                options,
                            });
                        }
                        3 => quoted(vm, &mut output, &vm.string_value(&get(vm, &node, TEXT)?)?)?,
                        4 => append(
                            vm,
                            &mut output,
                            &String::from_utf16_lossy(&dom::raw(vm, &owner, &node, false)?),
                        )?,
                        5 => append(vm, &mut output, "true")?,
                        6 => append(vm, &mut output, "false")?,
                        7 => append(vm, &mut output, "null")?,
                        _ => {
                            return Err(managed(
                                "System.InvalidOperationException",
                                "undefined JSON element",
                            )
                            .into())
                        }
                    }
                }
                Job::DomItems {
                    owner,
                    items,
                    at,
                    object,
                    depth,
                    options,
                } => {
                    if at == items.len() {
                        if at != 0 {
                            line(vm, &mut output, depth, options.indent)?;
                        }
                        append(vm, &mut output, if object { "}" } else { "]" })?;
                        continue;
                    }
                    let child = dom::element(vm, owner.clone(), items[at]);
                    if at != 0 {
                        append(vm, &mut output, ",")?;
                    }
                    line(vm, &mut output, depth + 1, options.indent)?;
                    if object {
                        let (_, _, node) = dom::node(vm, &child)?;
                        quoted(vm, &mut output, &vm.string_value(&get(vm, &node, NAME)?)?)?;
                        append(vm, &mut output, if options.indent { ": " } else { ":" })?;
                    }
                    jobs.push(Job::DomItems {
                        owner,
                        items,
                        at: at + 1,
                        object,
                        depth,
                        options: options.clone(),
                    });
                    jobs.push(Job::Dom(child, depth + 1, options));
                }
            }
        }
        Ok(())
    })();
    // The fixed synchronous CoreCLR converter disposes an enumerator after
    // normal exhaustion only. Its pending-disposable protocol belongs to
    // suspended streaming writes, which this buffered path does not perform.
    // Disposing here on an exception would change caller-filter ordering and
    // could replace the original failure with an unrelated Dispose exception.
    run?;
    Ok(output)
}
