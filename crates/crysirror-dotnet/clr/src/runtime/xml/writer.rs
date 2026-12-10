use super::*;
pub(super) fn encoding(vm: &mut Runtime, unicode: bool) -> VmResult<Value> {
    let v = Value::Object(vm.xml_default_encoding(unicode)?);
    vm.transient_roots.push(v.clone());
    Ok(v)
}

fn append(vm: &mut Runtime, r: &Value, s: &str) -> Result<()> {
    let value = appended(vm, r, DATA, s)?;
    set(vm, r, DATA, value)
}

fn appended(vm: &mut Runtime, r: &Value, field: u32, s: &str) -> Result<Value> {
    work(vm, s.len())?;
    let old_value = get(vm, r, field)?;
    let old_units = match &old_value {
        Value::Null => 0,
        Value::Object(reference) => match vm.heap.get(*reference)? {
            ObjectData::String(units) => units.len(),
            _ => return Err(invalid("XML output string storage")),
        },
        _ => return Err(invalid("XML output string reference")),
    };
    vm.heap.check_string_allocation(
        old_units
            .checked_add(s.encode_utf16().count())
            .ok_or_else(|| Error::ResourceLimit("XML output size overflow".into()))?,
    )?;
    let mut old = optional_text(vm, &old_value)?;
    old.try_reserve(s.len())
        .map_err(|_| Error::ResourceLimit("XML output buffer".into()))?;
    old.push_str(s);
    string(vm, &old)
}
fn frames(vm: &Runtime, r: &Value) -> Result<Vec<Value>> {
    values(vm, &get(vm, r, STACK)?)
}
fn save_frames(vm: &mut Runtime, r: &Value, v: Vec<Value>) -> Result<()> {
    let a = array(vm, v)?;
    set(vm, r, STACK, a)
}
pub(super) fn namespaces(vm: &Runtime, r: &Value) -> Result<std::collections::BTreeMap<String, String>> {
    let f = frames(vm, r)?;
    let mut map = std::collections::BTreeMap::from([
        ("".into(), "".into()),
        ("xml".into(), parser::XML.into()),
        ("xmlns".into(), parser::XMLNS.into()),
    ]);
    if let Some(f) = f.last() {
        for pair in values(vm, &get(vm, f, NAMESPACES)?)?.chunks_exact(2) {
            map.insert(text(vm, &pair[0])?, text(vm, &pair[1])?);
        }
    }
    Ok(map)
}
fn save_namespaces(
    vm: &mut Runtime,
    f: &Value,
    map: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    let mut vals = vec![];
    for (k, v) in map {
        vals.push(string(vm, k)?);
        vals.push(string(vm, v)?);
    }
    let a = array(vm, vals)?;
    set(vm, f, NAMESPACES, a)
}
fn escaped(vm: &mut Runtime, r: &Value, s: &str, attribute: bool) -> Result<String> {
    work(vm, s.len())?;
    let settings = get(vm, r, SETTINGS)?;
    let newline = optional_text(vm, &get(vm, &settings, NEWLINE)?)?;
    let handling = int(vm, &settings, NEWLINE_HANDLING)?;
    let escape_tabs = attribute && handling != 2 && int(vm, r, ENDPOINT_KIND)? != -1;
    // Count the exact escaped representation before allocating it. A short
    // admitted string can expand substantially through entities/newlines.
    let mut bytes = 0usize;
    let mut units = 0usize;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if !parser::valid_char(c) { return Err(argument("Invalid XML character.")); }
        let (next_bytes, next_units) = match c {
            '&' => (5, 5), '<' | '>' => (4, 4),
            '"' if attribute => (6, 6),
            '\r' if handling == 0 && !attribute => {
                if chars.peek() == Some(&'\n') { chars.next(); }
                (newline.len(), newline.encode_utf16().count())
            }
            '\n' if handling == 0 && !attribute => (newline.len(), newline.encode_utf16().count()),
            '\r' if handling != 2 => (5, 5),
            '\n' if attribute && handling != 2 => (5, 5),
            '\t' if escape_tabs => (5, 5),
            _ => (c.len_utf8(), c.len_utf16()),
        };
        bytes = bytes.checked_add(next_bytes).ok_or_else(||Error::ResourceLimit("XML escaping size overflow".into()))?;
        units = units.checked_add(next_units).ok_or_else(||Error::ResourceLimit("XML escaping size overflow".into()))?;
    }
    work(vm, bytes)?;
    vm.heap.check_string_allocation(units)?;
    let mut out = String::new();
    out.try_reserve_exact(bytes).map_err(|_|Error::ResourceLimit("XML escaping workspace".into()))?;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if !parser::valid_char(c) {
            return Err(argument("Invalid XML character."));
        }
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\r' if handling == 0 && !attribute => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str(&newline);
            }
            '\n' if handling == 0 && !attribute => out.push_str(&newline),
            '\r' if handling != 2 => out.push_str("&#xD;"),
            '\n' if attribute && handling != 2 => out.push_str("&#xA;"),
            '\t' if escape_tabs => {
                out.push_str("&#x9;")
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}
fn declarations(vm: &mut Runtime, r: &Value, f: &Value) -> Result<()> {
    let pending = values(vm, &get(vm, f, EMPTY)?)?;
    for pair in pending.rchunks_exact(2) {
        let prefix = text(vm, &pair[0])?;
        let ns = text(vm, &pair[1])?;
        let name = if prefix.is_empty() {
            "xmlns".into()
        } else {
            format!("xmlns:{prefix}")
        };
        let escaped = escaped(vm, r, &ns, true)?;
        append(vm, r, &format!(" {name}=\"{escaped}\""))?;
    }
    let empty = array(vm, vec![])?;
    set(vm, f, EMPTY, empty)
}
fn finish_start(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    if int(vm, r, STATE)? == 3 {
        end_attribute(vm, r)?;
    }
    if int(vm, r, START_OPEN)? != 0 {
        let f = frames(vm, r)?
            .last()
            .cloned()
            .ok_or_else(|| invalid("XML open element state"))?;
        declarations(vm, r, &f)?;
        append(vm, r, ">")?;
        set(vm, r, START_OPEN, Value::I32(0))?;
        set(vm, r, STATE, Value::I32(4))?;
    }
    Ok(())
}
fn indent(vm: &mut Runtime, r: &Value, depth: usize) -> Result<()> {
    let s = get(vm, r, SETTINGS)?;
    if int(vm, &s, INDENT)? == 0 {
        return Ok(());
    }
    let newline = optional_text(vm, &get(vm, &s, NEWLINE)?)?;
    let indent = optional_text(vm, &get(vm, &s, INDENT_CHARS)?)?;
    let mut value = newline;
    value.push_str(&indent.repeat(depth));
    append(vm, r, &value)
}
pub(super) fn declaration(
    vm: &mut Runtime,
    r: &Value,
    standalone: Option<bool>,
    explicit: bool,
) -> VmResult<()> {
    if int(vm, r, DECLARATION)? != 0 {
        if explicit {
            return Err(state_error("The XML declaration has already been written.").into());
        }
        return Ok(());
    }
    let s = get(vm, r, SETTINGS)?;
    if int(vm, &s, CONFORMANCE)? == 1 {
        if explicit {
            return Err(state_error("A document declaration is not valid for a fragment.").into());
        }
        return Ok(());
    }
    set(vm, r, DECLARATION, Value::I32(1))?;
    if int(vm, &s, OMIT_DECLARATION)? == 0 {
        let enc = get(vm, r, ENCODING)?;
        let name = virtual_call(
            vm,
            &enc,
            "System.Text.Encoding",
            "get_WebName",
            vec![],
            TypeSig::String,
            &[],
        )?
        .ok_or_else(|| invalid("Encoding.WebName returned void"))?;
        let label = text(vm, &name)?;
        let standalone = standalone.map_or(String::new(), |b| {
            format!(" standalone=\"{}\"", if b { "yes" } else { "no" })
        });
        append(
            vm,
            r,
            &format!("<?xml version=\"1.0\" encoding=\"{label}\"{standalone}?>"),
        )?;
    }
    set(vm, r, STATE, Value::I32(1))?;
    Ok(())
}
pub(super) fn start_element(
    vm: &mut Runtime,
    r: &Value,
    prefix: &str,
    local: &str,
    ns: Option<&str>,
) -> VmResult<()> {
    if !parser::valid_name(local, true) || !prefix.is_empty() && !parser::valid_name(prefix, true) {
        return Err(argument("Invalid XML element name.").into());
    }
    finish_start(vm, r)?;
    let mut frames = frames(vm, r)?;
    let settings = get(vm, r, SETTINGS)?;
    if frames.is_empty() && int(vm, r, ROOT_SEEN)? != 0 && int(vm, &settings, CONFORMANCE)? == 2 {
        return Err(state_error("A document can only have one root element.").into());
    }
    declaration(vm, r, None, false)?;
    if let Some(parent) = frames.last() {
        if int(vm, parent, HAS_TEXT)? == 0 {
            indent(vm, r, frames.len())?;
        }
        set(vm, parent, HAS_CHILD, Value::I32(1))?;
    } else if !optional_text(vm, &get(vm, r, DATA)?)?.is_empty() {
        indent(vm, r, 0)?;
    }
    let mut map = namespaces(vm, r)?;
    let uri = ns
        .map(str::to_owned)
        .unwrap_or_else(|| map.get(prefix).cloned().unwrap_or_default());
    if prefix == "xmlns"
        || uri == parser::XMLNS
        || (prefix == "xml") != (uri == parser::XML)
        || !prefix.is_empty() && uri.is_empty()
    {
        return Err(argument("Invalid namespace or reserved prefix.").into());
    }
    let name = if prefix.is_empty() {
        local.to_owned()
    } else {
        format!("{prefix}:{local}")
    };
    let mut pending = vec![];
    if map.get(prefix).map(String::as_str) != Some(uri.as_str()) {
        pending.push(string(vm, prefix)?);
        pending.push(string(vm, &uri)?);
        map.insert(prefix.into(), uri.clone());
    }
    let pending = array(vm, pending)?;
    let attrs = array(vm, vec![])?;
    let n = string(vm, &name)?;
    let pr = string(vm, prefix)?;
    let local = string(vm, local)?;
    let uri = string(vm, &uri)?;
    let frame = object(
        vm,
        "System.Object",
        &[
            (NAME, n),
            (PREFIX, pr),
            (LOCAL, local),
            (NAMESPACE, uri),
            (EMPTY, pending),
            (ATTRIBUTES, attrs),
            (HAS_TEXT, Value::I32(0)),
            (HAS_CHILD, Value::I32(0)),
        ],
    )?;
    save_namespaces(vm, &frame, &map)?;
    frames.push(frame);
    save_frames(vm, r, frames)?;
    append(vm, r, &format!("<{name}"))?;
    set(vm, r, START_OPEN, Value::I32(1))?;
    set(vm, r, ROOT_SEEN, Value::I32(1))?;
    set(vm, r, STATE, Value::I32(2))?;
    Ok(())
}
pub(super) fn attribute(
    vm: &mut Runtime,
    r: &Value,
    prefix: &str,
    local: &str,
    ns: Option<&str>,
    value: &str,
) -> VmResult<()> {
    attribute_text(vm, r, prefix, local, ns, value, None)
}

