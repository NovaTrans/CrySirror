//! ArraySegment keeps the real array identity and checked managed indices.
use super::*;

pub(super) const SEGMENT: &str = "System.ArraySegment`1";
const ENUMERATOR: &str = "System.ArraySegment`1+Enumerator";
const EMPTY: u32 = 0xfe11_0070;
const POSITION: u32 = 0xfe11_0071;
const ENUM_EMPTY: u32 = 0xfe11_0072;

pub(super) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if name == SEGMENT && ty.generic_args.len() == 1 {
        vec![
            (
                "System.Collections.Generic.IList`1",
                (ty.generic_args.clone()).into(),
            ),
            (
                "System.Collections.Generic.IReadOnlyList`1",
                (ty.generic_args.clone()).into(),
            ),
        ]
    } else if name == ENUMERATOR && ty.generic_args.len() == 1 {
        vec![(
            "System.Collections.Generic.IEnumerator`1",
            (ty.generic_args.clone()).into(),
        )]
    } else {
        vec![]
    }
}

pub(super) fn parts(vm: &Runtime, value: &Value) -> Result<(TypeHandle, Value, i32, i32)> {
    let value = vm.deref(value)?;
    let ty = match &value {
        Value::Struct(record) => record.ty.clone(),
        Value::Object(object) => match vm.heap.get(*object)? {
            ObjectData::Boxed { ty, .. } => ty.clone(),
            _ => return Err(invalid("ArraySegment is not a value record")),
        },
        _ => return Err(invalid("ArraySegment is not a value record")),
    };
    if !ty.is_builtin() || vm.base_type_name(&ty)? != SEGMENT || ty.generic_args.len() != 1 {
        return Err(invalid("expected ArraySegment<T>"));
    }
    Ok((
        ty,
        vm.async_get(&value, ARRAY)?,
        vm.async_i32(&value, START, 0)?,
        vm.async_i32(&value, LENGTH, 0)?,
    ))
}

pub(super) fn construct(
    vm: &mut Runtime,
    ty: &TypeHandle,
    array: Value,
    offset: i32,
    count: i32,
) -> VmResult<Value> {
    if matches!(array, Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "array"));
    }
    let (actual, length) = match vm.heap.get(array.as_object()?)? {
        ObjectData::Array {
            element_type,
            elements,
            lengths,
            lower_bounds,
        } if lengths.len() == 1 && lower_bounds == &[0] => (element_type.clone(), elements.len()),
        _ => return Err(invalid("ArraySegment requires a zero-based vector").into()),
    };
    let expected = ty
        .generic_args
        .first()
        .ok_or_else(|| invalid("ArraySegment element type"))?;
    if actual != *expected
        && !vm.array_reduced_type_match(&actual, expected)?
        && !vm.type_assignable(&actual, expected)?
    {
        return Err(managed(
            "System.ArrayTypeMismatchException",
            "ArraySegment element type",
        )
        .into());
    }
    if offset < 0 {
        return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "offset"));
    }
    if count < 0 {
        return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "count"));
    }
    if offset as usize > length || count as usize > length.saturating_sub(offset as usize) {
        return Err(managed(
            "System.ArgumentException",
            "Offset and length were out of bounds for the array.",
        )
        .into());
    }
    Ok(view(vm, ty, array, offset, count))
}

fn empty(vm: &mut Runtime, ty: &TypeHandle) -> Result<Value> {
    let key = field(ty, EMPTY);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    // ArraySegment<T>.Empty owns a distinct T[0], not Array.Empty<T>().
    let array = vm.async_array(ty.generic_args[0].clone(), vec![])?;
    let value = view(vm, ty, Value::Object(array), 0, 0);
    vm.statics.insert(key, value.clone());
    Ok(value)
}

pub(super) fn empty_value(vm: &mut Runtime, ty: &TypeHandle) -> Result<Value> {
    empty(vm, ty)
}

