//! Sorted-set bulk construction follows the fixed .NET 8 refill policy.
//! The temporary List is a real managed object: ICollection.CopyTo may retain
//! its array, and comparer callbacks must observe subsequent reads/writes.
use super::*;

fn list_call(
    vm: &mut Runtime,
    list: &Value,
    ty: &TypeHandle,
    name: &str,
    parameters: &[TypeHandle],
    result: TypeHandle,
    arguments: &[Value],
) -> VmResult<Option<Value>> {
    let e = ExternalMethod {
        owner: ty.clone(),
        name: name.into(),
        assembly: usize::MAX,
        method_token: None,
        method_args: parameters.iter().cloned().chain([result]).collect(),
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            calling_convention: 0,
            sentinel: None,
            params: (0..parameters.len())
                .map(|i| TypeSig::MVar(i as u32))
                .collect(),
            return_type: TypeSig::MVar(parameters.len() as u32),
        },
    };
    let mut values = vec![list.clone()];
    values.extend_from_slice(arguments);
    vm.list_runtime_call(&e, &values)
        .ok_or_else(|| invalid("sorted-set temporary List dispatch"))?
}

/// ImmutableExtensions.TryGetCount checks the nongeneric collection first,
/// then ICollection<T>, and finally IReadOnlyCollection<T>. LINQ's count
/// helper has a different order and is deliberately not used here.
fn try_count(vm: &mut Runtime, source: &Value, item: &TypeHandle) -> VmResult<Option<i32>> {
    for (name, arguments) in [
        ("System.Collections.ICollection", vec![]),
        (
            "System.Collections.Generic.ICollection`1",
            vec![item.clone()],
        ),
        (
            "System.Collections.Generic.IReadOnlyCollection`1",
            vec![item.clone()],
        ),
    ] {
        let owner = generic(vm, name, &arguments);
        if vm.assignable(source, &owner)? {
            let count = vm
                .linq_interface(
                    source.clone(),
                    name,
                    arguments,
                    "get_Count",
                    vec![],
                    TypeSig::I4,
                    &[],
                )?
                .ok_or_else(|| invalid("sorted-set source Count returned void"))?;
            return Ok(Some(count.as_i32()?));
        }
    }
    Ok(None)
}

pub(super) fn empty_with_comparer(
    vm: &mut Runtime,
    ty: &TypeHandle,
    cmp: Value,
) -> VmResult<Value> {
    if matches!(cmp, Value::Null) {
        empty(vm, ty, Family::SortedSet)
    } else {
        tree::wrap(
            vm,
            ty.clone(),
            Family::SortedSet,
            Value::Null,
            0,
            cmp,
            Value::Null,
        )
    }
}

fn finish_list(
    vm: &mut Runtime,
    this: &Value,
    ty: &TypeHandle,
    list: Value,
    list_type: &TypeHandle,
) -> VmResult<Value> {
    let item = ty.generic_args[0].clone();
    let (array, count) = vm.list_storage(list.as_object()?)?;
    if count == 0 {
        return Ok(this.clone());
    }
    let cmp = get(vm, this, KEY_COMPARER)?;
    // Array.Sort wraps comparer exceptions. Deduplication below deliberately
    // calls the comparer directly: its exceptions must not receive that wrap.
    vm.array_sort_in_place(array, item.clone(), 0, count, cmp.clone(), false)?;
    let mut unique = 1;
    for index in 1..count {
        charge(vm, 1)?;
        let (current, previous) = match vm.heap.get(array)? {
            ObjectData::Array { elements, .. } => {
                (elements.at(index), elements.at(index - 1))
            }
            _ => return Err(invalid("sorted-set List backing array").into()),
        };
        // Keep evaluated arguments alive if the callback changes this array.
        let mark = vm.transient_roots.len();
        vm.transient_roots
            .extend([current.clone(), previous.clone()]);
        let comparison = vm.linq_compare(&item, &current, &previous, &cmp);
        vm.transient_roots.truncate(mark);
        if comparison? != 0 {
            // list[index++] = list[i] reads again after Compare has returned.
            if let ObjectData::Array { elements, .. } = vm.heap.get_mut(array)? {
                { let v = elements.get(index).expect("index in range"); elements.set(unique, v)?; }
            }
            unique += 1;
        }
    }
    list_call(
        vm,
        &list,
        list_type,
        "RemoveRange",
        &[TypeHandle::builtin(8), TypeHandle::builtin(8)],
        TypeHandle::builtin(1),
        &[
            Value::I32(unique as i32),
            Value::I32((count - unique) as i32),
        ],
    )?;
    let mut values = array_values(vm, array)?;
    values.truncate(unique);
    let root = tree::from_ordered(vm, ty, Family::SortedSet, &values)?;
    tree::publish(vm, this, ty, Family::SortedSet, false, root, unique as i32)?
        .ok_or_else(|| invalid("sorted-set refill returned void").into())
}

