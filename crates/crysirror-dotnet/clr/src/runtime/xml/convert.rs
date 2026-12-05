//! `System.Xml.XmlConvert`: XML name validation and encoding, and the
//! invariant, XSD-lexical conversions between strings and primitive values.
use super::*;

const NAME: &str = "System.Xml.XmlConvert";

fn xml_error(message: &str) -> Error {
    managed("System.Xml.XmlException", message)
}

fn name_start(c: char) -> bool {
    c == '_' || c.is_alphabetic() || matches!(c as u32, 0x2070..=0x218f | 0x2c00..=0x2fef | 0x3001..=0xd7ff | 0xf900..=0xfdcf)
}

fn name_char(c: char) -> bool {
    name_start(c) || c.is_numeric() || matches!(c, '-' | '.' | '\u{b7}') || matches!(c as u32, 0x300..=0x36f | 0x203f..=0x2040)
        || c.is_alphanumeric()
}

fn verify(s: &str, colon: bool) -> std::result::Result<(), String> {
    let mut chars = s.chars();
    let Some(first) = chars.next() else { return Err("The empty string '' is not a valid name.".into()) };
    if !(name_start(first) || colon && first == ':') {
        return Err(format!("Name cannot begin with the '{first}' character, hexadecimal value 0x{:02X}.", first as u32));
    }
    for c in chars {
        if !(name_char(c) || colon && c == ':') {
            return Err(format!("The '{c}' character, hexadecimal value 0x{:02X}, cannot be included in a name.", c as u32));
        }
    }
    Ok(())
}

fn encode(s: &str, local: bool, token: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let escape_x = c == '_' && chars.get(i + 1) == Some(&'x');
        let ok = if i == 0 && !token { name_start(c) } else { name_char(c) } && !(local && c == ':') && !escape_x;
        if ok || (!local && c == ':') {
            out.push(c);
        } else if (c as u32) > 0xffff {
            out.push_str(&format!("_x{:08X}_", c as u32));
        } else {
            out.push_str(&format!("_x{:04X}_", c as u32));
        }
    }
    out
}

fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'_' && b.get(i + 1) == Some(&b'x') {
            for len in [4usize, 8] {
                if let Some(hex) = s.get(i + 2..i + 2 + len)
                    && b.get(i + 2 + len) == Some(&b'_')
                    && let Ok(v) = u32::from_str_radix(hex, 16)
                    && let Some(c) = char::from_u32(v)
                {
                    out.push(c);
                    i += 3 + len;
                    break;
                }
            }
            if out.len() > 0 && i < b.len() && b[i - 1] == b'_' {
                continue;
            }
        }
        if i < b.len() {
            let c = s[i..].chars().next().unwrap_or('\0');
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

fn float_text(v: f64, single: bool) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "INF".into() } else { "-INF".into() };
    }
    if v == 0.0 && v.is_sign_negative() {
        return "-0".into();
    }
    // Round-trip format with .NET exponent notation ("1E+20").
    let s = if single { format!("{}", v as f32) } else { format!("{v}") };
    let abs = v.abs();
    if abs != 0.0 && !(1e-5..1e15).contains(&abs) {
        let e = if single { format!("{:E}", v as f32) } else { format!("{v:E}") };
        let (m, x) = e.split_once('E').unwrap_or((&e, "0"));
        let x: i32 = x.parse().unwrap_or(0);
        return format!("{m}E{}{x:02}", if x < 0 { "-" } else { "+" }).replace("E--", "E-").replace(&format!("E-{:02}", -x), &format!("E-{:02}", x.abs()));
    }
    s
}

fn parse_float(s: &str) -> Option<f64> {
    let t = s.trim_matches(|c: char| c == ' ' || c == '\t' || c == '\n' || c == '\r');
    match t {
        "INF" => Some(f64::INFINITY),
        "-INF" => Some(f64::NEG_INFINITY),
        "NaN" => Some(f64::NAN),
        _ => t.parse().ok(),
    }
}

pub(crate) fn call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() || vm.base_type_name(&e.owner).ok()? != NAME || e.signature.has_this {
        return None;
    }
    let key = vm.external_key(e).ok()?;
    let params: Vec<&str> = key.parameter_types.iter().map(String::as_str).collect();
    Some(convert(vm, &e.name, &params, args))
}

