//! .NET 8 Guid values. Bytes are stored in the stable little-endian Guid byte
//! array convention; numeric components are interpreted explicitly, so this
//! representation does not inherit the host's integer endianness.
//! Parsing compatibility was checked against the MIT-licensed .NET 8.0.22
//! source retained in validation/dev27/guid-source, and independent CLR runs.
pub(super) mod utf8;
use super::*;
use std::cmp::Ordering;

const GUID: &str = "System.Guid";
const DATA: u32 = 0xfcc8_0001;
const EMPTY: u32 = 0xfcc8_0010;
const STRING: &str = "System.String";
const BOOL: &str = "System.Boolean";
const VOID: &str = "System.Void";
const INT: &str = "System.Int32";
const OBJECT: &str = "System.Object";
const PROVIDER: &str = "System.IFormatProvider";
const BYTE_ARRAY: &str = "System.Byte[]";
const READ_BYTES: &str = "System.ReadOnlySpan`1[System.Byte]";
const WRITE_BYTES: &str = "System.Span`1[System.Byte]";
const READ_CHARS: &str = "System.ReadOnlySpan`1[System.Char]";
const WRITE_CHARS: &str = "System.Span`1[System.Char]";
const GUID_REF: &str = "System.Guid&";
const INT_REF: &str = "System.Int32&";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParseFailure {
    Unrecognized,
    Length,
    Dashes,
    Hex,
    Brace,
    Prefix,
    Comma,
    LastNumber,
    EndBrace,
    Junk,
    ByteOverflow,
    IntegerOverflow,
    Format,
}
impl ParseFailure {
    fn message(self) -> &'static str {
        match self {
            Self::Unrecognized | Self::IntegerOverflow => "Unrecognized Guid format.",
            Self::Length => "Guid should contain 32 digits with 4 dashes (xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx).",
            Self::Dashes => "Dashes are in the wrong position for GUID parsing.",
            Self::Hex => "Guid string should only contain hexadecimal characters.",
            Self::Brace => "Expected {0xdddddddd, etc}.",
            Self::Prefix => "Expected 0x prefix.",
            Self::Comma => "Could not find a comma, or the length between the previous token and the comma was zero (i.e., '0x,'etc.).",
            Self::LastNumber => "Could not find a brace, or the length between the previous token and the brace was zero (i.e., '0x,'etc.).",
            Self::EndBrace => "Could not find the ending brace.",
            Self::Junk => "Additional non-parsable characters are at the end of the string.",
            Self::ByteOverflow => "Value was either too large or too small for an unsigned byte.",
            Self::Format => "Format string can be only \"D\", \"d\", \"N\", \"n\", \"P\", \"p\", \"B\", \"b\", \"X\" or \"x\".",
        }
    }
    fn trap(self, constructor: bool) -> Trap {
        if self == Self::IntegerOverflow && constructor {
            managed(
                "System.OverflowException",
                "Value was either too large or too small for a UInt32.",
            )
            .into()
        } else {
            managed("System.FormatException", self.message()).into()
        }
    }
}
type Parsed<T> = std::result::Result<T, ParseFailure>;