fn refill(vm: &mut Runtime, this: &Value, ty: &TypeHandle, source: Value) -> VmResult<Value> {
    let item = ty.generic_args[0].clone();
    let own_count = tree::count(vm, this)?;
    if own_count == 0 && try_count(vm, &source, &item)? == Some(0) {
        return Ok(this.clone());
    }
    let list_type = generic(vm, "System.Collections.Generic.List`1", &[item.clone()]);
    let list = Value::Object(vm.list_new_values(&list_type, vec![], 0)?);
    let _root = vm.heap.root(list.as_object()?)?;
    let enumerable = generic(vm, "System.Collections.Generic.IEnumerable`1", &[item]);
    list_call(
        vm,
        &list,
        &list_type,
        ".ctor",
        &[enumerable.clone()],
        TypeHandle::builtin(1),
        &[if own_count == 0 {
            source.clone()
        } else {
            this.clone()
        }],
    )?;
    if own_count != 0 {
        list_call(
            vm,
            &list,
            &list_type,
            "AddRange",
            &[enumerable],
            TypeHandle::builtin(1),
            &[source],
        )?;
    }
    finish_list(vm, this, ty, list, &list_type)
}

pub(super) fn from_values(
    vm: &mut Runtime,
    ty: TypeHandle,
    values: Vec<Value>,
    cmp: Value,
) -> VmResult<Value> {
    if vm.base_type_name(&ty)?.ends_with("+Builder") {
        // This path is used solely by CreateBuilder and has no input values.
        if !values.is_empty() {
            return Err(invalid("sorted-set builder bulk factory").into());
        }
        return tree::wrap(vm, ty, Family::SortedSet, Value::Null, 0, cmp, Value::Null);
    }
    let this = empty_with_comparer(vm, &ty, cmp)?;
    if values.is_empty() {
        return Ok(this);
    }
    let list_type = generic(vm, "System.Collections.Generic.List`1", &ty.generic_args);
    let length = values.len();
    let list = Value::Object(vm.list_new_values(&list_type, values, length)?);
    let _root = vm.heap.root(list.as_object()?)?;
    finish_list(vm, &this, &ty, list, &list_type)
}

