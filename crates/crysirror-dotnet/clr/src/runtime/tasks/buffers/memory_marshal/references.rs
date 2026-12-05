use super::*;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    if e.signature.has_this
        || e.method_args.len() != 1
        || e.signature.generic_arity != 1
        || !e.owner.generic_args.is_empty()
    {
        return Err(unsupported(e));
    }
    let element = e.method_args[0].clone();
    let reference = vm.compound_type(element.clone(), CompoundTypeKind::ByRef)?;
    let span = vm.async_named_type("System.Span`1", std::slice::from_ref(&element));
    let readonly = vm.async_named_type("System.ReadOnlySpan`1", std::slice::from_ref(&element));
    match e.name.as_str() {
        "GetReference"
            if shape(
                vm,
                e,
                args,
                false,
                1,
                std::slice::from_ref(&span),
                &reference,
            ) || shape(
                vm,
                e,
                args,
                false,
                1,
                std::slice::from_ref(&readonly),
                &reference,
            ) =>
        {
            if !vm.type_contains_references(&element, &mut HashSet::default())? {
                vm.memory_view_layout(&element)?;
            }
            let address = vm.span_reference(&args[0])?;
            Ok(Some(Value::ByRef(vm.writable_address(address))))
        }
        "GetArrayDataReference" => {
            let array_type = vm.compound_type(element.clone(), CompoundTypeKind::Vector)?;
            if !shape(vm, e, args, false, 1, &[array_type], &reference) {
                return Err(unsupported(e));
            }
            let array = args[0].as_object()?;
            let ObjectData::Array { element_type, .. } = vm.heap.get(array)? else {
                return Err(invalid("GetArrayDataReference requires array").into());
            };
            if element_type != &element {
                return Err(managed(
                    "System.ArrayTypeMismatchException",
                    "array data reference element",
                )
                .into());
            }
            if !vm.type_contains_references(&element, &mut HashSet::default())? {
                vm.memory_view_layout(&element)?;
            }
            Ok(Some(Value::ByRef(ManagedByRef::ArrayElement {
                array,
                index: 0,
            })))
        }
        "CreateSpan" | "CreateReadOnlySpan" => {
            let result = if e.name == "CreateSpan" {
                span
            } else {
                readonly
            };
            if !shape(
                vm,
                e,
                args,
                false,
                1,
                &[reference, TypeHandle::builtin(8)],
                &result,
            ) {
                return Err(unsupported(e));
            }
            let Value::ByRef(address) = &args[0] else {
                return Err(invalid("CreateSpan requires reference").into());
            };
            let length = args[1].as_i32()?;
            // This explicit unsafe construction stores the length verbatim,
            // including a negative value. Memory access validates its range.
            if let ManagedByRef::ArrayElement { array, index } = address {
                let index = i32::try_from(*index)
                    .map_err(|_| invalid("array data offset exceeds Int32"))?;
                return Ok(Some(vm.span_view(
                    &result,
                    Value::Object(*array),
                    index,
                    length,
                )));
            }
            let address = vm.address_view(
                address.clone(),
                &element,
                &element,
                0,
                e.name == "CreateReadOnlySpan",
            )?;
            let value = vm.span_view(&result, Value::ByRef(address), 0, length);
            Ok(Some(value))
        }
        "AsRef" => {
            let source_span = vm.async_named_type("System.Span`1", &[TypeHandle::builtin(5)]);
            let source_readonly =
                vm.async_named_type("System.ReadOnlySpan`1", &[TypeHandle::builtin(5)]);
            if !shape(
                vm,
                e,
                args,
                false,
                1,
                std::slice::from_ref(&source_span),
                &reference,
            ) && !shape(
                vm,
                e,
                args,
                false,
                1,
                std::slice::from_ref(&source_readonly),
                &reference,
            ) {
                return Err(unsupported(e));
            }
            let size = vm.memory_view_size(&element)?;
            vm.memory_view_layout(&TypeHandle::builtin(5))?;
            let (source, _, _, length) = vm.span_parts(&args[0])?;
            if (length as usize) < size {
                return Err(managed("System.ArgumentOutOfRangeException", "length").into());
            }
            let address = vm.span_reference(&args[0])?;
            let address = vm.address_view(
                address,
                &TypeHandle::builtin(5),
                &element,
                0,
                source == source_readonly,
            )?;
            Ok(Some(Value::ByRef(address)))
        }
        _ => Err(unsupported(e)),
    }
}