fn ensure_array(array: &Value) -> Result<()> {
    if matches!(array, Value::Null) {
        return Err(managed(
            "System.InvalidOperationException",
            "The underlying array is null.",
        ));
    }
    Ok(())
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> Option<VmResult<Option<Value>>> {
    if name == SEGMENT {
        return Some(invoke(vm, e, args));
    }
    if name == ENUMERATOR {
        return Some(enumerator(vm, e, args, name));
    }
    if e.signature.has_this
        && !args.is_empty()
        && (name.starts_with("System.Collections.") || name == "System.IDisposable")
    {
        if let Ok(ty) = vm.value_type(&args[0]) {
            if vm.base_type_name(&ty).ok().as_deref() == Some(ENUMERATOR) {
                return Some(enumerator(vm, e, args, name));
            }
        }
        if let Ok((ty, _, _, _)) = parts(vm, &args[0]) {
            return Some(interface(vm, e, args, name, &ty));
        }
    }
    if matches!(name, "System.Object" | "System.ValueType")
        && e.signature.has_this
        && !args.is_empty()
        && matches!(e.name.as_str(), "Equals" | "GetHashCode")
    {
        if let Ok((ty, _, _, _)) = parts(vm, &args[0]) {
            let mut forwarded = e.clone();
            forwarded.owner = ty;
            return Some(invoke(vm, &forwarded, args));
        }
    }
    None
}

fn invoke(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() || e.owner.generic_args.len() != 1 {
        return Err(unsupported(e));
    }
    let element = e.owner.generic_args[0].clone();
    let array = vm.compound_type(element.clone(), CompoundTypeKind::Vector)?;
    let int = TypeHandle::builtin(8);
    let void = TypeHandle::builtin(1);
    let boolean = TypeHandle::builtin(2);
    let params = e
        .signature
        .params
        .iter()
        .map(|p| vm.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    let (instance, result) = match (e.name.as_str(), params.as_slice()) {
        (".ctor", [a]) if *a == array => (true, void.clone()),
        (".ctor", [a, b, c]) if *a == array && *b == int && *c == int => (true, void.clone()),
        ("get_Empty", []) => (false, e.owner.clone()),
        ("op_Implicit", [a]) if *a == array => (false, e.owner.clone()),
        ("get_Array" | "ToArray", []) => (true, array.clone()),
        ("get_Offset" | "get_Count" | "GetHashCode", []) => (true, int.clone()),
        ("get_Item", [a]) if *a == int => (true, element.clone()),
        ("set_Item", [a, b]) if *a == int && *b == element => (true, void.clone()),
        ("Slice", [a]) if *a == int => (true, e.owner.clone()),
        ("Slice", [a, b]) if *a == int && *b == int => (true, e.owner.clone()),
        ("CopyTo", [a]) if *a == array || *a == e.owner => (true, void.clone()),
        ("CopyTo", [a, b]) if *a == array && *b == int => (true, void.clone()),
        ("GetEnumerator", []) => (
            true,
            vm.async_named_type(ENUMERATOR, std::slice::from_ref(&element)),
        ),
        ("Equals", [a]) if *a == e.owner || *a == TypeHandle::builtin(28) => {
            (true, boolean.clone())
        }
        ("op_Equality" | "op_Inequality", [a, b]) if *a == e.owner && *b == e.owner => {
            (false, boolean.clone())
        }
        _ => return Err(unsupported(e)),
    };
    if !shape(vm, e, args, instance, 0, &params, &result) {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        "get_Empty" => return Ok(Some(empty(vm, &e.owner)?)),
        ".ctor" | "op_Implicit" => {
            let input = &args[usize::from(instance)];
            let value = if e.name == "op_Implicit" && matches!(input, Value::Null) {
                vm.default_value(&e.owner)?
            } else {
                let (offset, count) = if params.len() == 3 {
                    (args[2].as_i32()?, args[3].as_i32()?)
                } else {
                    let count = if matches!(input, Value::Null) {
                        0
                    } else {
                        let length = match vm.heap.get(input.as_object()?)? {
                            ObjectData::Array { elements, .. } => elements.len(),
                            _ => {
                                return Err(managed(
                                    "System.ArgumentException",
                                    "object is not an array",
                                )
                                .into())
                            }
                        };
                        i32::try_from(length).map_err(|_| invalid("ArraySegment length"))?
                    };
                    (0, count)
                };
                construct(vm, &e.owner, input.clone(), offset, count)?
            };
            if instance {
                write_value(vm, &args[0], value)?;
                return Ok(None);
            }
            return Ok(Some(value));
        }
        _ => {}
    }
    let (actual, owner, offset, count) = parts(vm, &args[0])?;
    if actual != e.owner {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        "get_Array" => Ok(Some(owner)),
        "get_Offset" => Ok(Some(Value::I32(offset))),
        "get_Count" => Ok(Some(Value::I32(count))),
        "GetEnumerator" => {
            ensure_array(&owner)?;
            Ok(Some(new_enumerator(vm, &element, owner, offset, count)))
        }
        "CopyTo" => {
            ensure_array(&owner)?;
            let (destination, index) = if params[0] == e.owner {
                let (_, array, start, available) = parts(vm, &args[1])?;
                ensure_array(&array)?;
                if count > available {
                    return Err(vm.reflection_instantiation_error(
                        "System.ArgumentException",
                        "Destination is too short.",
                        Some("destination"),
                    ));
                }
                (array, start)
            } else {
                (
                    args[1].clone(),
                    args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0),
                )
            };
            vm.array_copy_slice(&owner, offset, &destination, index, count)?;
            Ok(None)
        }
        "get_Item" | "set_Item" => {
            let index = args[1].as_i32()?;
            if index < 0 || index >= count {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "index")
                );
            }
            let address = ManagedByRef::ArrayElement {
                array: owner.as_object()?,
                index: (offset + index) as usize,
            };
            if e.name == "get_Item" {
                Ok(Some(vm.read_byref(&address)?))
            } else {
                let value =
                    vm.array_typed_store_value(owner.as_object()?, &element, args[2].clone())?;
                vm.write_byref(&address, value)?;
                Ok(None)
            }
        }
        "Slice" => {
            ensure_array(&owner)?;
            let index = args[1].as_i32()?;
            let length = args
                .get(2)
                .map(Value::as_i32)
                .transpose()?
                .unwrap_or_else(|| count.saturating_sub(index));
            if index < 0 || index > count || length < 0 || length > count - index {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "index")
                );
            }
            Ok(Some(construct(
                vm,
                &e.owner,
                owner,
                offset + index,
                length,
            )?))
        }
        "ToArray" => {
            ensure_array(&owner)?;
            if count == 0 {
                let value = empty(vm, &e.owner)?;
                return Ok(Some(parts(vm, &value)?.1));
            }
            let length = usize::try_from(count).map_err(|_| invalid("ArraySegment length"))?;
            let start = usize::try_from(offset).map_err(|_| invalid("ArraySegment offset"))?;
            let end = start
                .checked_add(length)
                .ok_or_else(|| invalid("ArraySegment bounds"))?;
            let default = vm.default_value(&element)?;
            vm.heap
                .check_array_allocation_for_type(&element, length, 1, &default)?;
            let source = match vm.heap.get(owner.as_object()?)? {
                ObjectData::Array { elements, .. } => elements
                    .get_range(start..end)
                    .ok_or_else(|| invalid("ArraySegment bounds"))?,
                _ => return Err(invalid("ArraySegment requires an array").into()),
            };
            // Admit the requested slice before reserving its staging vector;
            // a small segment must never clone the entire backing array.
            let mut values = Vec::new();
            values.try_reserve_exact(length).map_err(|_| {
                managed(
                    "System.OutOfMemoryException",
                    "ArraySegment copy allocation",
                )
            })?;
            values.extend(source);
            Ok(Some(Value::Object(vm.async_array(element, values)?)))
        }
        "Equals" | "op_Equality" | "op_Inequality" => {
            let equal = parts(vm, &args[1]).ok().is_some_and(|(ty, a, s, n)| {
                ty == actual && a == owner && s == offset && n == count
            });
            Ok(Some(Value::I32(i32::from(if e.name == "op_Inequality" {
                !equal
            } else {
                equal
            }))))
        }
        "GetHashCode" => {
            let hash = if let Value::Object(object) = owner {
                vm.heap.get(object)?;
                (object.slot as i32)
                    .wrapping_mul(31)
                    .wrapping_add(object.generation as i32)
                    .wrapping_mul(31)
                    .wrapping_add(offset)
                    .wrapping_mul(31)
                    .wrapping_add(count)
            } else {
                0
            };
            Ok(Some(Value::I32(hash)))
        }
        _ => Err(unsupported(e)),
    }
}