fn attribute_text(
    vm: &mut Runtime,
    r: &Value,
    prefix: &str,
    local: &str,
    ns: Option<&str>,
    value: &str,
    encoded: Option<&str>,
) -> VmResult<()> {
    if int(vm, r, START_OPEN)? == 0 {
        return Err(state_error("An attribute requires an open start element.").into());
    }
    if !parser::valid_name(local, true) || !prefix.is_empty() && !parser::valid_name(prefix, true) {
        return Err(argument("Invalid XML attribute name.").into());
    }
    let frame = frames(vm, r)?
        .last()
        .cloned()
        .ok_or_else(|| invalid("XML attribute element"))?;
    let mut map = namespaces(vm, r)?;
    let mut prefix = prefix.to_owned();
    let mut uri = ns.map(str::to_owned).unwrap_or_else(|| {
        if prefix.is_empty() {
            String::new()
        } else {
            map.get(&prefix).cloned().unwrap_or_default()
        }
    });
    let declaration =
        prefix == "xmlns" || prefix.is_empty() && local == "xmlns" || uri == parser::XMLNS;
    if declaration {
        if prefix.is_empty() && local != "xmlns" {
            prefix = "xmlns".into();
        }
        let declared = if prefix == "xmlns" { local } else { "" };
        if declared == "xmlns"
            || value == parser::XMLNS
            || (declared == "xml") != (value == parser::XML)
            || !declared.is_empty() && value.is_empty()
        {
            return Err(argument("Invalid namespace declaration.").into());
        }
        if text(vm, &get(vm, &frame, PREFIX)?)? == declared
            && text(vm, &get(vm, &frame, NAMESPACE)?)? != value
        {
            return Err(
                xml_error("A prefix cannot be rebound within the same start element.").into(),
            );
        }
        for pair in values(vm, &get(vm, &frame, KIND)?)?.chunks_exact(2) {
            if text(vm, &pair[0])? == declared && text(vm, &pair[1])? != value {
                return Err(xml_error(
                    "An attribute prefix cannot be rebound within its start element.",
                )
                .into());
            }
        }
        map.insert(declared.into(), value.into());
        uri = parser::XMLNS.into();
        let pending = values(vm, &get(vm, &frame, EMPTY)?)?;
        let mut retained = Vec::new();
        for pair in pending.chunks_exact(2) {
            if text(vm, &pair[0])? != declared {
                retained.extend_from_slice(pair);
            }
        }
        let a = array(vm, retained)?;
        set(vm, &frame, EMPTY, a)?;
    } else {
        if prefix == "xml" && uri.is_empty() {
            uri = parser::XML.into();
        }
        if (prefix == "xml") != (uri == parser::XML) || !prefix.is_empty() && uri.is_empty() {
            return Err(argument("Invalid attribute namespace.").into());
        }
        let mut used = values(vm, &get(vm, &frame, KIND)?)?;
        let mut conflicting = !prefix.is_empty()
            && text(vm, &get(vm, &frame, PREFIX)?)? == prefix
            && text(vm, &get(vm, &frame, NAMESPACE)?)? != uri;
        for pair in used.chunks_exact(2) {
            if text(vm, &pair[0])? == prefix && text(vm, &pair[1])? != uri {
                conflicting = true;
            }
        }
        if (!uri.is_empty() && prefix.is_empty()) || conflicting {
            prefix = map
                .iter()
                .find(|(key, value)| !key.is_empty() && *value == &uri)
                .map(|(key, _)| key.clone())
                .unwrap_or_else(|| {
                    let mut n = 1;
                    loop {
                        let generated = format!("p{n}");
                        if !map.contains_key(&generated) {
                            break generated;
                        }
                        n += 1;
                    }
                });
        }
        if !prefix.is_empty() {
            used.push(string(vm, &prefix)?);
            used.push(string(vm, &uri)?);
            let a = array(vm, used)?;
            set(vm, &frame, KIND, a)?;
        }
        if !prefix.is_empty() && map.get(&prefix) != Some(&uri) {
            let mut pending = values(vm, &get(vm, &frame, EMPTY)?)?;
            pending.push(string(vm, &prefix)?);
            pending.push(string(vm, &uri)?);
            let a = array(vm, pending)?;
            set(vm, &frame, EMPTY, a)?;
            map.insert(prefix.clone(), uri.clone());
        }
    }
    let key = format!("{uri}\0{local}");
    let mut attrs = values(vm, &get(vm, &frame, ATTRIBUTES)?)?;
    for a in &attrs {
        if text(vm, a)? == key {
            return Err(xml_error("Duplicate attribute.").into());
        }
    }
    attrs.push(string(vm, &key)?);
    let a = array(vm, attrs)?;
    set(vm, &frame, ATTRIBUTES, a)?;
    save_namespaces(vm, &frame, &map)?;
    let name = if prefix.is_empty() {
        local.to_owned()
    } else {
        format!("{prefix}:{local}")
    };
    if int(vm, &get(vm, r, SETTINGS)?, NEWLINE_ATTRIBUTES)? != 0
        && int(vm, &get(vm, r, SETTINGS)?, INDENT)? != 0
    {
        indent(vm, r, frames(vm, r)?.len())?;
    } else {
        append(vm, r, " ")?;
    }
    let escaped;
    let output = match encoded {
        Some(value) => value,
        None => {
            escaped = self::escaped(vm, r, value, true)?;
            &escaped
        }
    };
    append(vm, r, &format!("{name}=\"{output}\""))?;
    set(vm, r, STATE, Value::I32(2))?;
    Ok(())
}
fn end_attribute(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    if int(vm, r, STATE)? != 3 {
        return Err(state_error("No attribute is open.").into());
    }
    let a = get(vm, r, PENDING_ATTRIBUTE)?;
    let prefix = optional_text(vm, &get(vm, &a, PREFIX)?)?;
    let local = text(vm, &get(vm, &a, LOCAL)?)?;
    let ns = get(vm, &a, NAMESPACE)?;
    let uri = if matches!(ns, Value::Null) {
        None
    } else {
        Some(text(vm, &ns)?)
    };
    let value = optional_text(vm, &get(vm, &a, TEXT)?)?;
    let encoded = optional_text(vm, &get(vm, &a, DATA)?)?;
    attribute_text(vm, r, &prefix, &local, uri.as_deref(), &value, Some(&encoded))?;
    set(vm, r, PENDING_ATTRIBUTE, Value::Null)?;
    Ok(())
}
pub(super) fn end_element(vm: &mut Runtime, r: &Value, full: bool) -> VmResult<()> {
    if int(vm, r, STATE)? == 3 {
        end_attribute(vm, r)?;
    }
    let mut f = frames(vm, r)?;
    let frame = f
        .pop()
        .ok_or_else(|| state_error("There is no open element."))?;
    if int(vm, r, START_OPEN)? != 0 && !full {
        declarations(vm, r, &frame)?;
        append(vm, r, " />")?;
        set(vm, r, START_OPEN, Value::I32(0))?;
    } else {
        finish_start(vm, r)?;
        if int(vm, &frame, HAS_CHILD)? != 0 && int(vm, &frame, HAS_TEXT)? == 0 {
            indent(vm, r, f.len())?;
        }
        append(vm, r, &format!("</{}>", text(vm, &get(vm, &frame, NAME)?)?))?;
    }
    save_frames(vm, r, f)?;
    set(vm, r, STATE, Value::I32(4))?;
    Ok(())
}
fn char_slice(vm: &mut Runtime, args: &[Value]) -> Result<String> {
    if args[1].is_null() {
        return Err(null("buffer"));
    }
    let object = args[1].as_object()?;
    let start = usize::try_from(args[2].as_i32()?).map_err(|_| range("index"))?;
    let count = usize::try_from(args[3].as_i32()?).map_err(|_| range("count"))?;
    let ObjectData::Array { elements, .. } = vm.heap.get(object)? else {
        return Err(invalid("XML character buffer"));
    };
    let end = start.checked_add(count).ok_or_else(|| range("count"))?;
    let slice = elements.get_range(start..end).ok_or_else(|| range("count"))?;
    vm.heap.check_string_allocation(count)?;
    let mut units = Vec::new();
    units.try_reserve_exact(count).map_err(|_| Error::ResourceLimit("XML character buffer".into()))?;
    for value in slice {
        units.push(value.as_i32()? as u16);
    }
    String::from_utf16(&units).map_err(|_| argument("Invalid UTF-16 surrogate pair."))
}

