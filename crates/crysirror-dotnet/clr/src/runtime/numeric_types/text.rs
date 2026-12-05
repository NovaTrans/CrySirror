use super::*;

fn specifier(format: &str) -> Result<(u8, Option<usize>)> {
    if format.is_empty() {
        return Ok((b'G', None));
    }
    let bytes = format.as_bytes();
    if !bytes[0].is_ascii_alphabetic() || !bytes[1..].iter().all(u8::is_ascii_digit) {
        return Err(Error::Unsupported("numeric custom formatting".into()));
    }
    let precision = if bytes.len() == 1 {
        None
    } else {
        Some(format[1..].parse::<usize>().map_err(|_| format_error())?)
    };
    if precision.is_some_and(|n| n > 999) {
        return Err(Error::Unsupported(
            "numeric format precision above 999".into(),
        ));
    }
    Ok((bytes[0], precision))
}
fn grouping(text: &str) -> String {
    let mut result = String::new();
    let whole = text.split('.').next().unwrap_or("");
    for (index, ch) in whole.chars().enumerate() {
        if index != 0 && (whole.len() - index) % 3 == 0 {
            result.push(',');
        }
        result.push(ch);
    }
    if let Some((_, fraction)) = text.split_once('.') {
        result.push('.');
        result.push_str(fraction);
    }
    result
}
fn add_sign(mut text: String, negative: bool) -> String {
    if negative {
        text.insert(0, '-');
    }
    text
}
fn scientific_parts(digits: &str, precision: usize) -> (String, i32) {
    let mut exponent = if digits == "0" {
        0
    } else {
        digits.len() as i32 - 1
    };
    let keep = precision.max(1);
    let mut output = digits.as_bytes()[..digits.len().min(keep)].to_vec();
    if digits.as_bytes().get(keep).is_some_and(|&n| n >= b'5') {
        let mut index = output.len();
        while index > 0 && output[index - 1] == b'9' {
            output[index - 1] = b'0';
            index -= 1;
        }
        if index == 0 {
            output[0] = b'1';
            exponent += 1;
        } else {
            output[index - 1] += 1;
        }
    }
    output.resize(keep, b'0');
    (String::from_utf8(output).unwrap(), exponent)
}
fn scientific(
    digits: &str,
    exponent: i32,
    upper: bool,
    min_exponent_digits: usize,
    trim: bool,
) -> String {
    let digits = if trim {
        digits.trim_end_matches('0')
    } else {
        digits
    };
    let digits = if digits.is_empty() { "0" } else { digits };
    let mut result = digits[..1].to_owned();
    if digits.len() > 1 {
        result.push('.');
        result.push_str(&digits[1..]);
    }
    result.push(if upper { 'E' } else { 'e' });
    result.push(if exponent < 0 { '-' } else { '+' });
    result.push_str(&format!(
        "{:0width$}",
        exponent.unsigned_abs(),
        width = min_exponent_digits
    ));
    result
}
fn fixed_digits(digits: &str, exponent: i32) -> String {
    if exponent < 0 {
        return format!("0.{}{}", "0".repeat((-exponent - 1) as usize), digits);
    }
    let before = exponent as usize + 1;
    if before >= digits.len() {
        format!("{digits}{}", "0".repeat(before - digits.len()))
    } else {
        format!("{}.{}", &digits[..before], &digits[before..])
    }
}
fn half_general(number: Number, precision: Option<usize>, upper: bool) -> String {
    let negative = number.bits & 0x8000 != 0;
    let value = f64::from(number.float()).abs();
    if value == 0.0 {
        return if negative { "-0".into() } else { "0".into() };
    }
    let actual = precision.filter(|&p| p != 0);
    let (text, threshold) = if let Some(p) = actual {
        (format!("{:.*e}", p - 1, value), p)
    } else {
        let mut selected = String::new();
        for p in 1..=5 {
            let candidate = format!("{:.*e}", p - 1, value);
            if half::from_double(candidate.parse::<f64>().unwrap()) == (number.bits as u16 & 0x7fff)
            {
                selected = candidate;
                break;
            }
            // The closest decimal at this precision can tie. Try the other
            // endpoint before increasing precision; 0x2400 is one such case.
            let exponent = candidate.split_once('e').unwrap().1.parse::<i32>().unwrap();
            let scale = 10f64.powi(p as i32 - 1 - exponent);
            let scaled = value * scale;
            if scaled.fract() == 0.5 {
                let other = format!("{:.*e}", p - 1, scaled.ceil() / scale);
                if half::from_double(other.parse::<f64>().unwrap()) == (number.bits as u16 & 0x7fff)
                {
                    selected = other;
                    break;
                }
            }
        }
        (selected, 5)
    };
    let (mantissa, exponent) = text.split_once('e').unwrap();
    let exponent = exponent.parse::<i32>().unwrap();
    let digits = mantissa.replace('.', "");
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let result = if exponent < -4 || exponent >= threshold as i32 {
        scientific(digits, exponent, upper, 2, false)
    } else {
        fixed_digits(digits, exponent)
    };
    add_sign(result, negative)
}
pub(super) fn format(number: Number, format: &str) -> Result<String> {
    if number.kind == Kind::Half {
        let f = number.float();
        if f.is_nan() {
            return Ok("NaN".into());
        }
        if f.is_infinite() {
            return Ok(if f.is_sign_negative() {
                "-Infinity".into()
            } else {
                "Infinity".into()
            });
        }
    }
    if crate::runtime::custom_format::is_custom(format) {
        use crate::runtime::custom_format::{Decimal, format as custom};
        let d = match number.kind {
            Kind::Signed => Decimal::from_integer(number.signed() < 0, number.signed().unsigned_abs()),
            Kind::Half => Decimal::from_f64(f64::from(number.float()), 5),
            _ => Decimal::from_integer(false, number.bits),
        };
        return Ok(custom(&d, format, (".", ",", "-", "%")));
    }
    let (code, precision) = specifier(format)?;
    let upper = code.to_ascii_uppercase();
    let negative = if number.kind == Kind::Half {
        number.bits & 0x8000 != 0
    } else {
        number.kind == Kind::Signed && number.signed() < 0
    };
    if number.kind == Kind::Half {
        if matches!(upper, b'G' | b'R') {
            return Ok(half_general(
                number,
                if upper == b'R' { None } else { precision },
                code.is_ascii_uppercase(),
            ));
        }
        if !matches!(upper, b'F' | b'N' | b'E' | b'C' | b'P') {
            return Err(format_error());
        }
        let value = f64::from(number.float()).abs();
        let p = precision.unwrap_or(if upper == b'E' { 6 } else { 2 });
        let mut body = if upper == b'E' {
            let raw = format!("{:.*e}", p, value);
            let (m, e) = raw.split_once('e').unwrap();
            scientific(
                &m.replace('.', ""),
                e.parse().unwrap(),
                code == b'E',
                3,
                false,
            )
        } else {
            format!(
                "{:.*}",
                p,
                if upper == b'P' { value * 100.0 } else { value }
            )
        };
        if matches!(upper, b'N' | b'C' | b'P') {
            body = grouping(&body);
        }
        return Ok(match upper {
            b'C' => {
                if negative {
                    format!("(¤{body})")
                } else {
                    format!("¤{body}")
                }
            }
            b'P' => format!("{} %", add_sign(body, negative)),
            _ => add_sign(body, negative),
        });
    }
    let magnitude = if negative {
        number.signed().unsigned_abs()
    } else {
        number.bits
    };
    let digits = magnitude.to_string();
    if matches!(upper, b'X' | b'B') {
        let mut result = if upper == b'B' {
            format!("{:b}", number.bits)
        } else if code == b'X' {
            format!("{:X}", number.bits)
        } else {
            format!("{:x}", number.bits)
        };
        if let Some(p) = precision {
            if p > result.len() {
                result = format!("{}{result}", "0".repeat(p - result.len()));
            }
        }
        return Ok(result);
    }
    if upper == b'D' {
        return Ok(add_sign(
            format!(
                "{}{}",
                "0".repeat(precision.unwrap_or(0).saturating_sub(digits.len())),
                digits
            ),
            negative,
        ));
    }
    if upper == b'G' {
        let p = precision.unwrap_or(0);
        if p == 0 || p >= digits.len() {
            return Ok(add_sign(digits, negative));
        }
        let (rounded, exponent) = scientific_parts(&digits, p);
        return Ok(add_sign(
            scientific(&rounded, exponent, code == b'G', 2, true),
            negative,
        ));
    }
    if upper == b'E' {
        let (rounded, exponent) = scientific_parts(&digits, precision.unwrap_or(6) + 1);
        return Ok(add_sign(
            scientific(&rounded, exponent, code == b'E', 3, false),
            negative,
        ));
    }
    if matches!(upper, b'F' | b'N' | b'C' | b'P') {
        let p = precision.unwrap_or(2);
        let mut body = digits;
        if upper == b'P' {
            body.push_str("00");
            if magnitude == 0 {
                body = "0".into();
            }
        }
        if p != 0 {
            body.push('.');
            body.push_str(&"0".repeat(p));
        }
        if matches!(upper, b'N' | b'C' | b'P') {
            body = grouping(&body);
        }
        return Ok(match upper {
            b'C' => {
                if negative {
                    format!("(¤{body})")
                } else {
                    format!("¤{body}")
                }
            }
            b'P' => format!("{} %", add_sign(body, negative)),
            _ => add_sign(body, negative),
        });
    }
    Err(format_error())
}
fn whitespace(c: char) -> bool {
    c == ' ' || ('\t'..='\r').contains(&c)
}
fn style_valid(kind: Kind, style: i32) -> bool {
    if style < 0 || style & !0x7ff != 0 {
        return false;
    }
    if kind == Kind::Half {
        return style & 0x600 == 0;
    }
    if style & 0x200 != 0 {
        return style & !0x203 == 0;
    }
    if style & 0x400 != 0 {
        return style & !0x403 == 0;
    }
    true
}
struct Parsed {
    negative: bool,
    digits: String,
    scale: i64,
}
fn decimal_grammar(input: &str, style: i32) -> Result<Parsed> {
    let mut units = Vec::new();
    units
        .try_reserve(input.chars().count())
        .map_err(|_| managed("System.OutOfMemoryException", "numeric parse characters"))?;
    units.extend(input.chars());
    let allow = |flag| style & flag != 0;
    let mut at = 0;
    let (mut negative, mut sign, mut paren, mut currency) = (false, false, false, false);
    loop {
        let Some(&ch) = units.get(at) else {
            break;
        };
        if whitespace(ch) && allow(1) && (!sign || currency) {
        } else if !sign && allow(4) && matches!(ch, '+' | '-') {
            negative = ch == '-';
            sign = true;
        } else if !sign && allow(16) && ch == '(' {
            negative = true;
            sign = true;
            paren = true;
        } else if !currency && allow(256) && ch == '¤' {
            currency = true;
        } else {
            break;
        }
        at += 1;
    }
    let mut digits = String::new();
    digits
        .try_reserve(input.len())
        .map_err(|_| managed("System.OutOfMemoryException", "numeric parse buffer"))?;
    let mut decimal = false;
    let mut fraction = 0i64;
    let mut any = false;
    while let Some(&ch) = units.get(at) {
        if ch.is_ascii_digit() {
            digits.push(ch);
            any = true;
            if decimal {
                fraction += 1;
            }
        } else if ch == '.' && allow(32) && !decimal {
            decimal = true;
        } else if ch == ',' && allow(64) && !decimal && any {
        } else {
            break;
        }
        at += 1;
    }
    if !any {
        return Err(format_error());
    }
    let mut exponent = 0i64;
    if units.get(at).is_some_and(|&c| matches!(c, 'e' | 'E')) && allow(128) {
        at += 1;
        let mut negative_exp = false;
        if units.get(at).is_some_and(|&c| matches!(c, '+' | '-')) {
            negative_exp = units[at] == '-';
            at += 1;
        }
        let begin = at;
        while let Some(&ch) = units.get(at) {
            if !ch.is_ascii_digit() {
                break;
            }
            exponent = exponent
                .saturating_mul(10)
                .saturating_add(ch as i64 - '0' as i64)
                .min(1_000_000_000);
            at += 1;
        }
        if at == begin {
            return Err(format_error());
        }
        if negative_exp {
            exponent = -exponent;
        }
    }
    loop {
        let Some(&ch) = units.get(at) else {
            break;
        };
        if whitespace(ch) && allow(2) {
        } else if !sign && allow(8) && matches!(ch, '+' | '-') {
            sign = true;
            negative = ch == '-';
        } else if paren && ch == ')' {
            paren = false;
        } else if !currency && allow(256) && ch == '¤' {
            currency = true;
        } else {
            break;
        }
        at += 1;
    }
    if paren || units[at..].iter().any(|&c| c != '\0') {
        return Err(format_error());
    }
    Ok(Parsed {
        negative,
        digits,
        scale: exponent - fraction,
    })
}
pub(super) fn parse(kind: Kind, input: &str, style: i32) -> Result<Number> {
    if !style_valid(kind, style) {
        return Err(managed("System.ArgumentException", "style"));
    }
    if kind != Kind::Half && style & 0x600 != 0 {
        let mut text = input.trim_end_matches('\0');
        if style & 1 != 0 {
            text = text.trim_start_matches(whitespace);
        }
        if style & 2 != 0 {
            text = text.trim_end_matches(whitespace);
        }
        if text.is_empty() {
            return Err(format_error());
        }
        let radix = if style & 0x200 != 0 { 16 } else { 2 };
        let mut bits = 0u128;
        let mut overflowed = false;
        for c in text.chars() {
            let digit = c
                .to_digit(radix)
                .filter(|_| c.is_ascii())
                .ok_or_else(format_error)?;
            if let Some(next) = bits
                .checked_mul(u128::from(radix))
                .and_then(|v| v.checked_add(u128::from(digit)))
            {
                bits = next;
            } else {
                overflowed = true;
            }
        }
        if overflowed {
            return Err(overflow());
        }
        return Ok(Number { kind, bits });
    }
    if kind == Kind::Half {
        let text = input.trim_matches(whitespace);
        let bits = if text.eq_ignore_ascii_case("NaN")
            || text.eq_ignore_ascii_case("+NaN")
            || text.eq_ignore_ascii_case("-NaN")
        {
            Some(0xfe00)
        } else if text.eq_ignore_ascii_case("Infinity") || text.eq_ignore_ascii_case("+Infinity") {
            Some(0x7c00)
        } else if text.eq_ignore_ascii_case("-Infinity") {
            Some(0xfc00)
        } else {
            None
        };
        if let Some(bits) = bits {
            return Ok(Number { kind, bits });
        }
    }
    let Parsed {
        negative,
        mut digits,
        mut scale,
    } = decimal_grammar(input, style)?;
    if kind == Kind::Half {
        return Ok(Number {
            kind,
            bits: u128::from(half::from_decimal(&digits, scale, negative)),
        });
    }
    digits = digits.trim_start_matches('0').to_owned();
    if digits.is_empty() {
        return Ok(Number::zero(kind));
    }
    if scale < 0 {
        let cut = usize::try_from(-scale).map_err(|_| overflow())?;
        if cut >= digits.len()
            || !digits.as_bytes()[digits.len() - cut..]
                .iter()
                .all(|&c| c == b'0')
        {
            return Err(overflow());
        }
        digits.truncate(digits.len() - cut);
        scale = 0;
    }
    if scale > 39 || digits.len().saturating_add(scale as usize) > 39 {
        return Err(overflow());
    }
    let mut magnitude = 0u128;
    for b in digits.bytes() {
        magnitude = magnitude
            .checked_mul(10)
            .and_then(|n| n.checked_add(u128::from(b - b'0')))
            .ok_or_else(overflow)?;
    }
    for _ in 0..scale {
        magnitude = magnitude.checked_mul(10).ok_or_else(overflow)?;
    }
    if kind == Kind::Unsigned {
        if negative {
            return Err(overflow());
        }
        return Ok(Number {
            kind,
            bits: magnitude,
        });
    }
    if magnitude
        > if negative {
            1u128 << 127
        } else {
            i128::MAX as u128
        }
    {
        return Err(overflow());
    }
    Ok(Number {
        kind,
        bits: if negative {
            magnitude.wrapping_neg()
        } else {
            magnitude
        },
    })
}

