//! System.Random for the explicitly selected .NET 8 intrinsic profile.
//!
//! Seeded sequence and derived-class dispatch follow the MIT-licensed .NET
//! 8.0.22 implementation retained in validation/dev28/random-source. The
//! subtractive generator retains its historical wrapping initialization.
//! Xoshiro256** is by David Blackman and Sebastiano Vigna (CC0). Every state
//! word is managed data; Shared has one state object per managed thread.
use super::*;

const RANDOM: &str = "System.Random";
const SHARED_TYPE: &str = "System.Random+ThreadSafeRandom";
const MODE: u32 = 0xfcc9_0001;
const STATE: u32 = 0xfcc9_0002;
const SEED: u32 = 0xfcc9_0003;
const INDEX: u32 = 0xfcc9_0004;
const PARTNER: u32 = 0xfcc9_0005;
const WORD: u32 = 0xfcc9_0010;
const SHARED: u32 = 0xfcc9_0020;
const THREAD_STATE: u32 = 0xfcc9_0021;
const SEEDED: i32 = 1;
const DERIVED: i32 = 2;
const XOSHIRO: i32 = 3;
const THREAD_SAFE: i32 = 4;

fn work(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(
            u64::try_from(count)
                .map_err(|_| Error::ResourceLimit("Random work overflow".into()))?,
        )
        .ok_or_else(|| Error::ResourceLimit("Random work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit("Random execution budget".into()));
    }
    Ok(())
}
fn parameter(vm: &mut Runtime, kind: &str, name: &str) -> Trap {
    vm.completion_parameter_error(kind, name)
}
fn missing() -> Trap {
    managed(
        "System.MissingMethodException",
        "Random member signature does not match its declaration.",
    )
    .into()
}
fn get(vm: &Runtime, object: ObjectRef, token: u32) -> Result<Value> {
    match vm.heap.get(object)? {
        ObjectData::Instance { ty, fields } => fields
            .get(&FieldHandle::new(usize::MAX, token, ty.clone()))
            .cloned()
            .ok_or_else(|| invalid("Random instance has not been initialized")),
        _ => Err(invalid("Random receiver must be an instance")),
    }
}
fn put(vm: &mut Runtime, object: ObjectRef, token: u32, value: Value) -> Result<()> {
    match vm.heap.get_mut(object)? {
        ObjectData::Instance { ty, fields } => {
            fields.insert(FieldHandle::new(usize::MAX, token, ty.clone()), value);
            Ok(())
        }
        _ => Err(invalid("Random receiver must be an instance")),
    }
}
fn mode(vm: &Runtime, object: ObjectRef) -> Result<i32> {
    get(vm, object, MODE)?.as_i32()
}
fn initialize_compat(vm: &mut Runtime, object: ObjectRef) -> Result<()> {
    if !matches!(get(vm, object, STATE)?, Value::Null) {
        return Ok(());
    }
    work(vm, 280)?;
    let seed = get(vm, object, SEED)?.as_i32()?;
    let subtraction = if seed == i32::MIN {
        i32::MAX
    } else {
        seed.abs()
    };
    let mut words = [0i32; 56];
    let mut mj = 161_803_398i32.wrapping_sub(subtraction);
    words[55] = mj;
    let mut mk = 1i32;
    let mut at = 0;
    for _ in 1..55 {
        at += 21;
        if at >= 55 {
            at -= 55;
        }
        words[at] = mk;
        mk = mj.wrapping_sub(mk);
        if mk < 0 {
            mk = mk.wrapping_add(i32::MAX);
        }
        mj = words[at];
    }
    for _ in 1..5 {
        for i in 1..56 {
            let mut n = i + 30;
            if n >= 55 {
                n -= 55;
            }
            words[i] = words[i].wrapping_sub(words[1 + n]);
            if words[i] < 0 {
                words[i] = words[i].wrapping_add(i32::MAX);
            }
        }
    }
    let element = TypeHandle::builtin(8);
    vm.heap
        .check_array_allocation_for_type(&element, 56, 1, &Value::I32(0))?;
    let state = vm.make_array(element, words.into_iter().map(Value::I32).collect())?;
    put(vm, object, STATE, Value::Object(state))?;
    put(vm, object, INDEX, Value::I32(0))?;
    put(vm, object, PARTNER, Value::I32(21))
}
fn compat_next(vm: &mut Runtime, object: ObjectRef) -> Result<i32> {
    initialize_compat(vm, object)?;
    work(vm, 1)?;
    let i = get(vm, object, INDEX)?.as_i32()? as usize % 55 + 1;
    let j = get(vm, object, PARTNER)?.as_i32()? as usize % 55 + 1;
    let state = get(vm, object, STATE)?.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get_mut(state)? else {
        return Err(invalid("Random seed storage is not an array"));
    };
    if elements.len() != 56 {
        return Err(invalid("Random seed storage length"));
    }
    let mut result = elements.at(i).as_i32()?.wrapping_sub(elements.at(j).as_i32()?);
    if result == i32::MAX {
        result -= 1;
    }
    if result < 0 {
        result = result.wrapping_add(i32::MAX);
    }
    elements.set(i, Value::I32(result))?;
    put(vm, object, INDEX, Value::I32(i as i32))?;
    put(vm, object, PARTNER, Value::I32(j as i32))?;
    Ok(result)
}
fn initialize_xoshiro(vm: &mut Runtime, object: ObjectRef) -> VmResult<()> {
    let mut bytes = [0u8; 32];
    loop {
        work(vm, 32)?;
        cryptography::fill_os_random(&mut bytes)?;
        if bytes.iter().any(|b| *b != 0) {
            break;
        }
    }
    for (i, part) in bytes.chunks_exact(8).enumerate() {
        put(
            vm,
            object,
            WORD + i as u32,
            Value::I64(u64::from_le_bytes(part.try_into().unwrap()) as i64),
        )?;
    }
    put(vm, object, MODE, Value::I32(XOSHIRO))?;
    Ok(())
}
fn new_state(vm: &mut Runtime) -> VmResult<ObjectRef> {
    let ty = vm.builtin_type("System.Random+XoshiroImpl");
    let object = vm.heap.allocate(ObjectData::Instance {
        ty,
        fields: crate::value::FieldMap::new(),
    })?;
    let _root = vm.heap.root(object)?;
    initialize_xoshiro(vm, object)?;
    Ok(object)
}
fn shared(vm: &mut Runtime) -> Result<Value> {
    let owner = vm.builtin_type(RANDOM);
    let key = FieldHandle::new(usize::MAX, SHARED, owner);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    let ty = vm.builtin_type(SHARED_TYPE);
    let object = vm.heap.allocate(ObjectData::Instance {
        ty,
        fields: crate::value::FieldMap::new(),
    })?;
    put(vm, object, MODE, Value::I32(THREAD_SAFE))?;
    let value = Value::Object(object);
    vm.statics.insert(key, value.clone());
    Ok(value)
}
fn state_receiver(vm: &mut Runtime, object: ObjectRef) -> VmResult<ObjectRef> {
    if mode(vm, object)? != THREAD_SAFE {
        return Ok(object);
    }
    let owner = vm.builtin_type(RANDOM);
    let key = FieldHandle::new(usize::MAX, THREAD_STATE, owner);
    let thread = vm.thread_id;
    if let Some(value) = vm
        .thread_statics
        .get(&thread)
        .and_then(|fields| fields.get(&key))
    {
        return Ok(value.as_object()?);
    }
    let object = new_state(vm)?;
    vm.thread_statics
        .entry(thread)
        .or_default()
        .insert(key, Value::Object(object));
    Ok(object)
}
fn xoshiro_next(vm: &mut Runtime, object: ObjectRef) -> Result<u64> {
    work(vm, 1)?;
    let mut s = [0u64; 4];
    for (i, word) in s.iter_mut().enumerate() {
        *word = get(vm, object, WORD + i as u32)?.as_i64()? as u64;
    }
    let result = s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
    let t = s[1] << 17;
    s[2] ^= s[0];
    s[3] ^= s[1];
    s[1] ^= s[2];
    s[0] ^= s[3];
    s[2] ^= t;
    s[3] = s[3].rotate_left(45);
    for (i, word) in s.into_iter().enumerate() {
        put(vm, object, WORD + i as u32, Value::I64(word as i64))?;
    }
    Ok(result)
}
fn virtual_call(
    vm: &mut Runtime,
    object: ObjectRef,
    name: &str,
    parameters: Vec<TypeSig>,
    result: TypeSig,
    arguments: &[Value],
) -> VmResult<Value> {
    let owner = vm.builtin_type(RANDOM);
    let target = CallTarget::External(std::sync::Arc::new(ExternalMethod {
        owner,
        name: name.into(),
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            params: parameters,
            return_type: result,
            calling_convention: 0,
            sentinel: None,
        },
        assembly: 0,
        method_args: vec![],
        method_token: None,
    }));
    let receiver = Value::Object(object);
    let target = vm.virtual_target(target, &receiver)?;
    let mut args = Vec::with_capacity(arguments.len() + 1);
    args.push(receiver);
    args.extend_from_slice(arguments);
    vm.invoke_target(target, args)?
        .ok_or_else(|| invalid("Random virtual call returned no value").into())
}
fn sample(vm: &mut Runtime, object: ObjectRef, derived: bool) -> VmResult<f64> {
    initialize_compat(vm, object)?;
    if derived {
        return Ok(virtual_call(vm, object, "Sample", vec![], TypeSig::R8, &[])?.as_f64()?);
    }
    Ok(f64::from(compat_next(vm, object)?) * (1.0 / f64::from(i32::MAX)))
}
fn bounded32(vm: &mut Runtime, object: ObjectRef, bound: u32) -> Result<u32> {
    loop {
        let product = u64::from(bound) * (xoshiro_next(vm, object)? >> 32);
        let low = product as u32;
        if low >= bound || low >= bound.wrapping_neg() % bound {
            return Ok((product >> 32) as u32);
        }
    }
}
fn bounded64(vm: &mut Runtime, object: ObjectRef, bound: u64) -> Result<u64> {
    loop {
        let product = u128::from(bound) * u128::from(xoshiro_next(vm, object)?);
        let low = product as u64;
        if low >= bound || low >= bound.wrapping_neg() % bound {
            return Ok((product >> 64) as u64);
        }
    }
}
fn next32(vm: &mut Runtime, object: ObjectRef, values: &[Value]) -> VmResult<i32> {
    if values.len() == 1 && values[0].as_i32()? < 0 {
        return Err(parameter(
            vm,
            "System.ArgumentOutOfRangeException",
            "maxValue",
        ));
    }
    let (minimum, maximum) = match values {
        [] => (0, i32::MAX),
        [maximum] => (0, maximum.as_i32()?),
        [minimum, maximum] => (minimum.as_i32()?, maximum.as_i32()?),
        _ => return Err(missing()),
    };
    if minimum > maximum {
        return Err(parameter(
            vm,
            "System.ArgumentOutOfRangeException",
            "minValue",
        ));
    }
    let state = state_receiver(vm, object)?;
    let kind = mode(vm, state)?;
    if kind == XOSHIRO {
        if values.is_empty() {
            loop {
                let n = xoshiro_next(vm, state)? >> 33;
                if n != i32::MAX as u64 {
                    return Ok(n as i32);
                }
            }
        }
        return Ok(
            (bounded32(vm, state, maximum.wrapping_sub(minimum) as u32)? as i32)
                .wrapping_add(minimum),
        );
    }
    if values.is_empty() {
        return Ok(compat_next(vm, state)?);
    }
    let range = i64::from(maximum) - i64::from(minimum);
    if range <= i64::from(i32::MAX) {
        let scaled = sample(vm, state, kind == DERIVED)? * range as f64;
        // Preserve the selected CoreCLR 8 intrinsic's conversion even when
        // a derived Sample returns NaN, infinity, or an out-of-range value.
        // General unchecked IL conversions have their own ECMA policy.
        let value = if scaled >= i32::MIN as f64 && scaled < 2_147_483_648.0 {
            scaled as i32
        } else {
            i32::MIN
        };
        return Ok(value.wrapping_add(minimum));
    }
    let mut value = compat_next(vm, state)?;
    if compat_next(vm, state)? % 2 == 0 {
        value = -value;
    }
    let fraction = (f64::from(value) + f64::from(i32::MAX - 1)) / 4_294_967_293.0;
    Ok(((fraction * range as f64) as i64 + i64::from(minimum)) as i32)
}
fn compat_u64(vm: &mut Runtime, object: ObjectRef, derived: bool) -> VmResult<u64> {
    let mut pieces = [0u64; 3];
    for (i, maximum) in [1 << 22, 1 << 22, 1 << 20].into_iter().enumerate() {
        pieces[i] = if derived {
            virtual_call(
                vm,
                object,
                "Next",
                vec![TypeSig::I4],
                TypeSig::I4,
                &[Value::I32(maximum)],
            )?
            .as_i32()? as u32 as u64
        } else {
            next32(vm, object, &[Value::I32(maximum)])? as u32 as u64
        };
    }
    Ok(pieces[0] | pieces[1] << 22 | pieces[2] << 44)
}
fn next64(vm: &mut Runtime, object: ObjectRef, values: &[Value]) -> VmResult<i64> {
    if values.len() == 1 && values[0].as_i64()? < 0 {
        return Err(parameter(
            vm,
            "System.ArgumentOutOfRangeException",
            "maxValue",
        ));
    }
    let (minimum, maximum) = match values {
        [] => (0, i64::MAX),
        [maximum] => (0, maximum.as_i64()?),
        [minimum, maximum] => (minimum.as_i64()?, maximum.as_i64()?),
        _ => return Err(missing()),
    };
    if minimum > maximum {
        return Err(parameter(
            vm,
            "System.ArgumentOutOfRangeException",
            "minValue",
        ));
    }
    let state = state_receiver(vm, object)?;
    let kind = mode(vm, state)?;
    if values.is_empty() {
        if kind != XOSHIRO {
            initialize_compat(vm, state)?;
        }
        loop {
            let n = if kind == XOSHIRO {
                xoshiro_next(vm, state)?
            } else {
                compat_u64(vm, state, kind == DERIVED)?
            } >> 1;
            if n != i64::MAX as u64 {
                return Ok(n as i64);
            }
        }
    }
    let range = maximum.wrapping_sub(minimum) as u64;
    if kind == XOSHIRO {
        return Ok((bounded64(vm, state, range)? as i64).wrapping_add(minimum));
    }
    if range <= 1 {
        return Ok(minimum);
    }
    initialize_compat(vm, state)?;
    let bits = 64 - (range - 1).leading_zeros();
    loop {
        let n = compat_u64(vm, state, kind == DERIVED)? >> (64 - bits);
        if n < range {
            return Ok((n as i64).wrapping_add(minimum));
        }
    }
}
fn floating(
    vm: &mut Runtime,
    object: ObjectRef,
    single: bool,
    base_sample: bool,
) -> VmResult<Value> {
    let state = state_receiver(vm, object)?;
    let kind = mode(vm, state)?;
    if kind == XOSHIRO {
        if base_sample {
            return Err(managed(
                "System.NotSupportedException",
                "Specified method is not supported.",
            )
            .into());
        }
        let raw = xoshiro_next(vm, state)?;
        return Ok(if single {
            Value::F32((raw >> 40) as f32 * (1.0 / (1u32 << 24) as f32))
        } else {
            Value::F64((raw >> 11) as f64 * (1.0 / (1u64 << 53) as f64))
        });
    }
    loop {
        // Meter rejected values too: a guest override may return 1 forever.
        work(vm, 1)?;
        let value = sample(vm, state, kind == DERIVED && !base_sample)?;
        if !single {
            return Ok(Value::F64(value));
        }
        let value = value as f32;
        if value < 1.0 {
            return Ok(Value::F32(value));
        }
    }
}
fn byte_buffer(vm: &mut Runtime, object: ObjectRef, value: &Value, is_span: bool) -> VmResult<()> {
    let mut span_ty = vm.builtin_type("System.Span`1");
    span_ty.generic_args = (vec![TypeHandle::builtin(5)]).into();
    let span = if is_span {
        vm.deref(value)?
    } else {
        if matches!(value, Value::Null) {
            return Err(parameter(vm, "System.ArgumentNullException", "buffer"));
        }
        vm.span_from_array(&span_ty, value.clone(), 0, None)?
    };
    vm.span_validate(&span)?;
    let (ty, _, _, length) = vm.span_parts(&span)?;
    if ty != span_ty {
        return Err(missing());
    }
    let _root = vm.span_root(&span)?;
    work(vm, length as usize)?;
    let state = state_receiver(vm, object)?;
    let kind = mode(vm, state)?;
    if kind != XOSHIRO {
        initialize_compat(vm, state)?;
    }
    let mut next = [0u8; 8];
    for index in 0..length {
        let value = if kind == XOSHIRO {
            if index % 8 == 0 {
                next = xoshiro_next(vm, state)?.to_ne_bytes();
            }
            i32::from(next[index as usize % 8])
        } else if kind == DERIVED && is_span {
            virtual_call(vm, object, "Next", vec![], TypeSig::I4, &[])?.as_i32()? & 255
        } else {
            compat_next(vm, state)? & 255
        };
        vm.span_write_values(&span, index as usize, &[Value::I32(value)])?;
    }
    Ok(())
}
fn generic(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
    ret: &str,
) -> VmResult<Option<Value>> {
    if e.method_args.len() != 1 || e.signature.generic_arity != 1 {
        return Err(missing());
    }
    // MemberRefs bind to the generic declaration, not a substituted overload
    // with the same resulting TypeHandles. A concrete int[] declaration must
    // not borrow GetItems<T>(T[], int) after MethodSpec substitution.
    let array_slot = |signature: &TypeSig| {
        matches!(signature,
        TypeSig::SzArray(element) if **element == TypeSig::MVar(0))
    };
    let span_slot = |signature: &TypeSig| {
        matches!(signature,
        TypeSig::GenericInst { is_value_type: true, args, .. } if args == &[TypeSig::MVar(0)])
    };
    let raw = &e.signature.params;
    let declared = match e.name.as_str() {
        "Shuffle" => {
            raw.len() == 1
                && (array_slot(&raw[0]) || span_slot(&raw[0]))
                && e.signature.return_type == TypeSig::Void
        }
        "GetItems" => {
            raw.len() == 2
                && ((array_slot(&raw[0]) || span_slot(&raw[0]))
                    && raw[1] == TypeSig::I4
                    && array_slot(&e.signature.return_type)
                    || span_slot(&raw[0])
                        && span_slot(&raw[1])
                        && e.signature.return_type == TypeSig::Void)
        }
        _ => false,
    };
    if !declared {
        return Err(missing());
    }
    let element = e.method_args[0].clone();
    let name = vm.type_name(&element)?;
    let mut read_ty = vm.builtin_type("System.ReadOnlySpan`1");
    read_ty.generic_args = (vec![element.clone()]).into();
    let mut write_ty = vm.builtin_type("System.Span`1");
    write_ty.generic_args = (vec![element.clone()]).into();
    let read_name = vm.type_name(&read_ty)?;
    let write_name = vm.type_name(&write_ty)?;
    let array_name = format!("{name}[]");
    let object = args[0].as_object()?;
    if e.name == "Shuffle"
        && ret == "System.Void"
        && (p == [array_name.clone()] || p == [write_name.clone()])
    {
        let span = if p[0] == array_name {
            if matches!(args[1], Value::Null) {
                return Err(parameter(vm, "System.ArgumentNullException", "values"));
            }
            vm.span_from_array(&write_ty, args[1].clone(), 0, None)?
        } else {
            vm.deref(&args[1])?
        };
        vm.span_validate(&span)?;
        let (actual, _, _, length) = vm.span_parts(&span)?;
        if actual != write_ty {
            return Err(missing());
        }
        let _root = vm.span_root(&span)?;
        work(vm, length as usize)?;
        for i in 0..length.saturating_sub(1) {
            let j = virtual_call(
                vm,
                object,
                "Next",
                vec![TypeSig::I4, TypeSig::I4],
                TypeSig::I4,
                &[Value::I32(i), Value::I32(length)],
            )?
            .as_i32()?;
            if i != j {
                let left = vm.read_byref(&vm.span_element_address(&span, i)?)?;
                let right = vm.read_byref(&vm.span_element_address(&span, j)?)?;
                vm.span_write_values(&span, i as usize, &[right])?;
                vm.span_write_values(&span, j as usize, &[left])?;
            }
        }
        return Ok(None);
    }
    if e.name != "GetItems" || p.len() != 2 {
        return Err(missing());
    }
    let allocated = p[1] == "System.Int32" && ret == array_name;
    let inplace = p == [read_name.clone(), write_name.clone()] && ret == "System.Void";
    if !(allocated && (p[0] == array_name || p[0] == read_name) || inplace) {
        return Err(missing());
    }
    let choices = if p[0] == array_name {
        if matches!(args[1], Value::Null) {
            return Err(parameter(vm, "System.ArgumentNullException", "choices"));
        }
        vm.span_from_array(&read_ty, args[1].clone(), 0, None)?
    } else {
        vm.deref(&args[1])?
    };
    vm.span_validate(&choices)?;
    let (actual, _, _, choice_count) = vm.span_parts(&choices)?;
    if actual != read_ty {
        return Err(missing());
    }
    let _choices = vm.span_root(&choices)?;
    let (destination, output) = if allocated {
        let length = args[2].as_i32()?;
        if length < 0 {
            return Err(parameter(
                vm,
                "System.ArgumentOutOfRangeException",
                "length",
            ));
        }
        work(vm, length as usize)?;
        let zero = vm.default_value(&element)?;
        vm.heap
            .check_array_allocation_for_type(&element, length as usize, 1, &zero)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(length as usize)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        values.resize(length as usize, zero);
        let output = Value::Object(vm.make_array(element, values)?);
        (
            vm.span_from_array(&write_ty, output.clone(), 0, None)?,
            Some(output),
        )
    } else {
        (vm.deref(&args[2])?, None)
    };
    vm.span_validate(&destination)?;
    let (actual, _, _, length) = vm.span_parts(&destination)?;
    if actual != write_ty {
        return Err(missing());
    }
    let _destination = vm.span_root(&destination)?;
    if choice_count == 0 {
        return Err(parameter(vm, "System.ArgumentException", "choices"));
    }
    work(vm, length as usize)?;
    for i in 0..length {
        let index = virtual_call(
            vm,
            object,
            "Next",
            vec![TypeSig::I4],
            TypeSig::I4,
            &[Value::I32(choice_count)],
        )?
        .as_i32()?;
        // Read after the callback and each prior write. Overlapping choices
        // and destination intentionally observe updates, just like CLR spans.
        let value = vm.read_byref(&vm.span_element_address(&choices, index)?)?;
        vm.span_write_values(&destination, i as usize, &[value])?;
    }
    Ok(output)
}
pub(super) fn signature_encoding(
    vm: &mut Runtime,
    e: &ExternalMethod,
    signature: &TypeSig,
) -> Result<bool> {
    match signature {
        TypeSig::Class(_) | TypeSig::ValueType(_) => {
            let ty =
                vm.resolve_sig(e.assembly, signature, &e.owner.generic_args, &e.method_args)?;
            Ok(vm.is_value_type(&ty)? == matches!(signature, TypeSig::ValueType(_)))
        }
        TypeSig::GenericInst {
            is_value_type,
            args,
            ..
        } => {
            let ty =
                vm.resolve_sig(e.assembly, signature, &e.owner.generic_args, &e.method_args)?;
            if vm.is_value_type(&ty)? != *is_value_type {
                return Ok(false);
            }
            for arg in args {
                if !signature_encoding(vm, e, arg)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        TypeSig::SzArray(inner) | TypeSig::ByRef(inner) | TypeSig::Ptr(inner) => {
            signature_encoding(vm, e, inner)
        }
        _ => Ok(true),
    }
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let owner = match vm.base_type_name(&e.owner) {
        Ok(name) => name,
        Err(error) => return Some(Err(error.into())),
    };
    if !matches!(owner.as_str(), RANDOM | SHARED_TYPE) {
        return None;
    }
    Some((|| {
        if !e.owner.generic_args.is_empty()
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
        {
            return Err(missing());
        }
        for signature in e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
        {
            if !signature_encoding(vm, e, signature)? {
                return Err(missing());
            }
        }
        let p = vm.external_key(e)?.parameter_types.clone();
        let ret_ty = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &e.method_args)?;
        let ret = vm.type_name(&ret_ty)?;
        if !e.signature.has_this {
            if owner == RANDOM
                && e.name == "get_Shared"
                && p.is_empty()
                && ret == RANDOM
                && e.signature.generic_arity == 0
                && e.method_args.is_empty()
            {
                return Ok(Some(shared(vm)?));
            }
            return Err(missing());
        }
        if matches!(e.name.as_str(), "GetItems" | "Shuffle") {
            return generic(vm, e, args, &p, &ret);
        }
        if e.signature.generic_arity != 0 || !e.method_args.is_empty() {
            return Err(missing());
        }
        let object = args[0].as_object()?;
        if e.name == ".ctor"
            && owner == RANDOM
            && ret == "System.Void"
            && (p.is_empty() || p == ["System.Int32"])
        {
            let actual = vm.value_type(&args[0])?;
            if actual == e.owner && p.is_empty() {
                initialize_xoshiro(vm, object)?;
                return Ok(None);
            }
            let seed = if p.is_empty() {
                let shared = shared(vm)?.as_object()?;
                next32(vm, shared, &[])?
            } else {
                args[1].as_i32()?
            };
            let kind = if actual == e.owner { SEEDED } else { DERIVED };
            put(vm, object, MODE, Value::I32(kind))?;
            put(vm, object, SEED, Value::I32(seed))?;
            put(vm, object, STATE, Value::Null)?;
            if kind == SEEDED {
                initialize_compat(vm, object)?;
            }
            return Ok(None);
        }
        match e.name.as_str() {
            "Next"
                if ret == "System.Int32"
                    && p.len() <= 2
                    && p.iter().all(|v| v == "System.Int32") =>
            {
                Ok(Some(Value::I32(next32(vm, object, &args[1..])?)))
            }
            "NextInt64"
                if ret == "System.Int64"
                    && p.len() <= 2
                    && p.iter().all(|v| v == "System.Int64") =>
            {
                Ok(Some(Value::I64(next64(vm, object, &args[1..])?)))
            }
            "NextDouble" | "Sample" if ret == "System.Double" && p.is_empty() => {
                Ok(Some(floating(vm, object, false, e.name == "Sample")?))
            }
            "NextSingle" if ret == "System.Single" && p.is_empty() => {
                Ok(Some(floating(vm, object, true, false)?))
            }
            "NextBytes"
                if ret == "System.Void"
                    && (p == ["System.Byte[]"] || p == ["System.Span`1[System.Byte]"]) =>
            {
                byte_buffer(vm, object, &args[1], p[0] != "System.Byte[]")?;
                Ok(None)
            }
            _ => Err(missing()),
        }
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/Dev28RandomFixture.dll");

    #[test]
    fn rejected_guest_samples_and_huge_results_honor_the_execution_budget() {
        for stress in [false, true] {
            for method in ["ResourceInfinite", "ResourceHugeArray"] {
                let mut vm = Runtime::with_config(RuntimeConfig {
                    gc_stress: stress,
                    max_steps: Some(5000),
                    ..Default::default()
                });
                let assembly = vm.load_assembly(FIXTURE).unwrap();
                let error = vm
                    .invoke_static(assembly, "Dev28RandomFixtures.Cases", method, &[])
                    .unwrap_err();
                assert!(
                    matches!(error, Error::ResourceLimit(_)),
                    "{method}: {error:?}"
                );
                assert!(vm.frames.is_empty());
                assert!(vm.transient_roots.is_empty());
                assert_eq!(vm.heap.stats().root_registrations, 0);
                let result = vm
                    .invoke_static(assembly, "Dev28RandomFixtures.Cases", "ResourceSeed", &[])
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    vm.get_string(result.as_object().unwrap()).unwrap(),
                    "534011718"
                );
            }
        }
    }

    #[test]
    fn independent_seed_state_is_collected_while_shared_state_remains_rooted() {
        let mut vm = Runtime::new();
        let ty = vm.builtin_type(RANDOM);
        let object = vm.new_object(&ty).unwrap();
        put(&mut vm, object, MODE, Value::I32(SEEDED)).unwrap();
        put(&mut vm, object, SEED, Value::I32(42)).unwrap();
        put(&mut vm, object, STATE, Value::Null).unwrap();
        let held = vm.heap.root(object).unwrap();
        initialize_compat(&mut vm, object).unwrap();
        let array = get(&vm, object, STATE).unwrap().as_object().unwrap();
        let shared = shared(&mut vm).unwrap().as_object().unwrap();
        let shared_state = state_receiver(&mut vm, shared).unwrap();
        vm.transient_roots.clear();
        vm.collect_garbage().unwrap();
        assert!(vm.heap.is_live(object) && vm.heap.is_live(array));
        assert!(vm.heap.is_live(shared) && vm.heap.is_live(shared_state));
        drop(held);
        vm.collect_garbage().unwrap();
        assert!(!vm.heap.is_live(object) && !vm.heap.is_live(array));
        assert!(vm.heap.is_live(shared) && vm.heap.is_live(shared_state));
        assert_eq!(vm.heap.stats().root_registrations, 0);
    }
}
