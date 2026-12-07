//! Managed dictionary projections. Public IEnumerable views do not silently
//! acquire mutable array interfaces; immutable ICollection views retain the
//! dictionary's actual key and value comparer behavior.
use super::*;
const KEY_ENUM: &str = "UnityClr.ImmutableKeysEnumerable`2";
const VALUE_ENUM: &str = "UnityClr.ImmutableValuesEnumerable`2";
const KEY_COLLECTION: &str = "UnityClr.ImmutableKeysCollection`2";
const VALUE_COLLECTION: &str = "UnityClr.ImmutableValuesCollection`2";
const KEY_CURSOR: &str = "UnityClr.ImmutableKeysCursor`2";
const VALUE_CURSOR: &str = "UnityClr.ImmutableValuesCursor`2";

pub(super) fn recognizes(name: &str) -> bool {
    matches!(
        name,
        KEY_ENUM | VALUE_ENUM | KEY_COLLECTION | VALUE_COLLECTION | KEY_CURSOR | VALUE_CURSOR
    )
}
pub(super) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if !recognizes(name) || ty.generic_args.len() != 2 {
        return vec![];
    }
    let output = ty.generic_args[usize::from(name.contains("Values"))].clone();
    if matches!(name, KEY_CURSOR | VALUE_CURSOR) {
        vec![("System.Collections.Generic.IEnumerator`1", vec![output])]
    } else if matches!(name, KEY_COLLECTION | VALUE_COLLECTION) {
        vec![
            ("System.Collections.Generic.ICollection`1", vec![output]),
            ("System.Collections.ICollection", vec![]),
        ]
    } else {
        vec![("System.Collections.Generic.IEnumerable`1", vec![output])]
    }
}
pub(super) fn new(
    vm: &mut Runtime,
    source: &Value,
    ty: &TypeHandle,
    kind: Family,
    builder: bool,
    values: bool,
    collection: bool,
) -> VmResult<Value> {
    let name = match (values, collection) {
        (false, false) => KEY_ENUM,
        (true, false) => VALUE_ENUM,
        (false, true) => KEY_COLLECTION,
        (true, true) => VALUE_COLLECTION,
    };
    let view_ty = generic(vm, name, &ty.generic_args);
    // The hash dictionary builder's yield iterator reads the builder when
    // iteration starts. Sorted dictionary projections capture their root.
    let live = builder && kind == Family::Dictionary && !collection;
    let data = if live {
        Value::Null
    } else {
        get(vm, source, DATA)?
    };
    let fields = HashMap::from_iter([
        (field(&view_ty, OWNER), vm.deref(source)?),
        (field(&view_ty, DATA), data),
        (field(&view_ty, MODE), Value::I32(i32::from(live))),
        (field(&view_ty, TREE_ROOT), get(vm, source, TREE_ROOT)?),
        (
            field(&view_ty, TREE_STORAGE),
            get(vm, source, TREE_STORAGE)?,
        ),
    ]);
    Ok(Value::Object(vm.heap.allocate(ObjectData::Instance {
        ty: view_ty,
        fields: fields.into(),
    })?))
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[TypeHandle],
    r: &TypeHandle,
    ty: &TypeHandle,
) -> VmResult<Option<Value>> {
    require(ty.generic_args.len() == 2 && e.signature.has_this, e)?;
    let name = vm.base_type_name(ty)?;
    let this = &args[0];
    let values = name.contains("Values");
    let output = ty.generic_args[usize::from(values)].clone();
    let void = TypeHandle::builtin(1);
    let boolty = TypeHandle::builtin(2);
    let int = TypeHandle::builtin(8);
    let object = TypeHandle::builtin(28);
    let declared = vm.base_type_name(&e.owner)?;
    let cursor = matches!(name.as_str(), KEY_CURSOR | VALUE_CURSOR);
    if cursor {
        require(p.is_empty() && e.method_args.is_empty(), e)?;
        return match e.name.as_str() {
            "get_Current" => {
                let nongeneric = declared == "System.Collections.IEnumerator";
                require(*r == if nongeneric { object } else { output.clone() }, e)?;
                let current = get(vm, this, CURRENT)?;
                if nongeneric {
                    vm.box_for_type(current, &output)
                        .map(Some)
                        .map_err(Into::into)
                } else {
                    Ok(Some(current))
                }
            }
            "Reset" => {
                require(*r == void, e)?;
                Err(readonly())
            }
            "Dispose" => {
                require(*r == void, e)?;
                put(vm, this, DISPOSED, Value::I32(1))?;
                let child = get(vm, this, tree_enum::CHILD)?;
                if !matches!(child, Value::Null) {
                    tree_enum::dispose(vm, &child)?;
                }
                Ok(None)
            }
            "MoveNext" => {
                require(*r == boolty, e)?;
                if number(vm, this, DISPOSED, 0)? != 0 {
                    return Ok(boolean(false));
                }
                if number(vm, this, TREE_STORAGE, 0)? != 0 {
                    let hash = number(vm, this, TREE_STORAGE, 0)? == 4;
                    let kind = if hash {
                        Family::Dictionary
                    } else {
                        Family::SortedDictionary
                    };
                    let mut child = get(vm, this, tree_enum::CHILD)?;
                    if matches!(child, Value::Null) {
                        let live = number(vm, this, MODE, 0)? != 0;
                        let owner = if live {
                            get(vm, this, OWNER)?
                        } else {
                            Value::Null
                        };
                        let root = if live {
                            get(vm, &owner, TREE_ROOT)?
                        } else {
                            get(vm, this, TREE_ROOT)?
                        };
                        child = tree_enum::create(vm, root, owner, ty, kind, true, false, 0)?;
                        put(vm, this, tree_enum::CHILD, child.clone())?;
                    }
                    let next = tree_enum::advance(vm, &child, kind);
                    if next.is_err() {
                        put(vm, this, DISPOSED, Value::I32(1))?;
                        tree_enum::dispose(vm, &child)?;
                    }
                    if !next? {
                        tree_enum::dispose(vm, &child)?;
                        put(vm, this, DISPOSED, Value::I32(1))?;
                        return Ok(boolean(false));
                    }
                    let current = tree_enum::current(vm, &child)?;
                    let pair = generic(vm, PAIR, &ty.generic_args);
                    let (key, value) = vm.ordered_pair_parts(&current, &pair)?;
                    put(vm, this, CURRENT, if values { value } else { key })?;
                    return Ok(boolean(true));
                }
                let source = get(vm, this, OWNER)?;
                let live = number(vm, this, MODE, 0)? != 0;
                let position = number(vm, this, POSITION, -1)?;
                if position < 0 && live {
                    put(vm, this, DATA, get(vm, &source, DATA)?)?;
                    put(
                        vm,
                        this,
                        VERSION,
                        Value::I32(expected_version(vm, &source)?),
                    )?;
                }
                if live {
                    if let Err(error) = check_version(vm, &source, number(vm, this, VERSION, 0)?) {
                        put(vm, this, DISPOSED, Value::I32(1))?;
                        return Err(error);
                    }
                }
                let state = snapshot(vm, this)?;
                let next = position.saturating_add(1) as usize;
                if next >= state.values.len() {
                    put(vm, this, DISPOSED, Value::I32(1))?;
                    return Ok(boolean(false));
                }
                let pair = generic(vm, PAIR, &ty.generic_args);
                let (key, value) = vm.ordered_pair_parts(&state.values[next], &pair)?;
                put(vm, this, CURRENT, if values { value } else { key })?;
                put(vm, this, POSITION, Value::I32(next as i32))?;
                Ok(boolean(true))
            }
            _ => Err(unsupported(e)),
        };
    }
    if e.name == "GetEnumerator" {
        let expected = generic(
            vm,
            "System.Collections.Generic.IEnumerator`1",
            &[output.clone()],
        );
        let ng = vm.builtin_type("System.Collections.IEnumerator");
        require(p.is_empty() && (*r == expected || *r == ng), e)?;
        let cursor_ty = generic(
            vm,
            if values { VALUE_CURSOR } else { KEY_CURSOR },
            &ty.generic_args,
        );
        let current = vm.default_value(&output)?;
        let fields = HashMap::from_iter([
            (field(&cursor_ty, OWNER), get(vm, this, OWNER)?),
            (field(&cursor_ty, DATA), get(vm, this, DATA)?),
            (field(&cursor_ty, MODE), get(vm, this, MODE)?),
            (field(&cursor_ty, POSITION), Value::I32(-1)),
            (field(&cursor_ty, DISPOSED), Value::I32(0)),
            (field(&cursor_ty, CURRENT), current),
            (field(&cursor_ty, TREE_ROOT), get(vm, this, TREE_ROOT)?),
            (
                field(&cursor_ty, TREE_STORAGE),
                get(vm, this, TREE_STORAGE)?,
            ),
        ]);
        return Ok(Some(Value::Object(vm.heap.allocate(
            ObjectData::Instance {
                ty: cursor_ty,
                fields: fields.into(),
            },
        )?)));
    }
    require(
        matches!(name.as_str(), KEY_COLLECTION | VALUE_COLLECTION),
        e,
    )?;
    let source = get(vm, this, OWNER)?;
    let source_type = vm.value_type(&source)?;
    match e.name.as_str() {
        "get_Count" => {
            require(p.is_empty() && *r == int, e)?;
            Ok(Some(Value::I32(snapshot(vm, this)?.values.len() as i32)))
        }
        "get_IsReadOnly" | "get_IsSynchronized" => {
            require(p.is_empty() && *r == boolty, e)?;
            Ok(boolean(true))
        }
        "get_SyncRoot" => {
            require(p.is_empty() && *r == object, e)?;
            Ok(Some(vm.deref(this)?))
        }
        "Add" | "Remove" | "Clear" => {
            require(
                if e.name == "Clear" {
                    p.is_empty() && *r == void
                } else {
                    p == [output] && *r == if e.name == "Remove" { boolty } else { void }
                },
                e,
            )?;
            Err(readonly())
        }
        "Contains" => {
            require(p == [output] && *r == boolty, e)?;
            keyed::view_contains(vm, &source, &source_type, values, &args[1]).map(boolean)
        }
        "CopyTo" => {
            let array = vector(vm, &output)?;
            let base = vm.builtin_type("System.Array");
            require(
                p == [
                    if declared == "System.Collections.ICollection" {
                        base
                    } else {
                        array
                    },
                    int,
                ] && *r == void,
                e,
            )?;
            null_item(vm, &args[1], "array")?;
            let destination = args[1].as_object()?;
            let length = match vm.heap.get(destination)? {
                ObjectData::Array { elements, .. } => elements.len(),
                _ => return Err(invalid("collection view copy destination").into()),
            };
            let index = args[2].as_i32()?;
            let snapshot = snapshot(vm, this)?;
            if index < 0
                || index as usize > length
                || snapshot.values.len() > length - index as usize
            {
                return Err(parameter(
                    vm,
                    "System.ArgumentOutOfRangeException",
                    "arrayIndex",
                ));
            }
            if snapshot.values.is_empty() {
                return Ok(None);
            }
            let pair = generic(vm, PAIR, &ty.generic_args);
            let mut items = Vec::new();
            for entry in snapshot.values {
                charge(vm, 1)?;
                let (key, value) = vm.ordered_pair_parts(&entry, &pair)?;
                items.push(if values { value } else { key });
            }
            let array = vm.make_array(output, items)?;
            let _root = vm.heap.root(array)?;
            vm.array_copy_into(array, destination, index)?;
            Ok(None)
        }
        _ => Err(unsupported(e)),
    }
}