#[derive(Clone)]
pub(super) struct View {
    pub span: Value,
    pub length: usize,
    pub element: u32,
}
pub(super) fn view(vm: &Runtime, input: &Value, element: u32, writable: bool) -> Result<View> {
    let (ty, owner, start, length) = vm.span_parts(input)?;
    if !ty.is_builtin()
        || ty.generic_args != [TypeHandle::builtin(element)]
        || vm.base_type_name(&ty)?
            != if writable {
                "System.Span`1"
            } else {
                "System.ReadOnlySpan`1"
            }
    {
        return Err(invalid("numeric span shape"));
    }
    vm.span_validate(input)?;
    Ok(View {
        span: vm.span_view(&ty, owner, start, length),
        length: length as usize,
        element,
    })
}
pub(super) fn values(vm: &Runtime, input: &View) -> Result<Vec<Value>> {
    let (ty, owner, start, length) = vm.span_parts(&input.span)?;
    if input.length > length as usize {
        return Err(invalid("numeric span read exceeds length"));
    }
    let span = vm.span_view(&ty, owner, start, input.length as i32);
    Ok(vm.span_elements(&span)?.1)
}
pub(super) fn units(vm: &Runtime, input: &View) -> Result<Vec<u16>> {
    let mut units = Vec::new();
    units
        .try_reserve_exact(input.length)
        .map_err(|_| managed("System.OutOfMemoryException", "numeric span read"))?;
    for value in values(vm, input)? {
        units.push(if input.element == 3 {
            value.as_i32()? as u16
        } else {
            u16::from(value.as_i32()? as u8)
        });
    }
    Ok(units)
}
pub(super) fn bytes(vm: &Runtime, input: &View) -> Result<Vec<u8>> {
    Ok(units(vm, input)?
        .into_iter()
        .map(|unit| unit as u8)
        .collect())
}
pub(super) fn write(vm: &mut Runtime, destination: &View, units: &[u16]) -> Result<()> {
    if units.len() > destination.length {
        return Err(invalid("numeric span write exceeds length"));
    }
    let values = units
        .iter()
        .map(|unit| Value::I32(i32::from(*unit)))
        .collect::<Vec<_>>();
    vm.span_write_values(&destination.span, 0, &values)
}
fn read_text(vm: &mut Runtime, input: &Value, name: &str) -> Result<Option<String>> {
    if name == "System.String" {
        if matches!(input, Value::Null) {
            return Ok(None);
        }
        let text = vm.string_value(input)?;
        charge(vm, text.len())?;
        return String::from_utf16(&text)
            .map(Some)
            .map_err(|_| format_error());
    }
    let element = if name == "System.ReadOnlySpan`1[System.Char]" {
        3
    } else if name == "System.ReadOnlySpan`1[System.Byte]" {
        5
    } else {
        return Err(invalid("numeric parse input signature"));
    };
    let input = view(vm, input, element, false)?;
    charge(vm, input.length)?;
    let text = units(vm, &input)?;
    if element == 3 {
        String::from_utf16(&text)
            .map(Some)
            .map_err(|_| format_error())
    } else {
        String::from_utf8(text.into_iter().map(|unit| unit as u8).collect())
            .map(Some)
            .map_err(|_| format_error())
    }
}
fn provider(vm: &Runtime, value: &Value) -> Result<()> {
    if vm.time_invariant_provider(value)? {
        Ok(())
    } else {
        Err(Error::Unsupported(
            "numeric types support null or InvariantCulture providers".into(),
        ))
    }
}
pub(super) fn format_arg(vm: &mut Runtime, input: &Value, span: bool) -> Result<String> {
    if !span && matches!(input, Value::Null) {
        return Ok(String::new());
    }
    read_text(
        vm,
        input,
        if span {
            "System.ReadOnlySpan`1[System.Char]"
        } else {
            "System.String"
        },
    )?
    .ok_or_else(format_error)
}
/// Integer D/default-G and radix paths resolve a provider only when they need
/// a sign. Explicit-precision G and all other standard formats resolve it once.
pub(super) fn format_provider(vm: &mut Runtime, number: Number, pattern: &str, provider: &Value, utf8: bool, target: crate::runtime::globalization::NumberFormatTarget) -> VmResult<Option<Vec<u16>>> {
    if crate::runtime::custom_format::is_custom(pattern) {
        let invariant = format(number, pattern)?;
        return vm.number_format_output(None, &invariant, pattern, utf8, target,
            |vm, count| charge(vm, count).map_err(Into::into));
    }
    if number.kind != Kind::Half {
        let (code, precision) = specifier(pattern)?;
        let code = code.to_ascii_uppercase();
        let negative = number.kind == Kind::Signed && number.signed() < 0;
        if matches!(code, b'X' | b'B') || !negative && (code == b'D' || code == b'G' && precision.unwrap_or(0) == 0) {
            let invariant = format(number, pattern)?;
            return vm.number_format_output(None, &invariant, pattern, utf8, target,
                |vm, count| charge(vm, count).map_err(Into::into));
        }
    }
    let profile = vm.number_format_profile(provider)?;
    let standard = profile.standard_format(pattern);
    let invariant = format(number, &standard)?;
    vm.number_format_output(Some(&profile), &invariant, pattern, utf8, target,
        |vm, count| charge(vm, count).map_err(Into::into))
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    kind: Kind,
    p: &[String],
    result: &str,
) -> Option<VmResult<Option<Value>>> {
    if !matches!(
        e.name.as_str(),
        "ToString" | "TryFormat" | "Parse" | "TryParse"
    ) {
        return None;
    }
    Some((|| {
        if e.signature.has_this && e.name == "ToString" && result == "System.String" {
            let number = operand(vm, &args[0], kind)?;
            let mut format_string = String::new();
            let mut selected_provider = &Value::Null;
            for (i, ty) in p.iter().enumerate() {
                match ty.as_str() {
                    "System.String" => format_string = format_arg(vm, &args[i + 1], false)?,
                    "System.IFormatProvider" => selected_provider = &args[i + 1],
                    _ => return Err(unsupported(e)),
                }
            }
            let text = format_provider(vm, number, &format_string, selected_provider, false,
                crate::runtime::globalization::NumberFormatTarget::String)?
                .ok_or_else(|| invalid("numeric String result was truncated"))?;
            return Ok(Some(Value::Object(vm.string_utf16(text)?)));
        }
        if e.signature.has_this
            && e.name == "TryFormat"
            && result == "System.Boolean"
            && p.len() == 4
        {
            let element = if p[0] == "System.Span`1[System.Char]" {
                3
            } else if p[0] == "System.Span`1[System.Byte]" {
                5
            } else {
                return Err(unsupported(e));
            };
            let destination = view(vm, &args[1], element, true)?;
            let out = output_ref(vm, &args[2], None)?;
            let number = operand(vm, &args[0], kind)?;
            let format_string = format_arg(vm, &args[3], true)?;
            let text = format_provider(vm, number, &format_string, &args[4], element == 5,
                crate::runtime::globalization::NumberFormatTarget::Span(destination.length))?;
            let success = text.is_some();
            let written = if let Some(data) = text {
                write(vm, &destination, &data)?;
                i32::try_from(data.len()).map_err(|_| overflow())?
            } else { 0 };
            vm.write_byref(&out, Value::I32(written))?;
            return Ok(Some(Value::I32(i32::from(success))));
        }
        if e.signature.has_this || p.is_empty() {
            return Err(unsupported(e));
        }
        let trying = e.name == "TryParse";
        if result
            != if trying {
                "System.Boolean"
            } else {
                kind.name()
            }
        {
            return Err(unsupported(e));
        }
        let out = if trying {
            Some(output_ref(vm, args.last().unwrap(), Some(kind))?)
        } else {
            None
        };
        if !trying && p[0] == "System.String" && matches!(args[0], Value::Null) {
            return Err(managed("System.ArgumentNullException", "s").into());
        }
        let mut style = if kind == Kind::Half { 167 } else { 7 };
        let end = p.len() - usize::from(trying);
        for (i, ty) in p.iter().enumerate().take(end).skip(1) {
            if ty == "System.Globalization.NumberStyles" {
                style = args[i].as_i32()?;
            }
        }
        if !style_valid(kind, style) {
            return Err(managed("System.ArgumentException", "style").into());
        }
        for (i, ty) in p.iter().enumerate().take(end).skip(1) {
            if ty == "System.IFormatProvider" {
                provider(vm, &args[i])?;
            }
        }
        let parsed = match read_text(vm, &args[0], &p[0]) {
            Ok(Some(text)) => parse(kind, &text, style),
            Ok(None) => Err(managed("System.ArgumentNullException", "s")),
            Err(error) => Err(error),
        };
        if let Some(out) = out {
            let (success, number) = match parsed {
                Ok(number) => (true, number),
                Err(Error::Managed { ref type_name, .. })
                    if matches!(
                        type_name.as_str(),
                        "System.FormatException"
                            | "System.OverflowException"
                            | "System.ArgumentNullException"
                    ) =>
                {
                    (false, Number::zero(kind))
                }
                Err(error) => return Err(error.into()),
            };
            let number = value(vm, number);
            vm.write_byref(&out, number)?;
            Ok(Some(Value::I32(i32::from(success))))
        } else {
            Ok(Some(value(vm, parsed?)))
        }
    })())
}

/// Double decimal parsing shares the invariant grammar, without narrowing through Half.
pub(super) fn parse_double(input: &str, style: i32) -> Result<f64> {
    if !style_valid(Kind::Half, style) {
        return Err(managed("System.ArgumentException", "style"));
    }
    let special = input.trim_matches(whitespace);
    if special.eq_ignore_ascii_case("NaN")
        || special.eq_ignore_ascii_case("+NaN")
        || special.eq_ignore_ascii_case("-NaN")
    {
        return Ok(f64::from_bits(0xfff8_0000_0000_0000));
    }
    if special.eq_ignore_ascii_case("Infinity") || special.eq_ignore_ascii_case("+Infinity") {
        return Ok(f64::INFINITY);
    }
    if special.eq_ignore_ascii_case("-Infinity") {
        return Ok(f64::NEG_INFINITY);
    }
    let Parsed {
        negative,
        digits,
        scale,
    } = decimal_grammar(input, style)?;
    format!("{}{digits}e{scale}", if negative { "-" } else { "" })
        .parse::<f64>()
        .map_err(|_| format_error())
}