fn new_enumerator(
    vm: &mut Runtime,
    element: &TypeHandle,
    owner: Value,
    start: i32,
    count: i32,
) -> Value {
    let ty = vm.async_named_type(ENUMERATOR, std::slice::from_ref(element));
    vm.async_struct(
        ty,
        &[
            (ARRAY, owner),
            (START, Value::I32(start)),
            (LENGTH, Value::I32(count)),
            (POSITION, Value::I32(start - 1)),
        ],
    )
}

fn index_of(
    vm: &mut Runtime,
    owner: &Value,
    start: i32,
    count: i32,
    element: &TypeHandle,
    sought: &Value,
) -> VmResult<i32> {
    if count == 0 {
        return Ok(-1);
    }
    // The receiver may itself be changed by Equals or another managed thread.
    // Retain the original array and arguments across every callback/safepoint.
    let array = owner.as_object()?;
    let _owner = vm.heap.root(array)?;
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(sought.clone());
    let result = (|| {
        for i in 0..count {
            vm.steps = vm.steps.checked_add(1).ok_or_else(|| {
                Error::ResourceLimit("ArraySegment search budget overflow".into())
            })?;
            if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
                return Err(
                    Error::ResourceLimit("ArraySegment search budget exhausted".into()).into(),
                );
            }
            vm.thread_safepoint()?;
            let value = vm.read_byref(&ManagedByRef::ArrayElement {
                array,
                index: (start + i) as usize,
            })?;
            vm.transient_roots.push(value.clone());
            let equal = vm.linq_equal(element, &value, sought, &Value::Null);
            vm.transient_roots.truncate(mark + 1);
            if equal? {
                return Ok(i);
            }
        }
        Ok(-1)
    })();
    vm.transient_roots.truncate(mark);
    result
}

