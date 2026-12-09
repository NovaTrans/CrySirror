// SPDX-License-Identifier: MPL-2.0
//! ASCII operations use the guest span's element type and byte provenance.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Arg {
    Scalar,
    Read,
    Write,
    Out,
    Other,
}

fn kind(vm: &mut Runtime, e: &ExternalMethod, sig: &TypeSig) -> Result<Arg> {
    if *sig == TypeSig::ByRef(Box::new(TypeSig::I4)) {
        return Ok(Arg::Out);
    }
    if matches!(sig, TypeSig::U1 | TypeSig::Char) {
        return Ok(Arg::Scalar);
    }
    let ty = vm.resolve_sig(e.assembly, sig, &[], &[])?;
    if ty.generic_args.len() != 1 || !ty.is_builtin() {
        return Ok(Arg::Other);
    }
    if !matches!(
        vm.base_type_name(&ty.generic_args[0])?.as_str(),
        "System.Byte" | "System.Char"
    ) {
        return Ok(Arg::Other);
    }
    vm.memory_view_layout(&ty.generic_args[0])?;
    Ok(match vm.base_type_name(&ty)?.as_str() {
        "System.ReadOnlySpan`1" => Arg::Read,
        "System.Span`1" => Arg::Write,
        _ => Arg::Other,
    })
}

fn len(vm: &Runtime, span: &Value) -> Result<i32> {
    vm.span_validate(span)?;
    Ok(vm.span_parts(span)?.3)
}

fn read(vm: &Runtime, span: &Value, i: i32) -> Result<i32> {
    vm.read_byref(&vm.span_element_address(span, i)?)?.as_i32()
}

fn byte_extent(vm: &Runtime, span: &Value, length: i32) -> Result<(ManagedByRef, i128, i128)> {
    let (ty, _, _, _) = vm.span_parts(span)?;
    let width = if vm.base_type_name(&ty.generic_args[0])? == "System.Byte" {
        1
    } else {
        2
    };
    let (root, offset) = vm.address_identity(&vm.span_reference(span)?)?;
    let start = offset as i128;
    Ok((root, start, start + i128::from(length) * width))
}

fn convert(vm: &mut Runtime, op: &str, src: &Value, dst: &Value, written: &Value) -> VmResult<i32> {
    let n = len(vm, src)?;
    let capacity = len(vm, dst)?;
    let limit = n.min(capacity);
    if matches!(op, "ToUpper" | "ToLower") && limit > 0 {
        let (a, first, end) = byte_extent(vm, src, n)?;
        let (b, second, other_end) = byte_extent(vm, dst, capacity)?;
        if a == b && first < other_end && second < end {
            return Err(managed(
                "System.InvalidOperationException",
                "This operation is invalid on overlapping buffers.",
            )
            .into());
        }
    }
    let Value::ByRef(out) = written else {
        return Err(invalid("expected written count reference").into());
    };
    vm.charge_bulk_steps(limit as u64)?;
    let mut i = 0;
    while i < limit {
        let v = read(vm, src, i)?;
        if !(0..128).contains(&v) {
            break;
        }
        let b = v as u8;
        let c = match op {
            "ToLower" | "ToLowerInPlace" => b.to_ascii_lowercase(),
            "ToUpper" | "ToUpperInPlace" => b.to_ascii_uppercase(),
            _ => b,
        };
        let address = vm.span_element_address(dst, i)?;
        vm.write_byref(&address, Value::I32(i32::from(c)))?;
        i += 1;
    }
    vm.write_byref(out, Value::I32(i))?;
    Ok(if i < limit {
        3
    } else if n > capacity {
        1
    } else {
        0
    })
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() || e.signature.has_this || !e.method_args.is_empty() || args.len() > 3
    {
        return Err(unsupported(e));
    }
    let mut kinds = [Arg::Other; 3];
    for (slot, parameter) in kinds.iter_mut().zip(&e.signature.params) {
        *slot = kind(vm, e, parameter)?;
    }
    let op = e.name.as_str();
    let ret = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
    let result = match (op, &kinds[..args.len()], vm.base_type_name(&ret)?.as_str()) {
        ("IsValid", [Arg::Scalar], "System.Boolean") => {
            Value::I32(i32::from((0..128).contains(&args[0].as_i32()?)))
        }
        ("IsValid", [Arg::Read], "System.Boolean") => {
            let n = len(vm, &args[0])?;
            vm.charge_bulk_steps(n as u64)?;
            let mut ok = true;
            for i in 0..n {
                if !(0..128).contains(&read(vm, &args[0], i)?) {
                    ok = false;
                    break;
                }
            }
            Value::I32(i32::from(ok))
        }
        ("Equals" | "EqualsIgnoreCase", [Arg::Read, Arg::Read], "System.Boolean") => {
            let n = len(vm, &args[0])?;
            let mut ok = n == len(vm, &args[1])?;
            if ok {
                vm.charge_bulk_steps(n as u64)?;
                for i in 0..n {
                    let (a, b) = (read(vm, &args[0], i)?, read(vm, &args[1], i)?);
                    if !(0..128).contains(&a)
                        || !(0..128).contains(&b)
                        || !(a == b
                            || op == "EqualsIgnoreCase"
                                && (a as u8).eq_ignore_ascii_case(&(b as u8)))
                    {
                        ok = false;
                        break;
                    }
                }
            }
            Value::I32(i32::from(ok))
        }
        ("Trim" | "TrimStart" | "TrimEnd", [Arg::Read], "System.Range") => {
            let mut end = len(vm, &args[0])?;
            vm.charge_bulk_steps(end as u64)?;
            let mut start = 0;
            let ws = |c| matches!(c, 9..=13 | 32);
            if op != "TrimEnd" {
                while start < end && ws(read(vm, &args[0], start)?) {
                    start += 1;
                }
            }
            if op != "TrimStart" {
                while start < end && ws(read(vm, &args[0], end - 1)?) {
                    end -= 1;
                }
            }
            let index = vm.builtin_type("System.Index");
            vm.range_value(
                &ret,
                vm.index_value(&index, start, false),
                vm.index_value(&index, end, false),
            )
        }
        (
            "ToUpper" | "ToLower" | "ToUtf16" | "FromUtf16",
            [Arg::Read, Arg::Write, Arg::Out],
            "System.Buffers.OperationStatus",
        ) => {
            if matches!(op, "ToUtf16" | "FromUtf16") {
                let source = vm.span_parts(&args[0])?.0;
                let dest = vm.span_parts(&args[1])?.0;
                if source.generic_args == dest.generic_args
                    || (vm.base_type_name(&source.generic_args[0])? == "System.Byte")
                        != (op == "ToUtf16")
                {
                    return Err(unsupported(e));
                }
            }
            Value::I32(convert(vm, op, &args[0], &args[1], &args[2])?)
        }
        (
            "ToUpperInPlace" | "ToLowerInPlace",
            [Arg::Write, Arg::Out],
            "System.Buffers.OperationStatus",
        ) => Value::I32(convert(vm, op, &args[0], &args[0], &args[1])?),
        _ => return Err(unsupported(e)),
    };
    Ok(Some(result))
}
