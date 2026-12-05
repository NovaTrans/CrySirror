//! A builder's escaped readonly reference addresses its mutable capacity array.
//! An explicit managed count separates occupied slots from capacity, so failed
//! in-place operations cannot retain overwritten values in a second vector.
use super::*;
fn allocate(
    vm: &mut Runtime,
    item: &TypeHandle,
    values: &[Value],
    capacity: usize,
) -> VmResult<ObjectRef> {
    let default = vm.default_value(item)?;
    vm.heap
        .check_array_allocation_for_type(item, capacity, 1, &default)?;
    charge(vm, capacity)?;
    let mut elements = Vec::new();
    elements
        .try_reserve_exact(capacity)
        .map_err(|_| Error::ResourceLimit("immutable array builder backing allocation".into()))?;
    elements.extend_from_slice(values);
    elements.resize(capacity, default);
    vm.make_array(item.clone(), elements).map_err(Into::into)
}
pub(super) fn ensure(vm: &mut Runtime, receiver: &Value, ty: &TypeHandle) -> VmResult<ObjectRef> {
    let current = get(vm, receiver, ARRAY_STORAGE)?;
    if !matches!(current, Value::Null) {
        return current.as_object().map_err(Into::into);
    }
    let state = snapshot(vm, receiver)?;
    let capacity = number(vm, receiver, CAPACITY, state.values.len() as i32)? as usize;
    let data = allocate(vm, &ty.generic_args[0], &state.values, capacity)?;
    put(vm, receiver, DATA, Value::Object(data))?;
    put(vm, receiver, ARRAY_STORAGE, Value::Object(data))?;
    put(
        vm,
        receiver,
        ARRAY_COUNT,
        Value::I32(state.values.len() as i32),
    )?;
    Ok(data)
}
pub(super) fn commit(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    values: &[Value],
    capacity: usize,
) -> VmResult<()> {
    let current = get(vm, receiver, ARRAY_STORAGE)?;
    let old_count = snapshot(vm, receiver)?.values.len();
    let current = if let Value::Object(object) = current {
        Some(object)
    } else {
        None
    };
    let actual = if let Some(object) = current {
        match vm.heap.get(object)? {
            ObjectData::Array { elements, .. } => elements.len(),
            _ => return Err(invalid("array builder backing is not a vector").into()),
        }
    } else {
        0
    };
    let data = if current.is_none() || actual != capacity {
        allocate(vm, &ty.generic_args[0], values, capacity)?
    } else {
        let current = current.unwrap();
        let default = vm.default_value(&ty.generic_args[0])?;
        charge(vm, old_count.max(values.len()))?;
        if let ObjectData::Array { elements, .. } = vm.heap.get_mut(current)? {
            elements.write_range(0, values)?;
            let tail = old_count.max(values.len()) - values.len();
            elements.fill(values.len(), tail, &default)?;

        }
        current
    };
    put(vm, receiver, DATA, Value::Object(data))?;
    put(vm, receiver, ARRAY_STORAGE, Value::Object(data))?;
    put(vm, receiver, ARRAY_COUNT, Value::I32(values.len() as i32))?;
    Ok(())
}
pub(super) fn set_capacity(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    capacity: i32,
) -> VmResult<()> {
    let prior = number(vm, receiver, CAPACITY, 0)?;
    if capacity == prior {
        return Ok(());
    }
    if capacity == 0 {
        let own = own_type(vm, ty, Family::Array);
        let empty = empty(vm, &own, Family::Array)?;
        put(vm, receiver, ARRAY_STORAGE, get(vm, &empty, DATA)?)?;
        put(vm, receiver, DATA, get(vm, &empty, DATA)?)?;
    } else {
        let values = snapshot(vm, receiver)?.values;
        let data = allocate(vm, &ty.generic_args[0], &values, capacity as usize)?;
        put(vm, receiver, ARRAY_STORAGE, Value::Object(data))?;
        put(vm, receiver, DATA, Value::Object(data))?;
    }
    put(vm, receiver, CAPACITY, Value::I32(capacity))?;
    Ok(())
}
pub(super) fn add_enumerable(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    source: Value,
) -> VmResult<()> {
    null_item(vm, &source, "items")?;
    let item = &ty.generic_args[0];
    let source_type = vm.value_type(&source)?;
    let collection = generic(
        vm,
        "System.Collections.Generic.ICollection`1",
        &[item.clone()],
    );
    let nongeneric = vm.builtin_type("System.Collections.ICollection");
    let readonly = generic(
        vm,
        "System.Collections.Generic.IReadOnlyCollection`1",
        &[item.clone()],
    );
    // CoreCLR tests the nongeneric count before the generic and readonly
    // counts. An implementation is allowed to expose different observations.
    let count_owner = if vm.type_assignable(&source_type, &nongeneric)? {
        Some(("System.Collections.ICollection", vec![]))
    } else if vm.type_assignable(&source_type, &collection)? {
        Some((
            "System.Collections.Generic.ICollection`1",
            vec![item.clone()],
        ))
    } else if vm.type_assignable(&source_type, &readonly)? {
        Some((
            "System.Collections.Generic.IReadOnlyCollection`1",
            vec![item.clone()],
        ))
    } else {
        None
    };
    let count = if let Some((owner, arguments)) = count_owner {
        let value = vm.linq_interface(
            source.clone(),
            owner,
            arguments,
            "get_Count",
            vec![],
            TypeSig::I4,
            &[],
        )?;
        Some(
            value
                .ok_or_else(|| invalid("collection count returned void"))?
                .as_i32()?,
        )
    } else {
        None
    };
    if let Some(count) = count {
        let before = snapshot(vm, receiver)?.values.len();
        let total = before
            .checked_add(count.max(0) as usize)
            .filter(|n| *n <= i32::MAX as usize)
            .ok_or_else(|| Error::ResourceLimit("immutable builder range length".into()))?;
        let capacity = number(vm, receiver, CAPACITY, 0)? as usize;
        if total > capacity {
            set_capacity(
                vm,
                receiver,
                ty,
                total.max(capacity.saturating_mul(2)).min(i32::MAX as usize) as i32,
            )?;
        }
        // Do not hand the mutable backing to an arbitrary ICollection.CopyTo.
        // Only these closed, known containers have the trusted copy path.
        let immutable = generic(vm, Family::Array.name(), &[item.clone()]);
        let list = generic(vm, "System.Collections.Generic.List`1", &[item.clone()]);
        let vector = vm.is_vector_type(&source_type)
            && vm
                .array_types
                .get(&source_type)
                .is_some_and(|(element, _)| element == item);
        let appended = if vector {
            Some(array_values(vm, source.as_object()?)?)
        } else if source_type == immutable {
            Some(snapshot(vm, &source)?.values)
        } else if source_type == list {
            Some(vm.serialization_list_elements(source.as_object()?)?)
        } else {
            None
        };
        if let Some(appended) = appended {
            let mut values = snapshot(vm, receiver)?.values;
            values.extend(appended);
            return builder_commit(vm, receiver, ty, Family::Array, values);
        }
    }
    visit_source(vm, source, item, |vm, value| {
        let mut values = snapshot(vm, receiver)?.values;
        values
            .try_reserve(1)
            .map_err(|_| Error::ResourceLimit("immutable builder range allocation".into()))?;
        values.push(value);
        builder_commit(vm, receiver, ty, Family::Array, values)?;
        Ok(true)
    })
}
pub(super) fn detach(vm: &mut Runtime, receiver: &Value, ty: &TypeHandle) -> VmResult<()> {
    let own = own_type(vm, ty, Family::Array);
    let empty = empty(vm, &own, Family::Array)?;
    put(vm, receiver, ARRAY_STORAGE, get(vm, &empty, DATA)?)?;
    put(vm, receiver, DATA, get(vm, &empty, DATA)?)?;
    put(vm, receiver, CAPACITY, Value::I32(0))?;
    put(vm, receiver, ARRAY_COUNT, Value::I32(0))?;
    // A moved array and escaped references retain the extracted backing.
    let version = expected_version(vm, receiver)?.wrapping_add(1);
    put(vm, receiver, VERSION, Value::I32(version))?;
    for token in [CACHED, HASHES, VALUES, KEYS] {
        put(vm, receiver, token, Value::Null)?;
    }
    Ok(())
}