fn interface(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
    actual: &TypeHandle,
) -> VmResult<Option<Value>> {
    let element = actual.generic_args[0].clone();
    let integer = TypeHandle::builtin(8);
    let boolean = TypeHandle::builtin(2);
    let void = TypeHandle::builtin(1);
    let list = name == "System.Collections.Generic.IList`1";
    let collection = name == "System.Collections.Generic.ICollection`1";
    let readonly_list = name == "System.Collections.Generic.IReadOnlyList`1";
    let readonly_collection = name == "System.Collections.Generic.IReadOnlyCollection`1";
    let generic_enumerable = name == "System.Collections.Generic.IEnumerable`1";
    let enumerable = generic_enumerable || name == "System.Collections.IEnumerable";
    if !(list || collection || readonly_list || readonly_collection || enumerable) {
        return Err(unsupported(e));
    }
    if !vm.type_assignable(actual, &e.owner)? {
        return Err(unsupported(e));
    }
    let declared = e
        .owner
        .generic_args
        .first()
        .cloned()
        .unwrap_or_else(|| element.clone());
    let array = vm.compound_type(element.clone(), CompoundTypeKind::Vector)?;
    let (params, returned) = match e.name.as_str() {
        "get_Count" if collection || readonly_collection => (vec![], integer.clone()),
        "get_IsReadOnly" if collection => (vec![], boolean.clone()),
        "get_Item" if list || readonly_list => (vec![integer.clone()], declared.clone()),
        "set_Item" if list => (vec![integer.clone(), element.clone()], void.clone()),
        "IndexOf" if list => (vec![element.clone()], integer.clone()),
        "Contains" if collection => (vec![element.clone()], boolean.clone()),
        "CopyTo" if collection => (vec![array, integer.clone()], void.clone()),
        "Add" if collection => (vec![element.clone()], void.clone()),
        "Clear" if collection => (vec![], void.clone()),
        "Remove" if collection => (vec![element.clone()], boolean.clone()),
        "Insert" if list => (vec![integer.clone(), element.clone()], void.clone()),
        "RemoveAt" if list => (vec![integer.clone()], void.clone()),
        "GetEnumerator" if enumerable => (
            vec![],
            if generic_enumerable {
                vm.async_named_type("System.Collections.Generic.IEnumerator`1", &[declared])
            } else {
                vm.builtin_type("System.Collections.IEnumerator")
            },
        ),
        _ => return Err(unsupported(e)),
    };
    if !shape(vm, e, args, true, 0, &params, &returned) {
        return Err(unsupported(e));
    }
    let (_, owner, start, count) = parts(vm, &args[0])?;
    if matches!(
        e.name.as_str(),
        "Add" | "Clear" | "Remove" | "Insert" | "RemoveAt"
    ) {
        return Err(managed(
            "System.NotSupportedException",
            "Collection was of a fixed size.",
        )
        .into());
    }
    if e.name == "get_Count" {
        return Ok(Some(Value::I32(count)));
    }
    if e.name == "get_IsReadOnly" {
        return Ok(Some(Value::I32(1)));
    }
    ensure_array(&owner)?;
    match e.name.as_str() {
        "get_Item" | "set_Item" => {
            let index = args[1].as_i32()?;
            if index < 0 || index >= count {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "index")
                );
            }
            let address = ManagedByRef::ArrayElement {
                array: owner.as_object()?,
                index: (start + index) as usize,
            };
            if e.name == "get_Item" {
                Ok(Some(vm.read_byref(&address)?))
            } else {
                let value =
                    vm.array_typed_store_value(owner.as_object()?, &element, args[2].clone())?;
                vm.write_byref(&address, value)?;
                Ok(None)
            }
        }
        "IndexOf" | "Contains" => {
            let found = index_of(vm, &owner, start, count, &element, &args[1])?;
            Ok(Some(Value::I32(if e.name == "Contains" {
                i32::from(found >= 0)
            } else {
                found
            })))
        }
        "CopyTo" => {
            vm.array_copy_slice(&owner, start, &args[1], args[2].as_i32()?, count)?;
            Ok(None)
        }
        "GetEnumerator" => {
            let enum_type = vm.async_named_type(ENUMERATOR, std::slice::from_ref(&element));
            let key = field(&enum_type, ENUM_EMPTY);
            if count == 0 {
                if let Some(cached) = vm.statics.get(&key) {
                    return Ok(Some(cached.clone()));
                }
            }
            let (owner, start) = if count == 0 {
                let empty = empty(vm, actual)?;
                (parts(vm, &empty)?.1, 0)
            } else {
                (owner, start)
            };
            let value = new_enumerator(vm, &element, owner, start, count);
            let boxed = vm.box_for_type(value, &enum_type)?;
            if count == 0 {
                vm.statics.insert(key, boxed.clone());
            }
            Ok(Some(boxed))
        }
        _ => Err(unsupported(e)),
    }
}