pub(super) fn write_text(vm: &mut Runtime, r: &Value, value: &str, raw: bool) -> VmResult<()> {
    write_content(vm, r, value, value, raw)
}

// A namespace declaration tracks the logical URI as well as its lexical XML.
// WriteRaw contributes its literal spelling; WriteCharEntity contributes the character.
fn write_content(vm: &mut Runtime, r: &Value, value: &str, logical: &str, raw: bool) -> VmResult<()> {
    if int(vm, r, STATE)? == 3 {
        let a = get(vm, r, PENDING_ATTRIBUTE)?;
        let encoded = if raw { value.to_owned() } else { escaped(vm, r, value, true)? };
        let text = appended(vm, &a, TEXT, logical)?;
        let encoded = appended(vm, &a, DATA, &encoded)?;
        let object = a.as_object()?;
        let mut pending = vm.heap.get(object)?.clone();
        let ObjectData::Instance { ty, fields } = &mut pending else {
            return Err(invalid("XML pending attribute").into());
        };
        fields.insert(field(ty, TEXT), text);
        fields.insert(field(ty, DATA), encoded);
        vm.heap.replace_data(object, pending)?;
        return Ok(());
    }
    if int(vm, r, STATE)? == 0 {
        declaration(vm, r, None, false)?;
    }
    finish_start(vm, r)?;
    let frames = frames(vm, r)?;
    if frames.is_empty()
        && int(vm, &get(vm, r, SETTINGS)?, CONFORMANCE)? == 2
        && !parser::whitespace(value)
        && !value.is_empty()
    {
        return Err(state_error("Text is not permitted outside the root element.").into());
    }
    if let Some(f) = frames.last() {
        set(vm, f, HAS_TEXT, Value::I32(1))?;
    }
    let encoded = if raw {
        value.to_owned()
    } else {
        escaped(vm, r, value, false)?
    };
    append(vm, r, &encoded)?;
    set(
        vm,
        r,
        STATE,
        Value::I32(if frames.is_empty() && int(vm, r, ROOT_SEEN)? == 0 {
            1
        } else {
            4
        }),
    )?;
    Ok(())
}
pub(super) fn flush(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    let output = optional_text(vm, &get(vm, r, DATA)?)?;
    let offset = number(vm, r, WRITTEN)? as usize;
    if offset > output.len() {
        return Err(invalid("XML writer flush offset").into());
    }
    let source = get(vm, r, SOURCE)?;
    match int(vm, r, ENDPOINT_KIND)? {
        0 => {
            let o = source.as_object()?;
            let mut prior = vm.string_builder_text(o)?;
            prior.extend(output[offset..].encode_utf16());
            vm.set_string_builder_text(o, prior)?;
        }
        1 => {
            if offset < output.len() {
                let units: Vec<Value> = output[offset..]
                    .encode_utf16()
                    .map(|c| Value::I32(c as i32))
                    .collect();
                let count = units.len();
                let buffer = Value::Object(vm.make_array(TypeHandle::builtin(3), units)?);
                vm.transient_roots.push(buffer.clone());
                virtual_call(
                    vm,
                    &source,
                    "System.IO.TextWriter",
                    "Write",
                    vec![
                        TypeSig::SzArray(Box::new(TypeSig::Char)),
                        TypeSig::I4,
                        TypeSig::I4,
                    ],
                    TypeSig::Void,
                    &[buffer, Value::I32(0), Value::I32(count as i32)],
                )?;
            }
            // Commit the successfully accepted write before the endpoint flush.
            // A failing Flush must not replay the same XML on a retry.
            set(vm, r, WRITTEN, Value::I64(output.len() as i64))?;
            virtual_call(
                vm,
                &source,
                "System.IO.TextWriter",
                "Flush",
                vec![],
                TypeSig::Void,
                &[],
            )?;
        }
        2 => {
            let enc = get(vm, r, ENCODING)?;
            let mut bytes = Vec::new();
            let include_preamble = number(vm, r, WRITTEN)? == 0 && int(vm, r, EMPTY)? == 0;
            if include_preamble {
                let preamble = virtual_call(
                    vm,
                    &enc,
                    "System.Text.Encoding",
                    "GetPreamble",
                    vec![],
                    TypeSig::SzArray(Box::new(TypeSig::U1)),
                    &[],
                )?
                .ok_or_else(|| invalid("Encoding.GetPreamble returned void"))?;
                bytes.extend(vm.io_bytes(&preamble)?);
            }
            if offset < output.len() {
                let s = string(vm, &output[offset..])?;
                let encoded = virtual_call(
                    vm,
                    &enc,
                    "System.Text.Encoding",
                    "GetBytes",
                    vec![TypeSig::String],
                    TypeSig::SzArray(Box::new(TypeSig::U1)),
                    &[s],
                )?
                .ok_or_else(|| invalid("Encoding.GetBytes returned void"))?;
                bytes.extend(vm.io_bytes(&encoded)?);
            }
            if !bytes.is_empty() {
                let length = bytes.len();
                let buffer = Value::Object(vm.make_array(
                    TypeHandle::builtin(5),
                    bytes.into_iter().map(|b| Value::I32(b as i32)).collect(),
                )?);
                vm.transient_roots.push(buffer.clone());
                virtual_call(
                    vm,
                    &source,
                    "System.IO.Stream",
                    "Write",
                    vec![
                        TypeSig::SzArray(Box::new(TypeSig::U1)),
                        TypeSig::I4,
                        TypeSig::I4,
                    ],
                    TypeSig::Void,
                    &[buffer, Value::I32(0), Value::I32(length as i32)],
                )?;
            }
            if include_preamble {
                set(vm, r, EMPTY, Value::I32(1))?;
            }
            set(vm, r, WRITTEN, Value::I64(output.len() as i64))?;
            virtual_call(
                vm,
                &source,
                "System.IO.Stream",
                "Flush",
                vec![],
                TypeSig::Void,
                &[],
            )?;
        }
        _ => return Err(invalid("XML writer endpoint kind").into()),
    }
    set(vm, r, WRITTEN, Value::I64(output.len() as i64))?;
    Ok(())
}
fn close(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    if int(vm, r, STATE)? == 5 {
        return Ok(());
    }
    let settings = get(vm, r, SETTINGS)?;
    let result = (|| {
        if int(vm, r, STATE)? != 6 && int(vm, &settings, END_DOCUMENT_ON_CLOSE)? != 0 {
            while !frames(vm, r)?.is_empty() {
                end_element(vm, r, false)?;
            }
        }
        flush(vm, r)
    })();
    set(vm, r, STATE, Value::I32(5))?;
    let closing = if int(vm, &settings, CLOSE_ENDPOINT)? != 0 && int(vm, r, ENDPOINT_KIND)? != 0 {
        let source = get(vm, r, SOURCE)?;
        let owner = if int(vm, r, ENDPOINT_KIND)? == 1 {
            "System.IO.TextWriter"
        } else {
            "System.IO.Stream"
        };
        virtual_call(vm, &source, owner, "Close", vec![], TypeSig::Void, &[]).map(|_| ())
    } else {
        Ok(())
    };
    result?;
    closing
}
fn parse_name_args(
    vm: &Runtime,
    args: &[Value],
    p: &[String],
    value: bool,
) -> Result<(String, String, Option<String>, Option<String>)> {
    let n = p
        .len()
        .checked_sub(usize::from(value))
        .ok_or_else(|| Error::Unsupported("XML name overload".into()))?;
    let offset = 1;
    if !p.iter().all(|s| s == "System.String") {
        return Err(Error::Unsupported("XML name overload".into()));
    }
    let (prefix, local, ns) = match n {
        1 => (String::new(), text(vm, &args[offset])?, None),
        2 => (
            String::new(),
            text(vm, &args[offset])?,
            Some(optional_text(vm, &args[offset + 1])?),
        ),
        3 => (
            optional_text(vm, &args[offset])?,
            text(vm, &args[offset + 1])?,
            if matches!(args[offset + 2], Value::Null) {
                None
            } else {
                Some(text(vm, &args[offset + 2])?)
            },
        ),
        _ => return Err(Error::Unsupported("XML name overload".into())),
    };
    let value = if value {
        Some(optional_text(vm, args.last().unwrap())?)
    } else {
        None
    };
    Ok((prefix, local, ns, value))
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
) -> VmResult<Option<Value>> {
    if !e.signature.has_this {
        if e.name != "Create" || !(p.len() == 1 || p.len() == 2) {
            return Err(unsupported(e));
        }
        if p.len() == 2 && p[1] != WRITER_SETTINGS {
            return Err(unsupported(e));
        }
        if matches!(args[0], Value::Null) {
            return Err(null("output").into());
        }
        let endpoint = match p[0].as_str() {
            "System.Text.StringBuilder" => 0,
            "System.IO.TextWriter" => 1,
            "System.IO.Stream" => 2,
            _ => return Err(unsupported(e)),
        };
        let settings = if p.len() == 2 && !matches!(args[1], Value::Null) {
            snapshot(vm, &args[1], true)?
        } else {
            let s = object(vm, WRITER_SETTINGS, &[])?;
            initialize_settings(vm, &s, true)?;
            set(vm, &s, READ_ONLY, Value::I32(1))?;
            s
        };
        if int(vm, &settings, CONFORMANCE)? == 0 {
            return Err(Error::Unsupported(
                "automatic XML conformance detection is not implemented".into(),
            )
            .into());
        }
        if int(vm, &settings, ASYNC)? != 0 {
            return Err(
                Error::Unsupported("asynchronous XML writer is not implemented".into()).into(),
            );
        }
        let enc = match endpoint {
            0 => encoding(vm, true)?,
            1 => virtual_call(
                vm,
                &args[0],
                "System.IO.TextWriter",
                "get_Encoding",
                vec![],
                TypeSig::Object,
                &[],
            )?
            .ok_or_else(|| invalid("TextWriter.Encoding returned void"))?,
            _ => {
                let e = get(vm, &settings, ENCODING)?;
                if matches!(e, Value::Null) {
                    encoding(vm, false)?
                } else {
                    e
                }
            }
        };
        set(vm, &settings, ENCODING, enc.clone())?;
        let data = string(vm, "")?;
        let stack = array(vm, vec![])?;
        return Ok(Some(object(
            vm,
            WRITER_IMPL,
            &[
                (SOURCE, args[0].clone()),
                (SETTINGS, settings),
                (ENCODING, enc),
                (DATA, data),
                (STACK, stack),
                (ENDPOINT_KIND, Value::I32(endpoint)),
                (STATE, Value::I32(0)),
                (WRITTEN, Value::I64(0)),
            ],
        )?));
    }
    let r = &args[0];
    if matches!(e.name.as_str(), "Close" | "Dispose") && (p.is_empty() || p == ["System.Boolean"]) {
        return close(vm, r).map(|_| None);
    }
    if e.name == "get_WriteState" && p.is_empty() {
        return Ok(Some(Value::I32(int(vm, r, STATE)?)));
    }
    if e.name == "get_Settings" && p.is_empty() {
        return Ok(Some(get(vm, r, SETTINGS)?));
    }
    if e.name == "Flush" && p.is_empty() {
        return flush(vm, r).map(|_| None);
    }
    if int(vm, r, STATE)? == 5 {
        set(vm, r, STATE, Value::I32(6))?;
        return Err(state_error("The XML writer is closed.").into());
    }
    if int(vm, r, STATE)? == 6 {
        return Err(state_error("The XML writer is in an error state.").into());
    }
    let result = (|| {
        match e.name.as_str() {
            "WriteNode" if p == [READER, "System.Boolean"] => {
                args[2].as_i32()?;
                copy_node(vm, r, &args[1])?;
            }
            "WriteStartDocument" if p.is_empty() || p == ["System.Boolean"] => {
                if int(vm, r, STATE)? != 0 {
                    return Err(state_error("A document has already started.").into());
                }
                declaration(
                    vm,
                    r,
                    if p.is_empty() {
                        None
                    } else {
                        Some(args[1].as_i32()? != 0)
                    },
                    true,
                )?;
            }
            "WriteEndDocument" if p.is_empty() => {
                while !frames(vm, r)?.is_empty() {
                    end_element(vm, r, false)?;
                }
                if int(vm, r, ROOT_SEEN)? == 0 {
                    return Err(state_error("Root element is missing.").into());
                }
            }
            "WriteStartElement" => {
                let (mut prefix, local, ns, _) = parse_name_args(vm, args, p, false)?;
                if p.len() == 2 || p.len() == 3 && matches!(args[1], Value::Null) {
                    if let Some(uri) = &ns {
                        if let Some((k, _)) = namespaces(vm, r)?.iter().find(|(_, v)| *v == uri) {
                            prefix = k.clone();
                        }
                    }
                }
                start_element(vm, r, &prefix, &local, ns.as_deref())?;
            }
            "WriteEndElement" | "WriteFullEndElement" if p.is_empty() => {
                end_element(vm, r, e.name == "WriteFullEndElement")?;
            }
            "WriteElementString" => {
                let (mut prefix, local, ns, value) = parse_name_args(vm, args, p, true)?;
                if p.len() == 3 || p.len() == 4 && matches!(args[1], Value::Null) {
                    if let Some(uri) = &ns {
                        if let Some((k, _)) = namespaces(vm, r)?.iter().find(|(_, v)| *v == uri) {
                            prefix = k.clone();
                        }
                    }
                }
                start_element(vm, r, &prefix, &local, ns.as_deref())?;
                if !value.as_ref().unwrap().is_empty() {
                    write_text(vm, r, value.as_ref().unwrap(), false)?;
                }
                end_element(vm, r, false)?;
            }
            "WriteAttributeString" => {
                if int(vm, r, STATE)? == 3 {
                    end_attribute(vm, r)?;
                }
                let (prefix, local, ns, value) = parse_name_args(vm, args, p, true)?;
                attribute(
                    vm,
                    r,
                    &prefix,
                    &local,
                    ns.as_deref(),
                    value.as_ref().unwrap(),
                )?;
            }
            "WriteStartAttribute" => {
                if int(vm, r, STATE)? == 3 {
                    end_attribute(vm, r)?;
                }
                if int(vm, r, START_OPEN)? == 0 {
                    return Err(state_error("An attribute requires an element.").into());
                }
                let (prefix, local, ns, _) = parse_name_args(vm, args, p, false)?;
                let prefix = string(vm, &prefix)?;
                let local = string(vm, &local)?;
                let ns = if let Some(ns) = ns {
                    string(vm, &ns)?
                } else {
                    Value::Null
                };
                let value = string(vm, "")?;
                let a = object(
                    vm,
                    "System.Object",
                    &[
                        (PREFIX, prefix),
                        (LOCAL, local),
                        (NAMESPACE, ns),
                        (TEXT, value),
                    ],
                )?;
                set(vm, r, PENDING_ATTRIBUTE, a)?;
                set(vm, r, STATE, Value::I32(3))?;
            }
            "WriteEndAttribute" if p.is_empty() => {
                end_attribute(vm, r)?;
            }
            "WriteChars" | "WriteRaw" if p == ["System.Char[]", "System.Int32", "System.Int32"] => {
                let value = char_slice(vm, args)?;
                write_text(vm, r, &value, e.name == "WriteRaw")?;
            }
            "WriteSurrogateCharEntity" => {
                let low = args[1].as_i32()? as u32;
                let high = args[2].as_i32()? as u32;
                if !(0xdc00..=0xdfff).contains(&low) || !(0xd800..=0xdbff).contains(&high) {
                    return Err(argument("Invalid UTF-16 surrogate pair.").into());
                }
                let code = 0x10000 + ((high - 0xd800) << 10) + low - 0xdc00;
                let character = char::from_u32(code).ok_or_else(|| argument("Invalid XML scalar."))?;
                write_content(vm, r, &format!("&#x{code:X};"), character.encode_utf8(&mut [0; 4]), true)?;
            }
            "WriteString" | "WriteRaw" | "WriteWhitespace" if p == ["System.String"] => {
                let value = optional_text(vm, &args[1])?;
                if e.name == "WriteWhitespace" && !parser::whitespace(&value) {
                    return Err(argument("Invalid whitespace.").into());
                }
                write_text(vm, r, &value, e.name == "WriteRaw")?;
            }
            "WriteComment" | "WriteCData" if p == ["System.String"] => {
                let value = optional_text(vm, &args[1])?;
                if value.chars().any(|c| !parser::valid_char(c)) {
                    return Err(argument("Invalid XML character.").into());
                }
                if int(vm, r, STATE)? == 0 {
                    declaration(vm, r, None, false)?;
                }
                finish_start(vm, r)?;
                if e.name == "WriteComment" {
                    if value.contains("--") || value.ends_with('-') {
                        return Err(argument("Invalid XML comment.").into());
                    }
                    append(vm, r, &format!("<!--{value}-->"))?;
                } else {
                    if frames(vm, r)?.is_empty()
                        && int(vm, &get(vm, r, SETTINGS)?, CONFORMANCE)? == 2
                    {
                        return Err(state_error("CDATA is not allowed outside the root.").into());
                    }
                    let escaped = value.replace("]]>", "]]]]><![CDATA[>");
                    append(vm, r, &format!("<![CDATA[{escaped}]]>"))?;
                    if let Some(f) = frames(vm, r)?.last() {
                        set(vm, f, HAS_TEXT, Value::I32(1))?;
                    }
                }
                set(
                    vm,
                    r,
                    STATE,
                    Value::I32(
                        if frames(vm, r)?.is_empty() && int(vm, r, ROOT_SEEN)? == 0 {
                            1
                        } else {
                            4
                        },
                    ),
                )?;
            }
            "WriteProcessingInstruction" if p == ["System.String", "System.String"] => {
                let name = text(vm, &args[1])?;
                let value = optional_text(vm, &args[2])?;
                if !parser::valid_name(&name, false)
                    || name.eq_ignore_ascii_case("xml")
                    || value.contains("?>")
                {
                    return Err(argument("Invalid processing instruction.").into());
                }
                if int(vm, r, STATE)? == 0 {
                    declaration(vm, r, None, false)?;
                }
                finish_start(vm, r)?;
                append(vm, r, &format!("<?{name} {value}?>"))?;
            }
            "WriteEntityRef" if p == ["System.String"] => {
                let name = text(vm, &args[1])?;
                if !parser::valid_name(&name, false) {
                    return Err(argument("Invalid entity name.").into());
                }
                let entity = format!("&{name};");
                let logical = match name.as_str() {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    _ => &entity,
                };
                write_content(vm, r, &entity, logical, true)?;
            }
            "WriteCharEntity" if p == ["System.Char"] => {
                let c = char::from_u32(args[1].as_i32()? as u32)
                    .filter(|c| parser::valid_char(*c))
                    .ok_or_else(|| argument("Invalid XML character."))?;
                write_content(vm, r, &format!("&#x{:X};", c as u32), c.encode_utf8(&mut [0; 4]), true)?;
            }
            "WriteValue" if p.len() == 1 => {
                let value = match p[0].as_str() {
                    "System.String" => optional_text(vm, &args[1])?,
                    "System.Int32" => args[1].as_i32()?.to_string(),
                    "System.Int64" => args[1].as_i64()?.to_string(),
                    "System.Boolean" => {
                        if args[1].as_i32()? != 0 {
                            "true".into()
                        } else {
                            "false".into()
                        }
                    }
                    _ => return Err(unsupported(e)),
                };
                write_text(vm, r, &value, false)?;
            }
            "LookupPrefix" if p == ["System.String"] => {
                let ns = text(vm, &args[1])?;
                let map = namespaces(vm, r)?;
                for (k, v) in map {
                    if v == ns {
                        return Ok(Some(string(vm, &k)?));
                    }
                }
                return Ok(Some(Value::Null));
            }
            _ => return Err(unsupported(e)),
        }
        Ok(None)
    })();
    if result.is_err() {
        set(vm, r, STATE, Value::I32(6))?;
    }
    result
}

