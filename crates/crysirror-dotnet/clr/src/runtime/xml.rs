//! Synchronous XML reader/writer contracts, with all long-lived state in traced
//! managed objects. XML entities never perform host file or network I/O.
use super::*;
pub(crate) mod convert;
mod input;
mod parser;
mod reader;
mod serializer;
#[cfg(test)]
mod tests;
mod text;
mod writer;

const READER: &str = "System.Xml.XmlReader";
const WRITER: &str = "System.Xml.XmlWriter";
const READER_IMPL: &str = "System.Xml.XmlTextReaderImpl";
const WRITER_IMPL: &str = "System.Xml.XmlWellFormedWriter";
const READER_SETTINGS: &str = "System.Xml.XmlReaderSettings";
const WRITER_SETTINGS: &str = "System.Xml.XmlWriterSettings";
const STRING_READER: &str = "System.IO.StringReader";
const STRING_WRITER: &str = "System.IO.StringWriter";
const SOURCE: u32 = 0xfd30_0001;
const SETTINGS: u32 = 0xfd30_0002;
const STATE: u32 = 0xfd30_0003;
const DATA: u32 = 0xfd30_0004;
const POSITION: u32 = 0xfd30_0005;
const ATTRIBUTE: u32 = 0xfd30_0006;
const ATTRIBUTE_TEXT: u32 = 0xfd30_0007;
const ENDPOINT_KIND: u32 = 0xfd30_0008;
const CLOSED: u32 = 0xfd30_0009;
const WRITTEN: u32 = 0xfd30_000a;
const STACK: u32 = 0xfd30_000b;
const START_OPEN: u32 = 0xfd30_000c;
const ROOT_SEEN: u32 = 0xfd30_000d;
const DECLARATION: u32 = 0xfd30_000e;
const PENDING_ATTRIBUTE: u32 = 0xfd30_000f;
const NAME_TABLE: u32 = 0xfd30_0010;
const BASE_URI: u32 = 0xfd30_0011;
const KIND: u32 = 0xfd30_0020;
const NAME: u32 = 0xfd30_0021;
const LOCAL: u32 = 0xfd30_0022;
const PREFIX: u32 = 0xfd30_0023;
const NAMESPACE: u32 = 0xfd30_0024;
const TEXT: u32 = 0xfd30_0025;
const DEPTH: u32 = 0xfd30_0026;
const EMPTY: u32 = 0xfd30_0027;
const ATTRIBUTES: u32 = 0xfd30_0028;
const NAMESPACES: u32 = 0xfd30_0029;
const LINE: u32 = 0xfd30_002a;
const COLUMN: u32 = 0xfd30_002b;
const SPACE: u32 = 0xfd30_002c;
const LANGUAGE: u32 = 0xfd30_002d;
const HAS_TEXT: u32 = 0xfd30_002e;
const HAS_CHILD: u32 = 0xfd30_002f;
const CLOSE_ENDPOINT: u32 = 0xfd30_0040;
const IGNORE_WHITESPACE: u32 = 0xfd30_0041;
const IGNORE_COMMENTS: u32 = 0xfd30_0042;
const IGNORE_PI: u32 = 0xfd30_0043;
const CONFORMANCE: u32 = 0xfd30_0044;
const DTD: u32 = 0xfd30_0045;
const CHECK_CHARS: u32 = 0xfd30_0046;
const MAX_CHARS: u32 = 0xfd30_0047;
const OMIT_DECLARATION: u32 = 0xfd30_0048;
const INDENT: u32 = 0xfd30_0049;
const INDENT_CHARS: u32 = 0xfd30_004a;
const NEWLINE: u32 = 0xfd30_004b;
const NEWLINE_HANDLING: u32 = 0xfd30_004c;
const ASYNC: u32 = 0xfd30_004d;
const READ_ONLY: u32 = 0xfd30_004e;
const ENCODING: u32 = 0xfd30_004f;
const END_DOCUMENT_ON_CLOSE: u32 = 0xfd30_0050;
const NEWLINE_ATTRIBUTES: u32 = 0xfd30_0051;
const MAX_ENTITY_CHARS: u32 = 0xfd30_0052;
const INPUT_BLOCK: u32 = 0xfd30_0053;
const INPUT_EOF: u32 = 0xfd30_0054;
const TOTAL_CHARS: u32 = 0xfd30_0055;
const CODEC: u32 = 0xfd30_0056;
const BYTE_CARRY: u32 = 0xfd30_0057;
const BYTE_COUNT: u32 = 0xfd30_0058;
const SURROGATE: u32 = 0xfd30_0059;
const PARSER_OFFSET: u32 = 0xfd30_005a;
const PARSER_LINE: u32 = 0xfd30_005b;
const PARSER_COLUMN: u32 = 0xfd30_005c;
const PARSER_CR: u32 = 0xfd30_005d;
const PARSER_ROOT: u32 = 0xfd30_005e;
const VALUE_POSITION: u32 = 0xfd30_005f;
const READING: u32 = 0xfd30_0060;
const INITIALIZED: u32 = 0xfd30_0061;
const CHUNK_FAILED: u32 = 0xfd30_0062;
const INPUT_USED: u32 = 0xfd30_0063;
const DECODE_ERROR: u32 = 0xfd30_0064;
const VALUE_PARTIAL: u32 = 0xfd30_0065;
const QUOTE: u32 = 0xfd30_0066;
const VALUE_LINE: u32 = 0xfd30_0067;
const VALUE_COLUMN: u32 = 0xfd30_0068;
const VALUE_RETRY_PREFIX: u32 = 0xfd30_0069;
const INPUT_CALLBACK_FAILED: u32 = 0xfd30_006a;

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("XML method/signature {} {:?}", e.name, e.signature)).into()
}
fn xml_error(message: &str) -> Error {
    managed("System.Xml.XmlException", message)
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn null(message: &str) -> Error {
    managed("System.ArgumentNullException", message)
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn state_error(message: &str) -> Error {
    managed("System.InvalidOperationException", message)
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn get(vm: &Runtime, r: &Value, token: u32) -> Result<Value> {
    match vm.deref(r)? {
        Value::Object(object) => match vm.heap.get(object)? {
            ObjectData::Instance { ty, fields } => Ok(fields
                .get(&field(ty, token))
                .cloned()
                .unwrap_or(Value::Null)),
            _ => Err(invalid("XML state object is not an instance")),
        },
        _ => Err(invalid("XML state requires an object")),
    }
}
fn set(vm: &mut Runtime, r: &Value, token: u32, value: Value) -> Result<()> {
    let o = r.as_object()?;
    let mut data = vm.heap.get(o)?.clone();
    let ObjectData::Instance { ty, fields } = &mut data else {
        return Err(invalid("XML state object is not an instance"));
    };
    fields.insert(field(ty, token), value);
    vm.heap.replace_data(o, data)
}
fn int(vm: &Runtime, r: &Value, token: u32) -> Result<i32> {
    match get(vm, r, token)? {
        Value::Null => Ok(0),
        v => v.as_i32(),
    }
}
fn number(vm: &Runtime, r: &Value, token: u32) -> Result<i64> {
    match get(vm, r, token)? {
        Value::Null => Ok(0),
        Value::I32(v) => Ok(v as i64),
        v => v.as_i64(),
    }
}
fn object(vm: &mut Runtime, name: &str, values: &[(u32, Value)]) -> Result<Value> {
    let ty = vm.builtin_type(name);
    let value = Value::Object(
        vm.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: values
                .iter()
                .map(|(key, val)| (field(&ty, *key), val.clone()))
                .collect(),
        })?,
    );
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn string(vm: &mut Runtime, text: &str) -> Result<Value> {
    let v = Value::Object(vm.string(text)?);
    vm.transient_roots.push(v.clone());
    Ok(v)
}
fn units(vm: &mut Runtime, text: Vec<u16>) -> Result<Value> {
    let v = Value::Object(vm.string_utf16(text)?);
    vm.transient_roots.push(v.clone());
    Ok(v)
}
fn text(vm: &Runtime, value: &Value) -> Result<String> {
    if matches!(value, Value::Null) {
        return Err(null("value"));
    }
    String::from_utf16(&vm.string_value(value)?)
        .map_err(|_| xml_error("Invalid UTF-16 in XML input."))
}
fn optional_text(vm: &Runtime, value: &Value) -> Result<String> {
    if matches!(value, Value::Null) {
        Ok(String::new())
    } else {
        text(vm, value)
    }
}
fn array(vm: &mut Runtime, values: Vec<Value>) -> Result<Value> {
    vm.heap
        .check_array_allocation(values.len(), 1, &Value::Null)?;
    let ty = vm.builtin_type("System.Object");
    let value = Value::Object(vm.heap.allocate(ObjectData::Array {
        element_type: ty,
        lengths: vec![values.len()],
        lower_bounds: vec![0],
        elements: values.into(),
    })?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn values(vm: &Runtime, value: &Value) -> Result<Vec<Value>> {
    if matches!(value, Value::Null) {
        return Ok(Vec::new());
    }
    match vm.heap.get(value.as_object()?)? {
        ObjectData::Array { elements, .. } => Ok(elements.to_vec()),
        _ => Err(invalid("XML list state is not an array")),
    }
}
fn work(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(count as u64)
        .ok_or_else(|| Error::ResourceLimit("XML budget overflow".into()))?;
    if vm.config.max_steps.is_some_and(|n| vm.steps > n) {
        return Err(Error::ResourceLimit(
            "XML execution budget exhausted".into(),
        ));
    }
    Ok(())
}
fn virtual_call(
    vm: &mut Runtime,
    r: &Value,
    owner: &str,
    name: &str,
    params: Vec<TypeSig>,
    ret: TypeSig,
    args: &[Value],
) -> VmResult<Option<Value>> {
    work(vm, 1)?;
    vm.linq_interface(r.clone(), owner, vec![], name, params, ret, args)
}
fn snapshot(vm: &mut Runtime, original: &Value, readonly: bool) -> Result<Value> {
    let ObjectData::Instance { ty, fields } = vm.heap.get(original.as_object()?)?.clone() else {
        return Err(invalid("XML settings state"));
    };
    let new = Value::Object(vm.heap.allocate(ObjectData::Instance { ty, fields })?);
    vm.transient_roots.push(new.clone());
    set(vm, &new, READ_ONLY, Value::I32(readonly as i32))?;
    Ok(new)
}
fn initialize_settings(vm: &mut Runtime, r: &Value, writing: bool) -> Result<()> {
    let props = [
        (CLOSE_ENDPOINT, 0),
        (IGNORE_WHITESPACE, 0),
        (IGNORE_COMMENTS, 0),
        (IGNORE_PI, 0),
        (CONFORMANCE, 2),
        (DTD, 0),
        (CHECK_CHARS, 1),
        (OMIT_DECLARATION, 0),
        (INDENT, 0),
        (NEWLINE_HANDLING, 0),
        (ASYNC, 0),
        (READ_ONLY, 0),
        (END_DOCUMENT_ON_CLOSE, 1),
        (NEWLINE_ATTRIBUTES, 0),
    ];
    for (k, v) in props {
        set(vm, r, k, Value::I32(v))?;
    }
    set(vm, r, MAX_CHARS, Value::I64(0))?;
    set(vm, r, MAX_ENTITY_CHARS, Value::I64(10_000_000))?;
    if writing {
        let indent = string(vm, "  ")?;
        set(vm, r, INDENT_CHARS, indent)?;
        let newline = string(vm, if cfg!(windows) { "\r\n" } else { "\n" })?;
        set(vm, r, NEWLINE, newline)?;
    }
    Ok(())
}
fn settings(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    writing: bool,
    p: &[String],
) -> VmResult<Option<Value>> {
    let r = &args[0];
    if e.name == ".ctor" && p.is_empty() {
        initialize_settings(vm, r, writing)?;
        return Ok(None);
    }
    if e.name == "Clone" && p.is_empty() {
        return Ok(Some(snapshot(vm, r, false)?));
    }
    if e.name == "Reset" && p.is_empty() {
        if int(vm, r, READ_ONLY)? != 0 {
            return Err(xml_error("The settings are read-only.").into());
        }
        initialize_settings(vm, r, writing)?;
        return Ok(None);
    }
    let (set_property, name) = if let Some(n) = e.name.strip_prefix("get_") {
        (false, n)
    } else if let Some(n) = e.name.strip_prefix("set_") {
        (true, n)
    } else {
        return Err(unsupported(e));
    };
    if set_property && int(vm, r, READ_ONLY)? != 0 {
        return Err(xml_error("The settings are read-only.").into());
    }
    let key = match name {
        "CloseInput" if !writing => CLOSE_ENDPOINT,
        "CloseOutput" if writing => CLOSE_ENDPOINT,
        "IgnoreWhitespace" if !writing => IGNORE_WHITESPACE,
        "IgnoreComments" if !writing => IGNORE_COMMENTS,
        "IgnoreProcessingInstructions" if !writing => IGNORE_PI,
        "ConformanceLevel" => CONFORMANCE,
        "DtdProcessing" if !writing => DTD,
        "CheckCharacters" => CHECK_CHARS,
        "MaxCharactersInDocument" if !writing => MAX_CHARS,
        "MaxCharactersFromEntities" if !writing => MAX_ENTITY_CHARS,
        "OmitXmlDeclaration" if writing => OMIT_DECLARATION,
        "Indent" if writing => INDENT,
        "IndentChars" if writing => INDENT_CHARS,
        "NewLineChars" if writing => NEWLINE,
        "NewLineHandling" if writing => NEWLINE_HANDLING,
        "Async" => ASYNC,
        "WriteEndDocumentOnClose" if writing => END_DOCUMENT_ON_CLOSE,
        "NewLineOnAttributes" if writing => NEWLINE_ATTRIBUTES,
        "Encoding" if writing => ENCODING,
        "NameTable" if !writing => NAME_TABLE,
        "XmlResolver" if !writing && set_property => {
            if !matches!(args[1], Value::Null) {
                return Err(Error::Unsupported(
                    "XML external resolvers are not implemented".into(),
                )
                .into());
            }
            return Ok(None);
        }
        _ => return Err(unsupported(e)),
    };
    if !set_property && p.is_empty() {
        if key == ENCODING && matches!(get(vm, r, key)?, Value::Null) {
            return Ok(Some(writer::encoding(vm, false)?));
        }
        return Ok(Some(get(vm, r, key)?));
    }
    if !set_property || p.len() != 1 {
        return Err(unsupported(e));
    }
    if int(vm, r, READ_ONLY)? != 0 {
        return Err(xml_error("The settings are read-only.").into());
    }
    if matches!(key, CONFORMANCE | DTD | NEWLINE_HANDLING) && !(0..=2).contains(&args[1].as_i32()?)
    {
        return Err(range(name).into());
    }
    if key == CHECK_CHARS && args[1].as_i32()? == 0 {
        return Err(Error::Unsupported(
            "XML character checking cannot be disabled in this profile".into(),
        )
        .into());
    }
    // LoadOptions on Mono sets Parse even for documents with no DOCTYPE.
    // Store the settings value. The parser rejects DTD declarations in Parse
    // mode before reading any entity, and never opens an external resolver.
    if matches!(key, MAX_CHARS | MAX_ENTITY_CHARS) && args[1].as_i64()? < 0 {
        return Err(range(name).into());
    }
    if matches!(key, INDENT_CHARS | NEWLINE | ENCODING) && matches!(args[1], Value::Null) {
        return Err(null(name).into());
    }
    if matches!(key, INDENT_CHARS | NEWLINE) {
        text(vm, &args[1])?;
    }
    if key == NAME_TABLE && !matches!(args[1], Value::Null) {
        let t = vm.value_type(&args[1])?;
        if !t.is_builtin() || vm.base_type_name(&t)? != "System.Xml.NameTable" {
            return Err(Error::Unsupported("custom XmlNameTable is not implemented".into()).into());
        }
    }
    set(vm, r, key, args[1].clone())?;
    Ok(None)
}
fn name_table(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
) -> VmResult<Option<Value>> {
    let r = &args[0];
    if e.name == ".ctor" && p.is_empty() {
        let a = array(vm, vec![])?;
        set(vm, r, DATA, a)?;
        return Ok(None);
    }
    if !matches!(e.name.as_str(), "Add" | "Get") {
        return Err(unsupported(e));
    }
    let candidate = match p {
        [s] if s == "System.String" => {
            text(vm, &args[1])?;
            args[1].clone()
        }
        [a, b, c] if a == "System.Char[]" && b == "System.Int32" && c == "System.Int32" => {
            let vals = values(vm, &args[1])?;
            let start = usize::try_from(args[2].as_i32()?).map_err(|_| range("offset"))?;
            let length = usize::try_from(args[3].as_i32()?).map_err(|_| range("length"))?;
            let selected = vals
                .get(start..start.checked_add(length).ok_or_else(|| range("length"))?)
                .ok_or_else(|| range("length"))?;
            units(
                vm,
                selected
                    .iter()
                    .map(|v| v.as_i32().map(|i| i as u16))
                    .collect::<Result<Vec<_>>>()?,
            )?
        }
        _ => return Err(unsupported(e)),
    };
    let source = vm.string_value(&candidate)?;
    let mut entries = values(vm, &get(vm, r, DATA)?)?;
    for entry in &entries {
        if vm.string_value(entry)? == source {
            return Ok(Some(entry.clone()));
        }
    }
    if e.name == "Get" {
        return Ok(Some(Value::Null));
    }
    entries.push(candidate.clone());
    let a = array(vm, entries)?;
    set(vm, r, DATA, a)?;
    Ok(Some(candidate))
}

fn supported_parameters(family: &str, name: &str, p: &[String]) -> bool {
    let strings = p.iter().all(|t| t == "System.String");
    if name == "Dispose" {
        return p.is_empty() || p == ["System.Boolean"];
    }
    if name == "Close" {
        return p.is_empty();
    }
    if matches!(family, READER_SETTINGS | WRITER_SETTINGS) {
        if matches!(name, ".ctor" | "Clone" | "Reset") {
            return p.is_empty();
        }
        if name.starts_with("get_") {
            return p.is_empty();
        }
        if let Some(n) = name.strip_prefix("set_") {
            let ty = match n {
                "ConformanceLevel" => "System.Xml.ConformanceLevel",
                "DtdProcessing" => "System.Xml.DtdProcessing",
                "NewLineHandling" => "System.Xml.NewLineHandling",
                "MaxCharactersInDocument" | "MaxCharactersFromEntities" => "System.Int64",
                "NewLineChars" | "IndentChars" => "System.String",
                "Encoding" => "System.Text.Encoding",
                "NameTable" => "System.Xml.XmlNameTable",
                "XmlResolver" => "System.Xml.XmlResolver",
                "CloseInput"
                | "CloseOutput"
                | "IgnoreWhitespace"
                | "IgnoreComments"
                | "IgnoreProcessingInstructions"
                | "CheckCharacters"
                | "OmitXmlDeclaration"
                | "Indent"
                | "Async"
                | "WriteEndDocumentOnClose"
                | "NewLineOnAttributes" => "System.Boolean",
                _ => return false,
            };
            return p == [ty];
        }
        return false;
    }
    if matches!(family, READER | READER_IMPL) {
        return match name {
            "Create" => {
                (1..=3).contains(&p.len())
                    && matches!(
                        p[0].as_str(),
                        "System.IO.TextReader" | "System.IO.Stream" | "System.String"
                    )
                    && (p.len() < 2 || p[1] == READER_SETTINGS)
                    && (p.len() < 3 || p[2] == "System.String")
            }
            "GetAttribute" | "get_Item" | "MoveToAttribute" => {
                p == ["System.Int32"] || strings && (p.len() == 1 || p.len() == 2)
            }
            "ReadToFollowing" => strings && (p.len() == 1 || p.len() == 2),
            "IsStartElement" | "ReadStartElement" | "ReadElementString" => strings && p.len() <= 2,
            "ReadElementContentAsString" => p.is_empty() || strings && p.len() == 2,
            "ReadValueChunk" => p == ["System.Char[]", "System.Int32", "System.Int32"],
            "LookupNamespace" => p == ["System.String"],
            _ => p.is_empty(),
        };
    }
    if matches!(family, WRITER | WRITER_IMPL) {
        return match name {
            "Create" => {
                (p.len() == 1 || p.len() == 2)
                    && matches!(
                        p[0].as_str(),
                        "System.IO.TextWriter" | "System.IO.Stream" | "System.Text.StringBuilder"
                    )
                    && (p.len() == 1 || p[1] == WRITER_SETTINGS)
            }
            "WriteStartElement" | "WriteStartAttribute" => strings && (1..=3).contains(&p.len()),
            "WriteElementString" | "WriteAttributeString" => strings && (2..=4).contains(&p.len()),
            "WriteStartDocument" => p.is_empty() || p == ["System.Boolean"],
            "WriteProcessingInstruction" => p == ["System.String", "System.String"],
            "WriteNode" => p == [READER, "System.Boolean"],
            "WriteCharEntity" => p == ["System.Char"],
            "WriteRaw" => p == ["System.String"] || p == ["System.Char[]", "System.Int32", "System.Int32"],
            "WriteChars" => p == ["System.Char[]", "System.Int32", "System.Int32"],
            "WriteSurrogateCharEntity" => p == ["System.Char", "System.Char"],
            "WriteString" | "WriteWhitespace" | "WriteComment" | "WriteCData"
            | "WriteEntityRef" | "LookupPrefix" => p == ["System.String"],
            "WriteValue" => {
                p.len() == 1
                    && matches!(
                        p[0].as_str(),
                        "System.String" | "System.Boolean" | "System.Int32" | "System.Int64"
                    )
            }
            _ => p.is_empty(),
        };
    }
    if matches!(family, STRING_READER | "System.IO.TextReader") {
        return match name {
            ".ctor" => {
                if family == STRING_READER {
                    p == ["System.String"]
                } else {
                    p.is_empty()
                }
            }
            "Read" => p.is_empty() || p == ["System.Char[]", "System.Int32", "System.Int32"],
            "ReadBlock" => p == ["System.Char[]", "System.Int32", "System.Int32"],
            _ => p.is_empty(),
        };
    }
    if matches!(family, STRING_WRITER | "System.IO.TextWriter") {
        return match name {
            ".ctor" => {
                p.is_empty()
                    || p == ["System.IFormatProvider"]
                    || family == STRING_WRITER
                        && (p == ["System.Text.StringBuilder"]
                            || p == ["System.Text.StringBuilder", "System.IFormatProvider"])
            }
            "set_NewLine" => p == ["System.String"],
            "Write" | "WriteLine" => {
                name == "WriteLine" && p.is_empty()
                    || p == ["System.String"]
                    || p == ["System.Char"]
                    || p == ["System.Char[]", "System.Int32", "System.Int32"]
            }
            _ => p.is_empty(),
        };
    }
    if family == "System.Xml.XmlConvert" {
        return if name == "ToString" {
            p.len() == 1
                && matches!(
                    p[0].as_str(),
                    "System.Boolean" | "System.Int32" | "System.Int64" | "System.Double"
                )
        } else {
            p == ["System.String"]
        };
    }
    if matches!(family, "System.Xml.XmlNameTable" | "System.Xml.NameTable") {
        return if name == ".ctor" {
            p.is_empty()
        } else {
            p == ["System.String"] || p == ["System.Char[]", "System.Int32", "System.Int32"]
        };
    }
    false
}

fn valid_signature(
    vm: &mut Runtime,
    e: &ExternalMethod,
    family: &str,
    p: &[String],
) -> VmResult<()> {
    let expected_this = !(family == "System.Xml.XmlConvert" || e.name == "Create");
    if e.signature.has_this != expected_this || !supported_parameters(family, &e.name, p) {
        return Err(unsupported(e));
    }
    if e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.generic_arity != 0
        || !e.method_args.is_empty()
        || !e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
            .all(|s| vm.linq_signature_type_kind(e, s, 0))
    {
        return Err(unsupported(e));
    }
    let t = vm.resolve_sig(
        e.assembly,
        &e.signature.return_type,
        &e.owner.generic_args,
        &e.method_args,
    )?;
    let actual = vm.type_name(&t)?;
    let name = e.name.as_str();
    let expected =
        if matches!(name, ".ctor" | "Close" | "Dispose" | "Reset") || name.starts_with("set_") {
            "System.Void"
        } else if matches!(family, READER_SETTINGS | WRITER_SETTINGS) {
            match name {
                "Clone" => family,
                "get_Encoding" => "System.Text.Encoding",
                "get_NameTable" => "System.Xml.XmlNameTable",
                "get_ConformanceLevel" => "System.Xml.ConformanceLevel",
                "get_DtdProcessing" => "System.Xml.DtdProcessing",
                "get_NewLineHandling" => "System.Xml.NewLineHandling",
                "get_MaxCharactersInDocument" | "get_MaxCharactersFromEntities" => "System.Int64",
                "get_IndentChars" | "get_NewLineChars" => "System.String",
                "get_CloseInput"
                | "get_CloseOutput"
                | "get_IgnoreWhitespace"
                | "get_IgnoreComments"
                | "get_IgnoreProcessingInstructions"
                | "get_CheckCharacters"
                | "get_OmitXmlDeclaration"
                | "get_Indent"
                | "get_Async"
                | "get_WriteEndDocumentOnClose"
                | "get_NewLineOnAttributes" => "System.Boolean",
                _ => return Err(unsupported(e)),
            }
        } else if matches!(family, READER | READER_IMPL) {
            match name {
                "Create" => READER,
                "get_Settings" => READER_SETTINGS,
                "get_NameTable" => "System.Xml.XmlNameTable",
                "get_ReadState" => "System.Xml.ReadState",
                "get_NodeType" | "MoveToContent" => "System.Xml.XmlNodeType",
                "get_XmlSpace" => "System.Xml.XmlSpace",
                "get_QuoteChar" => "System.Char",
                "get_ValueType" => "System.Type",
                "get_Name"
                | "get_LocalName"
                | "get_Prefix"
                | "get_NamespaceURI"
                | "get_Value"
                | "get_BaseURI"
                | "get_XmlLang"
                | "LookupNamespace"
                | "GetAttribute"
                | "get_Item"
                | "ReadContentAsString"
                | "ReadElementContentAsString"
                | "ReadElementString"
                | "ReadInnerXml"
                | "ReadOuterXml" => "System.String",
                "get_Depth"
                | "get_AttributeCount"
                | "get_LineNumber"
                | "get_LinePosition"
                | "ReadValueChunk"
                | "ReadContentAsInt"
                | "ReadElementContentAsInt" => "System.Int32",
                "ReadContentAsLong" | "ReadElementContentAsLong" => "System.Int64",
                "ReadContentAsDouble" | "ReadElementContentAsDouble" => "System.Double",
                "MoveToAttribute" if p == ["System.Int32"] => "System.Void",
                "ReadStartElement" | "ReadEndElement" | "Skip" => "System.Void",
                "Read"
                | "get_EOF"
                | "get_IsEmptyElement"
                | "get_HasValue"
                | "get_HasAttributes"
                | "get_CanResolveEntity"
                | "get_CanReadBinaryContent"
                | "get_CanReadValueChunk"
                | "get_IsDefault"
                | "HasLineInfo"
                | "MoveToAttribute"
                | "MoveToFirstAttribute"
                | "MoveToNextAttribute"
                | "MoveToElement"
                | "ReadAttributeValue"
                | "IsStartElement"
                | "ReadToFollowing"
                | "ReadContentAsBoolean"
                | "ReadElementContentAsBoolean" => "System.Boolean",
                _ => return Err(unsupported(e)),
            }
        } else if matches!(family, WRITER | WRITER_IMPL) {
            match name {
                "Create" => WRITER,
                "get_Settings" => WRITER_SETTINGS,
                "get_WriteState" => "System.Xml.WriteState",
                "LookupPrefix" => "System.String",
                n if n.starts_with("Write") || n == "Flush" => "System.Void",
                _ => return Err(unsupported(e)),
            }
        } else if matches!(family, STRING_READER | "System.IO.TextReader") {
            match name {
                "Read" | "Peek" | "ReadBlock" => "System.Int32",
                "ReadToEnd" | "ReadLine" => "System.String",
                _ => return Err(unsupported(e)),
            }
        } else if matches!(family, STRING_WRITER | "System.IO.TextWriter") {
            match name {
                "ToString" | "get_NewLine" => "System.String",
                "GetStringBuilder" => "System.Text.StringBuilder",
                "get_Encoding" => "System.Text.Encoding",
                "Write" | "WriteLine" | "Flush" => "System.Void",
                _ => return Err(unsupported(e)),
            }
        } else if family == "System.Xml.XmlConvert" {
            match name {
                "ToString" | "VerifyName" | "VerifyNCName" | "VerifyXmlChars" => "System.String",
                "ToBoolean" => "System.Boolean",
                "ToInt32" => "System.Int32",
                "ToInt64" => "System.Int64",
                "ToDouble" => "System.Double",
                _ => return Err(unsupported(e)),
            }
        } else if matches!(family, "System.Xml.NameTable" | "System.Xml.XmlNameTable")
            && matches!(name, "Add" | "Get")
        {
            "System.String"
        } else {
            return Err(unsupported(e));
        };
    // Erased result descriptors are used only by the runtime's own call bridge.
    let erased = e.assembly == usize::MAX
        && e.method_token.is_none()
        && actual == "System.Object"
        && matches!(
            expected,
            "System.Text.Encoding" | "System.Text.StringBuilder" | "System.Xml.XmlNameTable"
        );
    if actual != expected && !erased {
        return Err(unsupported(e));
    }
    Ok(())
}

pub(crate) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() {
        return None;
    }
    let owner = vm.base_type_name(&e.owner).ok()?;
    if owner == serializer::NAME {
        let mark = vm.transient_roots.len();
        vm.transient_roots.extend_from_slice(args);
        let result = serializer::call(vm, e, args);
        vm.transient_roots.truncate(mark);
        return Some(result);
    }
    let actual = if e.signature.has_this {
        args.first()
            .and_then(|v| vm.deref(v).ok())
            .and_then(|v| vm.value_type(&v).ok())
            .and_then(|t| vm.base_type_name(&t).ok())
    } else {
        None
    };
    if owner == "System.IDisposable"
        && e.name == "Dispose"
        && !actual.as_deref().is_some_and(|n| {
            matches!(
                n,
                STRING_READER | STRING_WRITER | "System.IO.StreamReader" | "System.IO.StreamWriter"
            )
        })
    {
        if !e.signature.has_this || !e.signature.params.is_empty() {
            return Some(Err(unsupported(e)));
        }
        if let Some(receiver) = args.first() {
            if let Ok(ty) = vm.value_type(receiver) {
                for (base, writing) in [
                    ("System.IO.TextReader", false),
                    ("System.IO.TextWriter", true),
                ] {
                    let base = vm.builtin_type(base);
                    if vm.type_assignable(&ty, &base).unwrap_or(false) {
                        let mark = vm.transient_roots.len();
                        vm.transient_roots.extend_from_slice(args);
                        let result = text::base_call(vm, e, args, writing);
                        vm.transient_roots.truncate(mark);
                        return Some(result);
                    }
                }
            }
        }
    }
    if matches!(
        owner.as_str(),
        "System.IO.TextReader" | "System.IO.TextWriter"
    ) && !actual.as_deref().is_some_and(|n| {
        matches!(
            n,
            STRING_READER | STRING_WRITER | "System.IO.StreamReader" | "System.IO.StreamWriter"
        )
    }) {
        let mark = vm.transient_roots.len();
        vm.transient_roots.extend_from_slice(args);
        let result = text::base_call(vm, e, args, owner == "System.IO.TextWriter");
        vm.transient_roots.truncate(mark);
        return Some(result);
    }
    let family = if matches!(
        owner.as_str(),
        "System.IDisposable"
            | "System.IO.TextReader"
            | "System.IO.TextWriter"
            | "System.Object"
            | "System.Xml.IXmlLineInfo"
    ) {
        actual.as_deref().unwrap_or(&owner)
    } else {
        &owner
    };
    if owner == "System.Object" && !(family == STRING_WRITER && e.name == "ToString") {
        return None;
    }
    if !matches!(
        family,
        READER
            | READER_IMPL
            | WRITER
            | WRITER_IMPL
            | READER_SETTINGS
            | WRITER_SETTINGS
            | STRING_READER
            | STRING_WRITER
            | "System.Xml.XmlNameTable"
            | "System.Xml.NameTable"
            | "System.Xml.XmlConvert"
    ) {
        return None;
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = (|| {
        if args.len() != e.signature.params.len() + usize::from(e.signature.has_this)
            || owner == "System.IDisposable" && !e.signature.params.is_empty()
        {
            return Err(unsupported(e));
        }
        if e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 0
            || !e.method_args.is_empty()
        {
            return Err(unsupported(e));
        }
        let key = vm.external_key(e)?;
        let p = &key.parameter_types;
        valid_signature(vm, e, family, p)?;
        match family {
            READER | READER_IMPL => reader::call(vm, e, args, p),
            WRITER | WRITER_IMPL => writer::call(vm, e, args, p),
            READER_SETTINGS => settings(vm, e, args, false, p),
            WRITER_SETTINGS => settings(vm, e, args, true, p),
            STRING_READER | STRING_WRITER => text::call(vm, e, args, family, p),
            "System.Xml.XmlNameTable" | "System.Xml.NameTable" => name_table(vm, e, args, p),
            "System.Xml.XmlConvert" => reader::convert(vm, e, args, p),
            _ => Err(unsupported(e)),
        }
    })();
    vm.transient_roots.truncate(mark);
    Some(result)
}
