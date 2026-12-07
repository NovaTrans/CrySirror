// SPDX-License-Identifier: MPL-2.0
//! Invariant UTF-8 scalar parsing and formatting over guest memory.
use super::*;

#[derive(Clone, Copy)]
struct Scalar {
    bits: u32,
    signed: bool,
    boolean: bool,
}

impl Scalar {
    fn named(name: &str) -> Option<Self> {
        let (bits, signed) = match name {
            "System.Boolean" => (1, false),
            "System.Byte" => (8, false),
            "System.SByte" => (8, true),
            "System.UInt16" => (16, false),
            "System.Int16" => (16, true),
            "System.UInt32" => (32, false),
            "System.Int32" => (32, true),
            "System.UInt64" => (64, false),
            "System.Int64" => (64, true),
            _ => return None,
        };
        Some(Self {
            bits,
            signed,
            boolean: bits == 1,
        })
    }
    fn mask(self) -> u64 {
        u64::MAX >> (64 - self.bits)
    }
    fn sext(self, bits: u64) -> i64 {
        ((bits << (64 - self.bits)) as i64) >> (64 - self.bits)
    }
    fn value(self, bits: u64) -> Value {
        let value = if self.signed {
            self.sext(bits)
        } else {
            bits as i64
        };
        if self.bits == 64 {
            Value::I64(value)
        } else {
            Value::I32(value as i32)
        }
    }
}

fn bad_format() -> Trap {
    managed("System.FormatException", "Format specifier was invalid.").into()
}

fn render(kind: Scalar, bits: u64, symbol: u8, precision: u8) -> VmResult<String> {
    let (symbol, precision) = if (symbol, precision) == (0, 0) {
        (b'G', 255)
    } else {
        (symbol, precision)
    };
    if kind.boolean {
        return Ok(match (symbol, bits != 0) {
            (b'G', true) => "True",
            (b'G', false) => "False",
            (b'l', true) => "true",
            (b'l', false) => "false",
            _ => return Err(bad_format()),
        }
        .to_owned());
    }
    let minimum = if precision == 255 {
        0
    } else {
        usize::from(precision)
    };
    let bits = bits & kind.mask();
    if matches!(symbol, b'X' | b'x') {
        return Ok(if symbol == b'X' {
            format!("{bits:0minimum$X}")
        } else {
            format!("{bits:0minimum$x}")
        });
    }
    let negative = kind.signed && kind.sext(bits) < 0;
    let mag = if negative {
        kind.sext(bits).unsigned_abs()
    } else {
        bits
    };
    let mut text = if negative {
        "-".to_owned()
    } else {
        String::new()
    };
    match symbol.to_ascii_uppercase() {
        b'D' => text.push_str(&format!("{mag:0minimum$}")),
        b'G' | b'R' => {
            if precision != 255 {
                return Err(managed(
                    "System.NotSupportedException",
                    "The general format with a precision is not supported.",
                )
                .into());
            }
            text.push_str(&mag.to_string());
        }
        b'N' => {
            let digits = mag.to_string();
            for (i, b) in digits.bytes().enumerate() {
                if i != 0 && (digits.len() - i) % 3 == 0 {
                    text.push(',');
                }
                text.push(char::from(b));
            }
            let digits = if precision == 255 { 2 } else { minimum };
            if digits > 0 {
                text.push('.');
                text.extend(std::iter::repeat_n('0', digits));
            }
        }
        _ => return Err(bad_format()),
    }
    Ok(text)
}

fn parse(
    kind: Scalar,
    format: u16,
    len: usize,
    mut at: impl FnMut(usize) -> Result<u8>,
) -> VmResult<Option<(u64, usize)>> {
    let f = u8::try_from(format).map_err(|_| bad_format())?;
    if kind.boolean {
        if !matches!(f, 0 | b'G' | b'l') {
            return Err(bad_format());
        }
        for (word, value) in [(b"true".as_slice(), 1), (b"false".as_slice(), 0)] {
            if len >= word.len() {
                let mut matches = true;
                for (i, &b) in word.iter().enumerate() {
                    if at(i)?.to_ascii_lowercase() != b {
                        matches = false;
                        break;
                    }
                }
                if matches {
                    return Ok(Some((value, word.len())));
                }
            }
        }
        return Ok(None);
    }
    let f = f.to_ascii_uppercase();
    if !matches!(f, 0 | b'D' | b'G' | b'R' | b'N' | b'X') {
        return Err(bad_format());
    }
    if len == 0 {
        return Ok(None);
    }
    let hex = f == b'X';
    let grouped = f == b'N';
    let mut i = 0;
    let mut negative = false;
    let first = at(0)?;
    if !hex && (kind.signed || grouped) {
        if first == b'+' {
            i = 1;
        } else if first == b'-' && kind.signed {
            i = 1;
            negative = true;
        }
    }
    let limit = if hex || !kind.signed {
        kind.mask()
    } else {
        (kind.mask() >> 1) + u64::from(negative)
    };
    let radix = if hex { 16 } else { 10 };
    let mut total = 0u64;
    let mut any = false;
    while i < len {
        let b = at(i)?;
        let digit = match b {
            b'0'..=b'9' => b - b'0',
            b'A'..=b'F' | b'a'..=b'f' if hex => b.to_ascii_uppercase() - b'A' + 10,
            b',' if grouped && any => {
                i += 1;
                continue;
            }
            _ => break,
        };
        let d = u64::from(digit);
        if total > (limit - d) / radix {
            return Ok(None);
        }
        total = total * radix + d;
        any = true;
        i += 1;
    }
    if grouped && i < len && at(i)? == b'.' {
        i += 1;
        while i < len {
            match at(i)? {
                b'0' => {
                    any = true;
                    i += 1;
                }
                b'1'..=b'9' => return Ok(None),
                _ => break,
            }
        }
    }
    Ok(any.then_some((
        if negative {
            total.wrapping_neg()
        } else {
            total
        },
        i,
    )))
}

