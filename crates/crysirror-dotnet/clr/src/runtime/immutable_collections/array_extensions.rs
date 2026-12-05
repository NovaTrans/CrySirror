//! Array-specific LINQ signatures are distinct from Enumerable signatures.
//! Eager operations retain array/default and predicate contracts; deferred
//! operations use the existing managed LINQ plan and its disposal machinery.
use super::*;
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[TypeHandle],
    r: &TypeHandle,
) -> VmResult<Option<Value>> {
    require(
        !e.signature.has_this && !p.is_empty() && !e.method_args.is_empty(),
        e,
    )?;
    let source_type = &p[0];
    let name = vm.base_type_name(source_type)?;
    let builder = name == "System.Collections.Immutable.ImmutableArray`1+Builder";
    require(
        (name == Family::Array.name() || builder) && source_type.generic_args.len() == 1,
        e,
    )?;
    if builder {
        null_item(vm, &args[0], "builder")?;
    }
    let item = source_type.generic_args[0].clone();
    let boolty = TypeHandle::builtin(2);
    let int = TypeHandle::builtin(8);
    let predicate = generic(vm, "System.Func`2", &[item.clone(), boolty.clone()]);
    // These specialized overloads validate callbacks before dereferencing a
    // default ImmutableArray; Any/All and deferred Select/Where validate the
    // array first. Keep that observable distinction from the .NET 8 source.
    if matches!(
        e.name.as_str(),
        "First" | "FirstOrDefault" | "Last" | "LastOrDefault" | "Single" | "SingleOrDefault"
    ) && p.len() == 2
    {
        null_item(vm, &args[1], "predicate")?;
    }
    if e.name == "Aggregate" {
        if e.method_args.len() == 3 {
            null_item(vm, &args[3], "resultSelector")?;
        }
        let index = if e.method_args.len() == 1 { 1 } else { 2 };
        if let Some(function) = args.get(index) {
            null_item(vm, function, "func")?;
        }
    }
    if e.name == "ToDictionary" {
        if let Some(selector) = args.get(1) {
            null_item(vm, selector, "keySelector")?;
        }
        if e.method_args.len() == 3 {
            if let Some(selector) = args.get(2) {
                null_item(vm, selector, "elementSelector")?;
            }
        }
    }
    if e.name == "SequenceEqual"
        && p.get(2)
            .is_some_and(|ty| kind_name(vm, ty, "System.Func`3"))
    {
        null_item(vm, &args[2], "predicate")?;
    }
    if e.name == "SequenceEqual"
        && p.get(1)
            .is_some_and(|ty| kind_name(vm, ty, "System.Collections.Generic.IEnumerable`1"))
    {
        null_item(vm, &args[1], "items")?;
    }
    if e.name == "ElementAtOrDefault" {
        require(
            !builder
                && e.method_args == [item.clone()]
                && p == [source_type.clone(), int.clone()]
                && *r == item,
            e,
        )?;
        if args[1].as_i32()? < 0 {
            return Ok(Some(vm.default_value(&item)?));
        }
    }
    let state = snapshot(vm, &args[0])?;
    let values = &state.values;
    let length = values.len();
    match e.name.as_str() {
        "Select" | "Where" | "SelectMany" => {
            require(!builder, e)?;
            let valid = match e.name.as_str() {
                "Where" => {
                    e.method_args == [item.clone()]
                        && p == [source_type.clone(), predicate]
                        && named(
                            vm,
                            r,
                            "System.Collections.Generic.IEnumerable`1",
                            std::slice::from_ref(&item),
                        )
                }
                "Select" => {
                    e.method_args.len() == 2
                        && e.method_args[0] == item
                        && p.len() == 2
                        && named(vm, &p[1], "System.Func`2", &e.method_args)
                        && named(
                            vm,
                            r,
                            "System.Collections.Generic.IEnumerable`1",
                            &e.method_args[1..],
                        )
                }
                _ => {
                    if e.method_args.len() != 3 || e.method_args[0] != item || p.len() != 3 {
                        false
                    } else {
                        let inner = generic(
                            vm,
                            "System.Collections.Generic.IEnumerable`1",
                            &e.method_args[1..2],
                        );
                        named(vm, &p[1], "System.Func`2", &[item.clone(), inner])
                            && named(vm, &p[2], "System.Func`3", &e.method_args)
                            && named(
                                vm,
                                r,
                                "System.Collections.Generic.IEnumerable`1",
                                &e.method_args[2..],
                            )
                    }
                }
            };
            require(valid, e)?;
            let mut delegated = e.clone();
            delegated.owner = vm.builtin_type("System.Linq.Enumerable");
            vm.linq_call(&delegated, args)
                .ok_or_else(|| unsupported(e))?
        }
        "ToArray" => {
            require(
                !builder
                    && e.method_args == [item.clone()]
                    && p.len() == 1
                    && *r == vector(vm, &item)?,
                e,
            )?;
            Ok(Some(Value::Object(if length == 0 {
                state.data
            } else {
                vm.make_array(item, values.clone())?
            })))
        }
        "ElementAt" | "ElementAtOrDefault" => {
            require(
                !builder
                    && e.method_args == [item.clone()]
                    && p == [source_type.clone(), int]
                    && *r == item,
                e,
            )?;
            let index = args[1].as_i32()?;
            if index >= 0 && (index as usize) < length {
                Ok(Some(values[index as usize].clone()))
            } else if e.name == "ElementAtOrDefault" {
                Ok(Some(vm.default_value(&item)?))
            } else {
                Err(managed("System.IndexOutOfRangeException", "immutable array index").into())
            }
        }
        "Any" | "All" | "First" | "FirstOrDefault" | "Last" | "LastOrDefault" | "Single"
        | "SingleOrDefault" => {
            let name = e.name.as_str();
            let test = matches!(name, "Any" | "All");
            require(
                e.method_args == [item.clone()]
                    && (p == [source_type.clone()]
                        || !builder && p == [source_type.clone(), predicate])
                    && *r == if test { boolty } else { item.clone() }
                    && (!builder
                        || matches!(
                            name,
                            "Any" | "First" | "FirstOrDefault" | "Last" | "LastOrDefault"
                        )),
                e,
            )?;
            let has_predicate = p.len() == 2;
            if name == "All" {
                require(has_predicate, e)?;
            }
            if has_predicate {
                null_item(vm, &args[1], "predicate")?;
            }
            if !has_predicate {
                if name == "Any" {
                    return Ok(boolean(length > 0));
                }
                if length == 0 {
                    return if name.ends_with("OrDefault") {
                        Ok(Some(vm.default_value(&item)?))
                    } else {
                        Err(managed(
                            "System.InvalidOperationException",
                            "sequence contains no elements",
                        )
                        .into())
                    };
                }
                if name.starts_with("Single") && length != 1 {
                    return Err(managed(
                        "System.InvalidOperationException",
                        "sequence contains more than one element",
                    )
                    .into());
                }
                return Ok(Some(
                    values[if name.starts_with("Last") {
                        length - 1
                    } else {
                        0
                    }]
                    .clone(),
                ));
            }
            let mut found = None;
            for offset in 0..length {
                let value = &values[if name.starts_with("Last") {
                    length - 1 - offset
                } else {
                    offset
                }];
                charge(vm, 1)?;
                let matches = vm
                    .linq_delegate(args[1].clone(), std::slice::from_ref(value))?
                    .as_i32()?
                    != 0;
                if name == "All" && !matches {
                    return Ok(boolean(false));
                }
                if !matches {
                    continue;
                }
                if name == "Any" {
                    return Ok(boolean(true));
                }
                if name.starts_with("Single") && found.is_some() {
                    return Err(managed(
                        "System.InvalidOperationException",
                        "sequence contains more than one matching element",
                    )
                    .into());
                }
                found = Some(value.clone());
                if name.starts_with("First") || name.starts_with("Last") {
                    break;
                }
            }
            if test {
                return Ok(boolean(name == "All"));
            }
            if let Some(value) = found {
                Ok(Some(value))
            } else if name.ends_with("OrDefault") {
                Ok(Some(vm.default_value(&item)?))
            } else {
                Err(managed(
                    "System.InvalidOperationException",
                    "sequence contains no matching element",
                )
                .into())
            }
        }
        "SequenceEqual" => {
            require(
                !builder
                    && e.method_args.len() == 2
                    && e.method_args[1] == item
                    && p.len() == 3
                    && *r == boolty,
                e,
            )?;
            let other = e.method_args[0].clone();
            let other_array = generic(vm, Family::Array.name(), std::slice::from_ref(&other));
            let other_enumerable = generic(
                vm,
                "System.Collections.Generic.IEnumerable`1",
                std::slice::from_ref(&other),
            );
            let comparer = comparer_type(vm, &item, false);
            let comparison = generic(vm, "System.Func`3", &[item.clone(), item.clone(), boolty]);
            let delegate = p[2] == comparison;
            require(
                (p[1] == other_array || p[1] == other_enumerable)
                    && (p[2] == comparer || delegate && p[1] == other_array),
                e,
            )?;
            if delegate {
                null_item(vm, &args[2], "predicate")?;
            }
            let mut index = 0;
            let mut equal = true;
            let mut compare = |vm: &mut Runtime, value: Value| -> VmResult<bool> {
                if index >= length {
                    equal = false;
                    return Ok(false);
                }
                let matches = if delegate {
                    vm.linq_delegate(args[2].clone(), &[values[index].clone(), value])?
                        .as_i32()?
                        != 0
                } else {
                    vm.linq_equal(&item, &values[index], &value, &args[2])?
                };
                index += 1;
                if !matches {
                    equal = false;
                }
                Ok(matches)
            };
            if p[1] == other_array {
                let other_state = snapshot(vm, &args[1])?;
                if state.data == other_state.data {
                    return Ok(boolean(true));
                }
                if other_state.values.len() != length {
                    return Ok(boolean(false));
                }
                for value in other_state.values {
                    charge(vm, 1)?;
                    if !compare(vm, value)? {
                        break;
                    }
                }
            } else {
                visit_source(vm, args[1].clone(), &other, &mut compare)?;
            }
            Ok(boolean(equal && index == length))
        }
        "Aggregate" => {
            require(!builder, e)?;
            let (accumulate, mut result, start, function, selector) = if e.method_args.len() == 1 {
                let f = generic(
                    vm,
                    "System.Func`3",
                    &[item.clone(), item.clone(), item.clone()],
                );
                require(
                    e.method_args == [item.clone()] && p == [source_type.clone(), f] && *r == item,
                    e,
                )?;
                null_item(vm, &args[1], "func")?;
                if values.is_empty() {
                    return Ok(Some(vm.default_value(&item)?));
                }
                (item.clone(), values[0].clone(), 1, 1, None)
            } else {
                require(
                    (e.method_args.len() == 2 || e.method_args.len() == 3)
                        && e.method_args.last() == Some(&item),
                    e,
                )?;
                let accumulator = e.method_args[0].clone();
                let f = generic(
                    vm,
                    "System.Func`3",
                    &[accumulator.clone(), item.clone(), accumulator.clone()],
                );
                let mut expected = vec![source_type.clone(), accumulator.clone(), f];
                let selector = if e.method_args.len() == 3 {
                    let outtype = e.method_args[1].clone();
                    expected.push(generic(
                        vm,
                        "System.Func`2",
                        &[accumulator.clone(), outtype.clone()],
                    ));
                    require(*r == outtype, e)?;
                    Some(3)
                } else {
                    require(*r == accumulator, e)?;
                    None
                };
                require(p == expected, e)?;
                null_item(vm, &args[2], "func")?;
                if let Some(index) = selector {
                    null_item(vm, &args[index], "resultSelector")?;
                }
                (accumulator, args[1].clone(), 0, 2, selector)
            };
            vm.transient_roots.push(result.clone());
            for value in &values[start..] {
                charge(vm, 1)?;
                result = vm.linq_delegate(args[function].clone(), &[result, value.clone()])?;
                if !vm.value_fits(&result, &accumulate)? {
                    return Err(invalid("aggregate returned wrong accumulator type").into());
                }
                vm.transient_roots.push(result.clone());
            }
            if let Some(selector) = selector {
                result = vm.linq_delegate(args[selector].clone(), &[result])?;
            }
            Ok(Some(result))
        }
        "ToDictionary" => {
            require(
                !builder
                    && (e.method_args.len() == 2 || e.method_args.len() == 3)
                    && e.method_args.last() == Some(&item)
                    && kind_name(vm, r, "System.Collections.Generic.Dictionary`2"),
                e,
            )?;
            let key = e.method_args[0].clone();
            let value = if e.method_args.len() == 3 {
                e.method_args[1].clone()
            } else {
                item.clone()
            };
            require(r.generic_args == [key.clone(), value.clone()], e)?;
            let key_selector = generic(vm, "System.Func`2", &[item.clone(), key.clone()]);
            let mut expected = vec![source_type.clone(), key_selector];
            let value_selector = if e.method_args.len() == 3 {
                expected.push(generic(vm, "System.Func`2", &[item.clone(), value.clone()]));
                Some(2)
            } else {
                None
            };
            let base = expected.len();
            if p.len() == base + 1 {
                expected.push(comparer_type(vm, &key, false));
            }
            require(p == expected, e)?;
            null_item(vm, &args[1], "keySelector")?;
            if let Some(index) = value_selector {
                null_item(vm, &args[index], "elementSelector")?;
            }
            let comparer = if p.len() > base {
                args[base].clone()
            } else {
                Value::Null
            };
            let result = vm.dictionary_new(r, length as i32, comparer)?;
            vm.transient_roots.push(result.clone());
            for source in values {
                charge(vm, 1)?;
                let key = vm.linq_delegate(args[1].clone(), std::slice::from_ref(source))?;
                vm.transient_roots.push(key.clone());
                let value = if let Some(index) = value_selector {
                    vm.linq_delegate(args[index].clone(), std::slice::from_ref(source))?
                } else {
                    source.clone()
                };
                vm.transient_roots.push(value.clone());
                vm.linq_interface(
                    result.clone(),
                    "System.Collections.Generic.IDictionary`2",
                    (r.generic_args.clone()).into(),
                    "Add",
                    vec![TypeSig::Var(0), TypeSig::Var(1)],
                    TypeSig::Void,
                    &[key, value],
                )?;
            }
            Ok(Some(result))
        }
        _ => Err(unsupported(e)),
    }
}
