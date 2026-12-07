use super::*;

pub(super) fn new(
    vm: &mut Runtime,
    e: &ExternalMethod,
    receiver: &Value,
    ty: &TypeHandle,
    kind: Family,
    builder: bool,
    returned: &TypeHandle,
) -> VmResult<Value> {
    let declared = vm.base_type_name(&e.owner)?;
    let interface = declared.starts_with("System.Collections.Generic.IEnumerable")
        || declared == "System.Collections.IEnumerable"
        || declared == "System.Collections.IDictionary";
    let item = element(vm, ty, kind);
    let public = generic(
        vm,
        &(kind.name().to_owned() + "+Enumerator"),
        &ty.generic_args,
    );
    let generic_cursor = generic(
        vm,
        "System.Collections.Generic.IEnumerator`1",
        std::slice::from_ref(&item),
    );
    let cursor = vm.builtin_type("System.Collections.IEnumerator");
    let dictionary_cursor = vm.builtin_type("System.Collections.IDictionaryEnumerator");
    require(
        *returned == public
            || *returned == generic_cursor
            || *returned == cursor
            || kind.dictionary() && *returned == dictionary_cursor,
        e,
    )?;
    if kind.tree() {
        return tree_enum::new(vm, e, receiver, ty, kind, builder, returned);
    }
    let data = get(vm, receiver, DATA)?;
    if matches!(data, Value::Null) && !(kind == Family::Array && !interface) {
        return Err(managed(
            if kind == Family::Array && interface {
                "System.InvalidOperationException"
            } else {
                "System.NullReferenceException"
            },
            "uninitialized immutable enumerator",
        )
        .into());
    }
    let boxed = *returned != public;
    // Public array/queue/stack enumerators have a pattern-only value type;
    // their interface cursor is a separately traced object with the same state.
    let enum_ty = if boxed && matches!(kind, Family::Array | Family::Queue | Family::Stack) {
        generic(
            vm,
            &(kind.name().to_owned() + "+EnumeratorObject"),
            &ty.generic_args,
        )
    } else {
        public
    };
    let fields = HashMap::from_iter([
        (field(&enum_ty, DATA), data),
        (
            field(&enum_ty, OWNER),
            if builder {
                vm.deref(receiver)?
            } else {
                Value::Null
            },
        ),
        (
            field(&enum_ty, VERSION),
            Value::I32(expected_version(vm, receiver)?),
        ),
        (field(&enum_ty, POSITION), Value::I32(-1)),
        (
            field(&enum_ty, MODE),
            Value::I32(i32::from(declared == "System.Collections.IDictionary")),
        ),
        (field(&enum_ty, DISPOSED), Value::I32(0)),
    ]);
    if vm.base_type_name(&enum_ty)?.ends_with("+EnumeratorObject") {
        return Ok(Value::Object(vm.heap.allocate(ObjectData::Instance {
            ty: enum_ty,
            fields: fields.into(),
        })?));
    }
    let value = Value::Struct(Box::new(StructValue {
        ty: enum_ty.clone(),
        fields: fields.into(),
    }));
    if boxed {
        Ok(Value::Object(
            vm.heap.allocate(ObjectData::Boxed { ty: enum_ty, value })?,
        ))
    } else {
        Ok(value)
    }
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[TypeHandle],
    r: &TypeHandle,
    ty: &TypeHandle,
    kind: Family,
) -> VmResult<Option<Value>> {
    if kind.tree() {
        return tree_enum::call(vm, e, args, p, r, ty, kind);
    }
    require(p.is_empty() && e.method_args.is_empty(), e)?;
    let this = &args[0];
    let declared = vm.base_type_name(&e.owner)?;
    let intbool = TypeHandle::builtin(2);
    let void = TypeHandle::builtin(1);
    let object = TypeHandle::builtin(28);
    let item = element(vm, ty, kind);
    let dictionary = declared == "System.Collections.IDictionaryEnumerator";
    let nongeneric = declared == "System.Collections.IEnumerator" || dictionary;
    let disposed = number(vm, this, DISPOSED, 0)? != 0;
    if (disposed || matches!(get(vm, this, DATA)?, Value::Null))
        && e.name != "Dispose"
        && matches!(
            kind,
            Family::List
                | Family::Dictionary
                | Family::HashSet
                | Family::SortedDictionary
                | Family::SortedSet
        )
    {
        return Err(managed("System.ObjectDisposedException", "enumerator").into());
    }
    let owner = get(vm, this, OWNER)?;
    let live_array = kind == Family::Array && !matches!(owner, Value::Null);
    if live_array && e.name == "MoveNext" {
        if disposed {
            return Ok(boolean(false));
        }
        put(vm, this, DATA, get(vm, &owner, DATA)?)?;
    }
    if live_array && e.name == "Reset" {
        return Err(readonly());
    }
    if matches!(e.name.as_str(), "MoveNext" | "Reset")
        && !matches!(owner, Value::Null)
        && !live_array
    {
        check_version(vm, &owner, number(vm, this, VERSION, 0)?)?;
    }
    let position = number(vm, this, POSITION, -1)?;
    match e.name.as_str() {
        "Dispose" => {
            require(*r == void, e)?;
            if live_array
                || matches!(
                    kind,
                    Family::List
                        | Family::Dictionary
                        | Family::HashSet
                        | Family::SortedDictionary
                        | Family::SortedSet
                )
            {
                put(vm, this, DISPOSED, Value::I32(1))?;
            }
            Ok(None)
        }
        "Reset" => {
            require(*r == void, e)?;
            put(vm, this, POSITION, Value::I32(-1))?;
            Ok(None)
        }
        "MoveNext" => {
            require(*r == intbool, e)?;
            let data = snapshot(vm, if live_array { &owner } else { this })?;
            let next = position.saturating_add(1);
            let available = next >= 0 && (next as usize) < data.values.len();
            if live_array {
                if available {
                    put(vm, this, CURRENT, data.values[next as usize].clone())?;
                } else {
                    put(vm, this, DISPOSED, Value::I32(1))?;
                }
            }
            put(
                vm,
                this,
                POSITION,
                Value::I32(next.min(data.values.len() as i32)),
            )?;
            Ok(boolean(available))
        }
        "get_Current" | "get_Entry" | "get_Key" | "get_Value" => {
            if position < 0 && matches!(kind, Family::Queue | Family::Stack) {
                return Err(managed(
                    "System.InvalidOperationException",
                    "enumerator has no current element",
                )
                .into());
            }
            if live_array && e.name == "get_Current" {
                require(
                    *r == if nongeneric {
                        object.clone()
                    } else {
                        item.clone()
                    },
                    e,
                )?;
                let value = get(vm, this, CURRENT)?;
                let value = if matches!(value, Value::Null) {
                    vm.default_value(&item)?
                } else {
                    value
                };
                return if nongeneric {
                    vm.box_for_type(value, &item).map(Some).map_err(Into::into)
                } else {
                    Ok(Some(value))
                };
            }
            let data = snapshot(vm, this)?;
            if position < 0 || position as usize >= data.values.len() {
                return Err(managed(
                    if kind == Family::Array
                        && !nongeneric
                        && !vm.base_type_name(ty)?.ends_with("+EnumeratorObject")
                    {
                        "System.IndexOutOfRangeException"
                    } else {
                        "System.InvalidOperationException"
                    },
                    "enumerator has no current element",
                )
                .into());
            }
            let value = data.values[position as usize].clone();
            if e.name == "get_Current" {
                require(
                    *r == if nongeneric {
                        object.clone()
                    } else {
                        item.clone()
                    },
                    e,
                )?;
                if !nongeneric {
                    return Ok(Some(value));
                }
                if !kind.dictionary() || number(vm, this, MODE, 0)? == 0 {
                    return vm.box_for_type(value, &item).map(Some).map_err(Into::into);
                }
            }
            require(kind.dictionary(), e)?;
            let (key, value) = vm.ordered_pair_parts(&value, &item)?;
            if e.name == "get_Key" {
                require(*r == object, e)?;
                return vm
                    .box_for_type(key, &ty.generic_args[0])
                    .map(Some)
                    .map_err(Into::into);
            }
            if e.name == "get_Value" {
                require(*r == object, e)?;
                return vm
                    .box_for_type(value, &ty.generic_args[1])
                    .map(Some)
                    .map_err(Into::into);
            }
            let entry = vm.builtin_type("System.Collections.DictionaryEntry");
            let key = vm.box_for_type(key, &ty.generic_args[0])?;
            vm.transient_roots.push(key.clone());
            let value = vm.box_for_type(value, &ty.generic_args[1])?;
            let value = vm.ordered_pair(&entry, key, value);
            if e.name == "get_Current" {
                vm.box_for_type(value, &entry).map(Some).map_err(Into::into)
            } else {
                require(*r == entry, e)?;
                Ok(Some(value))
            }
        }
        _ => Err(unsupported(e)),
    }
}
