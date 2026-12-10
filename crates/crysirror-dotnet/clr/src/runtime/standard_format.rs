// SPDX-License-Identifier: MPL-2.0
//! The two-byte StandardFormat used by System.Buffers formatters.
use super::*;

pub(super) const NAME: &str = "System.Buffers.StandardFormat";
const SPAN: &str = "System.ReadOnlySpan`1[System.Char]";
const OUT: &str = "System.Buffers.StandardFormat&";
// Original .NET 8.0.5 CoreLib FieldDefs.
const SYMBOL: u32 = 0x04000ab1;
const PRECISION: u32 = 0x04000ab2;

fn make(ty: &TypeHandle, symbol: u8, precision: u8) -> Value {
    let mut record = StructValue::new(ty.clone());
    for (token, byte) in [(SYMBOL, symbol), (PRECISION, precision)] {
        record.fields.insert(
            FieldHandle::new(usize::MAX, token, ty.clone()),
            Value::I32(i32::from(byte)),
        );
    }
    Value::Struct(Box::new(record))
}

pub(super) fn default_value(ty: &TypeHandle) -> Value {
    make(ty, 0, 0)
}

pub(super) fn parts(vm: &Runtime, value: &Value) -> Result<Option<(u8, u8)>> {
    let Some(&token) = vm.builtins.get(NAME) else {
        return Ok(None);
    };
    let ty = TypeHandle::builtin(token);
    let data = match value {
        Value::ByRef(r) => return parts(vm, &vm.read_byref(r)?),
        Value::Object(o) => match vm.heap.get(*o)? {
            ObjectData::Boxed {
                ty: boxed,
                value: Value::Struct(record),
            } if boxed == &ty => record,
            _ => return Ok(None),
        },
        Value::Struct(record) => record,
        _ => return Ok(None),
    };
    if data.ty != ty {
        return Ok(None);
    }
    let byte = |token| {
        data.fields
            .get(&FieldHandle::new(usize::MAX, token, ty.clone()))
            .map(Value::as_i32)
            .transpose()
            .map(|b| b.unwrap_or(0) as u8)
    };
    Ok(Some((byte(SYMBOL)?, byte(PRECISION)?)))
}

pub(super) fn format_text(symbol: u8, precision: u8) -> String {
    let mut text = String::new();
    if symbol != 0 {
        text.push(char::from(symbol));
        if precision != 255 {
            text.push_str(&precision.to_string());
        }
    }
    text
}

fn write(vm: &mut Runtime, dest: &Value, value: Value) -> Result<()> {
    match dest {
        Value::ByRef(r) => vm.write_byref(r, value),
        Value::Object(o) => vm.heap.mutate_data(*o, |obj| {
            let ObjectData::Boxed { value: target, .. } = obj else {
                return Err(invalid("StandardFormat requires an addressable receiver"));
            };
            *target = value;
            Ok(())
        }),
        _ => Err(invalid("StandardFormat output requires a reference")),
    }
}

fn create(vm: &mut Runtime, ty: &TypeHandle, symbol: u16, precision: u8) -> VmResult<Value> {
    if precision > 99 && precision != 255 {
        return Err(
            vm.completion_parameter_error("System.ArgumentOutOfRangeException", "precision")
        );
    }
    let symbol = u8::try_from(symbol).map_err(|_| {
        vm.completion_parameter_error("System.ArgumentOutOfRangeException", "symbol")
    })?;
    Ok(make(ty, symbol, precision))
}

