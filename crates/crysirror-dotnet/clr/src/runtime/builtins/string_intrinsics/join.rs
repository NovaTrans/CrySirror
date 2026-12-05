//! The nine CoreCLR 8 String.Join entry points, using managed owners only.
use super::*;

#[cfg(test)]
mod tests;

enum Source {
    Strings(bool),
    Objects,
    Enumerable(TypeHandle),
}

fn shape(vm: &mut Runtime, e: &ExternalMethod, count: usize) -> Option<(bool, Source)> {
    let s = &e.signature;
    if e.owner != TypeHandle::builtin(14)
        || e.name != "Join"
        || s.has_this
        || s.explicit_this
        || s.calling_convention != 0
        || s.sentinel.is_some()
        || s.return_type != TypeSig::String
        || s.params.len() != count
        || s.generic_arity as usize != e.method_args.len()
        || !matches!(count, 2 | 4)
    {
        return None;
    }
    let character = match s.params[0] {
        TypeSig::Char => true,
        TypeSig::String => false,
        _ => return None,
    };
    let source = if e.method_args.is_empty() {
        match &s.params[1] {
            TypeSig::SzArray(element) if **element == TypeSig::String => {
                if count == 4 && s.params[2..] != [TypeSig::I4, TypeSig::I4] {
                    return None;
                }
                Source::Strings(count == 4)
            }
            TypeSig::SzArray(element) if **element == TypeSig::Object && count == 2 => {
                Source::Objects
            }
            TypeSig::GenericInst {
                is_value_type: false,
                args,
                ..
            } if !character && count == 2 && args == &[TypeSig::String] => {
                Source::Enumerable(TypeHandle::builtin(14))
            }
            _ => return None,
        }
    } else if e.method_args.len() == 1
        && count == 2
        && matches!(&s.params[1], TypeSig::GenericInst { is_value_type: false, args, .. }
            if args == &[TypeSig::MVar(0)])
    {
        Source::Enumerable(e.method_args[0].clone())
    } else {
        return None;
    };
    if let Source::Enumerable(element) = &source {
        let actual = vm
            .resolve_sig(e.assembly, &s.params[1], &[], &e.method_args)
            .ok()?;
        if !actual.is_builtin()
            || actual.generic_args != [element.clone()]
            || vm.base_type_name(&actual).ok().as_deref()
                != Some("System.Collections.Generic.IEnumerable`1")
        {
            return None;
        }
    }
    Some((character, source))
}

fn memory() -> Error {
    managed(
        "System.OutOfMemoryException",
        "String.Join output is too large",
    )
}

fn charge(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(u64::try_from(count).map_err(|_| memory())?)
        .ok_or_else(|| Error::ResourceLimit("String.Join work counter overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit(
            "String.Join execution budget exhausted".into(),
        ));
    }
    Ok(())
}

fn empty(vm: &mut Runtime) -> Result<Value> {
    if let Some(&object) = vm.interned.get(&Vec::<u16>::new()) {
        return Ok(Value::Object(object));
    }
    let object = vm.string_utf16(Vec::new())?;
    vm.interned.insert(Vec::new(), object);
    Ok(Value::Object(object))
}

fn string_units<'a>(vm: &'a Runtime, value: &Value) -> Result<&'a [u16]> {
    if matches!(value, Value::Null) {
        return Ok(&[]);
    }
    match vm.heap.get(value.as_object()?)? {
        ObjectData::String(units) => Ok(units),
        _ => Err(invalid("String.Join expected a string value")),
    }
}

fn existing_string(vm: &mut Runtime, value: Value) -> Result<Value> {
    string_units(vm, &value)?;
    if matches!(value, Value::Null) {
        empty(vm)
    } else {
        Ok(value)
    }
}

fn append(vm: &mut Runtime, output: &mut Vec<u16>, units: &[u16]) -> Result<()> {
    let count = output
        .len()
        .checked_add(units.len())
        .filter(|&n| n <= i32::MAX as usize)
        .ok_or_else(memory)?;
    charge(vm, units.len())?;
    vm.heap.check_string_allocation(count)?;
    output.try_reserve(units.len()).map_err(|_| memory())?;
    output.extend_from_slice(units);
    Ok(())
}

