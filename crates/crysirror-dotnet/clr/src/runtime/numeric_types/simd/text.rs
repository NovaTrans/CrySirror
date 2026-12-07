use super::*;

pub(super) fn arguments(
    vm: &mut Runtime,
    args: &[Value],
    parameters: &[String],
    offset: usize,
) -> Result<String> {
    if parameters.len() == 2 && !vm.time_invariant_provider(&args[offset + 1])? {
        return Err(Error::Unsupported(
            "vector formatting supports null or InvariantCulture providers".into(),
        ));
    }
    let format = if parameters.is_empty() || matches!(args[offset], Value::Null) {
        String::new()
    } else {
        String::from_utf16(&vm.string_value(&args[offset])?).map_err(|_| format_error())?
    };
    charge(vm, format.len() + 1)?;
    Ok(format)
}
fn grouping(text: &str) -> String {
    let (whole, fraction) = text
        .split_once('.')
        .map_or((text, None), |(a, b)| (a, Some(b)));
    let mut result = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i != 0 && (whole.len() - i) % 3 == 0 {
            result.push(',');
        }
        result.push(ch);
    }
    if let Some(fraction) = fraction {
        result.push('.');
        result.push_str(fraction);
    }
    result
}
fn exponent(digits: &str, e: i32, upper: bool, pad: usize) -> String {
    let mut s = digits[..1].to_owned();
    if digits.len() > 1 {
        s.push('.');
        s.push_str(&digits[1..]);
    }
    s.push(if upper { 'E' } else { 'e' });
    s.push(if e < 0 { '-' } else { '+' });
    s.push_str(&format!("{:0width$}", e.unsigned_abs(), width = pad));
    s
}
fn fixed_digits(digits: &str, e: i32) -> String {
    if e < 0 {
        return format!("0.{}{}", "0".repeat((-e - 1) as usize), digits);
    }
    let whole = e as usize + 1;
    if whole >= digits.len() {
        format!("{digits}{}", "0".repeat(whole - digits.len()))
    } else {
        format!("{}.{}", &digits[..whole], &digits[whole..])
    }
}
pub(super) fn float(number: f64, single: bool, format: &str) -> Result<String> {
    if number.is_nan() {
        return Ok("NaN".into());
    }
    if number.is_infinite() {
        return Ok(if number < 0.0 {
            "-Infinity"
        } else {
            "Infinity"
        }
        .into());
    }
    let (code, precision) = if format.is_empty() {
        (b'G', None)
    } else {
        let bytes = format.as_bytes();
        if crate::runtime::custom_format::is_custom(format) {
            use crate::runtime::custom_format::{self, Decimal};
            let decimal = Decimal::from_f64(number, if single { 7 } else { 15 });
            return Ok(custom_format::format(&decimal, format, (".", ",", "-", "%")));
        }
        let precision = if bytes.len() == 1 {
            None
        } else {
            Some(format[1..].parse::<usize>().map_err(|_| format_error())?)
        };
        if precision.is_some_and(|p| p > 999) {
            return Err(Error::Unsupported(
                "vector numeric precision above 999".into(),
            ));
        }
        (bytes[0], precision)
    };
    let upper = code.to_ascii_uppercase();
    let negative = number.is_sign_negative();
    let number = number.abs();
    let mut body = if matches!(upper, b'G' | b'R') {
        let precision = if upper == b'R' {
            None
        } else {
            precision.filter(|&p| p != 0)
        };
        let raw = if let Some(p) = precision {
            format!("{:.*e}", p - 1, number)
        } else if single {
            format!("{:e}", number as f32)
        } else {
            format!("{number:e}")
        };
        let (mantissa, e) = raw.split_once('e').unwrap();
        let e = e.parse::<i32>().unwrap();
        let digits = mantissa.replace('.', "");
        let digits = digits.trim_end_matches('0');
        let digits = if digits.is_empty() { "0" } else { digits };
        let threshold = precision.unwrap_or(if single { 9 } else { 17 }) as i32;
        if e < -4 || e >= threshold {
            exponent(digits, e, code.is_ascii_uppercase(), 2)
        } else {
            fixed_digits(digits, e)
        }
    } else if upper == b'E' {
        let raw = format!("{:.*e}", precision.unwrap_or(6), number);
        let (mantissa, e) = raw.split_once('e').unwrap();
        exponent(
            &mantissa.replace('.', ""),
            e.parse().unwrap(),
            code == b'E',
            3,
        )
    } else if matches!(upper, b'F' | b'N' | b'C' | b'P') {
        let precision = precision.unwrap_or(2);
        let text = if upper == b'P' {
            // Scale the decimal point after exact binary-to-decimal rounding.
            // A floating multiply by 100 would round twice or overflow.
            let source = format!("{:.*}", precision + 2, number);
            let (whole, fraction) = source.split_once('.').unwrap();
            let integer = format!("{whole}{}", &fraction[..2]);
            let integer = integer.trim_start_matches('0');
            let integer = if integer.is_empty() { "0" } else { integer };
            if precision == 0 {
                integer.to_owned()
            } else {
                format!("{integer}.{}", &fraction[2..])
            }
        } else {
            format!("{number:.precision$}")
        };
        if upper == b'F' {
            text
        } else {
            grouping(&text)
        }
    } else {
        return Err(format_error());
    };
    if upper == b'C' {
        body = format!("¤{body}");
        if negative {
            body = format!("({body})");
        }
    } else {
        if upper == b'P' {
            body.push_str(" %");
        }
        if negative {
            body.insert(0, '-');
        }
    }
    Ok(body)
}
pub(super) fn record(vm: &mut Runtime, record: &Record, format: &str) -> Result<String> {
    let (kind, values) = match &record.data {
        Data::Fixed(kind, data) => {
            let mut values = Vec::new();
            for n in &data[..kind.count()] {
                let text = float(f64::from(*n), true, format)?;
                charge(vm, text.len())?;
                values.push(text);
            }
            (Some(*kind), values)
        }
        Data::Packed(width, data) => {
            let lane = packed::lane_type(vm, &record.ty.generic_args[0])?;
            let mut values = Vec::new();
            for i in 0..width / lane.bytes {
                let value = packed::scalar_value(lane, packed::get(data, i, lane));
                let text = match value {
                    Value::F32(n) => float(f64::from(n), true, format)?,
                    Value::F64(n) => float(n, false, format)?,
                    _ => {
                        let name = vm.base_type_name(&record.ty.generic_args[0])?;
                        let source = super::super::operations::source(vm, &value, &name)?;
                        let mut number = match source {
                            Source::Signed(n) => Number {
                                kind: Kind::Signed,
                                bits: n as u128,
                            },
                            Source::Unsigned(n) => Number {
                                kind: Kind::Unsigned,
                                bits: n,
                            },
                            _ => unreachable!(),
                        };
                        if lane.signed
                            && number.signed() < 0
                            && matches!(format.as_bytes().first(), Some(b'X' | b'x' | b'B' | b'b'))
                        {
                            number.kind = Kind::Unsigned;
                            number.bits &= (1u128 << (lane.bytes * 8)) - 1;
                        }
                        super::super::text::format(number, format)?
                    }
                };
                charge(vm, text.len())?;
                values.push(text);
            }
            (None, values)
        }
    };
    Ok(match kind {
        None | Some(Fixed::V2 | Fixed::V3 | Fixed::V4) => format!("<{}>", values.join(", ")),
        Some(Fixed::Q) => format!(
            "{{X:{} Y:{} Z:{} W:{}}}",
            values[0], values[1], values[2], values[3]
        ),
        Some(Fixed::Plane) => format!(
            "{{Normal:<{}, {}, {}> D:{}}}",
            values[0], values[1], values[2], values[3]
        ),
        Some(kind @ (Fixed::M32 | Fixed::M44)) => {
            let columns = if kind == Fixed::M32 { 2 } else { 4 };
            let mut rows = Vec::new();
            for (index, row) in values.chunks(columns).enumerate() {
                rows.push(format!(
                    "{{{}}}",
                    row.iter()
                        .enumerate()
                        .map(|(column, value)| format!("M{}{}:{value}", index + 1, column + 1))
                        .collect::<Vec<_>>()
                        .join(" ")
                ));
            }
            format!("{{ {} }}", rows.join(" "))
        }
    })
}
