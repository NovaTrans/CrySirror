// SPDX-License-Identifier: MPL-2.0
use super::*;

pub(in crate::runtime) fn handles(key: &MethodKey) -> bool {
    let p = &key.parameter_types;
    key.is_static
        && match (key.type_name.as_str(), key.name.as_str()) {
            ("System.Buffers.Text.Utf8Parser", "TryParse") => {
                p == &[READ_BYTES, GUID_REF, INT_REF, "System.Char"]
            }
            ("System.Buffers.Text.Utf8Formatter", "TryFormat") => {
                p == &[GUID, WRITE_BYTES, INT_REF, standard_format::NAME]
            }
            _ => false,
        }
}

fn length(symbol: u16) -> VmResult<usize> {
    match symbol {
        68 => Ok(36),
        78 => Ok(32),
        66 | 80 => Ok(38),
        _ => Err(managed("System.FormatException", "Format specifier was invalid.").into()),
    }
}

/// The UTF-8 parser consumes a prefix, accepts exactly ASCII hex digits, and
/// checks the first trailing byte for an unbracketed identifier.
fn parse_prefix(chars: &[u16], symbol: u16, n: usize) -> Option<[u8; 16]> {
    let text = chars.get(..n)?;
    if n != 38 && chars.get(n).is_some_and(|ch| digit(*ch).is_some()) {
        return None;
    }
    let inner = match symbol {
        66 => text.strip_prefix(&[123])?.strip_suffix(&[125])?,
        80 => text.strip_prefix(&[40])?.strip_suffix(&[41])?,
        _ => text,
    };
    if inner.iter().any(|&ch| ch != 45 && digit(ch).is_none()) {
        return None;
    }
    if symbol == 78 {
        parse_n(inner).ok()
    } else {
        parse_d(inner).ok()
    }
}

pub(in crate::runtime) fn invoke(
    vm: &mut Runtime,
    method: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let ret = vm.resolve_sig(method.assembly, &method.signature.return_type, &[], &[])?;
    if vm.type_name(&ret)? != BOOL
        || method.signature.explicit_this
        || method.signature.sentinel.is_some()
        || method.signature.calling_convention != 0
        || method.signature.generic_arity != 0
        || args.len() != 4
    {
        return Err(missing_declared_slot());
    }
    for sig in &method.signature.params {
        if !signature_encoding(vm, method, sig)? {
            return Err(missing_declared_slot());
        }
    }
    let success = if method.name == "TryFormat" {
        let (symbol, precision) = standard_format::parts(vm, &args[3])?
            .ok_or_else(|| invalid("StandardFormat required"))?;
        let symbol = if symbol == 0 && precision == 0 {
            68
        } else {
            u16::from(symbol)
        };
        let n = length(symbol)?;
        let span = vm.deref(&args[1])?;
        vm.span_validate(&span)?;
        let fits = vm.span_parts(&span)?.3 >= n as i32;
        if fits {
            let bytes = data(vm, &args[0])?.ok_or_else(|| invalid("Guid required"))?;
            let text = format(&bytes, &[symbol]).map_err(|e| e.trap(false))?;
            work(vm, n)?;
            let values = text
                .bytes()
                .map(|b| Value::I32(i32::from(b)))
                .collect::<Vec<_>>();
            vm.span_write_values(&span, 0, &values)?;
        }
        output(vm, &args[2], Value::I32(if fits { n as i32 } else { 0 }))?;
        fits
    } else {
        let symbol = args[3].as_i32()? as u16;
        let symbol = if symbol == 0 { 68 } else { symbol };
        let n = length(symbol)?;
        let span = vm.deref(&args[0])?;
        vm.span_validate(&span)?;
        let size = vm.span_parts(&span)?.3 as usize;
        let parsed = if size >= n {
            let scanned = size.min(n + usize::from(n != 38));
            work(vm, scanned)?;
            let mut chars = [0u16; 39];
            for (index, ch) in chars[..scanned].iter_mut().enumerate() {
                *ch = vm
                    .read_byref(&vm.span_element_address(&span, index as i32)?)?
                    .as_i32()? as u8 as u16;
            }
            parse_prefix(&chars[..scanned], symbol, n)
        } else {
            None
        };
        let ty = vm.builtin_type(GUID);
        output(vm, &args[1], value(ty, &parsed.unwrap_or_default()))?;
        output(
            vm,
            &args[2],
            Value::I32(if parsed.is_some() { n as i32 } else { 0 }),
        )?;
        parsed.is_some()
    };
    Ok(Some(Value::I32(i32::from(success))))
}