fn append_string(vm: &mut Runtime, output: &mut Vec<u16>, value: &Value) -> Result<()> {
    let length = string_units(vm, value)?.len();
    let count = output
        .len()
        .checked_add(length)
        .filter(|&n| n <= i32::MAX as usize)
        .ok_or_else(memory)?;
    charge(vm, length)?;
    vm.heap.check_string_allocation(count)?;
    output.try_reserve(length).map_err(|_| memory())?;
    output.extend_from_slice(string_units(vm, value)?);
    Ok(())
}

fn finish(vm: &mut Runtime, output: Vec<u16>) -> Result<Value> {
    if output.is_empty() {
        empty(vm)
    } else {
        vm.string_utf16(output).map(Value::Object)
    }
}

fn array(vm: &mut Runtime, value: &Value, strings: bool) -> Result<(ObjectRef, usize)> {
    let object = value.as_object()?;
    let (element, count) = match vm.heap.get(object)? {
        ObjectData::Array {
            element_type,
            lengths,
            lower_bounds,
            elements,
        } if lengths.len() == 1 && lower_bounds == &[0] && lengths[0] == elements.len() => {
            (element_type.clone(), elements.len())
        }
        _ => return Err(invalid("String.Join requires a zero-based vector")),
    };
    if if strings {
        element != TypeHandle::builtin(14)
    } else {
        vm.is_value_type(&element)?
    } {
        return Err(invalid(
            "String.Join array element type differs from its signature",
        ));
    }
    Ok((object, count))
}

fn item(vm: &Runtime, array: ObjectRef, index: usize) -> Result<Value> {
    match vm.heap.get(array)? {
        ObjectData::Array { elements, .. } => elements
            .get(index)
            
            .ok_or_else(|| invalid("String.Join array index exceeds its owner")),
        _ => Err(invalid("String.Join array owner changed")),
    }
}

fn strings(
    vm: &mut Runtime,
    owner: ObjectRef,
    start: usize,
    count: usize,
    separator: &[u16],
) -> VmResult<Value> {
    if count == 0 {
        return Ok(empty(vm)?);
    }
    if count == 1 {
        return Ok(existing_string(vm, item(vm, owner, start)?)?);
    }
    let mut length = (count - 1)
        .checked_mul(separator.len())
        .filter(|&n| n <= i32::MAX as usize)
        .ok_or_else(memory)?;
    charge(vm, count)?;
    for index in start..start + count {
        length = length
            .checked_add(string_units(vm, &item(vm, owner, index)?)?.len())
            .filter(|&n| n <= i32::MAX as usize)
            .ok_or_else(memory)?;
    }
    if length == 0 {
        return Ok(empty(vm)?);
    }
    charge(vm, length)?;
    vm.heap.check_string_allocation(length)?;
    let mut output = Vec::new();
    output.try_reserve_exact(length).map_err(|_| memory())?;
    for index in start..start + count {
        if index != start {
            output.extend_from_slice(separator);
        }
        output.extend_from_slice(string_units(vm, &item(vm, owner, index)?)?);
    }
    Ok(finish(vm, output)?)
}

fn text(vm: &mut Runtime, value: Value) -> VmResult<Value> {
    if matches!(value, Value::Null) {
        return Ok(value);
    }
    if let Value::Object(object) = &value {
        if matches!(vm.heap.get(*object)?, ObjectData::String(_)) {
            return Ok(value);
        }
    }
    let method = ExternalMethod {
        owner: TypeHandle::builtin(28),
        name: "ToString".into(),
        signature: signature(true, Vec::new(), TypeSig::String),
        assembly: usize::MAX,
        method_args: Vec::new(),
        method_token: None,
    };
    let target = vm.virtual_target(CallTarget::External(std::sync::Arc::new(method)), &value)?;
    let receiver = if let CallTarget::Managed(method) = &target {
        let owner = TypeHandle {
            assembly: method.assembly,
            token: vm.assembly(method.assembly)?.method(method.token)?.owner,
            generic_args: (method.type_args.clone()).into(),
        };
        if vm.is_value_type(&owner)? {
            match &value {
                Value::Object(object)
                    if matches!(vm.heap.get(*object)?, ObjectData::Boxed { .. }) =>
                {
                    Value::ByRef(ManagedByRef::Boxed(*object))
                }
                _ => value,
            }
        } else {
            value
        }
    } else {
        value
    };
    let result = vm
        .invoke_target(target, vec![receiver])?
        .ok_or_else(|| invalid("String.Join ToString returned void"))?;
    string_units(vm, &result)?;
    Ok(result)
}

