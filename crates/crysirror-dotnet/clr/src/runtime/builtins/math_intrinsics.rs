//! A module-level intrinsic family keeps its constants separate from the
//! Runtime impl home code-generation unit. This avoids the PPC32 ELF small-GOT
//! overflow in unoptimized builds; the checked linker enforces the object limit.
use super::*;

pub(super) fn call(
    _vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    key: &MethodKey,
) -> VmResult<Option<Value>> {
    if e.signature.has_this {
        return Err(unsupported(e));
    }
    if e.name == "Abs" && args.len() == 1 {
        let value = match args[0] {
            Value::I32(v) => {
                let absolute = match key.parameter_types.first().map(String::as_str) {
                    Some("System.SByte") => (v as i8).checked_abs().map(i32::from),
                    Some("System.Int16") => (v as i16).checked_abs().map(i32::from),
                    Some("System.Int32") => v.checked_abs(),
                    _ => return Err(unsupported(e)),
                }
                .ok_or_else(|| managed("System.OverflowException", "absolute value overflows"))?;
                Value::I32(absolute)
            }
            Value::I64(v) => {
                Value::I64(v.checked_abs().ok_or_else(|| {
                    managed("System.OverflowException", "absolute value overflows")
                })?)
            }
            Value::F32(v) => Value::F32(v.abs()),
            Value::F64(v) => Value::F64(v.abs()),
            _ => return Err(unsupported(e)),
        };
        return Ok(Some(value));
    }
    if matches!(e.name.as_str(), "Min" | "Max") && args.len() == 2 {
        let minimum = e.name == "Min";
        let choose_a = match (&args[0], &args[1]) {
            (Value::I32(a), Value::I32(b)) => {
                if key.parameter_types[0] == "System.UInt32" {
                    if minimum {
                        (*a as u32) < (*b as u32)
                    } else {
                        (*a as u32) > (*b as u32)
                    }
                } else if minimum {
                    a < b
                } else {
                    a > b
                }
            }
            (Value::I64(a), Value::I64(b)) => {
                if key.parameter_types[0] == "System.UInt64" {
                    if minimum {
                        (*a as u64) < (*b as u64)
                    } else {
                        (*a as u64) > (*b as u64)
                    }
                } else if minimum {
                    a < b
                } else {
                    a > b
                }
            }
            (Value::F32(_), Value::F32(_)) | (Value::F64(_), Value::F64(_)) => {
                let a = number(&args[0])?;
                let b = number(&args[1])?;
                if a.is_nan() {
                    true
                } else if b.is_nan() {
                    false
                } else if a == b {
                    if minimum {
                        a.is_sign_negative()
                    } else {
                        !a.is_sign_negative()
                    }
                } else if minimum {
                    a < b
                } else {
                    a > b
                }
            }
            _ => return Err(unsupported(e)),
        };
        return Ok(Some(args[if choose_a { 0 } else { 1 }].clone()));
    }
    if e.name == "Sign" && args.len() == 1 {
        let x = number(&args[0])?;
        if x.is_nan() {
            return Err(managed("System.ArithmeticException", "NaN has no sign").into());
        }
        return Ok(Some(Value::I32(if x > 0.0 {
            1
        } else if x < 0.0 {
            -1
        } else {
            0
        })));
    }
    if args.is_empty() || !matches!(args[0], Value::F32(_) | Value::F64(_)) {
        return Err(unsupported(e));
    }
    let x = number(&args[0])?;
    let result = match (e.name.as_str(), args.len()) {
        ("Sqrt", 1) => x.sqrt(),
        ("Sin", 1) => x.sin(),
        ("Cos", 1) => x.cos(),
        ("Tan", 1) => x.tan(),
        ("Asin", 1) => x.asin(),
        ("Acos", 1) => x.acos(),
        ("Atan", 1) => x.atan(),
        ("Sinh", 1) => x.sinh(),
        ("Cosh", 1) => x.cosh(),
        ("Tanh", 1) => x.tanh(),
        ("Exp", 1) => x.exp(),
        ("Log", 1) => x.ln(),
        ("Log10", 1) => x.log10(),
        ("Floor", 1) => x.floor(),
        ("Ceiling", 1) => x.ceil(),
        ("Truncate", 1) => x.trunc(),
        ("Pow", 2) => x.powf(number(&args[1])?),
        ("Atan2", 2) => x.atan2(number(&args[1])?),
        ("Log", 2) => x.log(number(&args[1])?),
        ("Round", 1) => x.round_ties_even(),
        ("Round", 2 | 3) => {
            let mut digits = 0;
            let mut mode = 0;
            for (param, arg) in key.parameter_types.iter().zip(args).skip(1) {
                match param.as_str() {
                    "System.Int32" => digits = arg.as_i32()?,
                    "System.MidpointRounding" => mode = arg.as_i32()?,
                    _ => return Err(unsupported(e)),
                }
            }
            let single = key.type_name == "System.MathF";
            if !(0..=if single { 6 } else { 15 }).contains(&digits) {
                return Err(managed("System.ArgumentOutOfRangeException", "digits").into());
            }
            let apply = |v:f64| -> VmResult<f64> {
                match mode {
                    0 => Ok(v.round_ties_even()), 1 => Ok(v.round()),
                    _ => Err(managed("System.ArgumentException", "unsupported MidpointRounding mode").into()),
                }
            };
            // Multiplication above 1e16 (1e8 for Single) can change already
            // integral values or overflow. The CLR preserves these inputs.
            if x.abs() >= if single {1.0e8} else {1.0e16} || !x.is_finite() {
                apply(0.0)?;
                x
            } else if single {
                let scale = 10f32.powi(digits);
                f64::from(apply(f64::from(x as f32 * scale))? as f32 / scale)
            } else {
                let scale = 10f64.powi(digits);
                apply(x * scale)? / scale
            }
        }
        _ => return Err(unsupported(e)),
    };
    Ok(Some(if key.type_name == "System.MathF" {
        Value::F32(result as f32)
    } else {
        Value::F64(result)
    }))
}
