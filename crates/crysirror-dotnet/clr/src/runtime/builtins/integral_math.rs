// SPDX-License-Identifier: MPL-2.0
use super::*;

fn integer(ty: &TypeSig) -> bool {
    matches!(
        ty,
        TypeSig::I1
            | TypeSig::U1
            | TypeSig::I2
            | TypeSig::U2
            | TypeSig::I4
            | TypeSig::U4
            | TypeSig::I8
            | TypeSig::U8
            | TypeSig::I
            | TypeSig::U
    )
}

pub(super) fn signature(name: &str, sig: &MethodSig) -> bool {
    use TypeSig::*;
    match (name, sig.params.as_slice(), &sig.return_type) {
        ("BigMul", [I4, I4], I8) => true,
        ("BigMul", [a, b, ByRef(c)], r) => matches!(a, I8 | U8) && a == b && a == &**c && a == r,
        ("DivRem", [a, b, ByRef(c)], r) => matches!(a, I4 | I8) && a == b && a == &**c && a == r,
        (
            "DivRem",
            [a, b],
            GenericInst {
                is_value_type: true,
                args,
                ..
            },
        ) => integer(a) && a == b && args.as_slice() == [a.clone(), a.clone()],
        ("Clamp", [a, b, c], r) => integer(a) && a == b && a == c && a == r,
        _ => false,
    }
}

fn widen(ty: &TypeSig, v: &Value) -> Result<i128> {
    use TypeSig::*;
    Ok(match ty {
        I1 => v.as_i32()? as i8 as i128,
        U1 => v.as_i32()? as u8 as i128,
        I2 => v.as_i32()? as i16 as i128,
        U2 => v.as_i32()? as u16 as i128,
        I4 => i128::from(v.as_i32()?),
        U4 => i128::from(v.as_i32()? as u32),
        I8 => i128::from(v.as_i64()?),
        U8 => i128::from(v.as_i64()? as u64),
        I => v.as_native_int()? as i128,
        U => v.as_native_int()? as usize as i128,
        _ => return Err(invalid("integral Math operand")),
    })
}

fn narrow(ty: &TypeSig, v: i128) -> Value {
    use TypeSig::*;
    match ty {
        I1 => Value::I32(i32::from(v as i8)),
        U1 => Value::I32(i32::from(v as u8)),
        I2 => Value::I32(i32::from(v as i16)),
        U2 => Value::I32(i32::from(v as u16)),
        I8 | U8 => Value::I64(v as i64),
        I | U => Value::NativeInt(v as isize),
        _ => Value::I32(v as i32),
    }
}

fn write(vm: &mut Runtime, out: &Value, value: Value) -> Result<()> {
    let Value::ByRef(reference) = out else {
        return Err(invalid("integral Math out reference"));
    };
    vm.write_byref(reference, value)
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let ty = &e.signature.params[0];
    let (a, b) = (widen(ty, &args[0])?, widen(ty, &args[1])?);
    let value = match e.name.as_str() {
        "Clamp" => {
            let max = widen(ty, &args[2])?;
            if b > max {
                return Err(managed(
                    "System.ArgumentException",
                    "The minimum exceeds the maximum.",
                )
                .into());
            }
            narrow(ty, a.clamp(b, max))
        }
        "BigMul" if args.len() == 2 => Value::I64((a * b) as i64),
        "BigMul" => {
            let bits = if *ty == TypeSig::U8 {
                (a as u128) * (b as u128)
            } else {
                (a * b) as u128
            };
            write(vm, &args[2], Value::I64(bits as i64))?;
            Value::I64((bits >> 64) as i64)
        }
        "DivRem" => {
            if b == 0 {
                return Err(managed(
                    "System.DivideByZeroException",
                    "Attempted to divide by zero.",
                )
                .into());
            }
            let signed_min = match ty {
                TypeSig::I4 => Some(i128::from(i32::MIN)),
                TypeSig::I8 => Some(i128::from(i64::MIN)),
                TypeSig::I => Some(isize::MIN as i128),
                _ => None,
            };
            if signed_min == Some(a) && b == -1 {
                return Err(managed(
                    "System.OverflowException",
                    "Arithmetic operation resulted in an overflow.",
                )
                .into());
            }
            let q = narrow(ty, a / b);
            let r = narrow(ty, a % b);
            if args.len() == 3 {
                write(vm, &args[2], r)?;
                q
            } else {
                let pair = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
                if vm.base_type_name(&pair)? != "System.ValueTuple`2" {
                    return Err(unsupported(e));
                }
                vm.tuple_value(&pair, &[q, r])?
            }
        }
        _ => return Err(unsupported(e)),
    };
    Ok(Some(value))
}