fn objects(vm: &mut Runtime, owner: ObjectRef, count: usize, separator: &[u16]) -> VmResult<Value> {
    if count == 0 {
        return Ok(empty(vm)?);
    }
    let first = text(vm, item(vm, owner, 0)?)?;
    if count == 1 {
        return Ok(existing_string(vm, first)?);
    }
    let mut output = Vec::new();
    append_string(vm, &mut output, &first)?;
    for index in 1..count {
        charge(vm, 1)?;
        append(vm, &mut output, separator)?;
        let value = text(vm, item(vm, owner, index)?)?;
        append_string(vm, &mut output, &value)?;
    }
    Ok(finish(vm, output)?)
}

fn string_storage(vm: &mut Runtime, source: &Value) -> Result<Option<(ObjectRef, usize)>> {
    let Value::Object(object) = source else {
        return Ok(None);
    };
    match vm.heap.get(*object)? {
        ObjectData::Array { element_type, .. } if *element_type == TypeHandle::builtin(14) => {
            return array(vm, source, true).map(Some)
        }
        ObjectData::Instance { ty, .. } => {
            let actual = ty.clone();
            let base = vm.collection_native_base(&actual)?;
            if base.is_builtin()
                && base.generic_args == [TypeHandle::builtin(14)]
                && vm.base_type_name(&base)? == "System.Collections.Generic.List`1"
            {
                return vm.list_storage(*object).map(Some);
            }
        }
        _ => {}
    }
    Ok(None)
}

fn boxed(vm: &mut Runtime, value: Value, element: &TypeHandle) -> Result<Value> {
    if !vm.value_fits(&value, element)? {
        return Err(invalid("String.Join Current has the wrong value type"));
    }
    let value = vm.box_for_type(value, element)?;
    vm.transient_roots.push(value.clone());
    Ok(value)
}

fn span_formattable(vm: &mut Runtime, element: &TypeHandle) -> Result<bool> {
    if element.is_builtin() && matches!(element.token, 4..=13 | 24 | 25) {
        return Ok(true);
    }
    if !vm.is_value_type(element)? || vm.nullable_inner(element)?.is_some() {
        return Ok(false);
    }
    let interface = vm.builtin_type("System.ISpanFormattable");
    vm.type_assignable(element, &interface)
}

// A managed analogue of DefaultInterpolatedStringHandler's 256-char initial
// buffer. Its remaining capacity and retry writes are visible to guest formatters.
struct FormatBuffer {
    owner: ObjectRef,
    root: usize,
    length: usize,
    capacity: usize,
}

