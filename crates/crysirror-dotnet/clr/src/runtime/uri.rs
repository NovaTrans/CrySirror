//! Traced URI and URI-builder objects with explicit fixed-profile admission.
//! Parsing, escaping and resolution execute here; no host CLR/network calls.
use super::*;
mod codec;
pub(super) mod idn;
mod parser;
mod builder;
#[cfg(test)]
mod tests;
use parser::{Failure, Parsed};

const URI: &str = "System.Uri";
const BUILDER: &str = "System.UriBuilder";
const OPTIONS: &str = "System.UriCreationOptions";
const STRING: &str = "System.String";
const OBJECT: &str = "System.Object";
const BOOL: &str = "System.Boolean";
const INT: &str = "System.Int32";
const CHAR: &str = "System.Char";
const VOID: &str = "System.Void";
const URI_REF: &str = "System.Uri&";
const INT_REF: &str = "System.Int32&";
const SPAN: &str = "System.Span\u{60}1[System.Char]";
const READ_SPAN: &str = "System.ReadOnlySpan\u{60}1[System.Char]";
const ORIGINAL: u32 = 0xfcba_0001;
const SCHEME: u32 = 0xfcba_0002;
const USER: u32 = 0xfcba_0003;
const HOST: u32 = 0xfcba_0004;
const DNS: u32 = 0xfcba_0005;
const IDN: u32 = 0xfcba_0006;
const PORT: u32 = 0xfcba_0007;
const PATH: u32 = 0xfcba_0008;
const QUERY: u32 = 0xfcba_0009;
const FRAGMENT: u32 = 0xfcba_000a;
const KIND: u32 = 0xfcba_000b;
const FLAGS: u32 = 0xfcba_000c;
const OPTION_DISABLE: u32 = 0xfcba_0010;