fn enumerator(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> VmResult<Option<Value>> {
    if args.is_empty() {
        return Err(unsupported(e));
    }
    let actual = vm.value_type(&args[0])?;
    if !actual.is_builtin()
        || vm.base_type_name(&actual)? != ENUMERATOR
        || actual.generic_args.len() != 1
    {
        return Err(unsupported(e));
    }
    if !vm.type_assignable(&actual, &e.owner)? {
        return Err(unsupported(e));
    }
    let element = actual.generic_args[0].clone();
    let returned = match e.name.as_str() {
        "MoveNext" if name == ENUMERATOR || name == "System.Collections.IEnumerator" => {
            TypeHandle::builtin(2)
        }
        "Dispose" if name == ENUMERATOR || name == "System.IDisposable" => TypeHandle::builtin(1),
        "Reset" if name == "System.Collections.IEnumerator" => TypeHandle::builtin(1),
        "get_Current" if name == "System.Collections.IEnumerator" => TypeHandle::builtin(28),
        "get_Current" if name == ENUMERATOR => element.clone(),
        "get_Current" if name == "System.Collections.Generic.IEnumerator`1" => {
            e.owner.generic_args[0].clone()
        }
        _ => return Err(unsupported(e)),
    };
    if !shape(vm, e, args, true, 0, &[], &returned) {
        return Err(unsupported(e));
    }
    let start = vm.async_i32(&args[0], START, 0)?;
    let count = vm.async_i32(&args[0], LENGTH, 0)?;
    let position = vm.async_i32(&args[0], POSITION, 0)?;
    let end = start
        .checked_add(count)
        .ok_or_else(|| invalid("ArraySegment enumerator bounds"))?;
    match e.name.as_str() {
        "Dispose" => Ok(None),
        "Reset" => {
            vm.async_set(&args[0], POSITION, Value::I32(start - 1))?;
            Ok(None)
        }
        "MoveNext" => {
            let next = if position < end {
                position + 1
            } else {
                position
            };
            vm.async_set(&args[0], POSITION, Value::I32(next))?;
            Ok(Some(Value::I32(i32::from(next < end))))
        }
        "get_Current" => {
            if position < start || position >= end {
                return Err(managed(
                    "System.InvalidOperationException",
                    "Enumeration has either not started or has already finished.",
                )
                .into());
            }
            let owner = vm.async_get(&args[0], ARRAY)?;
            let value = vm.read_byref(&ManagedByRef::ArrayElement {
                array: owner.as_object()?,
                index: position as usize,
            })?;
            Ok(Some(if name == "System.Collections.IEnumerator" {
                vm.box_for_type(value, &element)?
            } else {
                value
            }))
        }
        _ => Err(unsupported(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(
        owner: TypeHandle,
        name: &str,
        instance: bool,
        parameters: &[TypeHandle],
        returned: TypeHandle,
    ) -> ExternalMethod {
        ExternalMethod {
            owner,
            name: name.into(),
            signature: MethodSig {
                has_this: instance,
                explicit_this: false,
                calling_convention: 0,
                generic_arity: 0,
                params: (0..parameters.len())
                    .map(|i| TypeSig::MVar(i as u32))
                    .collect(),
                return_type: TypeSig::MVar(parameters.len() as u32),
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: parameters
                .iter()
                .cloned()
                .chain(std::iter::once(returned))
                .collect(),
            method_token: None,
        }
    }

    #[test]
    fn full_array_constructor_reuses_storage_at_the_heap_limit() {
        let mut vm = Runtime::new();
        let int = TypeHandle::builtin(8);
        let ty = vm.async_named_type(SEGMENT, std::slice::from_ref(&int));
        let array_type = vm
            .compound_type(int.clone(), CompoundTypeKind::Vector)
            .unwrap();
        let source = Value::Object(
            vm.async_array(int, (0..1024).map(Value::I32).collect())
                .unwrap(),
        );
        let value = view(&vm, &ty, Value::Null, 0, 0);
        let boxed = vm
            .heap
            .allocate(ObjectData::Boxed {
                ty: ty.clone(),
                value,
            })
            .unwrap();
        let before = vm.heap.stats();
        let usage = vm.heap.resource_usage().unwrap();
        let mut limits = vm.heap.resource_limits().clone();
        limits.max_live_objects = Some(usage.live_objects);
        limits.max_live_payload_bytes = Some(usage.live_payload_bytes);
        vm.heap.set_resource_limits(limits).unwrap();
        let ctor = method(
            ty.clone(),
            ".ctor",
            true,
            std::slice::from_ref(&array_type),
            TypeHandle::builtin(1),
        );
        let receiver = Value::ByRef(ManagedByRef::Boxed(boxed));
        assert_eq!(
            invoke(&mut vm, &ctor, &[receiver.clone(), source.clone()]).unwrap(),
            None
        );
        assert_eq!(
            parts(&vm, &receiver).unwrap(),
            (ty.clone(), source.clone(), 0, 1024)
        );
        let implicit = method(ty.clone(), "op_Implicit", false, &[array_type], ty.clone());
        let converted = invoke(&mut vm, &implicit, std::slice::from_ref(&source))
            .unwrap()
            .unwrap();
        assert_eq!(parts(&vm, &converted).unwrap(), (ty, source, 0, 1024));
        assert_eq!(vm.heap.stats(), before);
        assert_eq!(vm.heap.resource_usage().unwrap(), usage);
    }

    #[test]
    fn to_array_admits_only_the_slice_and_preserves_source_on_budget_failure() {
        let mut vm = Runtime::new();
        let int = TypeHandle::builtin(8);
        let ty = vm.async_named_type(SEGMENT, std::slice::from_ref(&int));
        let array_type = vm
            .compound_type(int.clone(), CompoundTypeKind::Vector)
            .unwrap();
        let source = Value::Object(
            vm.async_array(int, (0..128).map(Value::I32).collect())
                .unwrap(),
        );
        let segment = construct(&mut vm, &ty, source.clone(), 19, 3).unwrap();
        let to_array = method(ty, "ToArray", true, &[], array_type);
        let before = vm.heap.stats();
        let usage = vm.heap.resource_usage().unwrap();
        let mut limits = vm.heap.resource_limits().clone();
        limits.max_live_objects = Some(usage.live_objects);
        vm.heap.set_resource_limits(limits.clone()).unwrap();
        assert!(matches!(
            invoke(&mut vm, &to_array, std::slice::from_ref(&segment)),
            Err(Trap::Error(Error::ResourceLimit(_)))
        ));
        assert_eq!(vm.heap.stats(), before);
        assert_eq!(vm.heap.resource_usage().unwrap(), usage);
        assert_eq!(parts(&vm, &segment).unwrap().1, source);

        // This allows the three-element result, but not another 128-element
        // managed array. The original source stays intact and shares no slots.
        limits.max_live_objects = Some(usage.live_objects + 1);
        limits.max_live_payload_bytes =
            Some(usage.live_payload_bytes + usage.largest_object_payload_bytes / 2);
        vm.heap.set_resource_limits(limits).unwrap();
        let copied = invoke(&mut vm, &to_array, &[segment]).unwrap().unwrap();
        assert_ne!(copied, source);
        assert_eq!(
            vm.array_elements(&copied).unwrap(),
            vec![Value::I32(19), Value::I32(20), Value::I32(21)]
        );
        vm.write_byref(
            &ManagedByRef::ArrayElement {
                array: copied.as_object().unwrap(),
                index: 0,
            },
            Value::I32(999),
        )
        .unwrap();
        assert_eq!(
            vm.array_elements(&source).unwrap(),
            (0..128).map(Value::I32).collect::<Vec<_>>()
        );
    }

    #[test]
    fn interface_search_charges_each_element_and_releases_temporary_roots() {
        for name in ["Contains", "IndexOf"] {
            let mut vm = Runtime::new();
            let int = TypeHandle::builtin(8);
            let ty = vm.async_named_type(SEGMENT, std::slice::from_ref(&int));
            let contract = if name == "Contains" {
                "System.Collections.Generic.ICollection`1"
            } else {
                "System.Collections.Generic.IList`1"
            };
            let owner = vm.async_named_type(contract, std::slice::from_ref(&int));
            let returned = TypeHandle::builtin(if name == "Contains" { 2 } else { 8 });
            let search = method(owner, name, true, std::slice::from_ref(&int), returned);
            let source = Value::Object(
                vm.async_array(
                    int,
                    [900, 0, 1, 2, 3, 4, 900]
                        .into_iter()
                        .map(Value::I32)
                        .collect(),
                )
                .unwrap(),
            );
            let segment = construct(&mut vm, &ty, source.clone(), 1, 5).unwrap();
            vm.transient_roots.push(Value::I32(123));
            let roots = vm.transient_roots.clone();
            let before = vm.heap.stats();
            let steps = vm.steps;
            vm.config.max_steps = Some(steps + 3);
            assert!(matches!(
                interface(
                    &mut vm,
                    &search,
                    &[segment.clone(), Value::I32(3)],
                    contract,
                    &ty,
                ),
                Err(Trap::Error(Error::ResourceLimit(_)))
            ));
            assert_eq!(vm.steps, steps + 4);
            assert_eq!(vm.transient_roots, roots);
            assert_eq!(vm.heap.stats(), before);

            let steps = vm.steps;
            vm.config.max_steps = Some(steps + 4);
            assert_eq!(
                interface(&mut vm, &search, &[segment, Value::I32(3)], contract, &ty,).unwrap(),
                Some(Value::I32(if name == "Contains" { 1 } else { 3 }))
            );
            assert_eq!(vm.steps, steps + 4);
            assert_eq!(vm.transient_roots, roots);
            assert_eq!(vm.heap.stats(), before);

            let empty = construct(&mut vm, &ty, source.clone(), 7, 0).unwrap();
            vm.config.max_steps = Some(vm.steps);
            assert_eq!(
                interface(&mut vm, &search, &[empty, Value::I32(0)], contract, &ty,).unwrap(),
                Some(Value::I32(if name == "Contains" { 0 } else { -1 }))
            );
            assert_eq!(vm.steps, steps + 4);
            assert_eq!(vm.transient_roots, roots);
            assert_eq!(vm.heap.stats(), before);
            vm.collect_garbage().unwrap();
            assert!(!vm.heap.is_live(source.as_object().unwrap()));
        }
    }

    #[test]
    fn search_step_counter_overflow_is_a_resource_error_without_root_leaks() {
        let mut vm = Runtime::new();
        let int = TypeHandle::builtin(8);
        let source = Value::Object(vm.async_array(int.clone(), vec![Value::I32(1)]).unwrap());
        vm.steps = u64::MAX;
        let before = vm.heap.stats();
        assert!(matches!(
            index_of(&mut vm, &source, 0, 1, &int, &Value::I32(1)),
            Err(Trap::Error(Error::ResourceLimit(_)))
        ));
        assert_eq!(vm.steps, u64::MAX);
        assert!(vm.transient_roots.is_empty());
        assert_eq!(vm.heap.stats(), before);
    }
}