impl FormatBuffer {
    fn allocate(vm: &mut Runtime, capacity: usize) -> Result<ObjectRef> {
        charge(vm, capacity)?;
        vm.heap.check_array_allocation_for_type(
            &TypeHandle::builtin(3),
            capacity,
            1,
            &Value::I32(0),
        )?;
        let mut values = Vec::new();
        values.try_reserve_exact(capacity).map_err(|_| memory())?;
        values.resize(capacity, Value::I32(0));
        vm.make_array(TypeHandle::builtin(3), values)
    }
    fn new(vm: &mut Runtime) -> Result<Self> {
        let owner = Self::allocate(vm, 256)?;
        let root = vm.transient_roots.len();
        vm.transient_roots.push(Value::Object(owner));
        Ok(Self {
            owner,
            root,
            length: 0,
            capacity: 256,
        })
    }
    fn grow(&mut self, vm: &mut Runtime, required: usize) -> Result<()> {
        let desired = required.max(self.capacity.saturating_mul(2).min(0x3fff_ffdf));
        let capacity = if desired <= 1usize << 30 {
            desired.checked_next_power_of_two().ok_or_else(memory)?
        } else {
            desired
        };
        if capacity > i32::MAX as usize {
            return Err(memory());
        }
        let owner = Self::allocate(vm, capacity)?;
        for index in 0..self.length {
            let value = item(vm, self.owner, index)?;
            let ObjectData::Array { elements, .. } = vm.heap.get_mut(owner)? else {
                unreachable!()
            };
            elements.set(index, value)?;
        }
        charge(vm, self.length)?;
        self.owner = owner;
        self.capacity = capacity;
        vm.transient_roots[self.root] = Value::Object(owner);
        Ok(())
    }
    fn append(&mut self, vm: &mut Runtime, units: &[u16]) -> Result<()> {
        let count = self
            .length
            .checked_add(units.len())
            .filter(|&n| n <= i32::MAX as usize)
            .ok_or_else(memory)?;
        charge(vm, units.len())?;
        vm.heap.check_string_allocation(count)?;
        if count > self.capacity {
            self.grow(vm, count)?;
        }
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(self.owner)? else {
            unreachable!()
        };
        for (k, unit) in units.iter().take(count - self.length).enumerate() {
            elements.set(self.length + k, Value::I32(i32::from(*unit)))?;
        }
        self.length = count;
        Ok(())
    }
    fn append_string(&mut self, vm: &mut Runtime, value: &Value) -> Result<()> {
        let length = string_units(vm, value)?.len();
        let count = self
            .length
            .checked_add(length)
            .filter(|&n| n <= i32::MAX as usize)
            .ok_or_else(memory)?;
        charge(vm, length)?;
        vm.heap.check_string_allocation(count)?;
        if count > self.capacity {
            self.grow(vm, count)?;
        }
        for index in 0..length {
            let unit = string_units(vm, value)?[index];
            let ObjectData::Array { elements, .. } = vm.heap.get_mut(self.owner)? else {
                unreachable!()
            };
            elements.set(self.length + index, Value::I32(i32::from(unit)))?;
        }
        self.length = count;
        Ok(())
    }
    fn formatted(
        &mut self,
        vm: &mut Runtime,
        value: Value,
        element: &TypeHandle,
        provider: &Value,
    ) -> VmResult<()> {
        let mark = vm.transient_roots.len();
        let result = (|| {
            let original = value.clone();
            vm.transient_roots.push(original.clone());
            let value = boxed(vm, value, element)?;
            let receiver_root = vm.transient_roots.len() - 1;
            let enumeration = vm.enum_storage_type(element)?.is_some();
            if element.is_builtin() || enumeration {
                // Intrinsic numeric value types already own their exact text
                // conversion. Guest formatting callbacks take the interface path.
                if !enumeration && !vm.time_invariant_provider(provider)? {
                    return Err(Error::Unsupported(
                        "String.Join intrinsic value formatting requires invariant culture".into(),
                    )
                    .into());
                }
                let result = text(vm, value)?;
                return Ok(self.append_string(vm, &result)?);
            }
            let mut span_type = vm.builtin_type("System.Span`1");
            span_type.generic_args = (vec![TypeHandle::builtin(3)]).into();
            let mut format_type = vm.builtin_type("System.ReadOnlySpan`1");
            format_type.generic_args = (vec![TypeHandle::builtin(3)]).into();
            let provider_type = vm.builtin_type("System.IFormatProvider");
            let format = vm.span_from_array(&format_type, Value::Null, 0, None)?;
            let count = vm.make_array(TypeHandle::builtin(8), vec![Value::I32(0)])?;
            vm.transient_roots.push(Value::Object(count));
            // This is an internal descriptor, never an admitted guest MemberRef.
            // MVar carries already-resolved parameter identities without inventing
            // metadata tokens. Clear that descriptor context on a selected body.
            let method = ExternalMethod {
                owner: vm.builtin_type("System.ISpanFormattable"),
                name: "TryFormat".into(),
                signature: signature(
                    true,
                    vec![
                        TypeSig::MVar(0),
                        TypeSig::ByRef(Box::new(TypeSig::I4)),
                        TypeSig::MVar(1),
                        TypeSig::MVar(2),
                    ],
                    TypeSig::Bool,
                ),
                assembly: usize::MAX,
                method_args: vec![span_type.clone(), format_type, provider_type],
                method_token: None,
            };
            let mut target = vm.virtual_target(CallTarget::External(std::sync::Arc::new(method)), &value)?;
            let value_receiver;
            let mut receiver = match &mut target {
                CallTarget::Managed(method) => {
                    method.method_args.clear();
                    let owner = TypeHandle {
                        assembly: method.assembly,
                        token: vm.assembly(method.assembly)?.method(method.token)?.owner,
                        generic_args: (method.type_args.clone()).into(),
                    };
                    value_receiver = vm.is_value_type(&owner)?;
                    if value_receiver {
                        Value::ByRef(ManagedByRef::Boxed(value.as_object()?))
                    } else {
                        value
                    }
                }
                _ => {
                    return Err(Error::Unsupported(
                        "String.Join could not resolve the guest ISpanFormattable slot".into(),
                    )
                    .into())
                }
            };
            loop {
                charge(vm, 1)?;
                let destination = vm.span_from_array(
                    &span_type,
                    Value::Object(self.owner),
                    self.length as i32,
                    Some((self.capacity - self.length) as i32),
                )?;
                let result = vm
                    .invoke_target(
                        target.clone(),
                        vec![
                            receiver.clone(),
                            destination,
                            Value::ByRef(ManagedByRef::ArrayElement {
                                array: count,
                                index: 0,
                            }),
                            format.clone(),
                            provider.clone(),
                        ],
                    )?
                    .ok_or_else(|| invalid("String.Join TryFormat returned void"))?
                    .as_i32()?
                    != 0;
                if result {
                    let written = item(vm, count, 0)?.as_i32()?;
                    if written < 0 || written as usize > self.capacity - self.length {
                        return Err(
                            invalid("String.Join TryFormat returned an invalid length").into()
                        );
                    }
                    charge(vm, written as usize)?;
                    self.length += written as usize;
                    vm.heap.check_string_allocation(self.length)?;
                    break;
                }
                self.grow(vm, self.capacity.checked_add(1).ok_or_else(memory)?)?;
                // The interface cast in CoreCLR 8 copies T for each attempt.
                // Retrying must not retain mutations to that temporary receiver.
                let next = vm.box_for_type(original.clone(), element)?;
                vm.transient_roots[receiver_root] = next.clone();
                receiver = if value_receiver {
                    Value::ByRef(ManagedByRef::Boxed(next.as_object()?))
                } else {
                    next
                };
            }
            Ok(())
        })();
        vm.transient_roots.truncate(mark);
        result
    }
    fn finish(self, vm: &mut Runtime) -> Result<Value> {
        if self.length == 0 {
            return empty(vm);
        }
        charge(vm, self.length)?;
        vm.heap.check_string_allocation(self.length)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(self.length)
            .map_err(|_| memory())?;
        for index in 0..self.length {
            output.push(item(vm, self.owner, index)?.as_i32()? as u16);
        }
        finish(vm, output)
    }
}

