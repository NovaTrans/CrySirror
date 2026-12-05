//! Generic binary-integer contracts, complete-word rotations and logarithms.
use super::*;

pub(super) fn parents(ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    let mut parents = Vec::new();
    for name in [
        "System.Numerics.INumber`1",
        "System.Numerics.IBinaryInteger`1",
        "System.Numerics.IBinaryNumber`1",
        "System.Numerics.ISignedNumber`1",
        "System.Numerics.IIncrementOperators`1",
        "System.Numerics.IDecrementOperators`1",
    ] {
        parents.push((name, vec![ty.clone()]));
    }
    for name in [
        "System.Numerics.IUnaryPlusOperators`2",
        "System.Numerics.IUnaryNegationOperators`2",
        "System.Numerics.IAdditiveIdentity`2",
        "System.Numerics.IMultiplicativeIdentity`2",
    ] {
        parents.push((name, vec![ty.clone(), ty.clone()]));
    }
    for name in [
        "System.Numerics.IAdditionOperators`3",
        "System.Numerics.ISubtractionOperators`3",
        "System.Numerics.IMultiplyOperators`3",
        "System.Numerics.IDivisionOperators`3",
        "System.Numerics.IModulusOperators`3",
        "System.Numerics.IBitwiseOperators`3",
    ] {
        parents.push((name, vec![ty.clone(), ty.clone(), ty.clone()]));
    }
    for name in [
        "System.Numerics.IComparisonOperators`3",
        "System.Numerics.IEqualityOperators`3",
    ] {
        parents.push((name, vec![ty.clone(), ty.clone(), TypeHandle::builtin(2)]));
    }
    parents.push((
        "System.Numerics.IShiftOperators`3",
        vec![ty.clone(), TypeHandle::builtin(8), ty.clone()],
    ));
    parents
}
pub(super) fn owns(vm: &Runtime, e: &ExternalMethod, owner: &str) -> bool {
    e.owner.is_builtin()
        && e.owner.generic_args.first().is_some_and(|ty| {
            ty.is_builtin()
                && ty.generic_args.is_empty()
                && vm.base_type_name(ty).ok().as_deref() == Some(NAME)
        })
        && (owner.starts_with("System.Numerics.") && owner != NAME)
        && (!e.signature.has_this || owner == "System.Numerics.IBinaryInteger`1")
}
pub(super) fn static_target(
    vm: &mut Runtime,
    target: &CallTarget,
    constraint: &TypeHandle,
) -> Result<Option<CallTarget>> {
    let CallTarget::External(e) = target else {
        return Ok(None);
    };
    if e.signature.has_this
        || !constraint.is_builtin()
        || !constraint.generic_args.is_empty()
        || vm.base_type_name(constraint)? != NAME
        || e.owner.generic_args.first() != Some(constraint)
        || !owns(vm, e, &vm.base_type_name(&e.owner)?)
        || e.signature.params.len() > 8
    {
        return Ok(None);
    }
    let args = vec![Value::Null; e.signature.params.len()];
    Ok(numeric_types::dev19_schema(vm, e, &args)?.map(|_| target.clone()))
}
fn complete_words(number: &Integer) -> Result<usize> {
    let mut count = number.words.len().max(1);
    if number.sign < 0 {
        let top = number.words.last().copied().unwrap_or(0);
        if top > 0x8000_0000
            || top == 0x8000_0000
                && number.words[..number.words.len() - 1]
                    .iter()
                    .any(|&word| word != 0)
        {
            count = count.checked_add(1).ok_or_else(memory)?;
        }
    }
    Ok(count)
}
fn from_twos(mut words: Vec<u32>, allow_negative: bool, work: &mut Work) -> Result<Integer> {
    let negative = allow_negative && words.last().is_some_and(|word| word & 0x8000_0000 != 0);
    if negative {
        work.charge(words.len())?;
        let mut carry = 1u64;
        for word in &mut words {
            let converted = u64::from(!*word) + carry;
            *word = converted as u32;
            carry = converted >> 32;
        }
    }
    Ok(Integer::normalized(if negative { -1 } else { 1 }, words))
}
fn rotate(number: &Integer, shift: i32, left: bool, work: &mut Work) -> Result<Integer> {
    let count = complete_words(number)?;
    let width = count.checked_mul(32).ok_or_else(memory)?;
    let signed = if left {
        i64::from(shift)
    } else {
        -i64::from(shift)
    };
    let shift = signed.rem_euclid(i64::try_from(width).map_err(|_| memory())?) as usize;
    if shift == 0 {
        return Ok(number.clone());
    }
    let source = number.twos_words(count, work)?;
    let mut result = work.words(count)?;
    let (whole, part) = (shift / 32, shift % 32);
    for (i, word) in result.iter_mut().enumerate() {
        let at = (i + count - whole) % count;
        *word = source[at] << part;
        if part != 0 {
            *word |= source[(at + count - 1) % count] >> (32 - part);
        }
    }
    from_twos(result, number.sign < 0, work)
}
fn unsigned_right(number: &Integer, shift: i32, work: &mut Work) -> Result<Integer> {
    if shift == 0 {
        return Ok(number.clone());
    }
    if shift < 0 {
        return number.shift_left(shift.unsigned_abs() as usize, work);
    }
    let count = complete_words(number)?;
    let shift = shift as usize;
    if shift >= count.checked_mul(32).ok_or_else(memory)? {
        return Ok(if number.sign < 0 {
            Integer::from_i64(-1)
        } else {
            Integer::zero()
        });
    }
    let source = number.twos_words(count, work)?;
    let (whole, part) = (shift / 32, shift % 32);
    let mut result = work.words(count - whole)?;
    for (i, word) in result.iter_mut().enumerate() {
        *word = source[i + whole] >> part;
        if part != 0 {
            *word |= source.get(i + whole + 1).copied().unwrap_or(0) << (32 - part);
        }
    }
    from_twos(result, number.sign < 0, work)
}
fn shortest(number: &Integer, work: &mut Work) -> Result<usize> {
    if number.sign < 0 {
        number
            .abs()
            .subtract(&Integer::from_u64(1), work)?
            .bits()
            .checked_add(1)
            .ok_or_else(memory)
    } else {
        Ok(number.bits())
    }
}
fn log_base(x: f64, base: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if base.is_nan() {
        return base;
    }
    if base == 1.0 || x != 1.0 && (base == 0.0 || base == f64::INFINITY) {
        return f64::from_bits(0xfff8_0000_0000_0000);
    }
    let log = |n: f64| {
        if n < 0.0 {
            f64::from_bits(0x7ff8_0000_0000_0000)
        } else {
            n.ln()
        }
    };
    log(x) / log(base)
}
fn logarithm(number: &Integer, base: f64, work: &mut Work) -> Result<f64> {
    work.charge(number.words.len() + 1)?;
    if number.sign < 0 || base == 1.0 {
        return Ok(f64::from_bits(0xfff8_0000_0000_0000));
    }
    let one = number == &Integer::from_u64(1);
    if base == f64::INFINITY {
        return Ok(if one {
            0.0
        } else {
            f64::from_bits(0xfff8_0000_0000_0000)
        });
    }
    if base == 0.0 && !one {
        return Ok(f64::from_bits(0xfff8_0000_0000_0000));
    }
    if number.words.len() <= 1 && number.words.first().copied().unwrap_or(0) <= i32::MAX as u32 {
        return Ok(log_base(
            number.words.first().copied().unwrap_or(0) as f64,
            base,
        ));
    }
    let count = number.words.len();
    let high = u64::from(number.words[count - 1]);
    let middle = if count > 1 {
        u64::from(number.words[count - 2])
    } else {
        0
    };
    let low = if count > 2 {
        u64::from(number.words[count - 3])
    } else {
        0
    };
    let zeros = (high as u32).leading_zeros();
    let leading = (high << ((32 + zeros) & 63)) | (middle << zeros) | (low >> (32 - zeros));
    let bits = (count as i64) * 32 - i64::from(zeros);
    Ok(log_base(leading as f64, base) + (bits - 64) as f64 / log_base(base, 2.0))
}
fn array_view(vm: &mut Runtime, input: &Value, offset: Option<&Value>) -> Result<modern::View> {
    let length = if matches!(input, Value::Null) {
        0
    } else {
        match vm.heap.get(input.as_object()?)? {
            ObjectData::Array {
                element_type,
                elements,
                lengths,
                lower_bounds,
            } if *element_type == TypeHandle::builtin(5)
                && lengths == &[elements.len()]
                && lower_bounds == &[0] =>
            {
                elements.len()
            }
            _ => return Err(invalid("BigInteger binary byte array")),
        }
    };
    let start = offset.map(Value::as_i32).transpose()?.unwrap_or(0);
    if start < 0 || start as usize > length {
        return Err(managed("System.ArgumentOutOfRangeException", "start"));
    }
    let mut ty = vm.builtin_type("System.Span`1");
    ty.generic_args = (vec![TypeHandle::builtin(5)]).into();
    let span = vm.span_from_array(&ty, input.clone(), start, None)?;
    Ok(modern::View {
        span,
        length: length - start as usize,
        element: 5,
    })
}
fn binary_io(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
    work: &mut Work,
) -> VmResult<Option<Value>> {
    let name = e.name.as_str();
    let trying = name.starts_with("Try");
    let big = name.ends_with("BigEndian");
    if e.signature.has_this {
        let number = vm.big_integer_operand(&args[0], NAME, work)?;
        if p.is_empty() {
            let count = match name {
                "GetByteCount" => complete_words(&number)?.checked_mul(4).ok_or_else(memory)?,
                "GetShortestBitLength" => shortest(&number, work)?,
                _ => return Err(unsupported(e)),
            };
            return Ok(Some(Value::I32(
                i32::try_from(count).map_err(|_| overflow())?,
            )));
        }
        let destination = if p[0] == "System.Span`1[System.Byte]" {
            modern::view(vm, &args[1], 5, true)?
        } else {
            array_view(vm, &args[1], args.get(2))?
        };
        let output = if trying {
            Some(modern::out_ref(vm, &args[2], false)?)
        } else {
            None
        };
        let count = complete_words(&number)?;
        let byte_count = count.checked_mul(4).ok_or_else(memory)?;
        if destination.length < byte_count {
            if let Some(output) = output {
                vm.write_byref(&output, Value::I32(0))?;
                return Ok(Some(Value::I32(0)));
            }
            return Err(managed("System.ArgumentException", "destination").into());
        }
        let words = number.twos_words(count, work)?;
        work.charge(byte_count)?;
        modern::write(
            vm,
            &destination,
            (0..byte_count).map(|i| {
                let i = if big { byte_count - 1 - i } else { i };
                ((words[i / 4] >> (8 * (i % 4))) & 255) as i32
            }),
        )?;
        if let Some(output) = output {
            vm.write_byref(
                &output,
                Value::I32(i32::try_from(byte_count).map_err(|_| overflow())?),
            )?;
            return Ok(Some(Value::I32(1)));
        }
        return Ok(Some(Value::I32(
            i32::try_from(byte_count).map_err(|_| overflow())?,
        )));
    }
    let output = if trying {
        Some(modern::out_ref(vm, args.last().unwrap(), true)?)
    } else {
        None
    };
    let source = if p[0] == "System.ReadOnlySpan`1[System.Byte]" {
        modern::view(vm, &args[0], 5, false)?
    } else {
        array_view(vm, &args[0], if p.len() == 3 { args.get(1) } else { None })?
    };
    let unsigned = args[if trying { 1 } else { args.len() - 1 }].as_i32()? != 0;
    let units = modern::units(vm, &source, work)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(units.len().checked_add(1).ok_or_else(memory)?)
        .map_err(|_| memory())?;
    bytes.extend(units.into_iter().map(|v| v as u8));
    if big {
        bytes.reverse();
    }
    if unsigned {
        bytes.push(0);
    }
    let number = Integer::from_bytes(&bytes, work)?;
    let value = vm.big_integer_value(number, work)?;
    if let Some(output) = output {
        vm.write_byref(&output, value)?;
        Ok(Some(Value::I32(1)))
    } else {
        Ok(Some(value))
    }
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    work: &mut Work,
) -> Option<VmResult<Option<Value>>> {
    let name = e.name.as_str();
    if matches!(name, "op_Implicit" | "op_Explicit") && e.signature.params.len() == 1 {
        return Some((|| {
            let Some((parameters, result)) = numeric_types::dev19_schema(vm, e, args)? else {
                return Err(unsupported(e));
            };
            conversions::convert(
                vm,
                &args[0],
                &parameters[0],
                &result,
                numeric_types::Mode::Checked,
                work,
            )?
            .map(Some)
            .ok_or_else(|| unsupported(e))
        })());
    }
    let selected = matches!(
        name,
        "GetBitLength"
            | "GetShortestBitLength"
            | "LeadingZeroCount"
            | "TrailingZeroCount"
            | "PopCount"
            | "Log2"
            | "Log"
            | "Log10"
            | "RotateLeft"
            | "RotateRight"
            | "op_UnsignedRightShift"
            | "DivRem"
            | "Clamp"
            | "CopySign"
            | "MaxMagnitude"
            | "MinMagnitude"
            | "MaxMagnitudeNumber"
            | "MinMagnitudeNumber"
            | "MaxNumber"
            | "MinNumber"
            | "IsCanonical"
            | "IsComplexNumber"
            | "IsEvenInteger"
            | "IsFinite"
            | "IsImaginaryNumber"
            | "IsInfinity"
            | "IsInteger"
            | "IsNaN"
            | "IsNegative"
            | "IsNegativeInfinity"
            | "IsNormal"
            | "IsOddInteger"
            | "IsPositive"
            | "IsPositiveInfinity"
            | "IsRealNumber"
            | "IsSubnormal"
            | "IsZero"
            | "IsPow2"
            | "Sign"
            | "get_Radix"
            | "get_NegativeOne"
            | "get_AllBitsSet"
            | "get_AdditiveIdentity"
            | "get_MultiplicativeIdentity"
            | "op_CheckedUnaryNegation"
            | "op_CheckedIncrement"
            | "op_CheckedDecrement"
            | "op_CheckedDivision"
            | "ReadBigEndian"
            | "ReadLittleEndian"
            | "TryReadBigEndian"
            | "TryReadLittleEndian"
            | "WriteBigEndian"
            | "WriteLittleEndian"
            | "TryWriteBigEndian"
            | "TryWriteLittleEndian"
    ) || name == "GetByteCount" && e.signature.params.is_empty();
    if !selected {
        return None;
    }
    // The inherited out-parameter DivRem remains on its established path.
    if name == "DivRem" && e.signature.params.len() == 3 {
        return None;
    }
    Some((|| {
        let Some((p, result)) = numeric_types::dev19_schema(vm, e, args)? else {
            return Err(unsupported(e));
        };
        if name.contains("Endian") || matches!(name, "GetByteCount" | "GetShortestBitLength") {
            return binary_io(vm, e, args, &p, work);
        }
        if name == "GetBitLength" {
            let number = vm.big_integer_operand(&args[0], NAME, work)?;
            let bits = shortest(&number, work)? - usize::from(number.sign < 0);
            return Ok(Some(Value::I64(
                i64::try_from(bits).map_err(|_| overflow())?,
            )));
        }
        if e.signature.has_this {
            return Err(unsupported(e));
        }
        if p.is_empty() {
            if name == "get_Radix" {
                return Ok(Some(Value::I32(2)));
            }
            let integer = if matches!(name, "get_NegativeOne" | "get_AllBitsSet") {
                Integer::from_i64(-1)
            } else {
                Integer::from_u64(u64::from(name == "get_MultiplicativeIdentity"))
            };
            return Ok(Some(vm.big_integer_value(integer, work)?));
        }
        let a = vm.big_integer_operand(&args[0], NAME, work)?;
        if result == "System.Boolean" {
            let odd = a.words.first().copied().unwrap_or(0) & 1 != 0;
            let answer = match name {
                "IsCanonical" | "IsFinite" | "IsInteger" | "IsRealNumber" => true,
                "IsComplexNumber" | "IsImaginaryNumber" | "IsInfinity" | "IsNaN"
                | "IsNegativeInfinity" | "IsPositiveInfinity" | "IsSubnormal" => false,
                "IsNegative" => a.sign < 0,
                "IsPositive" => a.sign >= 0,
                "IsZero" => a.sign == 0,
                "IsNormal" => a.sign != 0,
                "IsEvenInteger" => !odd,
                "IsOddInteger" => odd,
                "IsPow2" => a.sign > 0 && a.words.iter().map(|x| x.count_ones()).sum::<u32>() == 1,
                _ => return Err(unsupported(e)),
            };
            return Ok(Some(Value::I32(i32::from(answer))));
        }
        if name == "Sign" {
            return Ok(Some(Value::I32(i32::from(a.sign))));
        }
        if matches!(name, "Log" | "Log10") {
            let base = if p.len() == 2 {
                match args[1] {
                    Value::F64(x) => x,
                    _ => return Err(invalid("BigInteger log base payload").into()),
                }
            } else if name == "Log10" {
                10.0
            } else {
                std::f64::consts::E
            };
            return Ok(Some(Value::F64(logarithm(&a, base, work)?)));
        }
        let answer = if p.len() == 1 {
            match name {
                "LeadingZeroCount" => Integer::from_u64(if a.sign < 0 {
                    0
                } else {
                    u64::from(a.words.last().copied().unwrap_or(0).leading_zeros())
                }),
                "TrailingZeroCount" => {
                    let mut count = 0u64;
                    if a.sign == 0 {
                        count = 32;
                    } else {
                        for word in &a.words {
                            count += u64::from(word.trailing_zeros());
                            if *word != 0 {
                                break;
                            }
                        }
                    }
                    Integer::from_u64(count)
                }
                "PopCount" => {
                    let words = a.twos_words(a.words.len().max(1), work)?;
                    Integer::from_u64(words.iter().map(|word| u64::from(word.count_ones())).sum())
                }
                "Log2" => {
                    if a.sign < 0 {
                        return Err(managed("System.ArgumentOutOfRangeException", "value").into());
                    }
                    Integer::from_u64(a.bits().saturating_sub(1) as u64)
                }
                "op_CheckedUnaryNegation" => a.negated(),
                "op_CheckedIncrement" => a.add(&Integer::from_u64(1), work)?,
                "op_CheckedDecrement" => a.subtract(&Integer::from_u64(1), work)?,
                _ => return Err(unsupported(e)),
            }
        } else if p[1] == "System.Int32" {
            let shift = args[1].as_i32()?;
            if name == "op_UnsignedRightShift" {
                unsigned_right(&a, shift, work)?
            } else {
                rotate(&a, shift, name == "RotateLeft", work)?
            }
        } else {
            let b = vm.big_integer_operand(&args[1], NAME, work)?;
            match name {
                "DivRem" => {
                    let (q, r) = a.divide_remainder(&b, work)?;
                    let q = vm.big_integer_value(q, work)?;
                    let mark = vm.transient_roots.len();
                    vm.transient_roots.push(q.clone());
                    let answer = (|| {
                        let r = vm.big_integer_value(r, work)?;
                        let ty = vm.resolve_sig(
                            e.assembly,
                            &e.signature.return_type,
                            &e.owner.generic_args,
                            &e.method_args,
                        )?;
                        vm.tuple_value(&ty, &[q, r])
                    })();
                    vm.transient_roots.truncate(mark);
                    return answer.map(Some).map_err(Into::into);
                }
                "op_CheckedDivision" => a.divide_remainder(&b, work)?.0,
                "CopySign" => {
                    let mut output = a.abs();
                    if b.sign < 0 {
                        output.sign = -output.sign;
                    }
                    output
                }
                "Clamp" => {
                    let c = vm.big_integer_operand(&args[2], NAME, work)?;
                    if b.compare(&c) == Ordering::Greater {
                        return Err(managed("System.ArgumentException", "min exceeds max").into());
                    }
                    if a.compare(&b) == Ordering::Less {
                        b
                    } else if a.compare(&c) == Ordering::Greater {
                        c
                    } else {
                        a
                    }
                }
                "MaxMagnitude" | "MaxMagnitudeNumber" | "MinMagnitude" | "MinMagnitudeNumber" => {
                    let order =
                        Integer::compare_words(&a.words, &b.words).then_with(|| a.compare(&b));
                    if (name.starts_with("Max") && order == Ordering::Less)
                        || (name.starts_with("Min") && order == Ordering::Greater)
                    {
                        b
                    } else {
                        a
                    }
                }
                "MaxNumber" => {
                    if a.compare(&b) == Ordering::Less {
                        b
                    } else {
                        a
                    }
                }
                "MinNumber" => {
                    if a.compare(&b) == Ordering::Greater {
                        b
                    } else {
                        a
                    }
                }
                _ => return Err(unsupported(e)),
            }
        };
        Ok(Some(vm.big_integer_value(answer, work)?))
    })())
}
