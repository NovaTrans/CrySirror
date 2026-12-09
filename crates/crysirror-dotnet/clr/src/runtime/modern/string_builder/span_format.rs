//! Real managed ISpanFormattable calls. The destination is an ordinary traced
//! Char array view, including the builder's actual current chunk where required.
use super::*;

pub(super) fn supported(vm: &mut Runtime, value: &Value,
    declared: &TypeHandle) -> Result<bool> {
    let value = vm.deref(value)?;
    if matches!(value, Value::Null) { return Ok(false); }
    let actual =
        match &value {
            Value::Object(object) =>
                vm.object_type_data(vm.heap.get(*object)?),
            Value::Struct(record) => record.ty.clone(),
            _ => declared.clone(),
        };
    // Intrinsic value formatting already owns its exact numeric/date conversion;
    // the observable TryFormat interface path here is for managed implementations.
    if actual.is_builtin() || vm.enum_storage_type(&actual)?.is_some() {
        return Ok(false);
    }
    let interface = vm.builtin_type("System.ISpanFormattable");
    vm.type_assignable(&actual, &interface)
}

fn attempt(vm: &mut Runtime, value: Value, ty: &TypeHandle,
    format: Option<&[u16]>, provider: &Value, destination: Value)
    -> VmResult<Option<i32>> {
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend([value.clone(), destination.clone(),
                provider.clone()]);
    let result =
        (||
                    {
                        work(vm, 1)?;
                        let value = object_argument(vm, value, ty)?;
                        let mut span_type = vm.builtin_type("System.Span`1");
                        span_type.generic_args = (vec![TypeHandle::builtin(3)]).into();
                        let mut format_type =
                            vm.builtin_type("System.ReadOnlySpan`1");
                        format_type.generic_args = (vec![TypeHandle::builtin(3)]).into();
                        let format =
                            if let Some(text) = format {
                                let owner = Value::Object(vm.string_utf16(text.to_vec())?);
                                vm.transient_roots.push(owner.clone());
                                vm.span_view(&format_type, owner, 0, text.len() as i32)
                            } else { vm.span_view(&format_type, Value::Null, 0, 0) };
                        let count =
                            array(vm, TypeHandle::builtin(8), vec![Value::I32(0)])?;
                        vm.transient_roots.push(Value::Object(count));
                        let provider_type =
                            vm.builtin_type("System.IFormatProvider");
                        let method =
                            ExternalMethod {
                                owner: vm.builtin_type("System.ISpanFormattable"),
                                name: "TryFormat".into(),
                                signature: MethodSig {
                                    has_this: true,
                                    explicit_this: false,
                                    generic_arity: 0,
                                    params: vec![TypeSig::MVar(0),
                                        TypeSig::ByRef(Box::new(TypeSig::I4)), TypeSig::MVar(1),
                                        TypeSig::MVar(2)],
                                    return_type: TypeSig::Bool,
                                    calling_convention: 0,
                                    sentinel: None,
                                },
                                assembly: usize::MAX,
                                method_args: vec![span_type, format_type, provider_type],
                                method_token: None,
                            };
                        let mut target =
                            vm.virtual_target(CallTarget::External(std::sync::Arc::new(method)), &value)?;
                        let receiver =
                            match &mut target {
                                CallTarget::Managed(method) => {
                                    method.method_args.clear();
                                    let actual = vm.value_type(&value)?;
                                    if vm.is_value_type(&actual)? {
                                        Value::ByRef(ManagedByRef::Boxed(value.as_object()?))
                                    } else { value }
                                }
                                _ =>
                                    return Err(Error::Unsupported("StringBuilder could not resolve the managed ISpanFormattable slot".into()).into()),
                            };
                        let succeeded =
                            vm.invoke_target(target,
                                                        vec![receiver, destination,
                                                            Value::ByRef(ManagedByRef::ArrayElement
                                                            { array: count, index: 0 }), format,
                                                            provider.clone()])?.ok_or_else(||
                                                    invalid("ISpanFormattable.TryFormat returned void"))?.as_i32()?
                                != 0;
                        let ObjectData::Array { elements, .. } =
                            vm.heap.get(count)? else { unreachable!() };
                        Ok(if succeeded {
                                Some(elements.at(0).as_i32()?)
                            } else { None })
                    })();
    vm.transient_roots.truncate(mark);
    result
}