fn whitespace(ch: u16) -> bool {
    char::from_u32(u32::from(ch)).is_some_and(char::is_whitespace)
}
fn trim(mut input: &[u16]) -> &[u16] {
    while input.first().is_some_and(|ch| whitespace(*ch)) {
        input = &input[1..];
    }
    while input.last().is_some_and(|ch| whitespace(*ch)) {
        input = &input[..input.len() - 1];
    }
    input
}
fn digit(ch: u16) -> Option<u32> {
    match ch {
        48..=57 => Some(u32::from(ch - 48)),
        65..=70 => Some(u32::from(ch - 65 + 10)),
        97..=102 => Some(u32::from(ch - 97 + 10)),
        _ => None,
    }
}
fn prefix(input: &[u16]) -> bool {
    input.len() >= 2 && input[0] == b'0' as u16 && (input[1] | 0x20) == b'x' as u16
}
fn hex(input: &[u16], compatibility: bool) -> Parsed<u32> {
    let mut input = input;
    if compatibility {
        if input.first() == Some(&(b'+' as u16)) {
            input = &input[1..];
        }
        if prefix(input) {
            input = &input[2..];
        }
    }
    while input.first() == Some(&(b'0' as u16)) {
        input = &input[1..];
    }
    let mut value = 0u32;
    for (index, ch) in input.iter().enumerate() {
        let Some(digit) = digit(*ch) else {
            return Err(if index > 8 {
                ParseFailure::IntegerOverflow
            } else {
                ParseFailure::Hex
            });
        };
        value = value.wrapping_mul(16).wrapping_add(digit);
    }
    if input.len() > 8 {
        return Err(ParseFailure::IntegerOverflow);
    }
    Ok(value)
}
fn numeric(bytes: &mut [u8; 16], a: u32, b: u32, c: u32) {
    bytes[..4].copy_from_slice(&a.to_le_bytes());
    bytes[4..6].copy_from_slice(&(b as u16).to_le_bytes());
    bytes[6..8].copy_from_slice(&(c as u16).to_le_bytes());
}
fn reverse_abc(bytes: &mut [u8; 16]) {
    bytes[..4].reverse();
    bytes[4..6].reverse();
    bytes[6..8].reverse();
}
fn parse_n(input: &[u16]) -> Parsed<[u8; 16]> {
    if input.len() != 32 {
        return Err(ParseFailure::Length);
    }
    let mut bytes = [0; 16];
    for (index, pair) in input.chunks_exact(2).enumerate() {
        bytes[index] = (digit(pair[0]).ok_or(ParseFailure::Hex)? * 16
            + digit(pair[1]).ok_or(ParseFailure::Hex)?) as u8;
    }
    reverse_abc(&mut bytes);
    Ok(bytes)
}
fn parse_d(input: &[u16]) -> Parsed<[u8; 16]> {
    if input.len() != 36 {
        return Err(ParseFailure::Length);
    }
    if [8, 13, 18, 23].iter().any(|i| input[*i] != b'-' as u16) {
        return Err(ParseFailure::Dashes);
    }
    let mut compact = [0u16; 32];
    let mut position = 0;
    for (index, ch) in input.iter().enumerate() {
        if ![8, 13, 18, 23].contains(&index) {
            compact[position] = *ch;
            position += 1;
        }
    }
    if let Ok(bytes) = parse_n(&compact) {
        return Ok(bytes);
    }
    if !input
        .iter()
        .any(|ch| [b'x' as u16, b'X' as u16, b'+' as u16].contains(ch))
    {
        return Err(ParseFailure::Hex);
    }
    let mut bytes = [0; 16];
    let mut compat = || -> Parsed<[u8; 16]> {
        numeric(
            &mut bytes,
            hex(&input[..8], true)?,
            hex(&input[9..13], true)?,
            hex(&input[14..18], true)?,
        );
        bytes[8..10].copy_from_slice(&(hex(&input[19..23], true)? as u16).to_be_bytes());
        bytes[10..12].copy_from_slice(&(hex(&input[24..28], true)? as u16).to_be_bytes());
        if input[28..].iter().any(|ch| digit(*ch).is_none()) {
            return Err(ParseFailure::Hex);
        }
        bytes[12..16].copy_from_slice(&hex(&input[28..], false)?.to_be_bytes());
        Ok(bytes)
    };
    compat().map_err(|_| ParseFailure::Hex)
}
fn parse_x(input: &[u16]) -> Parsed<[u8; 16]> {
    let clean: Vec<u16> = input
        .iter()
        .copied()
        .filter(|ch| !whitespace(*ch))
        .collect();
    let input = clean.as_slice();
    if input.first() != Some(&(b'{' as u16)) {
        return Err(ParseFailure::Brace);
    }
    let mut at = 1;
    let mut values = [0u32; 11];
    for (index, value) in values.iter_mut().enumerate() {
        if index == 3 {
            if input.get(at) != Some(&(b'{' as u16)) {
                return Err(ParseFailure::Brace);
            }
            at += 1;
        }
        if !prefix(input.get(at..).unwrap_or_default()) {
            return Err(ParseFailure::Prefix);
        }
        at += 2;
        let delimiter = if index == 10 { b'}' } else { b',' } as u16;
        let end = input
            .get(at..)
            .and_then(|tail| tail.iter().position(|ch| *ch == delimiter));
        let end = end.filter(|length| *length > 0).ok_or(if index == 10 {
            ParseFailure::LastNumber
        } else {
            ParseFailure::Comma
        })? + at;
        *value = hex(&input[at..end], true)?;
        if index >= 3 && *value > 255 {
            return Err(ParseFailure::ByteOverflow);
        }
        at = end + 1;
    }
    if input.get(at) != Some(&(b'}' as u16)) {
        return Err(ParseFailure::EndBrace);
    }
    if at + 1 != input.len() {
        return Err(ParseFailure::Junk);
    }
    let mut bytes = [0; 16];
    numeric(&mut bytes, values[0], values[1], values[2]);
    for (dest, value) in bytes[8..].iter_mut().zip(&values[3..]) {
        *dest = *value as u8;
    }
    Ok(bytes)
}
fn parse(input: &[u16], exact: Option<&[u16]>) -> Parsed<[u8; 16]> {
    let input = trim(input);
    let format = match exact {
        Some(format) if format.len() == 1 => (format[0] | 0x20) as u32,
        Some(_) => return Err(ParseFailure::Format),
        None => {
            if input.len() < 32 {
                return Err(ParseFailure::Unrecognized);
            }
            match input[0] {
                40 => u32::from(b'p'),
                123 if input[9] == b'-' as u16 => u32::from(b'b'),
                123 => u32::from(b'x'),
                _ if input[8] == b'-' as u16 => u32::from(b'd'),
                _ => u32::from(b'n'),
            }
        }
    };
    match format {
        100 => parse_d(input),
        110 => parse_n(input),
        98 | 112 => {
            let (open, close) = if format == 98 { (123, 125) } else { (40, 41) };
            if input.len() != 38 || input[0] != open || input[37] != close {
                return Err(ParseFailure::Length);
            }
            parse_d(&input[1..37])
        }
        120 => parse_x(input),
        _ => Err(ParseFailure::Format),
    }
}
fn format(bytes: &[u8; 16], spec: &[u16]) -> Parsed<String> {
    let kind = if spec.is_empty() {
        b'd' as u16
    } else if spec.len() == 1 {
        spec[0] | 0x20
    } else {
        return Err(ParseFailure::Format);
    };
    let a = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let b = u16::from_le_bytes(bytes[4..6].try_into().unwrap());
    let c = u16::from_le_bytes(bytes[6..8].try_into().unwrap());
    let d = u16::from_be_bytes(bytes[8..10].try_into().unwrap());
    let rest = bytes[10..]
        .iter()
        .map(|value| format!("{value:02x}"))
        .collect::<String>();
    Ok(match kind {
        100 => format!("{a:08x}-{b:04x}-{c:04x}-{d:04x}-{rest}"),
        110 => format!("{a:08x}{b:04x}{c:04x}{d:04x}{rest}"),
        98 => format!("{{{a:08x}-{b:04x}-{c:04x}-{d:04x}-{rest}}}"),
        112 => format!("({a:08x}-{b:04x}-{c:04x}-{d:04x}-{rest})"),
        120 => format!(
            "{{0x{a:08x},0x{b:04x},0x{c:04x},{{{}}}}}",
            bytes[8..]
                .iter()
                .map(|value| format!("0x{value:02x}"))
                .collect::<Vec<_>>()
                .join(",")
        ),
        _ => return Err(ParseFailure::Format),
    })
}
fn compare(left: &[u8; 16], right: &[u8; 16]) -> i32 {
    let mut a = *left;
    let mut b = *right;
    reverse_abc(&mut a);
    reverse_abc(&mut b);
    match a.cmp(&b) {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
pub(super) fn value(ty: TypeHandle, bytes: &[u8; 16]) -> Value {
    let mut record = StructValue::new(ty);
    for (index, bytes) in bytes.chunks_exact(4).enumerate() {
        record.fields.insert(
            field(&record.ty, DATA + index as u32),
            Value::I32(i32::from_le_bytes(bytes.try_into().unwrap())),
        );
    }
    Value::Struct(Box::new(record))
}
fn data(vm: &Runtime, input: &Value) -> Result<Option<[u8; 16]>> {
    let input = vm.deref(input)?;
    let record = match input {
        Value::Struct(record) => record,
        Value::Object(object) => match vm.heap.get(object)? {
            ObjectData::Boxed { value, .. } => return data(vm, value),
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    if !record.ty.is_builtin() || vm.base_type_name(&record.ty)? != GUID {
        return Ok(None);
    }
    let mut bytes = [0; 16];
    for (index, dest) in bytes.chunks_exact_mut(4).enumerate() {
        let n = record
            .fields
            .get(&field(&record.ty, DATA + index as u32))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0);
        dest.copy_from_slice(&n.to_le_bytes());
    }
    Ok(Some(bytes))
}
pub(crate) fn text(vm: &Runtime, input: &Value) -> Result<Option<String>> {
    data(vm, input)?
        .map(|bytes| format(&bytes, &[]).map_err(|_| invalid("default Guid format")))
        .transpose()
}
pub(crate) fn equal(vm: &Runtime, left: &Value, right: &Value) -> Result<Option<bool>> {
    Ok(data(vm, left)?
        .map(|left| data(vm, right).map(|right| Some(left) == right))
        .transpose()?)
}
pub(crate) fn hash(vm: &Runtime, input: &Value) -> Result<Option<i32>> {
    Ok(data(vm, input)?.map(|mut bytes| {
        if cfg!(target_endian = "big") {
            reverse_abc(&mut bytes);
        }
        bytes.chunks_exact(4).fold(0, |hash, n| {
            hash ^ i32::from_ne_bytes(n.try_into().unwrap())
        })
    }))
}
pub(crate) fn intrinsic_field(
    vm: &mut Runtime,
    owner: &TypeHandle,
    name: &str,
) -> Result<Option<(FieldHandle, TypeHandle)>> {
    if !owner.is_builtin() || vm.base_type_name(owner)? != GUID || name != "Empty" {
        return Ok(None);
    }
    let handle = field(owner, EMPTY);
    vm.statics
        .entry(handle.clone())
        .or_insert_with(|| value(owner.clone(), &[0; 16]));
    Ok(Some((handle, owner.clone())))
}
fn work(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(
            u64::try_from(count).map_err(|_| Error::ResourceLimit("Guid work overflow".into()))?,
        )
        .ok_or_else(|| Error::ResourceLimit("Guid work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit("Guid execution budget".into()));
    }
    Ok(())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("Guid overload {} {:?}", e.name, e.signature)).into()
}
fn missing_declared_slot() -> Trap {
    managed(
        "System.MissingMethodException",
        "Guid dispatch does not match the declared member signature.",
    )
    .into()
}

// Resolving a signature produces the same TypeHandle for `class Guid` and
// `valuetype Guid`, and likewise erases a GenericInst's class/value marker.
// MemberRef binding still needs those declaration markers. Check them before
// selecting an intrinsic so a malformed reference cannot borrow a valid slot.
fn signature_encoding(
    vm: &mut Runtime,
    method: &ExternalMethod,
    signature: &TypeSig,
) -> Result<bool> {
    match signature {
        TypeSig::Class(_) | TypeSig::ValueType(_) => {
            let ty = vm.resolve_sig(
                method.assembly,
                signature,
                &method.owner.generic_args,
                &method.method_args,
            )?;
            Ok(vm.is_value_type(&ty)? == matches!(signature, TypeSig::ValueType(_)))
        }
        TypeSig::GenericInst {
            is_value_type,
            args,
            ..
        } => {
            let ty = vm.resolve_sig(
                method.assembly,
                signature,
                &method.owner.generic_args,
                &method.method_args,
            )?;
            if vm.is_value_type(&ty)? != *is_value_type {
                return Ok(false);
            }
            for argument in args {
                if !signature_encoding(vm, method, argument)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        TypeSig::Ptr(inner)
        | TypeSig::ByRef(inner)
        | TypeSig::Array(inner, _)
        | TypeSig::SzArray(inner)
        | TypeSig::Pinned(inner)
        | TypeSig::Modified { ty: inner, .. } => signature_encoding(vm, method, inner),
        _ => Ok(true),
    }
}
fn output(vm: &mut Runtime, dest: &Value, value: Value) -> Result<()> {
    let Value::ByRef(reference) = dest else {
        return Err(invalid("Guid output requires a managed reference"));
    };
    vm.write_byref(reference, value)
}
fn chars(vm: &mut Runtime, input: &Value, span: bool) -> Result<Vec<u16>> {
    let count = if span {
        vm.span_parts(input)?.3 as usize
    } else if matches!(input, Value::Null) {
        0
    } else {
        match vm.heap.get(input.as_object()?)? {
            ObjectData::String(text) => text.len(),
            _ => return Err(invalid("Guid text input must be String")),
        }
    };
    work(vm, count)?;
    if span {
        vm.span_char_text(input)
    } else if matches!(input, Value::Null) {
        Ok(Vec::new())
    } else {
        vm.string_value(input)
    }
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
    let direct = owner == GUID;
    let interface = matches!(
        owner.as_str(),
        OBJECT
            | "System.ValueType"
            | "System.IComparable"
            | "System.IComparable`1"
            | "System.IEquatable`1"
            | "System.IFormattable"
            | "System.ISpanFormattable"
            | "System.IUtf8SpanFormattable"
    );
    let interface_slot = match owner.as_str() {
        OBJECT | "System.ValueType" => {
            matches!(e.name.as_str(), "ToString" | "Equals" | "GetHashCode")
        }
        "System.IComparable" | "System.IComparable`1" => e.name == "CompareTo",
        "System.IEquatable`1" => e.name == "Equals",
        "System.IFormattable" => e.name == "ToString",
        "System.ISpanFormattable" | "System.IUtf8SpanFormattable" => e.name == "TryFormat",
        _ => false,
    };
    if !direct
        && !(interface
            && interface_slot
            && e.signature.has_this
            && args
                .first()
                .is_some_and(|v| data(vm, v).ok().flatten().is_some()))
    {
        return None;
    }
    Some((|| {
        if e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 0
            || !e.method_args.is_empty()
        {
            return Err(unsupported(e));
        }
        if !e.owner.generic_args.is_empty()
            && !(matches!(
                owner.as_str(),
                "System.IComparable`1" | "System.IEquatable`1"
            ) && e.owner.generic_args.len() == 1
                && vm.type_name(&e.owner.generic_args[0])? == GUID)
        {
            return Err(unsupported(e));
        }
        if matches!(
            owner.as_str(),
            "System.IComparable`1" | "System.IEquatable`1"
        ) && e.signature.params != [TypeSig::Var(0)]
        {
            // The declaration is Equals(!0)/CompareTo(!0). A concrete Guid
            // parameter on a closed interface is a different MemberRef.
            return Err(missing_declared_slot());
        }
        for signature in e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
        {
            if !signature_encoding(vm, e, signature)? {
                return Err(missing_declared_slot());
            }
        }
        let p = e
            .signature
            .params
            .iter()
            .map(|t| {
                let ty = vm.resolve_sig(e.assembly, t, &e.owner.generic_args, &[])?;
                vm.type_name(&ty)
            })
            .collect::<Result<Vec<_>>>()?;
        let r = vm.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &[],
        )?;
        let ret = vm.type_name(&r)?;
        let p: Vec<&str> = p.iter().map(String::as_str).collect();
        if !direct {
            let slot = match (owner.as_str(), e.name.as_str()) {
                (OBJECT | "System.ValueType", "ToString") => p.is_empty() && ret == STRING,
                (OBJECT | "System.ValueType", "Equals") => p == [OBJECT] && ret == BOOL,
                (OBJECT | "System.ValueType", "GetHashCode") => p.is_empty() && ret == INT,
                ("System.IComparable", "CompareTo") => p == [OBJECT] && ret == INT,
                ("System.IComparable`1", "CompareTo") => p == [GUID] && ret == INT,
                ("System.IEquatable`1", "Equals") => p == [GUID] && ret == BOOL,
                ("System.IFormattable", "ToString") => p == [STRING, PROVIDER] && ret == STRING,
                ("System.ISpanFormattable", "TryFormat") => {
                    p == [WRITE_CHARS, INT_REF, READ_CHARS, PROVIDER] && ret == BOOL
                }
                ("System.IUtf8SpanFormattable", "TryFormat") => {
                    p == [WRITE_BYTES, INT_REF, READ_CHARS, PROVIDER] && ret == BOOL
                }
                _ => false,
            };
            if !slot {
                return Err(missing_declared_slot());
            }
        }
        let ty = vm.builtin_type(GUID);
        if !e.signature.has_this {
            if !direct {
                return Err(unsupported(e));
            }
            if e.name == "NewGuid" && p.is_empty() && ret == GUID {
                work(vm, 16)?;
                let mut bytes = [0; 16];
                cryptography::fill_os_random(&mut bytes)?;
                bytes[7] = (bytes[7] & 15) | 0x40;
                bytes[8] = (bytes[8] & 63) | 0x80;
                return Ok(Some(value(ty, &bytes)));
            }
            if p == [GUID, GUID] && ret == BOOL {
                let left = data(vm, &args[0])?.ok_or_else(|| invalid("Guid lhs"))?;
                let right = data(vm, &args[1])?.ok_or_else(|| invalid("Guid rhs"))?;
                let ordered = match e.name.as_str() {
                    "op_Equality" => left == right,
                    "op_Inequality" => left != right,
                    "op_LessThan" => compare(&left, &right) < 0,
                    "op_LessThanOrEqual" => compare(&left, &right) <= 0,
                    "op_GreaterThan" => compare(&left, &right) > 0,
                    "op_GreaterThanOrEqual" => compare(&left, &right) >= 0,
                    _ => return Err(unsupported(e)),
                };
                return Ok(Some(Value::I32(i32::from(ordered))));
            }
            let is_try = matches!(e.name.as_str(), "TryParse" | "TryParseExact");
            let exact = matches!(e.name.as_str(), "ParseExact" | "TryParseExact");
            if !matches!(
                e.name.as_str(),
                "Parse" | "TryParse" | "ParseExact" | "TryParseExact"
            ) {
                return Err(unsupported(e));
            }
            let input_span = p.first() == Some(&READ_CHARS);
            if p.first() != Some(&STRING) && !input_span {
                return Err(unsupported(e));
            }
            let valid = if exact {
                p == [
                    if input_span { READ_CHARS } else { STRING },
                    if input_span { READ_CHARS } else { STRING },
                ] && !is_try
                    && ret == GUID
                    || p == [
                        if input_span { READ_CHARS } else { STRING },
                        if input_span { READ_CHARS } else { STRING },
                        GUID_REF,
                    ] && is_try
                        && ret == BOOL
            } else {
                let input = if input_span { READ_CHARS } else { STRING };
                (!is_try && ret == GUID && (p == [input] || p == [input, PROVIDER]))
                    || (is_try
                        && ret == BOOL
                        && (p == [input, GUID_REF] || p == [input, PROVIDER, GUID_REF]))
            };
            if !valid {
                return Err(unsupported(e));
            }
            if !input_span && matches!(args[0], Value::Null) && !is_try {
                return Err(vm.completion_parameter_error("System.ArgumentNullException", "input"));
            }
            if exact && !input_span && matches!(args[1], Value::Null) && !is_try {
                return Err(vm.completion_parameter_error("System.ArgumentNullException", "format"));
            }
            let input = chars(vm, &args[0], input_span)?;
            let spec = if exact {
                Some(chars(vm, &args[1], input_span)?)
            } else {
                None
            };
            let parsed = if !input_span && matches!(args[0], Value::Null) {
                Err(ParseFailure::Unrecognized)
            } else {
                parse(&input, spec.as_deref())
            };
            if is_try {
                let ok = parsed.is_ok();
                output(
                    vm,
                    args.last().unwrap(),
                    value(ty, &parsed.unwrap_or([0; 16])),
                )?;
                return Ok(Some(Value::I32(i32::from(ok))));
            }
            return Ok(Some(value(
                ty,
                &parsed.map_err(|failure| failure.trap(false))?,
            )));
        }
        if e.name == ".ctor" && direct && ret == VOID {
            let mut bytes = [0; 16];
            if p == [STRING] {
                if matches!(args[1], Value::Null) {
                    return Err(vm.completion_parameter_error("System.ArgumentNullException", "g"));
                }
                let input = chars(vm, &args[1], false)?;
                bytes = parse(&input, None).map_err(|failure| failure.trap(true))?;
            } else if p == [BYTE_ARRAY] || p == [READ_BYTES] || p == [READ_BYTES, BOOL] {
                if p[0] == BYTE_ARRAY && matches!(args[1], Value::Null) {
                    return Err(vm.completion_parameter_error("System.ArgumentNullException", "b"));
                }
                let length = if p[0] == BYTE_ARRAY {
                    match vm.heap.get(args[1].as_object()?)? {
                        ObjectData::Array { elements, .. } => elements.len(),
                        _ => return Err(invalid("Guid byte constructor requires an array").into()),
                    }
                } else {
                    vm.span_parts(&args[1])?.3 as usize
                };
                if length != 16 {
                    return Err(vm.completion_parameter_error("System.ArgumentException", "b"));
                }
                let input = if p[0] == BYTE_ARRAY {
                    vm.io_bytes(&args[1])?
                } else {
                    let (element, items) = vm.span_elements(&args[1])?;
                    if element != TypeHandle::builtin(5) {
                        return Err(unsupported(e));
                    }
                    items
                        .iter()
                        .map(|item| Ok(item.as_i32()? as u8))
                        .collect::<Result<Vec<_>>>()?
                };
                if input.len() != 16 {
                    return Err(vm.completion_parameter_error("System.ArgumentException", "b"));
                }
                bytes.copy_from_slice(&input);
                if p.len() == 2 && args[2].as_i32()? != 0 {
                    reverse_abc(&mut bytes);
                }
            } else if p == [INT, "System.Int16", "System.Int16", BYTE_ARRAY] {
                if matches!(args[4], Value::Null) {
                    return Err(vm.completion_parameter_error("System.ArgumentNullException", "d"));
                }
                let length = match vm.heap.get(args[4].as_object()?)? {
                    ObjectData::Array { elements, .. } => elements.len(),
                    _ => return Err(invalid("Guid tail requires an array").into()),
                };
                if length != 8 {
                    return Err(vm.completion_parameter_error("System.ArgumentException", "d"));
                }
                numeric(
                    &mut bytes,
                    args[1].as_i32()? as u32,
                    args[2].as_i32()? as u32,
                    args[3].as_i32()? as u32,
                );
                let input = vm.io_bytes(&args[4])?;
                bytes[8..].copy_from_slice(&input);
            } else if p.len() == 11
                && (p[..3] == [INT, "System.Int16", "System.Int16"]
                    || p[..3] == ["System.UInt32", "System.UInt16", "System.UInt16"])
                && p[3..].iter().all(|t| *t == "System.Byte")
            {
                numeric(
                    &mut bytes,
                    args[1].as_i32()? as u32,
                    args[2].as_i32()? as u32,
                    args[3].as_i32()? as u32,
                );
                for (dest, input) in bytes[8..].iter_mut().zip(&args[4..]) {
                    *dest = input.as_i32()? as u8;
                }
            } else {
                return Err(unsupported(e));
            }
            output(vm, &args[0], value(ty, &bytes))?;
            return Ok(None);
        }
        let bytes = data(vm, &args[0])?.ok_or_else(|| invalid("Guid receiver required"))?;
        if e.name == "ToString"
            && ret == STRING
            && (p.is_empty() || p == [STRING] || p == [STRING, PROVIDER])
        {
            let spec = if p.is_empty() {
                Vec::new()
            } else {
                chars(vm, &args[1], false)?
            };
            let text = format(&bytes, &spec).map_err(|failure| failure.trap(false))?;
            return Ok(Some(Value::Object(vm.string(&text)?)));
        }
        if e.name == "GetHashCode" && p.is_empty() && ret == INT {
            return Ok(Some(Value::I32(hash(vm, &args[0])?.unwrap())));
        }
        if e.name == "Equals" && (p == [GUID] || p == [OBJECT]) && ret == BOOL {
            return Ok(Some(Value::I32(i32::from(
                data(vm, &args[1])? == Some(bytes),
            ))));
        }
        if e.name == "CompareTo" && (p == [GUID] || p == [OBJECT]) && ret == INT {
            if p == [OBJECT] && matches!(args[1], Value::Null) {
                return Ok(Some(Value::I32(1)));
            }
            let other = data(vm, &args[1])?.ok_or_else(|| {
                vm.completion_parameter_error("System.ArgumentException", "value")
            })?;
            return Ok(Some(Value::I32(compare(&bytes, &other))));
        }
        if e.name == "ToByteArray" && (p.is_empty() || p == [BOOL]) && ret == BYTE_ARRAY {
            let mut bytes = bytes;
            if !p.is_empty() && args[1].as_i32()? != 0 {
                reverse_abc(&mut bytes);
            }
            return Ok(Some(Value::Object(vm.make_array(
                TypeHandle::builtin(5),
                bytes.iter().map(|b| Value::I32(i32::from(*b))).collect(),
            )?)));
        }
        if e.name == "TryWriteBytes"
            && ret == BOOL
            && (p == [WRITE_BYTES] || p == [WRITE_BYTES, BOOL, INT_REF])
        {
            let (_, _, _, length) = vm.span_parts(&args[1])?;
            if length < 16 {
                if p.len() == 3 {
                    output(vm, &args[3], Value::I32(0))?;
                }
                return Ok(Some(Value::I32(0)));
            }
            let mut bytes = bytes;
            if p.len() == 3 && args[2].as_i32()? != 0 {
                reverse_abc(&mut bytes);
            }
            vm.span_write_values(
                &args[1],
                0,
                &bytes
                    .iter()
                    .map(|b| Value::I32(i32::from(*b)))
                    .collect::<Vec<_>>(),
            )?;
            if p.len() == 3 {
                output(vm, &args[3], Value::I32(16))?;
            }
            return Ok(Some(Value::I32(1)));
        }
        if e.name == "TryFormat"
            && ret == BOOL
            && (p == [WRITE_CHARS, INT_REF, READ_CHARS]
                || p == [WRITE_BYTES, INT_REF, READ_CHARS]
                || !direct
                    && (p == [WRITE_CHARS, INT_REF, READ_CHARS, PROVIDER]
                        || p == [WRITE_BYTES, INT_REF, READ_CHARS, PROVIDER]))
        {
            let spec = chars(vm, &args[3], true)?;
            let text = format(&bytes, &spec).map_err(|failure| failure.trap(false))?;
            let (_, _, _, length) = vm.span_parts(&args[1])?;
            if (length as usize) < text.len() {
                output(vm, &args[2], Value::I32(0))?;
                return Ok(Some(Value::I32(0)));
            }
            vm.span_write_values(
                &args[1],
                0,
                &text
                    .bytes()
                    .map(|b| Value::I32(i32::from(b)))
                    .collect::<Vec<_>>(),
            )?;
            output(vm, &args[2], Value::I32(text.len() as i32))?;
            return Ok(Some(Value::I32(1)));
        }
        Err(unsupported(e))
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_guid_input_hits_work_budget_before_copying_or_mutating_output() {
        let mut vm = Runtime::with_config(RuntimeConfig {
            max_steps: Some(32),
            ..RuntimeConfig::default()
        });
        let input = Value::Object(vm.string(&"0".repeat(100_000)).unwrap());
        let heap_before = vm.heap.stats();
        assert!(matches!(
            chars(&mut vm, &input, false),
            Err(Error::ResourceLimit(_))
        ));
        assert_eq!(vm.heap.stats().live_objects, heap_before.live_objects);
        assert!(vm.transient_roots.is_empty());
        assert!(vm.pending_exception.is_none());
    }

    #[test]
    fn guid_random_and_bad_signatures_do_not_bypass_the_host_budget() {
        let mut vm = Runtime::with_config(RuntimeConfig {
            max_steps: Some(0),
            ..RuntimeConfig::default()
        });
        let ty = vm.builtin_type(GUID);
        let mut external = ExternalMethod {
            owner: ty,
            name: "NewGuid".into(),
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                generic_arity: 0,
                params: Vec::new(),
                return_type: TypeSig::I4,
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: Vec::new(),
            method_token: None,
        };
        // A forged scalar return cannot become a successful random Guid call.
        assert!(matches!(
            call(&mut vm, &external, &[]).unwrap(),
            Err(Trap::Error(Error::Unsupported(_)))
        ));
        let assembly = vm
            .load_assembly(include_bytes!("../../tests/fixtures/Dev27GuidFixture.dll"))
            .unwrap();
        let error = vm
            .invoke_static(assembly, "Dev27GuidFixtures.Cases", "NewGuidContract", &[])
            .unwrap_err();
        assert!(matches!(error, Error::ResourceLimit(_)));
        assert!(vm.frames.is_empty());
        assert!(vm.transient_roots.is_empty());
        assert!(vm.pending_exception.is_none());
        external.signature.has_this = true;
        // Object.GetType must remain on its ordinary reflection route.
        external.owner = vm.builtin_type(OBJECT);
        external.name = "GetType".into();
        let actual = value(vm.builtin_type(GUID), &[0; 16]);
        assert!(call(&mut vm, &external, &[actual]).is_none());
    }
}