fn field(ty: &TypeHandle, id: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, id, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("URI member/signature {}::{}, {:?}",e.owner.token,e.name,e.signature)).into()
}
fn arg(vm: &mut Runtime, kind: &str, param: Option<&str>) -> Trap {
    vm.reflection_instantiation_error(kind, "Invalid URI argument.", param)
}
fn format_error() -> Trap {
    managed("System.UriFormatException",
            "Invalid URI: the URI could not be parsed.").into()
}
fn absolute_error() -> Trap {
    managed("System.InvalidOperationException",
            "This operation is not supported for a relative URI.").into()
}
fn parse_error(vm: &mut Runtime, error: Failure) -> Trap {
    match error {
        Failure::Kind => arg(vm, "System.ArgumentException", None),
        Failure::Format => format_error(),
        Failure::Provider => Error::Unsupported(idn::description()).into(),
    }
}
fn optional_parse(vm: &mut Runtime,
    result: std::result::Result<Parsed, Failure>)
    -> VmResult<Option<Parsed>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Failure::Provider) => Err(parse_error(vm, Failure::Provider)),
        Err(_) => Ok(None),
    }
}
fn work(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps =
        vm.steps.checked_add(count as
                        u64).ok_or_else(||
                    Error::ResourceLimit("URI work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|n| vm.steps > n) {
        return Err(Error::ResourceLimit("URI execution budget".into()));
    }
    Ok(())
}
fn units(vm: &mut Runtime, chars: &[u16]) -> Result<Value> {
    vm.heap.check_string_allocation(chars.len())?;
    let value =
        Value::Object(vm.heap.allocate(ObjectData::String(chars.to_vec()))?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn string(vm: &mut Runtime, text: &str) -> Result<Value> {
    vm.heap.check_string_allocation(text.encode_utf16().count())?;
    let value = Value::Object(vm.string(text)?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn input(vm: &mut Runtime, value: &Value, param: &str) -> VmResult<Vec<u16>> {
    if matches!(value,Value::Null) {
        return Err(arg(vm, "System.ArgumentNullException", Some(param)));
    }
    let ObjectData::String(text) =
        vm.heap.get(value.as_object()?)? else {
            return Err(invalid("URI text must be a String").into());
        };
    let n = text.len();
    work(vm, n.saturating_mul(64))?;
    vm.heap.check_string_allocation(n)?;
    Ok(vm.string_value(value)?)
}
fn get(vm: &Runtime, value: &Value, id: u32) -> Result<Value> {
    let object = vm.deref(value)?.as_object()?;
    let ObjectData::Instance { ty, fields } =
        vm.heap.get(object)? else {
            return Err(invalid("URI instance expected"));
        };
    fields.get(&field(ty,
                        id)).cloned().ok_or_else(||
            invalid("Uninitialized URI state"))
}
fn text_field(vm: &Runtime, value: &Value, id: u32) -> Result<String> {
    Ok(String::from_utf16_lossy(&vm.string_value(&get(vm, value, id)?)?))
}
fn family(vm: &mut Runtime, value: &Value) -> Option<String> {
    let v = vm.deref(value).ok()?;
    let ty = vm.value_type(&v).ok()?;
    if !ty.is_builtin() || !ty.generic_args.is_empty() { return None; }
    let n = vm.base_type_name(&ty).ok()?;
    matches!(n.as_str(),URI|BUILDER|OPTIONS).then_some((n).into())
}
fn parsed(vm: &mut Runtime, value: &Value) -> VmResult<Parsed> {
    if family(vm, value).as_deref() != Some(URI) {
        return Err(invalid("exact URI receiver required").into());
    }
    let original = vm.string_value(&get(vm, value, ORIGINAL)?)?;
    work(vm, original.len())?;
    let flags = get(vm, value, FLAGS)?.as_i32()?;
    Ok(Parsed {
            original,
            absolute: flags & 1 != 0,
            scheme: text_field(vm, value, SCHEME)?,
            user: text_field(vm, value, USER)?,
            host: text_field(vm, value, HOST)?,
            dns: text_field(vm, value, DNS)?,
            idn: text_field(vm, value, IDN)?,
            port: get(vm, value, PORT)?.as_i32()?,
            path: text_field(vm, value, PATH)?,
            query: text_field(vm, value, QUERY)?,
            fragment: text_field(vm, value, FRAGMENT)?,
            kind: get(vm, value, KIND)?.as_i32()?,
            authority: flags & 2 != 0,
            mailto: flags & 4 != 0,
            implicit_file: flags & 8 != 0,
            dos: flags & 16 != 0,
            unc: flags & 32 != 0,
            well_formed: flags & 64 != 0,
            user_escaped: flags & 128 != 0,
            dangerous: flags & 256 != 0,
        })
}
fn put(vm: &mut Runtime, target: &Value, values: &[(u32, Value)])
    -> Result<()> {
    let object = vm.deref(target)?.as_object()?;
    let mut data = vm.heap.get(object)?.clone();
    let ObjectData::Instance { ty, fields } =
        &mut data else { return Err(invalid("URI instance expected")); };
    for (id, value) in values {
        fields.insert(field(ty, *id), value.clone());
    }
    vm.heap.replace_data(object, data)
}
fn store(vm: &mut Runtime, target: &Value, value: &Parsed) -> VmResult<()> {
    let mut values = vec![(ORIGINAL,units(vm,&value.original)?)];
    for (id, s) in
        [(SCHEME, &value.scheme), (USER, &value.user), (HOST, &value.host),
                (DNS, &value.dns), (IDN, &value.idn), (PATH, &value.path),
                (QUERY, &value.query), (FRAGMENT, &value.fragment)] {
        values.push((id, string(vm, s)?));
    }
    let flags =
        i32::from(value.absolute) | i32::from(value.authority) << 1 |
                                    i32::from(value.mailto) << 2 |
                                i32::from(value.implicit_file) << 3 |
                            i32::from(value.dos) << 4 | i32::from(value.unc) << 5 |
                    i32::from(value.well_formed) << 6 |
                i32::from(value.user_escaped) << 7 |
            i32::from(value.dangerous) << 8;
    values.extend([(PORT, Value::I32(value.port)),
                (KIND, Value::I32(value.kind)), (FLAGS, Value::I32(flags))]);
    put(vm, target, &values)?;
    Ok(())
}
fn make(vm: &mut Runtime, value: &Parsed) -> VmResult<Value> {
    let ty = vm.builtin_type(URI);
    let result =
        Value::Object(vm.heap.allocate(ObjectData::Instance {
                        ty,
                        fields: crate::value::FieldMap::new(),
                    })?);
    vm.transient_roots.push(result.clone());
    store(vm, &result, value)?;
    Ok(result)
}
fn options(vm: &Runtime, value: &Value) -> Result<bool> {
    let v = vm.deref(value)?;
    let record =
        match v {
            Value::Struct(r) => r,
            Value::Object(o) =>
                match vm.heap.get(o)? {
                    ObjectData::Boxed { value: Value::Struct(r), .. } =>
                        r.clone(),
                    _ => return Err(invalid("URI creation options receiver")),
                },
            _ => return Err(invalid("URI creation options receiver")),
        };
    if !record.ty.is_builtin() || vm.base_type_name(&record.ty)? != OPTIONS {
        return Err(invalid("URI creation options type"));
    }
    Ok(record.fields.get(&field(&record.ty,
                                        OPTION_DISABLE)).map(Value::as_i32).transpose()?.unwrap_or(0)
            != 0)
}
fn set_options(vm: &mut Runtime, target: &Value, value: bool) -> Result<()> {
    let mut record =
        match vm.deref(target)? {
            Value::Struct(r) => r,
            _ =>
                return Err(invalid("URI creation options require managed value receiver")),
        };
    if vm.base_type_name(&record.ty)? != OPTIONS {
        return Err(invalid("URI creation options type"));
    }
    record.fields.insert(field(&record.ty, OPTION_DISABLE),
        Value::I32(i32::from(value)));
    let Value::ByRef(dest) =
        target else {
            return Err(invalid("URI creation options setter requires byref"));
        };
    vm.validate_memory_view_output(dest, Some(&record.ty))?;
    if vm.address_element_type(dest)? != record.ty {
        return Err(invalid("URI creation options destination type"));
    }
    vm.write_byref(dest, Value::Struct(record))
}
fn write_out(vm: &mut Runtime, dest: &Value, value: Value, ty: &str)
    -> Result<()> {
    let dest = output_address(vm, dest, ty)?;
    vm.write_byref(&dest, value)
}
fn output_address(vm: &mut Runtime, value: &Value, ty: &str)
    -> Result<ManagedByRef> {
    let Value::ByRef(dest) =
        value else {
            return Err(invalid("URI output must be a managed reference"));
        };
    let expected = vm.builtin_type(ty);
    vm.validate_memory_view_output(dest, Some(&expected))?;
    if vm.address_element_type(dest)? != expected {
        return Err(invalid("URI output type identity"));
    }
    if matches!(dest,ManagedByRef::Static(field) if field.owner.is_builtin())
        {
        return Err(invalid("URI output cannot overwrite a builtin readonly static"));
    }
    vm.read_byref(dest)?;
    Ok(dest.clone())
}
fn shape(vm: &mut Runtime, e: &ExternalMethod, args: &[Value])
    -> VmResult<(Vec<String>, String)> {
    if !e.owner.generic_args.is_empty() || e.signature.explicit_this ||
                            e.signature.calling_convention != 0 ||
                        e.signature.sentinel.is_some() ||
                    e.signature.generic_arity != 0 || !e.method_args.is_empty()
            ||
            args.len() !=
                e.signature.params.len() + usize::from(e.signature.has_this) {
        return Err(unsupported(e));
    }
    let mut names = Vec::new();
    for sig in
        e.signature.params.iter().chain(std::iter::once(&e.signature.return_type))
        {
        if !vm.linq_signature_type_kind(e, sig, 0) {
            return Err(unsupported(e));
        }
        let ty = vm.resolve_sig(e.assembly, sig, &e.owner.generic_args, &[])?;
        names.push(vm.type_name(&ty)?);
    }
    let result = names.pop().unwrap();
    Ok((names, result))
}
fn key(vm: &mut Runtime, value: &Parsed) -> VmResult<Vec<u16>> {
    if !value.absolute { return Ok(value.original.clone()); }
    let host = value.host.encode_utf16().collect::<Vec<_>>();
    let host =
        if value.host.is_ascii() {
            value.host.to_ascii_uppercase().encode_utf16().collect::<Vec<_>>()
        } else { vm.globalization_uri_case_key(&host)? };
    let text = codec::unescape(&format!("{}{}",value.path,value.query), true);
    let mut request = text.encode_utf16().collect::<Vec<_>>();
    if value.dos || value.unc {
        request =
            if text.is_ascii() {
                text.to_ascii_uppercase().encode_utf16().collect()
            } else { vm.globalization_uri_case_key(&request)? };
    }
    let mut out =
        format!("{}|",value.scheme).encode_utf16().collect::<Vec<_>>();
    out.extend(host);
    out.extend(format!("|{}|",value.port).encode_utf16());
    out.extend(request);
    Ok(out)
}
fn equal(vm: &mut Runtime, left: &Parsed, right: &Parsed) -> VmResult<bool> {
    if left.absolute != right.absolute { return Ok(false); }
    Ok(key(vm, left)? == key(vm, right)?)
}
fn parsed_hash(vm: &mut Runtime, value: &Parsed) -> VmResult<i32> {
    let mut h = 2166136261u32;
    for c in key(vm, value)? {
        h = (h ^ u32::from(c)).wrapping_mul(16777619);
    }
    Ok(h as i32)
}
fn equals_object(vm: &mut Runtime, value: &Parsed, other: &Value)
    -> VmResult<bool> {
    if matches!(other,Value::Null) { return Ok(false); }
    if family(vm, other).as_deref() == Some(URI) {
        let other = parsed(vm, other)?;
        return equal(vm, value, &other);
    }
    if matches!(other,Value::Object(object) if
            matches!(vm.heap.get(*object),Ok(ObjectData::String(_)))) {
        let text = input(vm, other, "comparand")?;
        if let Some(other) =
                optional_parse(vm,
                        Parsed::parse(&text, if value.absolute { 1 } else { 2 },
                            false, false))? {
            return equal(vm, value, &other);
        }
    }
    Ok(false)
}
pub(crate) fn intrinsic_hash(vm: &mut Runtime, value: &Value)
    -> VmResult<Option<i32>> {
    let family = family(vm, value);
    if !matches!(family.as_deref(),Some(URI|BUILDER)) { return Ok(None); }
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(value.clone());
    let result =
        (||
                    {
                        let target =
                            if family.as_deref() == Some(BUILDER) {
                                builder::get_uri(vm, value)?
                            } else { value.clone() };
                        vm.transient_roots.push(target.clone());
                        let parsed = parsed(vm, &target)?;
                        Ok(Some(parsed_hash(vm, &parsed)?))
                    })();
    vm.transient_roots.truncate(mark);
    result
}
pub(crate) fn intrinsic_equal(vm: &mut Runtime, left: &Value, right: &Value)
    -> VmResult<Option<bool>> {
    let family = family(vm, left);
    if !matches!(family.as_deref(),Some(URI|BUILDER)) { return Ok(None); }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend([left.clone(), right.clone()]);
    let result =
        (||
                    {
                        let same =
                            if family.as_deref() == Some(BUILDER) {
                                builder::equals_object(vm, left, right)?
                            } else {
                                let value = parsed(vm, left)?;
                                equals_object(vm, &value, right)?
                            };
                        Ok(Some(same))
                    })();
    vm.transient_roots.truncate(mark);
    result
}
// The field names, values and declared types were recorded independently from
// CoreCLR 8.0.22 in validation/dev33/uri/exploration-02/observations.json.
pub(crate) fn intrinsic_field(vm: &mut Runtime, owner: &TypeHandle,
    name: &str) -> Result<Option<(FieldHandle, TypeHandle)>> {
    if !owner.is_builtin() || !owner.generic_args.is_empty() ||
            vm.base_type_name(owner)? != URI {
        return Ok(None);
    }
    let fields =
        [("UriSchemeFile", "file"), ("UriSchemeFtp", "ftp"),
                ("UriSchemeSftp", "sftp"), ("UriSchemeFtps", "ftps"),
                ("UriSchemeGopher", "gopher"), ("UriSchemeHttp", "http"),
                ("UriSchemeHttps", "https"), ("UriSchemeWs", "ws"),
                ("UriSchemeWss", "wss"), ("UriSchemeMailto", "mailto"),
                ("UriSchemeNews", "news"), ("UriSchemeNntp", "nntp"),
                ("UriSchemeSsh", "ssh"), ("UriSchemeTelnet", "telnet"),
                ("UriSchemeNetTcp", "net.tcp"),
                ("UriSchemeNetPipe", "net.pipe"), ("SchemeDelimiter", "://")];
    let Some((i, (_, text))) =
        fields.iter().enumerate().find(|(_, v)|
                v.0 == name) else { return Ok(None); };
    let handle = field(owner, 0xfcba_0200 + i as u32);
    if !vm.statics.contains_key(&handle) {
        let value = Value::Object(vm.string(text)?);
        vm.statics.insert(handle.clone(), value);
    }
    Ok(Some((handle, vm.builtin_type(STRING))))
}
pub(crate) fn text(vm: &mut Runtime, value: &Value)
    -> VmResult<Option<Vec<u16>>> {
    match family(vm, value).as_deref() {
        Some(URI) => {
            let p = parsed(vm, value)?;
            Ok(Some(if p.absolute {
                        p.full(3).encode_utf16().collect()
                    } else { p.original }))
        }
        Some(BUILDER) =>
            Ok(Some(builder::display(vm, value)?.encode_utf16().collect())),
        _ => Ok(None),
    }
}
pub(crate) fn call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value])
    -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() { return None; }
    let owner = vm.base_type_name(&e.owner).ok()?;
    let direct = matches!(owner.as_str(),URI|BUILDER|OPTIONS);
    let forwarded =
        matches!(owner.as_str(),OBJECT|"System.IFormattable"|"System.ISpanFormattable"|"System.Runtime.Serialization.ISerializable");
    let receiver =
        if e.signature.has_this {
            args.first().and_then(|x| family(vm, x))
        } else { None };
    let target =
        if direct {
            owner.clone()
        } else { if !forwarded { return None; } (receiver?).into() };
    if !direct && owner == OBJECT &&
            !matches!(e.name.as_str(),"ToString"|"Equals"|"GetHashCode") {
        return None;
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result =
        (||
                    {
                        let (p, r) = shape(vm, e, args)?;
                        let p = p.iter().map(String::as_str).collect::<Vec<_>>();
                        if target == OPTIONS {
                            if !e.signature.has_this { return Err(unsupported(e)); }
                            return match (e.name.as_str(), p.as_slice(), r.as_str()) {
                                    ("get_DangerousDisablePathAndQueryCanonicalization", [],
                                        BOOL) =>
                                        Ok(Some(Value::I32(i32::from(options(vm, &args[0])?)))),
                                    ("set_DangerousDisablePathAndQueryCanonicalization", [BOOL],
                                        VOID) => {
                                        set_options(vm, &args[0], args[1].as_i32()? != 0)?;
                                        Ok(None)
                                    }
                                    _ => Err(unsupported(e)),
                                };
                        }
                        if e.signature.has_this &&
                                family(vm, &args[0]).as_deref() != Some(target.as_str()) {
                            return Err(unsupported(e));
                        }
                        if target == BUILDER {
                            return builder::call(vm, e, args, &p, &r);
                        }
                        if target != URI { return Err(unsupported(e)); }
                        if e.signature.has_this {
                            if !admit_instance(&e.name, &p, &r, &owner) {
                                return Err(unsupported(e));
                            }
                            instance(vm, e, args, &p, &r, &owner)
                        } else { static_call(vm, e, args, &p, &r) }
                    })();
    vm.transient_roots.truncate(mark);
    Some(result)
}
fn admit_instance(name: &str, p: &[&str], r: &str, owner: &str) -> bool {
    match name {
        ".ctor" =>
            r == VOID &&
                matches!(p,[STRING]|[STRING,BOOL]|[STRING,"System.UriKind"]|[STRING,"System.UriCreationOptions&"]|[URI,STRING]|[URI,STRING,BOOL]|[URI,URI]),
        "get_OriginalString" | "get_AbsoluteUri" | "get_Scheme" | "get_Host" |
            "get_DnsSafeHost" | "get_IdnHost" | "get_UserInfo" |
            "get_Authority" | "get_AbsolutePath" | "get_Query" |
            "get_Fragment" | "get_PathAndQuery" | "get_LocalPath" =>
            p.is_empty() && r == STRING,
        "get_IsAbsoluteUri" | "get_UserEscaped" | "IsWellFormedOriginalString"
            | "get_IsDefaultPort" | "get_IsFile" | "get_IsUnc" |
            "get_IsLoopback" => p.is_empty() && r == BOOL,
        "get_Port" | "GetHashCode" => p.is_empty() && r == INT,
        "get_HostNameType" => p.is_empty() && r == "System.UriHostNameType",
        "get_Segments" => p.is_empty() && r == "System.String[]",
        "ToString" =>
            r == STRING &&
                (p.is_empty() ||
                        owner == "System.IFormattable" &&
                            p == [STRING, "System.IFormatProvider"]),
        "Equals" => p == [OBJECT] && r == BOOL,
        "GetComponents" =>
            p == ["System.UriComponents", "System.UriFormat"] && r == STRING,
        "GetLeftPart" => p == ["System.UriPartial"] && r == STRING,
        "MakeRelativeUri" => p == [URI] && r == URI,
        "MakeRelative" => p == [URI] && r == STRING,
        "IsBaseOf" => p == [URI] && r == BOOL,
        "TryFormat" =>
            r == BOOL &&
                (p == [SPAN, INT_REF] ||
                        owner == "System.ISpanFormattable" &&
                            p == [SPAN, INT_REF, READ_SPAN, "System.IFormatProvider"]),
        "GetObjectData" =>
            owner == "System.Runtime.Serialization.ISerializable" && r == VOID
                &&
                p ==
                    ["System.Runtime.Serialization.SerializationInfo",
                            "System.Runtime.Serialization.StreamingContext"],
        _ => false,
    }
}

fn create(vm: &mut Runtime, args: &[Value], p: &[&str]) -> VmResult<Parsed> {
    if p.first() == Some(&STRING) {
        let input = input(vm, &args[0], "uriString")?;
        let mut kind = 1;
        let mut disabled = false;
        let mut escaped = false;
        match p {
            [STRING] => (),
            [STRING, "System.UriKind"] => kind = args[1].as_i32()?,
            [STRING, BOOL] => escaped = args[1].as_i32()? != 0,
            [STRING, "System.UriCreationOptions&"] =>
                disabled = options(vm, &args[1])?,
            _ =>
                return Err(Error::Unsupported("URI constructor declaration".into()).into()),
        }
        return Parsed::parse(&input, kind, disabled,
                    escaped).map_err(|x| parse_error(vm, x));
    }
    if p == [URI, STRING] || p == [URI, STRING, BOOL] || p == [URI, URI] {
        if matches!(args[0],Value::Null) {
            return Err(arg(vm, "System.ArgumentNullException",
                        Some("baseUri")));
        }
        let base = parsed(vm, &args[0])?;
        if !base.absolute {
            return Err(arg(vm, "System.ArgumentOutOfRangeException",
                        Some("baseUri")));
        }
        if matches!(args[1],Value::Null) {
            if p[1] == STRING {
                return Parsed::resolve(&base, &[],
                            false).map_err(|x| parse_error(vm, x));
            }
            return Err(arg(vm, "System.ArgumentNullException",
                        Some("relativeUri")));
        }
        let escaped = p.len() == 3 && args[2].as_i32()? != 0;
        let input =
            if p[1] == URI {
                let relative = parsed(vm, &args[1])?;
                if relative.absolute { return Ok(relative); }
                relative.original
            } else { input(vm, &args[1], "relativeUri")? };
        return Parsed::resolve(&base, &input,
                    escaped).map_err(|x| parse_error(vm, x));
    }
    Err(Error::Unsupported("URI constructor declaration".into()).into())
}

fn instance(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], p: &[&str],
    r: &str, owner: &str) -> VmResult<Option<Value>> {
    if e.name == ".ctor" && r == VOID {
        let value = create(vm, &args[1..], p)?;
        store(vm, &args[0], &value)?;
        return Ok(None);
    }
    let value = parsed(vm, &args[0])?;
    if e.name == "get_OriginalString" && p.is_empty() && r == STRING {
        return Ok(Some(get(vm, &args[0], ORIGINAL)?));
    }
    if e.name == "get_IsAbsoluteUri" && p.is_empty() && r == BOOL {
        return Ok(Some(Value::I32(i32::from(value.absolute))));
    }
    if e.name == "get_UserEscaped" && p.is_empty() && r == BOOL {
        return Ok(Some(Value::I32(i32::from(value.user_escaped))));
    }
    if e.name == "IsWellFormedOriginalString" && p.is_empty() && r == BOOL {
        return Ok(Some(Value::I32(i32::from(value.well_formed))));
    }
    if e.name == "ToString" && r == STRING &&
            (p.is_empty() ||
                    owner == "System.IFormattable" &&
                        p == [STRING, "System.IFormatProvider"]) {
        return Ok(Some(if value.absolute {
                        string(vm, &value.full(3))?
                    } else { units(vm, &value.original)? }));
    }
    if e.name == "GetHashCode" && p.is_empty() && r == INT {
        return Ok(Some(Value::I32(parsed_hash(vm, &value)?)));
    }
    if e.name == "GetObjectData" &&
                    owner == "System.Runtime.Serialization.ISerializable" &&
                p ==
                    ["System.Runtime.Serialization.SerializationInfo",
                            "System.Runtime.Serialization.StreamingContext"] &&
            r == VOID {
        if matches!(args[1],Value::Null) {
            return Err(managed("System.NullReferenceException",
                            "Object reference not set to an instance of an object.").into());
        }
        let info = args[1].as_object()?;
        let absolute =
            if value.absolute { value.full(1) } else { String::new() };
        let absolute = string(vm, &absolute)?;
        let ty = vm.builtin_type(STRING);
        vm.serialization_info_add(info, "AbsoluteUri", absolute, ty.clone())?;
        if !value.absolute {
            let relative =
                codec::escape(&String::from_utf16_lossy(&value.original), 1,
                    true);
            let relative = string(vm, &relative)?;
            vm.serialization_info_add(info, "RelativeUri", relative, ty)?;
        }
        return Ok(None);
    }
    if e.name == "Equals" && p == [OBJECT] && r == BOOL {
        let equal = equals_object(vm, &value, &args[1])?;
        return Ok(Some(Value::I32(i32::from(equal))));
    }
    if e.name == "TryFormat" && r == BOOL &&
            (p == [SPAN, INT_REF] ||
                    owner == "System.ISpanFormattable" &&
                        p == [SPAN, INT_REF, READ_SPAN, "System.IFormatProvider"]) {
        let target = &args[1];
        let written = &args[2];
        output_address(vm, written, INT)?;
        let (ty, _, _, length) = vm.span_parts(target)?;
        if vm.type_name(&ty)? != SPAN {
            return Err(invalid("URI TryFormat requires Span<Char>").into());
        }
        vm.span_validate(target)?;
        let text =
            if value.absolute {
                value.full(3).encode_utf16().collect::<Vec<_>>()
            } else { value.original };
        let success = text.len() <= length as usize;
        if success {
            vm.span_write_values(target, 0,
                    &text.iter().map(|c|
                                    Value::I32(i32::from(*c))).collect::<Vec<_>>())?;
        }
        write_out(vm, written,
                Value::I32(if success { text.len() as i32 } else { 0 }),
                INT)?;
        return Ok(Some(Value::I32(i32::from(success))));
    }
    if e.name == "GetComponents" &&
                p == ["System.UriComponents", "System.UriFormat"] &&
            r == STRING {
        let bits = args[1].as_i32()? as u32;
        let format = args[2].as_i32()?;
        if bits & 0x8000_0000 != 0 && bits != 0x8000_0000 {
            return Err(arg(vm, "System.ArgumentOutOfRangeException",
                        Some("components")));
        }
        if !(1..=3).contains(&format) {
            return Err(arg(vm, "System.ArgumentOutOfRangeException",
                        Some("uriFormat")));
        }
        if value.dangerous && (bits & 48 != 0) {
            return Err(absolute_error());
        }
        if !value.absolute && bits != 0x8000_0000 {
            return Err(absolute_error());
        }
        let s =
            value.components(bits,
                        format).map_err(|f|
                        if f == Failure::Kind {
                            arg(vm, "System.ArgumentOutOfRangeException",
                                Some("components"))
                        } else { parse_error(vm, f) })?;
        return Ok(Some(string(vm, &s)?));
    }
    if !value.absolute {
        if e.name == "IsBaseOf" && p == [URI] && r == BOOL {
            if matches!(args[1],Value::Null) {
                return Err(arg(vm, "System.ArgumentNullException",
                            Some("uri")));
            }
            return Ok(Some(Value::I32(0)));
        }
        return Err(absolute_error());
    }
    if p.is_empty() {
        let txt =
            match (e.name.as_str(), r) {
                ("get_AbsoluteUri", STRING) => Some(value.full(1)),
                ("get_Scheme", STRING) => Some(value.scheme.clone()),
                ("get_Host", STRING) => Some(value.host.clone()),
                ("get_DnsSafeHost", STRING) => Some(value.dns.clone()),
                ("get_IdnHost", STRING) =>
                    Some(value.idn_host().map_err(|f| parse_error(vm, f))?),
                ("get_UserInfo", STRING) => Some(value.user.clone()),
                ("get_Authority", STRING) => Some(value.authority_text()),
                ("get_AbsolutePath", STRING) => Some(value.absolute_path()),
                ("get_Query", STRING) => Some(value.query.clone()),
                ("get_Fragment", STRING) => Some(value.fragment.clone()),
                ("get_PathAndQuery", STRING) =>
                    Some(format!("{}{}",value.absolute_path(),value.query)),
                ("get_LocalPath", STRING) => Some(value.local_path()),
                _ => None,
            };
        if let Some(s) = txt { return Ok(Some(string(vm, &s)?)); }
        let number =
            match (e.name.as_str(), r) {
                ("get_Port", INT) => Some(value.port),
                ("get_HostNameType", "System.UriHostNameType") =>
                    Some(value.kind),
                ("get_IsDefaultPort", BOOL) =>
                    Some(i32::from(value.is_default_port())),
                ("get_IsFile", BOOL) =>
                    Some(i32::from(value.scheme == "file")),
                ("get_IsUnc", BOOL) => Some(i32::from(value.unc)),
                ("get_IsLoopback", BOOL) => Some(i32::from(value.loopback())),
                _ => None,
            };
        if let Some(n) = number { return Ok(Some(Value::I32(n))); }
        if e.name == "get_Segments" && r == "System.String[]" {
            let segments = value.segments();
            vm.heap.check_array_allocation_for_type(&TypeHandle::builtin(14),
                    segments.len(), 1, &Value::Null)?;
            let mut values = Vec::new();
            for s in &segments { values.push(string(vm, s)?); }
            let array =
                vm.heap.allocate(ObjectData::Array {
                            element_type: TypeHandle::builtin(14),
                            lengths: vec![values.len()],
                            lower_bounds: vec![0],
                            elements: values.into(),
                        })?;
            return Ok(Some(Value::Object(array)));
        }
    }
    if e.name == "GetLeftPart" && p == ["System.UriPartial"] && r == STRING {
        let part = args[1].as_i32()?;
        let s =
            match part {
                0 =>
                    format!("{}:{}",value.scheme,if
                        value.authority&&!value.mailto{"//"}else{""}),
                1 =>
                    if value.authority && !value.mailto {
                        value.prefix(true, false)
                    } else { String::new() },
                2 => format!("{}{}",value.prefix(true,false),value.path),
                3 =>
                    format!("{}{}{}",value.prefix(true,false),value.path,value.query),
                _ =>
                    return Err(arg(vm, "System.ArgumentException",
                                Some("part"))),
            };
        return Ok(Some(string(vm, &s)?));
    }
    if p == [URI] &&
            matches!(e.name.as_str(),"MakeRelativeUri"|"MakeRelative"|"IsBaseOf")
        {
        if matches!(args[1],Value::Null) {
            return Err(arg(vm, "System.ArgumentNullException", Some("uri")));
        }
        let other = parsed(vm, &args[1])?;
        if e.name == "IsBaseOf" && r == BOOL {
            return Ok(Some(Value::I32(i32::from(value.is_base_of(&other)))));
        }
        if !other.absolute { return Err(absolute_error()); }
        let relative = value.relative_to(&other);
        if e.name == "MakeRelativeUri" && r == URI {
            return Ok(Some(make(vm, &relative)?));
        }
        if e.name == "MakeRelative" && r == STRING {
            return Ok(Some(if relative.absolute {
                            string(vm, &relative.full(1))?
                        } else {
                            let text = String::from_utf16_lossy(&relative.original);
                            string(vm,
                                    &text[..text.find(['?', '#']).unwrap_or(text.len())])?
                        }));
        }
    }
    Err(unsupported(e))
}

fn static_call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value],
    p: &[&str], r: &str) -> VmResult<Option<Value>> {
    if matches!(e.name.as_str(),"op_Equality"|"op_Inequality") &&
                p == [URI, URI] && r == BOOL {
        let equal =
            if matches!(args[0],Value::Null) || matches!(args[1],Value::Null)
                {
                matches!((&args[0],&args[1]),(Value::Null,Value::Null))
            } else {
                let a = parsed(vm, &args[0])?;
                let b = parsed(vm, &args[1])?;
                equal(vm, &a, &b)?
            };
        return Ok(Some(Value::I32(i32::from(if e.name == "op_Equality" {
                                equal
                            } else { !equal }))));
    }
    if e.name == "TryCreate" && r == BOOL && p.last() == Some(&URI_REF) {
        let out = &args[args.len() - 1];
        let params = &p[..p.len() - 1];
        if !matches!(params,[STRING,"System.UriKind"]|[STRING,"System.UriCreationOptions&"]|[URI,STRING]|[URI,URI])
            {
            return Err(unsupported(e));
        }
        output_address(vm, out, URI)?;
        if params == [STRING, "System.UriKind"] &&
                    !matches!(args[0],Value::Null) &&
                !(0..=2).contains(&args[1].as_i32()?) {
            return Err(arg(vm, "System.ArgumentException", None));
        }
        if params == [URI, URI] && matches!(args[0],Value::Null) {
            write_out(vm, out, Value::Null, URI)?;
            return Ok(Some(Value::I32(0)));
        }
        if params == [URI, URI] && !matches!(args[1],Value::Null) &&
                parsed(vm, &args[1])?.absolute {
            write_out(vm, out, args[1].clone(), URI)?;
            return Ok(Some(Value::I32(1)));
        }
        let result =
            if params.first() == Some(&URI) {
                if params[1] == URI && !matches!(args[1],Value::Null) &&
                        parsed(vm, &args[1])?.absolute {
                    Some(parsed(vm, &args[1])?)
                } else if params[1] == STRING &&
                        !matches!(args[1],Value::Null) {
                    let text = input(vm, &args[1], "relativeUri")?;
                    if let Some(value) =
                            optional_parse(vm, Parsed::parse(&text, 1, false, false))? {
                        Some(value)
                    } else if matches!(args[0],Value::Null) {
                        None
                    } else {
                        let base = parsed(vm, &args[0])?;
                        if base.absolute {
                            optional_parse(vm, Parsed::resolve(&base, &text, false))?
                        } else { None }
                    }
                } else if matches!(args[0],Value::Null) ||
                        matches!(args[1],Value::Null) {
                    None
                } else {
                    let base = parsed(vm, &args[0])?;
                    let rel = parsed(vm, &args[1])?;
                    if base.absolute {
                        optional_parse(vm,
                                Parsed::resolve(&base, &rel.original, false))?
                    } else { None }
                }
            } else if matches!(args[0],Value::Null) {
                None
            } else {
                let text = input(vm, &args[0], "uriString")?;
                let kind =
                    if params[1] == "System.UriKind" {
                        args[1].as_i32()?
                    } else { 1 };
                let disable =
                    params[1] != "System.UriKind" && options(vm, &args[1])?;
                optional_parse(vm,
                        Parsed::parse(&text, kind, disable, false))?
            };
        let ok = result.is_some();
        let value =
            if let Some(p) = result { make(vm, &p)? } else { Value::Null };
        write_out(vm, out, value, URI)?;
        return Ok(Some(Value::I32(i32::from(ok))));
    }
    if p == [STRING] {
        if e.name == "CheckSchemeName" && r == BOOL {
            let ok =
                if matches!(args[0],Value::Null) {
                    false
                } else {
                    codec::scheme(&String::from_utf16_lossy(&input(vm, &args[0],
                                            "schemeName")?))
                };
            return Ok(Some(Value::I32(i32::from(ok))));
        }
        if e.name == "CheckHostName" && r == "System.UriHostNameType" {
            let kind =
                if matches!(args[0],Value::Null) {
                    0
                } else {
                    codec::host_kind(&String::from_utf16_lossy(&input(vm,
                                            &args[0], "name")?))
                };
            return Ok(Some(Value::I32(kind)));
        }
        if r == STRING &&
                matches!(e.name.as_str(),"EscapeDataString"|"EscapeUriString"|"UnescapeDataString")
            {
            let input =
                input(vm, &args[0],
                        if e.name == "UnescapeDataString" {
                            "stringToUnescape"
                        } else { "stringToEscape" })?;
            if e.name == "UnescapeDataString" {
                let out = codec::unescape_units(&input);
                return Ok(Some(if out == input {
                                args[0].clone()
                            } else { units(vm, &out)? }));
            }
            let text = String::from_utf16_lossy(&input);
            let kind = u8::from(e.name == "EscapeUriString");
            let count =
                codec::escaped_len(&text, kind,
                            false).ok_or_else(||
                            Error::ResourceLimit("URI escape length overflow".into()))?;
            vm.heap.check_string_allocation(count)?;
            let out = codec::escape(&text, kind, false);
            return Ok(Some(string(vm, &out)?));
        }
    }
    if e.name == "IsWellFormedUriString" && p == [STRING, "System.UriKind"] &&
            r == BOOL {
        if matches!(args[0],Value::Null) { return Ok(Some(Value::I32(0))); }
        let kind = args[1].as_i32()?;
        if !(0..=2).contains(&kind) {
            return Err(arg(vm, "System.ArgumentException", None));
        }
        let good =
            if matches!(args[0],Value::Null) {
                false
            } else {
                let s = input(vm, &args[0], "uriString")?;
                optional_parse(vm,
                            Parsed::parse(&s, kind, false,
                                false))?.is_some_and(|v| v.well_formed)
            };
        return Ok(Some(Value::I32(i32::from(good))));
    }
    if e.name == "HexEscape" && p == [CHAR] && r == STRING {
        let c = args[0].as_i32()?;
        if !(0..=255).contains(&c) {
            return Err(arg(vm, "System.ArgumentOutOfRangeException",
                        Some("character")));
        }
        return Ok(Some(string(vm, &format!("%{c:02X}"))?));
    }
    if e.name == "IsHexDigit" && p == [CHAR] && r == BOOL {
        let c = args[0].as_i32()?;
        return Ok(Some(Value::I32(i32::from((0..=255).contains(&c) &&
                                codec::hex(c as u8).is_some()))));
    }
    if e.name == "FromHex" && p == [CHAR] && r == INT {
        let c = args[0].as_i32()?;
        let h =
            if (0..=255).contains(&c) { codec::hex(c as u8) } else { None };
        return h.map(|v|
                        Some(Value::I32(i32::from(v)))).ok_or_else(||
                    arg(vm, "System.ArgumentException", Some("digit")));
    }
    if (e.name == "HexUnescape" && p == [STRING, INT_REF] && r == CHAR) ||
            (e.name == "IsHexEncoding" && p == [STRING, INT] && r == BOOL) {
        let idx =
            if e.name == "HexUnescape" {
                vm.deref(&args[1])?.as_i32()?
            } else { args[1].as_i32()? };
        if e.name == "HexUnescape" && idx < 0 {
            return Err(arg(vm, "System.ArgumentOutOfRangeException",
                        Some("index")));
        }
        if matches!(args[0],Value::Null) {
            return Err(managed("System.NullReferenceException",
                            "Object reference not set to an instance of an object.").into());
        }
        let s = input(vm, &args[0], "pattern")?;
        let hex_at =
            if idx >= 0 {
                let i = idx as usize;
                s.get(i) == Some(&37) &&
                        s.get(i +
                                    1).is_some_and(|c|
                                *c < 128 && codec::hex(*c as u8).is_some()) &&
                    s.get(i +
                                2).is_some_and(|c|
                            *c < 128 && codec::hex(*c as u8).is_some())
            } else { false };
        if e.name == "IsHexEncoding" {
            return Ok(Some(Value::I32(i32::from(hex_at))));
        }
        if idx < 0 || idx as usize >= s.len() {
            return Err(arg(vm, "System.ArgumentOutOfRangeException",
                        Some("index")));
        }
        let i = idx as usize;
        let (ch, next) =
            if hex_at {
                (((codec::hex(s[i + 1] as u8).unwrap() << 4) |
                                codec::hex(s[i + 2] as u8).unwrap()) as u16, idx + 3)
            } else { (s[i], idx + 1) };
        write_out(vm, &args[1], Value::I32(next), INT)?;
        return Ok(Some(Value::I32(i32::from(ch))));
    }
    if e.name == "Compare" &&
                p ==
                    [URI, URI, "System.UriComponents", "System.UriFormat",
                            "System.StringComparison"] && r == INT {
        let comparison = args[4].as_i32()?;
        let n =
            if matches!(args[0],Value::Null) || matches!(args[1],Value::Null)
                {
                i32::from(!matches!(args[0],Value::Null)) -
                    i32::from(!matches!(args[1],Value::Null))
            } else {
                let a = parsed(vm, &args[0])?;
                let b = parsed(vm, &args[1])?;
                if !a.absolute || !b.absolute {
                    if a.absolute != b.absolute {
                        i32::from(a.absolute) - i32::from(b.absolute)
                    } else {
                        if !(0..=5).contains(&comparison) {
                            return Err(arg(vm, "System.ArgumentException",
                                        Some("comparisonType")));
                        }
                        vm.globalization_compare_uri_units(comparison, &a.original,
                                &b.original)?
                    }
                } else {
                    if !(0..=5).contains(&comparison) {
                        return Err(arg(vm, "System.ArgumentException",
                                    Some("comparisonType")));
                    }
                    let bits = args[2].as_i32()? as u32;
                    let format = args[3].as_i32()?;
                    if !(1..=3).contains(&format) {
                        return Err(arg(vm, "System.ArgumentOutOfRangeException",
                                    Some("uriFormat")));
                    }
                    if (a.dangerous || b.dangerous) && bits & 48 != 0 {
                        return Err(absolute_error());
                    }
                    let a =
                        a.components(bits,
                                    format).map_err(|_|
                                    arg(vm, "System.ArgumentOutOfRangeException",
                                        Some("components")))?;
                    let b =
                        b.components(bits,
                                    format).map_err(|_|
                                    arg(vm, "System.ArgumentOutOfRangeException",
                                        Some("components")))?;
                    vm.globalization_compare_uri_units(comparison,
                            &a.encode_utf16().collect::<Vec<_>>(),
                            &b.encode_utf16().collect::<Vec<_>>())?
                }
            };
        return Ok(Some(Value::I32(n)));
    }
    Err(unsupported(e))
}