fn parse(
    vm: &mut Runtime,
    ty: &TypeHandle,
    input: &Value,
    span: bool,
    throws: bool,
) -> VmResult<Option<Value>> {
    let count = if span {
        vm.span_validate(input)?;
        vm.span_parts(input)?.3 as usize
    } else if input.is_null() {
        0
    } else {
        let ObjectData::String(s) = vm.heap.get(input.as_object()?)? else {
            return Err(invalid("StandardFormat.Parse string").into());
        };
        s.len()
    };
    if count == 0 {
        return Ok(Some(default_value(ty)));
    }
    let unit = |vm: &Runtime, i: usize| -> Result<u16> {
        if span {
            Ok(vm
                .read_byref(&vm.span_element_address(input, i as i32)?)?
                .as_i32()? as u16)
        } else {
            let ObjectData::String(s) = vm.heap.get(input.as_object()?)? else {
                return Err(invalid("StandardFormat.Parse string"));
            };
            Ok(s[i])
        }
    };
    vm.steps = vm
        .steps
        .checked_add(count as u64)
        .ok_or_else(|| Error::ResourceLimit("StandardFormat parse work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit("StandardFormat parse work".into()).into());
    }
    let symbol = unit(vm, 0)?;
    let mut precision = if count == 1 { 255u16 } else { 0 };
    for i in 1..count {
        let digit = unit(vm, i)?.wrapping_sub(u16::from(b'0'));
        let reason = if digit > 9 {
            Some("Cannot parse precision.")
        } else {
            precision = precision * 10 + digit;
            (precision > 99).then_some("Precision exceeds 99.")
        };
        if let Some(reason) = reason {
            return if throws {
                Err(managed("System.FormatException", reason).into())
            } else {
                Ok(None)
            };
        }
    }
    Ok(Some(create(vm, ty, symbol, precision as u8)?))
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    key: &MethodKey,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let bad = || Error::Unsupported(format!("StandardFormat overload {}", e.name));
    if e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.generic_arity != 0
        || !e.method_args.is_empty()
        || !e.owner.generic_args.is_empty()
        || args.len() != key.parameter_types.len() + usize::from(!key.is_static)
    {
        return Err(bad().into());
    }
    let ret = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
    let ret = vm.type_name(&ret)?;
    let p = &key.parameter_types;
    let ty = &e.owner;
    let value = match (key.is_static, e.name.as_str(), ret.as_str()) {
        (false, ".ctor", "System.Void") if p == &["System.Char", "System.Byte"] => {
            let v = create(vm, ty, args[1].as_i32()? as u16, args[2].as_i32()? as u8)?;
            write(vm, &args[0], v)?;
            return Ok(None);
        }
        (true, "op_Implicit", NAME) if p == &["System.Char"] => {
            create(vm, ty, args[0].as_i32()? as u16, 255)?
        }
        (true, "Parse", NAME) if p == &[SPAN] || p == &["System.String"] => {
            parse(vm, ty, &args[0], p[0] == SPAN, true)?.ok_or_else(bad)?
        }
        (true, "TryParse", "System.Boolean") if p == &[SPAN, OUT] => {
            write(vm, &args[1], default_value(ty))?;
            let parsed = parse(vm, ty, &args[0], true, false)?;
            let ok = parsed.is_some();
            if let Some(val) = parsed {
                write(vm, &args[1], val)?;
            }
            Value::I32(i32::from(ok))
        }
        _ => {
            let (s, n) = parts(vm, args.first().ok_or_else(bad)?)?.ok_or_else(bad)?;
            let flag = |v| Value::I32(i32::from(v));
            match (key.is_static, e.name.as_str(), ret.as_str()) {
                (false, "get_Precision", "System.Byte") if p.is_empty() => Value::I32(i32::from(n)),
                (false, "get_Symbol", "System.Char") if p.is_empty() => Value::I32(i32::from(s)),
                (false, "get_IsDefault", "System.Boolean") if p.is_empty() => {
                    flag(s == 0 && n == 0)
                }
                (false, "get_HasPrecision", "System.Boolean") if p.is_empty() => flag(n != 255),
                (false, "Equals", "System.Boolean") if p == &[NAME] || p == &["System.Object"] => {
                    flag(parts(vm, &args[1])? == Some((s, n)))
                }
                (true, "op_Equality" | "op_Inequality", "System.Boolean") if p == &[NAME, NAME] => {
                    flag((parts(vm, &args[1])? == Some((s, n))) == (e.name == "op_Equality"))
                }
                (false, "GetHashCode", "System.Int32") if p.is_empty() => {
                    Value::I32(i32::from(s ^ n))
                }
                (false, "ToString", "System.String") if p.is_empty() => {
                    let text = format_text(s, n);
                    Value::Object(vm.string(&text)?)
                }
                _ => return Err(bad().into()),
            }
        }
    };
    Ok(Some(value))
}