pub(super) fn builder(vm: &mut Runtime, object: ObjectRef, value: Value,
    ty: &TypeHandle, format: Option<&[u16]>, provider: &Value)
    -> VmResult<Option<usize>> {
    let state = read(vm, object)?;
    let tail = state.chunks.last().unwrap();
    let mut span_type = vm.builtin_type("System.Span`1");
    span_type.generic_args = (vec![TypeHandle::builtin(3)]).into();
    let destination =
        vm.span_from_array(&span_type,
                Value::Object(tail.buffer.ok_or_else(||
                                invalid("StringBuilder chunk buffer"))?),
                tail.data.len() as i32,
                Some((tail.capacity - tail.data.len()) as i32))?;
    let Some(written) =
        attempt(vm, value, ty, format, provider,
                destination)? else { return Ok(None); };
    // Callbacks may append, clear, or replace the current buffer. CLR updates
    // the current chunk after the callback, and validates against its new space.
    let mut state = read(vm, object)?;
    let tail = state.chunks.last_mut().unwrap();
    if written < 0 || written as usize > tail.capacity - tail.data.len() {
        return Err(format_error());
    }
    let length = tail.data.len() + written as usize;
    let ObjectData::Array { elements, .. } =
        vm.heap.get(tail.buffer.unwrap())? else { unreachable!() };
    tail.data =
        elements.slice_vec(..length)?.into_iter().map(|v|
                        v.as_i32().map(|n| n as u16)).collect::<Result<Vec<_>>>()?;
    publish(vm, object, &mut state)?;
    Ok(Some(written as usize))
}

pub(super) fn temporary(vm: &mut Runtime, value: Value, ty: &TypeHandle,
    format: Option<&[u16]>, provider: &Value, capacity: usize, offset: usize)
    -> VmResult<Option<Vec<u16>>> {
    vm.heap.check_array_allocation_for_type(&TypeHandle::builtin(3), capacity,
            1, &Value::I32(0))?;
    work(vm, capacity)?;
    let mut data = Vec::new();
    data.try_reserve_exact(capacity).map_err(|e|
                Error::ResourceLimit(e.to_string()))?;
    data.resize(capacity, Value::I32(0));
    let owner = array(vm, TypeHandle::builtin(3), data)?;
    let _root = vm.heap.root(owner)?;
    let mut span_type = vm.builtin_type("System.Span`1");
    span_type.generic_args = (vec![TypeHandle::builtin(3)]).into();
    let destination =
        vm.span_from_array(&span_type, Value::Object(owner), offset as i32,
                Some((capacity - offset) as i32))?;
    let Some(written) =
        attempt(vm, value, ty, format, provider,
                destination)? else { return Ok(None); };
    if written < 0 || written as usize > capacity - offset {
        return Err(format_error());
    }
    let ObjectData::Array { elements, .. } =
        vm.heap.get(owner)? else { unreachable!() };
    Ok(Some(elements.range_to_vec(offset, written as usize)?.iter().map(|v|
                            v.as_i32().map(|n| n as u16)).collect::<Result<Vec<_>>>()?))

}

pub(super) fn grow(vm: &mut Runtime, value: Value, ty: &TypeHandle,
    format: Option<&[u16]>, provider: &Value, mut capacity: usize,
    offset: usize) -> VmResult<Vec<u16>> {
    loop {
        if let Some(text) =
                temporary(vm, value.clone(), ty, format, provider, capacity,
                        offset)? {
            return Ok(text);
        }
        capacity =
            capacity.checked_mul(2).filter(|n|
                            *n <=
                                i32::MAX as
                                    usize).ok_or_else(||
                        Error::ResourceLimit("ISpanFormattable retry capacity overflow".into()))?;
    }
}