fn convert(vm: &mut Runtime, name: &str, params: &[&str], args: &[Value]) -> VmResult<Option<Value>> {
    let text = |vm: &Runtime, v: &Value| -> VmResult<String> {
        if v.is_null() {
            return Err(managed("System.ArgumentNullException", "Value cannot be null.").into());
        }
        Ok(String::from_utf16_lossy(&vm.string_value(v)?))
    };
    let string = |vm: &mut Runtime, s: &str| -> VmResult<Option<Value>> { Ok(Some(Value::Object(vm.string(s)?))) };
    let format = |what: &str, s: &str| -> Trap {
        managed("System.FormatException", &format!("The string '{s}' is not a valid {what} value.")).into()
    };
    match (name, params) {
        ("VerifyNCName" | "VerifyName", ["System.String"]) => {
            let s = text(vm, &args[0])?;
            verify(&s, name == "VerifyName").map_err(|m| Trap::from(xml_error(&m)))?;
            Ok(Some(args[0].clone()))
        }
        ("VerifyNMTOKEN", ["System.String"]) => {
            let s = text(vm, &args[0])?;
            if s.is_empty() || !s.chars().all(|c| name_char(c) || c == ':') {
                return Err(xml_error(&format!("Invalid NmToken value '{s}'.")).into());
            }
            Ok(Some(args[0].clone()))
        }
        ("VerifyTOKEN" | "VerifyXmlChars" | "VerifyPublicId" | "VerifyWhitespace", ["System.String"]) => {
            if args[0].is_null() {
                return Ok(Some(Value::Null));
            }
            let s = text(vm, &args[0])?;
            if s.chars().any(|c| (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r')) {
                return Err(xml_error("Invalid character in the given string.").into());
            }
            Ok(Some(args[0].clone()))
        }
        ("IsNCNameChar" | "IsStartNCNameChar" | "IsXmlChar" | "IsWhitespaceChar" | "IsPublicIdChar", ["System.Char"]) => {
            let c = char::from_u32(args[0].as_i32()? as u32).unwrap_or('\0');
            let r = match name {
                "IsNCNameChar" => name_char(c),
                "IsStartNCNameChar" => name_start(c),
                "IsWhitespaceChar" => matches!(c, ' ' | '\t' | '\n' | '\r'),
                _ => (c as u32) >= 0x20 || matches!(c, '\t' | '\n' | '\r'),
            };
            Ok(Some(Value::I32(i32::from(r))))
        }
        ("EncodeName" | "EncodeLocalName" | "EncodeNmToken", ["System.String"]) => {
            if args[0].is_null() {
                return Ok(Some(Value::Null));
            }
            let s = text(vm, &args[0])?;
            string(vm, &encode(&s, name == "EncodeLocalName", name == "EncodeNmToken"))
        }
        ("DecodeName", ["System.String"]) => {
            if args[0].is_null() {
                return Ok(Some(Value::Null));
            }
            let s = text(vm, &args[0])?;
            string(vm, &decode(&s))
        }
        ("ToString", [ty]) => {
            let v = &args[0];
            let s = match *ty {
                "System.Boolean" => (if v.as_i32()? != 0 { "true" } else { "false" }).to_owned(),
                "System.Char" => char::from_u32(v.as_i32()? as u32).unwrap_or('\0').to_string(),
                "System.SByte" | "System.Int16" | "System.Int32" => v.as_i32()?.to_string(),
                "System.Byte" => (v.as_i32()? as u8).to_string(),
                "System.UInt16" => (v.as_i32()? as u16).to_string(),
                "System.UInt32" => (v.as_i32()? as u32).to_string(),
                "System.Int64" => v.as_i64()?.to_string(),
                "System.UInt64" => (v.as_i64()? as u64).to_string(),
                "System.Single" => match v {
                    Value::F32(f) => float_text(f64::from(*f), true),
                    Value::F64(f) => float_text(*f, true),
                    _ => return Err(invalid("XmlConvert.ToString(Single)").into()),
                },
                "System.Double" => match v {
                    Value::F64(f) => float_text(*f, false),
                    Value::F32(f) => float_text(f64::from(*f), false),
                    _ => return Err(invalid("XmlConvert.ToString(Double)").into()),
                },
                _ => return Err(unsupported_name(NAME, "ToString", ty)),
            };
            string(vm, &s)
        }
        (target, ["System.String"]) if target.starts_with("To") => {
            let s = text(vm, &args[0])?;
            let t = s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r'));
            Ok(Some(match target {
                "ToBoolean" => match t {
                    "true" | "1" => Value::I32(1),
                    "false" | "0" => Value::I32(0),
                    _ => return Err(format("Boolean", &s)),
                },
                "ToInt32" | "ToInt16" | "ToSByte" | "ToByte" | "ToUInt16" => {
                    let v: i64 = t.parse().map_err(|_| format("Int32", &s))?;
                    let (lo, hi) = match target {
                        "ToInt16" => (i16::MIN as i64, i16::MAX as i64),
                        "ToSByte" => (i8::MIN as i64, i8::MAX as i64),
                        "ToByte" => (0, 255),
                        "ToUInt16" => (0, 65535),
                        _ => (i32::MIN as i64, i32::MAX as i64),
                    };
                    if v < lo || v > hi {
                        return Err(managed("System.OverflowException", "Value was either too large or too small.").into());
                    }
                    Value::I32(v as i32)
                }
                "ToUInt32" => Value::I32(t.parse::<u32>().map_err(|_| format("UInt32", &s))? as i32),
                "ToInt64" => Value::I64(t.parse::<i64>().map_err(|_| format("Int64", &s))?),
                "ToUInt64" => Value::I64(t.parse::<u64>().map_err(|_| format("UInt64", &s))? as i64),
                "ToDouble" => Value::F64(parse_float(&s).ok_or_else(|| format("Double", &s))?),
                "ToSingle" => Value::F32(parse_float(&s).ok_or_else(|| format("Single", &s))? as f32),
                "ToChar" => {
                    let mut c = s.chars();
                    match (c.next(), c.next()) {
                        (Some(ch), None) => Value::I32(ch as i32),
                        _ => return Err(format("Char", &s)),
                    }
                }
                _ => return Err(unsupported_name(NAME, target, "System.String")),
            }))
        }
        _ => Err(unsupported_name(NAME, name, &params.join(","))),
    }
}

fn unsupported_name(owner: &str, name: &str, params: &str) -> Trap {
    Error::Unsupported(format!("game host denies CLR method {owner}::{name}({params})")).into()
}