/// Internal fragment writer used by ReadInnerXml / ReadOuterXml. Its string is
/// an explicitly requested result; it has no endpoint and is never flushed.
pub(super) fn fragment_writer(vm: &mut Runtime) -> VmResult<Value> {
    let settings = object(vm, WRITER_SETTINGS, &[])?;
    initialize_settings(vm, &settings, true)?;
    set(vm, &settings, CONFORMANCE, Value::I32(1))?;
    set(vm, &settings, OMIT_DECLARATION, Value::I32(1))?;
    set(vm, &settings, NEWLINE_HANDLING, Value::I32(1))?;
    let data = string(vm, "")?;
    let stack = array(vm, vec![])?;
    object(
        vm,
        WRITER_IMPL,
        &[
            (SETTINGS, settings),
            (DATA, data),
            (STACK, stack),
            (ENDPOINT_KIND, Value::I32(-1)),
            (STATE, Value::I32(0)),
        ],
    )
    .map_err(Trap::from)
}

pub(super) fn copy_event(vm: &mut Runtime, writer: &Value, reader: &Value) -> VmResult<()> {
    let kind = reader::kind(vm, reader)?;
    let Some(node) = reader::underlying(vm, reader)? else {
        return Ok(());
    };
    match kind {
        1 => {
            start_element(
                vm,
                writer,
                &text(vm, &get(vm, &node, PREFIX)?)?,
                &text(vm, &get(vm, &node, LOCAL)?)?,
                Some(&text(vm, &get(vm, &node, NAMESPACE)?)?),
            )?;
            for attr in values(vm, &get(vm, &node, ATTRIBUTES)?)? {
                attribute(
                    vm,
                    writer,
                    &text(vm, &get(vm, &attr, PREFIX)?)?,
                    &text(vm, &get(vm, &attr, LOCAL)?)?,
                    Some(&text(vm, &get(vm, &attr, NAMESPACE)?)?),
                    &text(vm, &get(vm, &attr, TEXT)?)?,
                )?;
            }
            if int(vm, &node, EMPTY)? != 0 {
                end_element(vm, writer, false)?;
            }
        }
        15 => end_element(vm, writer, true)?,
        3 | 13 | 14 => {
            reader::finish_value(vm, reader)?;
            write_text(vm, writer, &reader::value_text(vm, reader)?, false)?;
        }
        4 | 7 | 8 => {
            let value = reader::value_text(vm, reader)?;
            if int(vm, writer, STATE)? == 0 {
                declaration(vm, writer, None, false)?;
            }
            finish_start(vm, writer)?;
            let markup = match kind {
                4 => format!("<![CDATA[{}]]>", value.replace("]]>", "]]]]><![CDATA[>")),
                7 => {
                    let name = text(vm, &get(vm, &node, NAME)?)?;
                    if value.is_empty() {
                        format!("<?{name}?>")
                    } else {
                        format!("<?{name} {value}?>")
                    }
                }
                _ => format!("<!--{value}-->"),
            };
            append(vm, writer, &markup)?;
            if kind == 4 {
                if let Some(frame) = frames(vm, writer)?.last() {
                    set(vm, frame, HAS_TEXT, Value::I32(1))?;
                }
            }
            set(
                vm,
                writer,
                STATE,
                Value::I32(
                    if frames(vm, writer)?.is_empty() && int(vm, writer, ROOT_SEEN)? == 0 {
                        1
                    } else {
                        4
                    },
                ),
            )?;
        }
        17 => {
            if int(vm, writer, STATE)? != 0 {
                return Err(state_error("XML declaration must be first.").into());
            }
            let settings = get(vm, writer, SETTINGS)?;
            if int(vm, &settings, CONFORMANCE)? == 1 {
                return Err(state_error("An XML declaration is not allowed in a fragment.").into());
            }
            if int(vm, &settings, OMIT_DECLARATION)? == 0 {
                append(
                    vm,
                    writer,
                    &format!("<?xml {}?>", text(vm, &get(vm, &node, TEXT)?)?),
                )?;
            }
            set(vm, writer, DECLARATION, Value::I32(1))?;
            set(vm, writer, STATE, Value::I32(1))?;
        }
        0 | 2 => {}
        _ => {
            return Err(Error::Unsupported(
                "XML node kind is outside the synchronous copy profile".into(),
            )
            .into())
        }
    }
    Ok(())
}