fn enumerate(
    vm: &mut Runtime,
    source: Value,
    element: &TypeHandle,
    separator: &[u16],
) -> VmResult<Value> {
    let enumerator = vm.linq_enumerator(source, element)?;
    vm.transient_roots.push(enumerator.clone());
    let outcome = (|| {
        if !vm.linq_next(&enumerator)? {
            return Ok(empty(vm)?);
        }
        charge(vm, 1)?;
        let first = vm.linq_current(&enumerator, element)?;
        vm.transient_roots.push(first.clone());
        let character = *element == TypeHandle::builtin(3);
        let formattable = !character && span_formattable(vm, element)?;
        if character || formattable {
            if !vm.linq_next(&enumerator)? {
                let value = boxed(vm, first, element)?;
                let value = text(vm, value)?;
                return Ok(existing_string(vm, value)?);
            }
            if formattable {
                let provider = vm.globalization_get_current_culture(false)?;
                vm.transient_roots.push(provider.clone());
                let mut output = FormatBuffer::new(vm)?;
                output.formatted(vm, first, element, &provider)?;
                loop {
                    charge(vm, 1)?;
                    output.append(vm, separator)?;
                    let value = vm.linq_current(&enumerator, element)?;
                    output.formatted(vm, value, element, &provider)?;
                    if !vm.linq_next(&enumerator)? {
                        break;
                    }
                }
                return Ok(output.finish(vm)?);
            }
            let mut output = Vec::new();
            append(vm, &mut output, &[first.as_i32()? as u16])?;
            loop {
                charge(vm, 1)?;
                append(vm, &mut output, separator)?;
                let value = vm.linq_current(&enumerator, element)?.as_i32()? as u16;
                append(vm, &mut output, &[value])?;
                if !vm.linq_next(&enumerator)? {
                    break;
                }
            }
            return Ok(finish(vm, output)?);
        }
        let first = boxed(vm, first, element)?;
        let first = text(vm, first)?;
        vm.transient_roots.push(first.clone());
        if !vm.linq_next(&enumerator)? {
            return Ok(existing_string(vm, first)?);
        }
        let mut output = Vec::new();
        append_string(vm, &mut output, &first)?;
        loop {
            charge(vm, 1)?;
            append(vm, &mut output, separator)?;
            let mark = vm.transient_roots.len();
            let value = vm.linq_current(&enumerator, element)?;
            let value = boxed(vm, value, element)?;
            let value = text(vm, value)?;
            append_string(vm, &mut output, &value)?;
            vm.transient_roots.truncate(mark);
            if !vm.linq_next(&enumerator)? {
                break;
            }
        }
        Ok(finish(vm, output)?)
    })();
    let roots = match &outcome {
        Ok(value) => vec![enumerator.clone(), value.clone()],
        Err(_) => vec![enumerator.clone()],
    };
    vm.complete_with_cleanup(outcome, &roots, |vm| vm.linq_dispose(enumerator))
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let Some((character, source)) = shape(vm, e, args.len()) else {
        return Err(unsupported(e));
    };
    if matches!(args[1], Value::Null) {
        let name = if matches!(source, Source::Strings(_)) {
            "value"
        } else {
            "values"
        };
        return Err(vm.completion_parameter_error("System.ArgumentNullException", name));
    }
    let selected = if let Source::Strings(slice) = &source {
        let (owner, length) = array(vm, &args[1], true)?;
        let (start, count) = if *slice {
            let start = args[2].as_i32()?;
            let count = args[3].as_i32()?;
            if start < 0 {
                return Err(vm.completion_parameter_error(
                    "System.ArgumentOutOfRangeException",
                    "startIndex",
                ));
            }
            if count < 0 {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "count")
                );
            }
            if count as usize > length || start as usize > length - count as usize {
                return Err(vm.completion_parameter_error(
                    "System.ArgumentOutOfRangeException",
                    "startIndex",
                ));
            }
            (start as usize, count as usize)
        } else {
            (0, length)
        };
        Some((owner, start, count))
    } else {
        None
    };
    let separator = if character {
        vec![args[0].as_i32()? as u16]
    } else {
        let length = string_units(vm, &args[0])?.len();
        charge(vm, length)?;
        let mut units = Vec::new();
        units.try_reserve_exact(length).map_err(|_| memory())?;
        units.extend_from_slice(string_units(vm, &args[0])?);
        units
    };
    charge(vm, 1)?;
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let outcome = (|| {
        let value = match source {
            Source::Strings(_) => {
                let (owner, start, count) = selected.unwrap();
                strings(vm, owner, start, count, &separator)?
            }
            Source::Objects => {
                let (owner, count) = array(vm, &args[1], false)?;
                objects(vm, owner, count, &separator)?
            }
            Source::Enumerable(element) => {
                if element == TypeHandle::builtin(14) {
                    if let Some((owner, count)) = string_storage(vm, &args[1])? {
                        return Ok(Some(strings(vm, owner, 0, count, &separator)?));
                    }
                }
                enumerate(vm, args[1].clone(), &element, &separator)?
            }
        };
        Ok(Some(value))
    })();
    vm.transient_roots.truncate(mark);
    outcome
}
