//! A fixed-size byte sequence with explicitly decoded scalar lanes.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Lane {
    pub token: u32,
    pub bytes: usize,
    pub signed: bool,
    pub floating: bool,
}
impl Lane {
    fn mask(self) -> u64 {
        if self.bytes == 8 {
            u64::MAX
        } else {
            (1u64 << (self.bytes * 8)) - 1
        }
    }
    fn signed(self, bits: u64) -> i64 {
        let shift = 64 - self.bytes * 8;
        ((bits << shift) as i64) >> shift
    }
    fn float(self, bits: u64) -> f64 {
        if self.bytes == 4 {
            f64::from(f32::from_bits(bits as u32))
        } else {
            f64::from_bits(bits)
        }
    }
    fn float_bits(self, n: f64) -> u64 {
        if self.bytes == 4 {
            u64::from((n as f32).to_bits())
        } else {
            n.to_bits()
        }
    }
    fn one(self) -> u64 {
        if self.floating {
            self.float_bits(1.0)
        } else {
            1
        }
    }
}
pub(super) fn lane_type(vm: &Runtime, ty: &TypeHandle) -> Result<Lane> {
    if !ty.is_builtin() || !ty.generic_args.is_empty() {
        return Err(managed(
            "System.NotSupportedException",
            "vector element type is not supported",
        ));
    }
    let (bytes, signed, floating) = match ty.token {
        4 => (1, true, false),
        5 => (1, false, false),
        6 => (2, true, false),
        7 => (2, false, false),
        8 => (4, true, false),
        9 => (4, false, false),
        10 => (8, true, false),
        11 => (8, false, false),
        12 => (4, true, true),
        13 => (8, true, true),
        24 => (std::mem::size_of::<usize>(), true, false),
        25 => (std::mem::size_of::<usize>(), false, false),
        _ => {
            return Err(managed(
                "System.NotSupportedException",
                &format!("unsupported vector element {}", vm.base_type_name(ty)?),
            ))
        }
    };
    Ok(Lane {
        token: ty.token,
        bytes,
        signed,
        floating,
    })
}
pub(super) fn get(words: &[u64; 8], index: usize, lane: Lane) -> u64 {
    let at = index * lane.bytes;
    let raw = (words[at / 8] >> ((at % 8) * 8)) & lane.mask();
    if cfg!(target_endian = "little") || lane.bytes == 1 {
        raw
    } else {
        raw.swap_bytes() >> (64 - lane.bytes * 8)
    }
}
fn set(words: &mut [u64; 8], index: usize, lane: Lane, bits: u64) {
    let at = index * lane.bytes;
    let shift = (at % 8) * 8;
    let bits = if cfg!(target_endian = "little") || lane.bytes == 1 {
        bits & lane.mask()
    } else {
        (bits & lane.mask()).swap_bytes() >> (64 - lane.bytes * 8)
    };
    words[at / 8] = (words[at / 8] & !(lane.mask() << shift)) | (bits << shift);
}
pub(super) fn scalar_value(lane: Lane, bits: u64) -> Value {
    match lane.token {
        4 => Value::I32(bits as i8 as i32),
        5 => Value::I32(bits as u8 as i32),
        6 => Value::I32(bits as i16 as i32),
        7 => Value::I32(bits as u16 as i32),
        8 | 9 => Value::I32(bits as i32),
        10 | 11 => Value::I64(bits as i64),
        12 => Value::F32(f32::from_bits(bits as u32)),
        13 => Value::F64(f64::from_bits(bits)),
        24 | 25 => Value::NativeInt(bits as isize),
        _ => unreachable!(),
    }
}
fn scalar_bits(vm: &Runtime, input: &Value, lane: Lane) -> Result<u64> {
    let value = vm.deref(input)?;
    Ok((match (lane.token, value) {
        (4..=9, Value::I32(n)) => n as u64,
        (10 | 11, Value::I64(n)) => n as u64,
        (24 | 25, Value::NativeInt(n)) => n as usize as u64,
        (12, Value::F32(n)) => u64::from(n.to_bits()),
        (12, Value::F64(n)) => u64::from((n as f32).to_bits()),
        (13, Value::F64(n)) => n.to_bits(),
        (13, Value::F32(n)) => f64::from(n).to_bits(),
        _ => return Err(invalid("packed vector scalar payload")),
    }) & lane.mask())
}
fn equal_lane(lane: Lane, a: u64, b: u64, object: bool) -> bool {
    if lane.floating {
        let (a, b) = (lane.float(a), lane.float(b));
        a == b || object && a.is_nan() && b.is_nan()
    } else {
        a == b
    }
}
pub(super) fn equals(
    vm: &Runtime,
    ty: &TypeHandle,
    width: usize,
    a: &[u64; 8],
    b: &[u64; 8],
    object: bool,
) -> Result<bool> {
    let lane = lane_type(vm, &ty.generic_args[0])?;
    Ok((0..width / lane.bytes).all(|i| equal_lane(lane, get(a, i, lane), get(b, i, lane), object)))
}
pub(super) fn hash(vm: &Runtime, ty: &TypeHandle, width: usize, data: &[u64; 8]) -> Result<u32> {
    let lane = lane_type(vm, &ty.generic_args[0])?;
    let mut hash = 2_166_136_261u32;
    for i in 0..width / lane.bytes {
        let mut bits = get(data, i, lane);
        if lane.floating {
            let n = lane.float(bits);
            if n == 0.0 {
                bits = 0;
            } else if n.is_nan() {
                bits = if lane.bytes == 4 {
                    0x7f80_0000
                } else {
                    0x7ff0_0000_0000_0000
                };
            }
        }
        for byte in bits.to_le_bytes() {
            hash = (hash ^ u32::from(byte)).wrapping_mul(16_777_619);
        }
    }
    Ok(hash)
}
fn operand(vm: &Runtime, input: &Value) -> Result<Record> {
    match read(vm, input)? {
        Some(
            record @ Record {
                data: Data::Packed(..),
                ..
            },
        ) => Ok(record),
        _ => Err(invalid("packed vector operand")),
    }
}
fn data(vm: &Runtime, input: &Value) -> Result<(TypeHandle, usize, [u64; 8])> {
    let record = operand(vm, input)?;
    let Data::Packed(width, words) = record.data else {
        unreachable!()
    };
    Ok((record.ty, width, words))
}
fn binary(lane: Lane, name: &str, a: u64, b: u64) -> Result<u64> {
    if lane.floating {
        let arithmetic = matches!(name, "Add" | "Subtract" | "Multiply" | "Divide");
        if arithmetic {
            // The fixed CoreCLR scalar profile propagates the left NaN first.
            // Preserve its payload and sign explicitly on every target.
            let quiet = if lane.bytes == 4 {
                0x0040_0000
            } else {
                0x0008_0000_0000_0000
            };
            if lane.float(a).is_nan() {
                return Ok(a | quiet);
            }
            if lane.float(b).is_nan() {
                return Ok(b | quiet);
            }
        }
        if lane.bytes == 4 {
            let (x, y) = (f32::from_bits(a as u32), f32::from_bits(b as u32));
            let result = match name {
                "Add" => x + y,
                "Subtract" => x - y,
                "Multiply" => x * y,
                "Divide" => x / y,
                "Min" => {
                    if x < y {
                        x
                    } else {
                        y
                    }
                }
                "Max" => {
                    if x > y {
                        x
                    } else {
                        y
                    }
                }
                _ => return Err(invalid("floating vector operation")),
            };
            return Ok(u64::from(if arithmetic && result.is_nan() {
                NEG_NAN.to_bits()
            } else {
                result.to_bits()
            }));
        }
        let (x, y) = (f64::from_bits(a), f64::from_bits(b));
        let result = match name {
            "Add" => x + y,
            "Subtract" => x - y,
            "Multiply" => x * y,
            "Divide" => x / y,
            "Min" => {
                if x < y {
                    x
                } else {
                    y
                }
            }
            "Max" => {
                if x > y {
                    x
                } else {
                    y
                }
            }
            _ => return Err(invalid("floating vector operation")),
        };
        return Ok(if arithmetic && result.is_nan() {
            0xfff8_0000_0000_0000
        } else {
            result.to_bits()
        });
    }
    let result = match name {
        "Add" => a.wrapping_add(b),
        "Subtract" => a.wrapping_sub(b),
        "Multiply" => a.wrapping_mul(b),
        "Divide" => {
            if b == 0 {
                return Err(managed(
                    "System.DivideByZeroException",
                    "vector lane division by zero",
                ));
            }
            if lane.signed {
                let (x, y) = (lane.signed(a), lane.signed(b));
                if lane.bytes >= 4
                    && x == (if lane.bytes == 8 {
                        i64::MIN
                    } else {
                        i64::from(i32::MIN)
                    })
                    && y == -1
                {
                    return Err(overflow());
                }
                x.wrapping_div(y) as u64
            } else {
                a / b
            }
        }
        "Min" => {
            if if lane.signed {
                lane.signed(a) < lane.signed(b)
            } else {
                a < b
            } {
                a
            } else {
                b
            }
        }
        "Max" => {
            if if lane.signed {
                lane.signed(a) > lane.signed(b)
            } else {
                a > b
            } {
                a
            } else {
                b
            }
        }
        _ => return Err(invalid("integer vector operation")),
    };
    Ok(result & lane.mask())
}
fn comparison(lane: Lane, name: &str, a: u64, b: u64) -> bool {
    let (eq, lt, gt) = if lane.floating {
        let (a, b) = (lane.float(a), lane.float(b));
        (a == b, a < b, a > b)
    } else if lane.signed {
        let (a, b) = (lane.signed(a), lane.signed(b));
        (a == b, a < b, a > b)
    } else {
        (a == b, a < b, a > b)
    };
    match name {
        "Equals" => eq,
        "LessThan" => lt,
        "LessThanOrEqual" => lt || eq,
        "GreaterThan" => gt,
        "GreaterThanOrEqual" => gt || eq,
        _ => false,
    }
}
fn unary(lane: Lane, name: &str, a: u64) -> Result<u64> {
    if name == "Negate" {
        return binary(lane, "Subtract", 0, a);
    }
    if name == "Abs" {
        return if lane.floating {
            Ok(a & !(1u64 << (lane.bytes * 8 - 1)))
        } else if lane.signed {
            let x = lane.signed(a);
            if x == -(1i128 << (lane.bytes * 8 - 1)) as i64 {
                return Err(overflow());
            }
            Ok(x.unsigned_abs())
        } else {
            Ok(a)
        };
    }
    if lane.floating {
        return Ok(if lane.bytes == 4 {
            let x = f32::from_bits(a as u32);
            u64::from(
                match name {
                    "Sqrt" | "SquareRoot" => x.sqrt(),
                    "Ceiling" => x.ceil(),
                    "Floor" => x.floor(),
                    _ => return Err(invalid("vector unary operation")),
                }
                .to_bits(),
            )
        } else {
            let x = f64::from_bits(a);
            match name {
                "Sqrt" | "SquareRoot" => x.sqrt(),
                "Ceiling" => x.ceil(),
                "Floor" => x.floor(),
                _ => return Err(invalid("vector unary operation")),
            }
            .to_bits()
        });
    }
    if matches!(name, "Sqrt" | "SquareRoot") {
        let n = if lane.signed {
            lane.signed(a) as f64
        } else {
            a as f64
        };
        return Ok(convert_lane(
            Lane {
                token: 13,
                bytes: 8,
                signed: true,
                floating: true,
            },
            lane,
            n.sqrt().to_bits(),
        ));
    }
    Err(invalid("unsupported vector element unary operation"))
}
fn convert_lane(source: Lane, target: Lane, bits: u64) -> u64 {
    if target.floating {
        if target.bytes == 4 && !source.floating {
            return u64::from(if source.signed {
                (source.signed(bits) as f32).to_bits()
            } else {
                (bits as f32).to_bits()
            });
        }
        let n = if source.floating {
            source.float(bits)
        } else if source.signed {
            source.signed(bits) as f64
        } else {
            bits as f64
        };
        return target.float_bits(n);
    }
    if !source.floating {
        return (if source.signed {
            source.signed(bits) as u64
        } else {
            bits
        }) & target.mask();
    }
    let x = source.float(bits).trunc();
    // CoreCLR8 scalar fallback's unchecked conversion policy. These are
    // bit operations on bounded values, never host casts with undefined ranges.
    let signed = |n: f64, width: usize| -> u64 {
        let limit = 2f64.powi((width * 8 - 1) as i32);
        if !n.is_finite() || n < -limit || n >= limit {
            1u64 << (width * 8 - 1)
        } else {
            n as i64 as u64
        }
    };
    if target.signed {
        return signed(x, target.bytes.max(4)) & target.mask();
    }
    if target.bytes <= 4 {
        return signed(x, 8) & target.mask();
    }
    if x < 9223372036854775808.0 {
        signed(x, 8)
    } else {
        signed(x - 9223372036854775808.0, 8) ^ 0x8000_0000_0000_0000
    }
}
#[derive(Clone)]
pub(super) struct Slice {
    pub owner: Value,
    pub start: usize,
    pub length: usize,
    parameter: &'static str,
}
pub(super) fn slice(
    vm: &Runtime,
    input: &Value,
    element: &TypeHandle,
    offset: Option<&Value>,
    writable: bool,
) -> Result<Slice> {
    if let Value::Object(object) = input {
        if let ObjectData::Array {
            element_type,
            elements,
            lengths,
            lower_bounds,
        } = vm.heap.get(*object)?
        {
            if element_type != element || lengths != &[elements.len()] || lower_bounds != &[0] {
                return Err(invalid("vector array element or dimensions"));
            }
            let start = offset.map(Value::as_i32).transpose()?.unwrap_or(0);
            if start < 0
                || start as usize > elements.len()
                || (writable && offset.is_some() && start as usize == elements.len())
            {
                return Err(managed(
                    "System.ArgumentOutOfRangeException",
                    if writable { "startIndex" } else { "index" },
                ));
            }
            return Ok(Slice {
                owner: input.clone(),
                start: start as usize,
                length: elements.len() - start as usize,
                parameter: "index",
            });
        }
    }
    if matches!(input, Value::Null) {
        return Err(managed(
            "System.NullReferenceException",
            "null vector array",
        ));
    }
    let span_type = vm.span_parts(input)?.0;
    let span_writable = vm.base_type_name(&span_type)? == "System.Span`1";
    if writable && !span_writable {
        return Err(invalid("vector destination requires a writable span"));
    }
    let view = super::super::text::view(vm, input, element.token, span_writable)?;
    Ok(Slice {
        owner: view.span,
        start: 0,
        length: view.length,
        parameter: "values",
    })
}
fn byref_slice(
    vm: &Runtime,
    input: &Value,
    element: &TypeHandle,
    offset: Option<&Value>,
    writable: bool,
) -> Result<Slice> {
    let Value::ByRef(address) = input else {
        return Err(invalid("vector load/store requires byref"));
    };
    if writable && readonly(address) {
        return Err(invalid("vector store requires writable byref"));
    }
    let ManagedByRef::ArrayElement { array, index } = address else {
        return Err(Error::Unsupported(
            "vector LoadUnsafe/StoreUnsafe currently require an array-backed managed byref".into(),
        ));
    };
    let offset = match offset {
        None => 0,
        Some(Value::NativeInt(n)) => *n as usize,
        _ => return Err(invalid("vector element offset must be native unsigned")),
    };
    let at = index
        .checked_add(offset)
        .ok_or_else(|| managed("System.IndexOutOfRangeException", "vector byref offset"))?;
    let ObjectData::Array {
        element_type,
        elements,
        lengths,
        lower_bounds,
    } = vm.heap.get(*array)?
    else {
        return Err(invalid("vector byref array"));
    };
    if element_type != element || lengths != &[elements.len()] || lower_bounds != &[0] {
        return Err(invalid("vector byref element identity"));
    }
    if at > elements.len() {
        return Err(managed(
            "System.IndexOutOfRangeException",
            "vector byref offset",
        ));
    }
    Ok(Slice {
        owner: Value::Object(*array),
        start: at,
        length: elements.len() - at,
        parameter: "index",
    })
}
pub(super) fn read_slice(vm: &Runtime, view: &Slice, count: usize) -> Result<Vec<Value>> {
    if view.length < count {
        return Err(managed(
            "System.ArgumentOutOfRangeException",
            view.parameter,
        ));
    }
    if matches!(&view.owner, Value::Struct(_)) {
        let (ty, owner, start, _) = vm.span_parts(&view.owner)?;
        let span = vm.span_view(&ty, owner, start, count as i32);
        return Ok(vm.span_elements(&span)?.1);
    }
    let ObjectData::Array { elements, .. } = vm.heap.get(view.owner.as_object()?)? else {
        return Err(invalid("vector slice owner"));
    };
    Ok(elements.slice_vec(view.start..view.start + count)?)
}
pub(super) fn write_slice(vm: &mut Runtime, view: &Slice, values: Vec<Value>) -> Result<()> {
    if view.length < values.len() {
        return Err(managed("System.ArgumentException", "destination"));
    }
    if matches!(&view.owner, Value::Struct(_)) {
        return vm.span_write_values(&view.owner, 0, &values);
    }
    let ObjectData::Array { elements, .. } = vm.heap.get_mut(view.owner.as_object()?)? else {
        return Err(invalid("vector slice owner"));
    };
    elements.write_range(view.start, &values)?;
    Ok(())
}
fn index(value: &Value, count: usize) -> Result<usize> {
    let n = value.as_i32()?;
    if n < 0 || n as usize >= count {
        return Err(managed("System.ArgumentOutOfRangeException", "index"));
    }
    Ok(n as usize)
}
fn return_type(vm: &mut Runtime, e: &ExternalMethod) -> Result<TypeHandle> {
    vm.resolve_sig(
        e.assembly,
        &e.signature.return_type,
        &e.owner.generic_args,
        &e.method_args,
    )
}
fn parameter_type(vm: &mut Runtime, e: &ExternalMethod, index: usize) -> Result<TypeHandle> {
    let signature = match &e.signature.params[index] {
        TypeSig::ByRef(inner) => inner.as_ref(),
        other => other,
    };
    vm.resolve_sig(e.assembly, signature, &e.owner.generic_args, &e.method_args)
}
fn create_type(vm: &Runtime, ty: &TypeHandle) -> Result<(usize, Lane)> {
    let width = packed_width(&vm.base_type_name(ty)?)
        .ok_or_else(|| invalid("packed vector result type"))?;
    if ty.generic_args.len() != 1 {
        return Err(invalid("packed vector arity"));
    }
    Ok((width, lane_type(vm, &ty.generic_args[0])?))
}
fn populate(vm: &Runtime, view: &Slice, lane: Lane, count: usize) -> Result<[u64; 8]> {
    let values = read_slice(vm, view, count)?;
    let mut words = [0; 8];
    for (i, value) in values.iter().enumerate() {
        set(&mut words, i, lane, scalar_bits(vm, value, lane)?);
    }
    Ok(words)
}