pub(super) fn copy_node(vm: &mut Runtime, writer: &Value, reader: &Value) -> VmResult<()> {
    if matches!(reader, Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "reader"));
    }
    let ty = vm.value_type(reader)?;
    if vm.base_type_name(&ty)? != READER_IMPL {
        return Err(Error::Unsupported(
            "WriteNode requires an XmlReader.Create reader in this profile".into(),
        )
        .into());
    }
    let initial = int(vm, reader, STATE)? == 0;
    if initial && !reader::read(vm, reader)? {
        return Ok(());
    }
    let Some(node) = reader::underlying(vm, reader)? else {
        return Ok(());
    };
    let depth = int(vm, &node, DEPTH)?;
    let subtree = reader::kind(vm, reader)? == 1 && int(vm, &node, EMPTY)? == 0;
    if reader::kind(vm, reader)? == 2 {
        reader::read(vm, reader)?;
        return Ok(());
    }
    loop {
        let mark = vm.transient_roots.len();
        let done = !initial
            && (!subtree
                || reader::kind(vm, reader)? == 15
                    && reader::underlying(vm, reader)?
                        .is_some_and(|n| int(vm, &n, DEPTH).ok() == Some(depth)));
        let result = copy_event(vm, writer, reader);
        vm.transient_roots.truncate(mark);
        result?;
        let more = reader::read(vm, reader)?;
        if done || !more {
            break;
        }
    }
    Ok(())
}