fn put(vm: &mut Runtime, target: &Value, value: Value) -> Result<()> {
    let Value::ByRef(address) = target else {
        return Err(invalid(
            "UTF-8 scalar out argument requires a managed reference",
        ));
    };
    vm.write_byref(address, value)
}

pub(super) fn handles(key: &MethodKey) -> bool {
    let [first, second, consumed, _] = key.parameter_types.as_slice() else {
        return false;
    };
    key.is_static
        && consumed == "System.Int32&"
        && match (key.type_name.as_str(), key.name.as_str()) {
            ("System.Buffers.Text.Utf8Formatter", "TryFormat") => Scalar::named(first).is_some(),
            ("System.Buffers.Text.Utf8Parser", "TryParse") => {
                second.strip_suffix('&').and_then(Scalar::named).is_some()
            }
            _ => false,
        }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    key: &MethodKey,
    a: &[Value],
) -> VmResult<Option<Value>> {
    let miss = || {
        Error::Unsupported(format!(
            "UTF-8 scalar member {}::{} {:?}",
            key.type_name, e.name, key.parameter_types
        ))
    };
    let p = &key.parameter_types;
    let ret = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
    if !key.is_static
        || e.signature.explicit_this
        || e.signature.sentinel.is_some()
        || e.signature.calling_convention != 0
        || e.signature.generic_arity != 0
        || !e.method_args.is_empty()
        || !e.owner.generic_args.is_empty()
        || a.len() != 4
        || p.len() != 4
        || p[2] != "System.Int32&"
        || vm.type_name(&ret)? != "System.Boolean"
    {
        return Err(miss().into());
    }
    let success = match (key.type_name.as_str(), e.name.as_str()) {
        ("System.Buffers.Text.Utf8Formatter", "TryFormat")
            if p[1] == "System.Span`1[System.Byte]" && p[3] == standard_format::NAME =>
        {
            let kind = Scalar::named(&p[0]).ok_or_else(miss)?;
            let bits = if kind.bits == 64 {
                a[0].as_i64()? as u64
            } else {
                a[0].as_i32()? as u64
            };
            let (s, n) = standard_format::parts(vm, &a[3])?.ok_or_else(miss)?;
            let text = render(kind, bits, s, n)?;
            let dst = vm.deref(&a[1])?;
            vm.span_validate(&dst)?;
            let fits = vm.span_parts(&dst)?.3 >= text.len() as i32;
            if fits {
                let values = text
                    .bytes()
                    .map(|b| Value::I32(i32::from(b)))
                    .collect::<Vec<_>>();
                vm.span_write_values(&dst, 0, &values)?;
            }
            put(
                vm,
                &a[2],
                Value::I32(if fits { text.len() as i32 } else { 0 }),
            )?;
            fits
        }
        ("System.Buffers.Text.Utf8Parser", "TryParse")
            if p[0] == "System.ReadOnlySpan`1[System.Byte]" && p[3] == "System.Char" =>
        {
            let kind = p[1]
                .strip_suffix('&')
                .and_then(Scalar::named)
                .ok_or_else(miss)?;
            let src = vm.deref(&a[0])?;
            vm.span_validate(&src)?;
            let n = vm.span_parts(&src)?.3 as usize;
            let parsed = parse(kind, a[3].as_i32()? as u16, n, |i| {
                vm.steps = vm
                    .steps
                    .checked_add(1)
                    .ok_or_else(|| Error::ResourceLimit("UTF-8 parse work".into()))?;
                if vm.config.max_steps.is_some_and(|l| vm.steps > l) {
                    return Err(Error::ResourceLimit("UTF-8 parse work".into()));
                }
                Ok(vm
                    .read_byref(&vm.span_element_address(&src, i as i32)?)?
                    .as_i32()? as u8)
            })?;
            let (bits, count) = parsed.unwrap_or_default();
            put(vm, &a[1], kind.value(bits))?;
            put(vm, &a[2], Value::I32(count as i32))?;
            parsed.is_some()
        }
        _ => return Err(miss().into()),
    };
    Ok(Some(Value::I32(i32::from(success))))
}