fn reduction(
    lane: Lane,
    a: &[u64; 8],
    b: Option<&[u64; 8]>,
    start: usize,
    count: usize,
    explicit: bool,
) -> Result<u64> {
    let width = count * lane.bytes;
    if explicit && width > if b.is_some() { 8 } else { 16 } {
        let lower = reduction(lane, a, b, start, count / 2, true)?;
        let upper = reduction(lane, a, b, start + count / 2, count / 2, true)?;
        return binary(lane, "Add", lower, upper);
    }
    if explicit && b.is_some() && count == 1 {
        return binary(
            lane,
            "Multiply",
            get(a, start, lane),
            get(b.unwrap(), start, lane),
        );
    }
    let mut sum = 0;
    if explicit && b.is_some() {
        let b = b.unwrap();
        for i in (start..start + count).step_by(2) {
            let x = binary(lane, "Multiply", get(a, i, lane), get(b, i, lane))?;
            let y = binary(lane, "Multiply", get(a, i + 1, lane), get(b, i + 1, lane))?;
            sum = binary(lane, "Add", sum, binary(lane, "Add", x, y)?)?;
        }
    } else {
        for i in start..start + count {
            let n = get(a, i, lane);
            let n = if let Some(b) = b {
                binary(lane, "Multiply", n, get(b, i, lane))?
            } else {
                n
            };
            sum = binary(lane, "Add", sum, n)?;
        }
    }
    Ok(sum)
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    effective: &TypeHandle,
    p: &[String],
    result: &str,
) -> VmResult<Option<Value>> {
    let name = e.name.as_str();
    if name == "get_IsHardwareAccelerated" {
        return Ok(Some(Value::I32(0)));
    }
    if name == "get_IsSupported" {
        return Ok(Some(Value::I32(i32::from(
            effective.generic_args.len() == 1 && lane_type(vm, &effective.generic_args[0]).is_ok(),
        ))));
    }
    let receiver = if e.signature.has_this {
        Some(operand(vm, &args[0])?)
    } else {
        None
    };
    if receiver
        .as_ref()
        .is_some_and(|record| record.ty != *effective)
    {
        return Err(invalid("packed vector receiver identity").into());
    }
    for (i, parameter) in p.iter().enumerate() {
        if !parameter.ends_with('&')
            && (parameter.starts_with("System.Numerics.Vector`1[")
                || parameter.starts_with("System.Runtime.Intrinsics.Vector"))
        {
            let ty = parameter_type(vm, e, i)?;
            let record = operand(vm, &args[i + usize::from(e.signature.has_this)])?;
            if record.ty != ty {
                return Err(invalid("packed vector parameter identity").into());
            }
        }
    }
    if matches!(
        name,
        "get_Count" | "get_Zero" | "get_One" | "get_AllBitsSet"
    ) {
        let (width, lane) = create_type(vm, effective)?;
        charge(vm, width)?;
        if name == "get_Count" {
            return Ok(Some(Value::I32((width / lane.bytes) as i32)));
        }
        let mut words = [0; 8];
        for i in 0..width / lane.bytes {
            set(
                &mut words,
                i,
                lane,
                if name == "get_One" {
                    lane.one()
                } else if name == "get_AllBitsSet" {
                    lane.mask()
                } else {
                    0
                },
            );
        }
        return Ok(Some(packed_value(effective, width, words)));
    }
    if name == ".ctor" || name.starts_with("Create") {
        let ty = if name == ".ctor" {
            effective.clone()
        } else {
            return_type(vm, e)?
        };
        let (width, lane) = create_type(vm, &ty)?;
        charge(vm, width * 2)?;
        let values = &args[usize::from(e.signature.has_this)..];
        let count = width / lane.bytes;
        let mut words = [0; 8];
        if p[0].ends_with("[]")
            || p[0].starts_with("System.Span`1[")
            || p[0].starts_with("System.ReadOnlySpan`1[")
        {
            let element = if p[0] == "System.ReadOnlySpan`1[System.Byte]" {
                TypeHandle::builtin(5)
            } else {
                ty.generic_args[0].clone()
            };
            let input = slice(vm, &values[0], &element, values.get(1), false)?;
            if element == TypeHandle::builtin(5) && lane.token != 5 {
                for (i, value) in read_slice(vm, &input, width)?.iter().enumerate() {
                    words[i / 8] |= u64::from(value.as_i32()? as u8) << ((i % 8) * 8);
                }
            } else {
                words = populate(vm, &input, lane, count)?;
            }
        } else if p[0].starts_with("System.Runtime.Intrinsics.Vector") {
            let (_, half, left) = data(vm, &values[0])?;
            let (_, other, right) = data(vm, &values[1])?;
            if half != other || half * 2 != width {
                return Err(invalid("vector Create halves").into());
            }
            words[..half / 8].copy_from_slice(&left[..half / 8]);
            words[half / 8..width / 8].copy_from_slice(&right[..half / 8]);
        } else if values.len() == 1 {
            let value = scalar_bits(vm, &values[0], lane)?;
            for i in 0..if name.starts_with("CreateScalar") {
                1
            } else {
                count
            } {
                set(&mut words, i, lane, value);
            }
        } else {
            if values.len() != count {
                return Err(invalid("vector scalar lane count").into());
            }
            for (i, value) in values.iter().enumerate() {
                set(&mut words, i, lane, scalar_bits(vm, value, lane)?);
            }
        }
        let value = packed_value(&ty, width, words);
        if name == ".ctor" {
            write_receiver(vm, &args[0], value, &ty)?;
            return Ok(None);
        }
        return Ok(Some(value));
    }
    if let Some(record) = &receiver {
        let Data::Packed(width, words) = &record.data else {
            unreachable!()
        };
        let lane = lane_type(vm, &record.ty.generic_args[0])?;
        charge(vm, *width)?;
        match name {
            "get_Item" => {
                return Ok(Some(scalar_value(
                    lane,
                    get(words, index(&args[1], width / lane.bytes)?, lane),
                )))
            }
            "Equals" => {
                return Ok(Some(Value::I32(i32::from(
                    equal(vm, &args[0], &args[1])?.unwrap_or(false),
                ))))
            }
            "GetHashCode" => {
                return Ok(Some(
                    Value::I32(hash(vm, &record.ty, *width, words)? as i32),
                ))
            }
            "ToString" => {
                let format = text::arguments(vm, args, p, 1)?;
                let text = text::record(vm, record, &format)?;
                charge(vm, text.len())?;
                return Ok(Some(Value::Object(vm.string(&text)?)));
            }
            "CopyTo" | "TryCopyTo" => {
                let view = slice(vm, &args[1], &record.ty.generic_args[0], args.get(2), true)?;
                if name == "TryCopyTo" && view.length < width / lane.bytes {
                    return Ok(Some(Value::I32(0)));
                }
                let values = (0..width / lane.bytes)
                    .map(|i| scalar_value(lane, get(words, i, lane)))
                    .collect();
                write_slice(vm, &view, values)?;
                return Ok((name == "TryCopyTo").then_some(Value::I32(1)));
            }
            _ => return Err(unsupported(e)),
        }
    }
    if name == "LoadUnsafe" {
        let ty = return_type(vm, e)?;
        let (width, lane) = create_type(vm, &ty)?;
        let view = byref_slice(vm, &args[0], &ty.generic_args[0], args.get(1), false)?;
        charge(vm, width * 2)?;
        return Ok(Some(packed_value(
            &ty,
            width,
            populate(vm, &view, lane, width / lane.bytes)?,
        )));
    }
    // Fixed-field numerics can be safely converted to an explicitly sized packed value.
    if name == "AsVector128"
        && p.first()
            .is_some_and(|n| matches!(Fixed::from_name(n), Some(Fixed::V2 | Fixed::V3 | Fixed::V4)))
    {
        let kind = Fixed::from_name(&p[0]).unwrap();
        let data = fixed_operand(vm, &args[0], kind)?;
        let ty = return_type(vm, e)?;
        let (width, lane) = create_type(vm, &ty)?;
        let mut words = [0; 8];
        for i in 0..kind.count() {
            set(&mut words, i, lane, u64::from(data[i].to_bits()));
        }
        return Ok(Some(packed_value(&ty, width, words)));
    }
    let first = args
        .first()
        .ok_or_else(|| invalid("packed vector argument"))?;
    let (ty, width, a) = if matches!(name, "op_Multiply" | "Multiply")
        && !p[0].starts_with("System.Numerics.Vector")
        && !p[0].starts_with("System.Runtime.Intrinsics.Vector")
    {
        data(vm, &args[1])?
    } else {
        data(vm, first)?
    };
    let lane = lane_type(vm, &ty.generic_args[0])?;
    let count = width / lane.bytes;
    charge(vm, width * 2)?;
    if matches!(name, "CopyTo" | "TryCopyTo" | "StoreUnsafe") {
        let view = if name == "StoreUnsafe" {
            byref_slice(vm, &args[1], &ty.generic_args[0], args.get(2), true)?
        } else {
            slice(vm, &args[1], &ty.generic_args[0], args.get(2), true)?
        };
        if name == "TryCopyTo" && view.length < count {
            return Ok(Some(Value::I32(0)));
        }
        write_slice(
            vm,
            &view,
            (0..count)
                .map(|i| scalar_value(lane, get(&a, i, lane)))
                .collect(),
        )?;
        return Ok((name == "TryCopyTo").then_some(Value::I32(1)));
    }
    if matches!(name, "ToScalar" | "GetElement") {
        let i = if name == "ToScalar" {
            0
        } else {
            index(&args[1], count)?
        };
        return Ok(Some(scalar_value(lane, get(&a, i, lane))));
    }
    if name == "ExtractMostSignificantBits" {
        let mut bits = 0u64;
        for i in 0..count {
            bits |= ((get(&a, i, lane) >> (lane.bytes * 8 - 1)) & 1) << i;
        }
        return Ok(Some(if result == "System.UInt64" {
            Value::I64(bits as i64)
        } else {
            Value::I32(bits as i32)
        }));
    }
    if matches!(name, "op_Equality" | "op_Inequality") {
        let (_, _, b) = data(vm, &args[1])?;
        let equal = equals(vm, &ty, width, &a, &b, false)?;
        return Ok(Some(Value::I32(i32::from(if name == "op_Equality" {
            equal
        } else {
            !equal
        }))));
    }
    if matches!(name, "AsVector2" | "AsVector3" | "AsVector4") {
        let kind =
            Fixed::from_name(result).ok_or_else(|| invalid("fixed vector reinterpret result"))?;
        let mut values = [0.0; 16];
        for i in 0..kind.count() {
            values[i] = f32::from_bits(get(&a, i, lane) as u32);
        }
        return Ok(Some(fixed_value(vm, kind, &values)));
    }
    if name == "Widen" && p.len() == 3
        || name == "Widen" && result.starts_with("System.ValueTuple`2[")
    {
        let tuple = if p.len() == 1 {
            Some(return_type(vm, e)?)
        } else {
            None
        };
        let target = if let Some(tuple) = &tuple {
            tuple.generic_args[0].clone()
        } else {
            parameter_type(vm, e, 1)?
        };
        let (_, wide) = create_type(vm, &target)?;
        let addresses = if p.len() == 3 {
            Some((
                output(vm, &args[1], &target)?,
                output(vm, &args[2], &target)?,
            ))
        } else {
            None
        };
        let mut halves = [[0; 8]; 2];
        for half in 0..2 {
            for i in 0..count / 2 {
                set(
                    &mut halves[half],
                    i,
                    wide,
                    convert_lane(lane, wide, get(&a, i + half * count / 2, lane)),
                );
            }
        }
        let lower = packed_value(&target, width, halves[0]);
        let upper = packed_value(&target, width, halves[1]);
        if let Some((a, b)) = addresses {
            vm.write_byref(&a, lower)?;
            vm.write_byref(&b, upper)?;
            return Ok(None);
        }
        return Ok(Some(vm.tuple_value(&tuple.unwrap(), &[lower, upper])?));
    }
    if matches!(name, "Sum" | "Dot") {
        let b = if name == "Dot" {
            Some(data(vm, &args[1])?.2)
        } else {
            None
        };
        let explicit = vm.base_type_name(&ty)? != "System.Numerics.Vector`1";
        let sum = reduction(lane, &a, b.as_ref(), 0, count, explicit)?;
        return Ok(Some(scalar_value(lane, sum)));
    }
    let compare = name.trim_end_matches("All").trim_end_matches("Any");
    if matches!(
        compare,
        "Equals" | "LessThan" | "GreaterThan" | "LessThanOrEqual" | "GreaterThanOrEqual"
    ) {
        let b = data(vm, &args[1])?.2;
        let mut any = false;
        let mut all = true;
        let mut words = [0; 8];
        for i in 0..count {
            let success = comparison(lane, compare, get(&a, i, lane), get(&b, i, lane));
            any |= success;
            all &= success;
            set(&mut words, i, lane, if success { lane.mask() } else { 0 });
        }
        if result == "System.Boolean" {
            return Ok(Some(Value::I32(i32::from(if name.ends_with("All") {
                all
            } else {
                any
            }))));
        }
        return Ok(Some(packed_value(&return_type(vm, e)?, width, words)));
    }
    let target = return_type(vm, e)?;
    let (target_width, target_lane) = create_type(vm, &target)?;
    let mut words = [0; 8];
    if name.starts_with("As") || name == "op_Explicit" || name.starts_with("ToVector") {
        let bytes = width.min(target_width);
        words[..bytes / 8].copy_from_slice(&a[..bytes / 8]);
    } else if name == "GetLower" || name == "GetUpper" {
        let start = if name == "GetUpper" {
            target_width / 8
        } else {
            0
        };
        words[..target_width / 8].copy_from_slice(&a[start..start + target_width / 8]);
    } else if name == "WithLower" || name == "WithUpper" {
        words = a;
        let (_, half, b) = data(vm, &args[1])?;
        let start = if name == "WithUpper" { half / 8 } else { 0 };
        words[start..start + half / 8].copy_from_slice(&b[..half / 8]);
    } else if name == "WithElement" {
        words = a;
        set(
            &mut words,
            index(&args[1], count)?,
            lane,
            scalar_bits(vm, &args[2], lane)?,
        );
    } else if name == "ConditionalSelect" {
        let b = data(vm, &args[1])?.2;
        let c = data(vm, &args[2])?.2;
        for i in 0..width / 8 {
            words[i] = (a[i] & b[i]) | (!a[i] & c[i]);
        }
    } else if matches!(
        name,
        "BitwiseAnd"
            | "BitwiseOr"
            | "Xor"
            | "AndNot"
            | "op_BitwiseAnd"
            | "op_BitwiseOr"
            | "op_ExclusiveOr"
    ) {
        let b = data(vm, &args[1])?.2;
        for i in 0..width / 8 {
            words[i] = match name {
                "BitwiseAnd" | "op_BitwiseAnd" => a[i] & b[i],
                "BitwiseOr" | "op_BitwiseOr" => a[i] | b[i],
                "Xor" | "op_ExclusiveOr" => a[i] ^ b[i],
                _ => a[i] & !b[i],
            };
        }
    } else if name == "OnesComplement" || name == "op_OnesComplement" {
        for i in 0..width / 8 {
            words[i] = !a[i];
        }
    } else if name == "op_UnaryPlus" {
        words = a;
    } else if matches!(
        name,
        "ShiftLeft"
            | "ShiftRightLogical"
            | "ShiftRightArithmetic"
            | "op_LeftShift"
            | "op_RightShift"
            | "op_UnsignedRightShift"
    ) {
        let shift = args[1].as_i32()? as u32 & (if lane.bytes == 8 { 63 } else { 31 });
        for i in 0..count {
            let n = get(&a, i, lane);
            let bits = match name {
                "ShiftLeft" | "op_LeftShift" => n.wrapping_shl(shift),
                "ShiftRightArithmetic" => lane.signed(n).wrapping_shr(shift) as u64,
                "op_RightShift" if lane.signed => lane.signed(n).wrapping_shr(shift) as u64,
                _ => n.wrapping_shr(shift),
            };
            set(&mut words, i, lane, bits);
        }
    } else if name == "Shuffle" {
        let (index_type, _, indices) = data(vm, &args[1])?;
        let index_lane = lane_type(vm, &index_type.generic_args[0])?;
        for i in 0..count {
            let index = get(&indices, i, index_lane);
            set(
                &mut words,
                i,
                lane,
                if index < count as u64 {
                    get(&a, index as usize, lane)
                } else {
                    0
                },
            );
        }
    } else if name.starts_with("ConvertTo")
        || matches!(name, "WidenLower" | "WidenUpper" | "Narrow")
    {
        let target_count = target_width / target_lane.bytes;
        let upper = name == "WidenUpper";
        let b = if name == "Narrow" {
            Some(data(vm, &args[1])?.2)
        } else {
            None
        };
        for i in 0..target_count {
            let n = if let Some(b) = &b {
                if i < count {
                    get(&a, i, lane)
                } else {
                    get(b, i - count, lane)
                }
            } else {
                get(&a, i + if upper { target_count } else { 0 }, lane)
            };
            set(
                &mut words,
                i,
                target_lane,
                convert_lane(lane, target_lane, n),
            );
        }
    } else {
        let operation = match name {
            "op_Addition" => "Add",
            "op_Subtraction" => "Subtract",
            "op_Multiply" => "Multiply",
            "op_Division" => "Divide",
            "op_UnaryNegation" => "Negate",
            other => other,
        };
        if matches!(
            operation,
            "Add" | "Subtract" | "Multiply" | "Divide" | "Min" | "Max"
        ) {
            let (a, b) = if !p[0].starts_with("System.Numerics.Vector")
                && !p[0].starts_with("System.Runtime.Intrinsics.Vector")
            {
                let scalar = scalar_bits(vm, &args[0], lane)?;
                let mut left = [0; 8];
                for i in 0..count {
                    set(&mut left, i, lane, scalar);
                }
                (left, a)
            } else if p[1].starts_with("System.Numerics.Vector")
                || p[1].starts_with("System.Runtime.Intrinsics.Vector")
            {
                (a, data(vm, &args[1])?.2)
            } else {
                let scalar = scalar_bits(vm, &args[1], lane)?;
                let mut right = [0; 8];
                for i in 0..count {
                    set(&mut right, i, lane, scalar);
                }
                (a, right)
            };
            for i in 0..count {
                set(
                    &mut words,
                    i,
                    lane,
                    binary(lane, operation, get(&a, i, lane), get(&b, i, lane))?,
                );
            }
        } else if matches!(
            operation,
            "Abs" | "Negate" | "Sqrt" | "SquareRoot" | "Ceiling" | "Floor"
        ) {
            for i in 0..count {
                set(
                    &mut words,
                    i,
                    lane,
                    unary(lane, operation, get(&a, i, lane))?,
                );
            }
        } else {
            return Err(unsupported(e));
        }
    }
    Ok(Some(packed_value(&target, target_width, words)))
}