pub(super) fn union(
    vm: &mut Runtime,
    this: &Value,
    ty: &TypeHandle,
    source: Value,
) -> VmResult<Value> {
    null_item(vm, &source, "other")?;
    let cmp = get(vm, this, KEY_COMPARER)?;
    let count = tree::count(vm, this)?;
    let source_ty = vm.value_type(&source)?;
    let source_name = vm.base_type_name(&source_ty)?;
    if family(&source_name) == Some(Family::SortedSet) && source_ty.generic_args == ty.generic_args
    {
        // TryCastToImmutableSortedSet freezes a Builder even if its comparer
        // differs and we ultimately need to enumerate the original Builder.
        let other = if source_name.ends_with("+Builder") {
            tree::to_immutable(vm, &source, &source_ty, Family::SortedSet)?
        } else {
            source.clone()
        };
        vm.transient_roots.push(other.clone());
        if cmp == get(vm, &other, KEY_COMPARER)? {
            let other_count = tree::count(vm, &other)?;
            if other_count == 0 {
                return Ok(this.clone());
            }
            if count == 0 {
                return Ok(other);
            }
            if other_count > count {
                return union(vm, &other, ty, this.clone());
            }
        }
    }
    let refill_needed = count == 0
        || try_count(vm, &source, &ty.generic_args[0])?
            .is_some_and(|n| (count.wrapping_add(n) as f32) * 0.15_f32 > count as f32);
    if refill_needed {
        return refill(vm, this, ty, source);
    }
    let mut root = tree::root(vm, this)?;
    visit_source(vm, source, &ty.generic_args[0], |vm, entry| {
        root = tree_keyed::add(
            vm,
            root.clone(),
            entry,
            ty,
            Family::SortedSet,
            &cmp,
            &Value::Null,
            false,
        )?
        .0;
        Ok(true)
    })?;
    let count = tree::size(vm, &root)?;
    tree::publish(vm, this, ty, Family::SortedSet, false, root, count)?
        .ok_or_else(|| invalid("sorted-set union returned void").into())
}

pub(super) fn with_comparer(
    vm: &mut Runtime,
    this: &Value,
    ty: &TypeHandle,
    cmp: Value,
) -> VmResult<Value> {
    // WithComparer constructs a new empty wrapper even when changing back to
    // the default comparer; it does not canonicalize that wrapper to Empty.
    let result = tree::wrap(
        vm,
        ty.clone(),
        Family::SortedSet,
        Value::Null,
        0,
        cmp,
        Value::Null,
    )?;
    union(vm, &result, ty, this.clone())
}

pub(super) fn symmetric_difference(
    vm: &mut Runtime,
    this: &Value,
    ty: &TypeHandle,
    builder: bool,
    source: Value,
) -> VmResult<Option<Value>> {
    let own = own_type(vm, ty, Family::SortedSet);
    let original = if builder {
        tree::to_immutable(vm, this, ty, Family::SortedSet)?
    } else {
        this.clone()
    };
    vm.transient_roots.push(original.clone());
    // Builder.SymmetricExceptWith calls ToImmutable before the immutable
    // method checks its other argument, so null must still freeze/cache it.
    null_item(vm, &source, "other")?;
    let cmp = get(vm, &original, KEY_COMPARER)?;
    let initial = empty_with_comparer(vm, &own, cmp.clone())?;
    let other = union(vm, &initial, &own, source)?;
    vm.transient_roots.push(other.clone());
    let mut result = if tree::count(vm, &original)? == 0 {
        // Clear on an already empty set retains that exact wrapper, including
        // an empty noncanonical instance produced by WithComparer(default).
        original.clone()
    } else {
        empty_with_comparer(vm, &own, cmp.clone())?
    };
    for (from, except) in [(original.clone(), other.clone()), (other, original)] {
        let except_root = tree::root(vm, &except)?;
        visit_source(vm, from, &own.generic_args[0], |vm, entry| {
            let (found, _) = tree_keyed::find(
                vm,
                except_root.clone(),
                &entry,
                &own,
                Family::SortedSet,
                &cmp,
            )?;
            if tree::is_empty(&found) {
                let root = tree::root(vm, &result)?;
                let next = tree_keyed::add(
                    vm,
                    root,
                    entry,
                    &own,
                    Family::SortedSet,
                    &cmp,
                    &Value::Null,
                    false,
                )?
                .0;
                let count = tree::size(vm, &next)?;
                result = tree::publish(vm, &result, &own, Family::SortedSet, false, next, count)?
                    .ok_or_else(|| invalid("sorted-set symmetric result returned void"))?;
                vm.transient_roots.push(result.clone());
            }
            Ok(true)
        })?;
    }
    if builder {
        tree::commit(
            vm,
            this,
            tree::root(vm, &result)?,
            tree::count(vm, &result)?,
        )?;
        Ok(None)
    } else {
        Ok(Some(result))
    }
}
