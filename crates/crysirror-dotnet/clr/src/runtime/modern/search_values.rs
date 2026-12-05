//! Portable span searches and immutable byte/UTF-16 SearchValues snapshots.
//! No instruction-set, pointer-width or native-endian assumption is required.
use super::*;
#[rustfmt::skip]
mod catalog;
mod live;
#[cfg(test)]
mod range_tests;
const SEARCH: &str = "System.Buffers.SearchValues`1";
const FACTORY: &str = "System.Buffers.SearchValues";
const CONTENTS: u32 = 0xfb00_0501;

pub(super) fn handles(owner: &str, method: &str) -> bool {
    matches!(owner, SEARCH | FACTORY)
        || owner == "System.MemoryExtensions"
            && matches!(
                method,
                "IndexOf"
                    | "LastIndexOf"
                    | "IndexOfAny"
                    | "LastIndexOfAny"
                    | "IndexOfAnyExcept"
                    | "LastIndexOfAnyExcept"
                    | "Contains"
                    | "ContainsAny"
                    | "ContainsAnyExcept"
                    | "SequenceEqual"
                    | "SequenceCompareTo"
                    | "StartsWith"
                    | "EndsWith"
                    | "IndexOfAnyInRange"
                    | "IndexOfAnyExceptInRange"
                    | "LastIndexOfAnyInRange"
                    | "LastIndexOfAnyExceptInRange"
                    | "ContainsAnyInRange"
                    | "ContainsAnyExceptInRange"
            )
}
fn work(vm: &mut Runtime) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(1)
        .ok_or_else(|| Error::ResourceLimit("span search work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|max| vm.steps > max) {
        return Err(Error::ResourceLimit("span search execution budget".into()));
    }
    Ok(())
}
fn span_type(vm: &Runtime, ty: &TypeHandle, element: &TypeHandle) -> bool {
    ty.is_builtin()
        && matches!(
            vm.base_type_name(ty).ok().as_deref(),
            Some("System.Span`1" | "System.ReadOnlySpan`1")
        )
        && ty.generic_args == [element.clone()]
}
fn readonly(vm: &Runtime, ty: &TypeHandle, element: &TypeHandle) -> bool {
    span_type(vm, ty, element)
        && vm.base_type_name(ty).ok().as_deref() == Some("System.ReadOnlySpan`1")
}
fn elements(vm: &Runtime, span: &Value) -> Result<Vec<Value>> {
    vm.span_elements(span).map(|(_, values)| values)
}
fn search_data(vm: &Runtime, search: &Value, element: &TypeHandle) -> Result<Vec<i32>> {
    let reference = vm.deref(search)?.as_object()?;
    let ObjectData::Instance { ty, fields } = vm.heap.get(reference)? else {
        return Err(invalid("SearchValues instance"));
    };
    if !ty.is_builtin() || vm.base_type_name(ty)? != SEARCH || ty.generic_args != [element.clone()]
    {
        return Err(invalid("SearchValues element type"));
    }
    let data = fields
        .get(&field(ty, CONTENTS))
        .ok_or_else(|| invalid("SearchValues was not initialized"))?;
    vm.array_elements(data)?.iter().map(Value::as_i32).collect()
}
fn integer_width(element: &TypeHandle) -> Option<u32> {
    if !element.is_builtin() || !element.generic_args.is_empty() {
        return None;
    }
    Some(match element.token {
        4 | 5 => 8,
        3 | 6 | 7 => 16,
        8 | 9 => 32,
        10 | 11 => 64,
        24 | 25 => usize::BITS,
        _ => return None,
    })
}
fn integer_bits(vm: &Runtime, element: &TypeHandle, value: &Value) -> Result<u64> {
    let value = vm.deref(value)?;
    Ok(match element.token {
        3..=9 => value.as_i32()? as u32 as u64,
        10 | 11 => value.as_i64()? as u64,
        24 | 25 => value.as_native_int()? as usize as u64,
        _ => return Err(invalid("span range integer storage")),
    })
}
fn range_element(vm: &Runtime, span: &Value, index: usize) -> Result<Value> {
    let index = i32::try_from(index).map_err(|_| invalid("span range index overflow"))?;
    vm.read_byref(&vm.span_element_address(span, index)?)
}
fn range_compare(
    vm: &mut Runtime,
    element: &TypeHandle,
    receiver: &Value,
    current: &Value,
) -> VmResult<i32> {
    if element.is_builtin() {
        return vm.linq_compare(element, receiver, current, &Value::Null);
    }
    // This is a constrained IComparable<T>.CompareTo invocation. In particular,
    // a non-null custom receiver must observe CompareTo(null), and mutable value
    // bounds retain their local state between calls inside the search.
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(current.clone());
    let result = (|| {
        vm.linq_interface(
            receiver.clone(),
            "System.IComparable`1",
            vec![element.clone()],
            "CompareTo",
            vec![TypeSig::Var(0)],
            TypeSig::I4,
            std::slice::from_ref(current),
        )?
        .ok_or_else(|| invalid("span range CompareTo returned void"))?
        .as_i32()
        .map_err(Into::into)
    })();
    vm.transient_roots.truncate(mark);
    result
}
fn range_call(
    vm: &mut Runtime,
    element: &TypeHandle,
    args: &[Value],
    method: &str,
    boolean: bool,
) -> VmResult<Option<Value>> {
    // The reference validates both bounds before looking at even an empty span.
    for (bound, name) in [(&args[1], "lowInclusive"), (&args[2], "highInclusive")] {
        if matches!(vm.deref(bound)?, Value::Null) {
            return Err(vm.reflection_instantiation_error(
                "System.ArgumentNullException",
                "Value cannot be null.",
                Some(name),
            ));
        }
    }
    let (ty, owner, start, length) = vm.span_parts(&args[0])?;
    if !span_type(vm, &ty, element) {
        return Err(invalid("span range element identity").into());
    }
    let (start, length) = (start as usize, length as usize);
    let end = start
        .checked_add(length)
        .ok_or_else(|| invalid("span range bounds overflow"))?;
    match &owner {
        Value::Null if start == 0 && length == 0 => {}
        Value::Object(object) => match vm.heap.get(*object)? {
            ObjectData::String(data) if *element == TypeHandle::builtin(3) && end <= data.len() => {
            }
            ObjectData::Array {
                element_type,
                elements,
                ..
            } if element_type == element && end <= elements.len() => {}
            _ => return Err(invalid("span range backing identity or bounds").into()),
        },
        Value::ByRef(ManagedByRef::MemoryView { .. }) => vm.span_validate(&args[0])?,
        _ => return Err(invalid("span range backing owner").into()),
    }
    if length == 0 {
        return Ok(Some(Value::I32(if boolean { 0 } else { -1 })));
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend(args.iter().cloned());
    let result = (|| {
        let integer = if let Some(width) = integer_width(element) {
            let mask = u64::MAX >> (64 - width);
            let low = integer_bits(vm, element, &args[1])? & mask;
            let high = integer_bits(vm, element, &args[2])? & mask;
            Some((mask, low, high.wrapping_sub(low) & mask))
        } else {
            None
        };
        let (low, high) = if integer.is_none() && !element.is_builtin() {
            let low = vm.box_for_type(vm.deref(&args[1])?, element)?;
            vm.transient_roots.push(low.clone());
            let high = vm.box_for_type(vm.deref(&args[2])?, element)?;
            vm.transient_roots.push(high.clone());
            (low, high)
        } else {
            (vm.deref(&args[1])?, vm.deref(&args[2])?)
        };
        let last = method.starts_with("Last");
        let except = method.contains("Except");
        for offset in 0..length {
            work(vm)?;
            let at = if last { length - offset - 1 } else { offset };
            let current = range_element(vm, &args[0], at)?;
            let found = if let Some((mask, low, range)) = integer {
                // Fixed .NET 8 hardware-enabled wrapper semantics, implemented
                // in scalar Rust on every target. No host SIMD/byte order test.
                (integer_bits(vm, element, &current)?.wrapping_sub(low) & mask) <= range
            } else if range_compare(vm, element, &low, &current)? <= 0 {
                // 'current' is a ref in SpanHelpers: the first callback may
                // replace that array element before the second reads it.
                let current = range_element(vm, &args[0], at)?;
                range_compare(vm, element, &high, &current)? >= 0
            } else {
                false
            };
            if found != except {
                return Ok(Some(Value::I32(if boolean { 1 } else { at as i32 })));
            }
        }
        Ok(Some(Value::I32(if boolean { 0 } else { -1 })))
    })();
    vm.transient_roots.truncate(mark);
    result
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let owner = vm.base_type_name(&e.owner)?;
    if !e.owner.is_builtin()
        || e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || args.len() != e.signature.params.len() + usize::from(e.signature.has_this)
        || e.method_args.len() != e.signature.generic_arity as usize
        || !e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
            .all(|s| vm.linq_signature_type_kind(e, s, 0))
    {
        return Err(unsupported(e));
    }
    let parameters = e
        .signature
        .params
        .iter()
        .map(|s| vm.resolve_sig(e.assembly, s, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    let returned = vm.resolve_sig(
        e.assembly,
        &e.signature.return_type,
        &e.owner.generic_args,
        &e.method_args,
    )?;
    let method_type = e
        .method_args
        .first()
        .map(|t| vm.type_name(t))
        .transpose()?
        .unwrap_or_default();
    let owner_type = e
        .owner
        .generic_args
        .first()
        .map(|t| vm.type_name(t))
        .transpose()?
        .unwrap_or_default();
    let parameter_names = parameters
        .iter()
        .map(|t| vm.type_name(t))
        .collect::<Result<Vec<_>>>()?;
    let return_name = vm.type_name(&returned)?;
    let substitute = |s: &str| s.replace("!!0", &method_type).replace("!0", &owner_type);
    let declared = catalog::API
        .iter()
        .any(|(o, n, instance, arity, result, p)| {
            *o == owner
                && *n == e.name
                && *instance == e.signature.has_this
                && *arity == e.method_args.len()
                && substitute(result) == return_name
                && p.len() == parameter_names.len()
                && p.iter()
                    .zip(&parameter_names)
                    .all(|(a, b)| substitute(a) == *b)
        });
    if !declared {
        return Err(unsupported(e));
    }
    if owner == FACTORY {
        if e.signature.has_this
            || !e.owner.generic_args.is_empty()
            || e.signature.generic_arity != 0
            || e.name != "Create"
            || parameters.len() != 1
            || !returned.is_builtin()
            || vm.base_type_name(&returned)? != SEARCH
            || returned.generic_args.len() != 1
        {
            return Err(unsupported(e));
        }
        let element = &returned.generic_args[0];
        if ![TypeHandle::builtin(3), TypeHandle::builtin(5)].contains(element)
            || !readonly(vm, &parameters[0], element)
        {
            return Err(unsupported(e));
        }
        let mut values = elements(vm, &args[0])?
            .iter()
            .map(Value::as_i32)
            .collect::<Result<Vec<_>>>()?;
        for _ in &values {
            work(vm)?;
        }
        values.sort_unstable();
        values.dedup();
        let array = vm.make_array(
            element.clone(),
            values.into_iter().map(Value::I32).collect(),
        )?;
        let roots = vm.transient_roots.len();
        vm.transient_roots.push(Value::Object(array));
        let result = vm.heap.allocate(ObjectData::Instance {
            ty: returned.clone(),
            fields: crate::value::FieldMap::from_iter([(field(&returned, CONTENTS), Value::Object(array))]),
        });
        vm.transient_roots.truncate(roots);
        return Ok(Some(Value::Object(result?)));
    }
    if owner == SEARCH {
        if !e.signature.has_this
            || e.signature.generic_arity != 0
            || e.owner.generic_args.len() != 1
            || e.name != "Contains"
            || parameters != e.owner.generic_args
            || returned != TypeHandle::builtin(2)
        {
            return Err(unsupported(e));
        }
        let values = search_data(vm, &args[0], &e.owner.generic_args[0])?;
        work(vm)?;
        return Ok(Some(Value::I32(i32::from(
            values.binary_search(&args[1].as_i32()?).is_ok(),
        ))));
    }
    if owner != "System.MemoryExtensions"
        || e.signature.has_this
        || !e.owner.generic_args.is_empty()
        || e.method_args.len() != 1
        || parameters.len() < 2
    {
        return Err(unsupported(e));
    }
    let element = &e.method_args[0];
    if !span_type(vm, &parameters[0], element) {
        return Err(unsupported(e));
    }
    let method = e.name.as_str();
    let boolean = matches!(
        method,
        "Contains"
            | "ContainsAny"
            | "ContainsAnyExcept"
            | "ContainsAnyInRange"
            | "ContainsAnyExceptInRange"
            | "SequenceEqual"
            | "StartsWith"
            | "EndsWith"
    );
    if returned != TypeHandle::builtin(if boolean { 2 } else { 8 }) {
        return Err(unsupported(e));
    }
    if method.ends_with("InRange") {
        if parameters.len() != 3 || parameters[1..].iter().any(|p| p != element) {
            return Err(unsupported(e));
        }
        return range_call(vm, element, args, method, boolean);
    }
    live::call(vm, e, args, element, &parameters, boolean)
}
