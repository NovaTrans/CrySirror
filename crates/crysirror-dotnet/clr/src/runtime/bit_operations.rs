// SPDX-License-Identifier: MPL-2.0
//! The fixed-width and native-sized overloads of System.Numerics.BitOperations.
use super::*;

fn crc32c(mut crc: u32, data: u64, width: usize) -> u32 {
    // CoreCLR folds multi-byte operands least significant byte first.
    for byte in &data.to_le_bytes()[..width] {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1));
        }
    }
    crc
}

pub(super) fn evaluate(e: &ExternalMethod, args: &[Value]) -> VmResult<Value> {
    use TypeSig::{Bool, I, I4, I8, U, U1, U2, U4, U8};
    let bad = || {
        Error::Unsupported(format!(
            "BitOperations overload {} {:?}",
            e.name, e.signature
        ))
    };
    let sig = &e.signature;
    if sig.has_this
        || sig.explicit_this
        || sig.generic_arity != 0
        || sig.calling_convention != 0
        || sig.sentinel.is_some()
        || !e.owner.generic_args.is_empty()
        || !e.method_args.is_empty()
        || args.len() != sig.params.len()
    {
        return Err(bad().into());
    }
    if e.name == "Crc32C" {
        let [U4, data] = sig.params.as_slice() else {
            return Err(bad().into());
        };
        if sig.return_type != U4 {
            return Err(bad().into());
        }
        let (bits, width) = match data {
            U1 => (u64::from(args[1].as_i32()? as u8), 1),
            U2 => (u64::from(args[1].as_i32()? as u16), 2),
            U4 => (u64::from(args[1].as_i32()? as u32), 4),
            U8 => (args[1].as_i64()? as u64, 8),
            _ => return Err(bad().into()),
        };
        return Ok(Value::I32(
            crc32c(args[0].as_i32()? as u32, bits, width) as i32
        ));
    }
    let Some((ty, rest)) = sig.params.split_first() else {
        return Err(bad().into());
    };
    let (value, width) = match ty {
        U4 | I4 => (u64::from(args[0].as_i32()? as u32), 32),
        U8 | I8 => (args[0].as_i64()? as u64, 64),
        U | I => (args[0].as_native_int()? as usize as u64, usize::BITS),
        _ => return Err(bad().into()),
    };
    let signed = matches!(ty, I4 | I8 | I);
    let leading = value.leading_zeros() - (64 - width);
    let typed = |bits: u64| match ty {
        U8 => Value::I64(bits as i64),
        U => Value::NativeInt(bits as isize),
        _ => Value::I32(bits as i32),
    };
    let result = &sig.return_type;
    match (e.name.as_str(), rest, result) {
        ("IsPow2", [], Bool) => Ok(Value::I32(i32::from(
            value.is_power_of_two() && !(signed && leading == 0),
        ))),
        ("TrailingZeroCount", [], I4) => Ok(Value::I32(value.trailing_zeros().min(width) as i32)),
        ("LeadingZeroCount", [], I4) if !signed => Ok(Value::I32(leading as i32)),
        ("Log2", [], I4) if !signed => Ok(Value::I32(value.checked_ilog2().unwrap_or(0) as i32)),
        ("PopCount", [], I4) if !signed => Ok(Value::I32(value.count_ones() as i32)),
        ("RoundUpToPowerOf2", [], _) if !signed && ty == result => Ok(typed(if value == 0 {
            0
        } else {
            value.checked_next_power_of_two().unwrap_or(0)
        })),
        (name @ ("RotateLeft" | "RotateRight"), [I4], _) if !signed && ty == result => {
            let count = args[1].as_i32()? as u32;
            let left = name == "RotateLeft";
            let bits = if width == 32 {
                let v = value as u32;
                u64::from(if left {
                    v.rotate_left(count)
                } else {
                    v.rotate_right(count)
                })
            } else if left {
                value.rotate_left(count)
            } else {
                value.rotate_right(count)
            };
            Ok(typed(bits))
        }
        _ => Err(bad().into()),
    }
}
