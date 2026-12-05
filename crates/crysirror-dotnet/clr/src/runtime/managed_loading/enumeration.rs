//! AssemblyLoadContext.All has the lifecycle of CoreCLR's yield iterator.
//! Its first MoveNext captures weak registry identities. Only Current is a
//! strong managed edge, including after exhaustion and the no-op Dispose.
use super::*;

pub(super) const ITERATOR: &str = "UnityClr.LoadContextAllIterator";
const STATE: u32 = 0xfcc7_0101;
const CREATOR: u32 = 0xfcc7_0102;
const SNAPSHOT: u32 = 0xfcc7_0103;
const NEXT: u32 = 0xfcc7_0104;
const CURRENT: u32 = 0xfcc7_0105;

fn key(vm: &mut Runtime, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, vm.builtin_type(ITERATOR))
}

fn get(vm: &mut Runtime, receiver: &Value, token: u32) -> Result<Value> {
    let field = key(vm, token);
    let ObjectData::Instance { fields, .. } = vm.heap.get(receiver.as_object()?)? else {
        return Err(invalid("load context iterator is not an instance"));
    };
    fields
        .get(&field)
        .cloned()
        .ok_or_else(|| invalid("load context iterator field is missing"))
}

fn put(vm: &mut Runtime, receiver: &Value, entries: &[(u32, Value)]) -> Result<()> {
    let fields = entries
        .iter()
        .map(|(token, value)| (key(vm, *token), value.clone()))
        .collect::<Vec<_>>();
    let object = receiver.as_object()?;
    let mut data = vm.heap.get(object)?.clone();
    let ObjectData::Instance { fields: target, .. } = &mut data else {
        return Err(invalid("load context iterator is not an instance"));
    };
    target.extend(fields);
    vm.heap.replace_data(object, data)
}

pub(super) fn new(vm: &mut Runtime, state: i32) -> Result<Value> {
    let ty = vm.builtin_type(ITERATOR);
    let creator = i64::try_from(vm.thread_id).map_err(|_| {
        Error::ResourceLimit("load context iterator thread identity overflow".into())
    })?;
    let fields = HashMap::from_iter([
        (
            FieldHandle::new(usize::MAX, STATE, ty.clone()),
            Value::I32(state),
        ),
        (
            FieldHandle::new(usize::MAX, CREATOR, ty.clone()),
            Value::I64(creator),
        ),
        (
            FieldHandle::new(usize::MAX, SNAPSHOT, ty.clone()),
            Value::Null,
        ),
        (
            FieldHandle::new(usize::MAX, NEXT, ty.clone()),
            Value::I64(0),
        ),
        (
            FieldHandle::new(usize::MAX, CURRENT, ty.clone()),
            Value::Null,
        ),
    ]);
    Ok(Value::Object(
        vm.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?,
    ))
}

fn move_next(vm: &mut Runtime, receiver: &Value) -> VmResult<bool> {
    let state = get(vm, receiver, STATE)?.as_i32()?;
    if state != 0 && state != 1 {
        return Ok(false);
    }
    // A failed MoveNext does not restart the iterator on a later invocation.
    put(vm, receiver, &[(STATE, Value::I32(-1))])?;
    if state == 0 {
        default_context(vm)?;
        let count = vm.managed_loading.contexts.len();
        work(vm, count)?;
        let mut ids = Vec::new();
        ids.try_reserve_exact(count)
            .map_err(|_| Error::ResourceLimit("load context weak snapshot allocation".into()))?;
        for (id, object) in vm.managed_loading.contexts.iter().enumerate() {
            if !vm.managed_loading.unloading.contains(&id) && vm.heap.is_live(*object) {
                ids.push(Value::I64(i64::try_from(id).map_err(|_| {
                    Error::ResourceLimit("load context snapshot identity overflow".into())
                })?));
            }
        }
        let element = vm.builtin_type("System.Int64");
        let snapshot = Value::Object(vm.make_array(element, ids)?);
        vm.transient_roots.push(snapshot.clone());
        put(vm, receiver, &[(SNAPSHOT, snapshot), (NEXT, Value::I64(0))])?;
    }
    let snapshot = get(vm, receiver, SNAPSHOT)?.as_object()?;
    let mut next = usize::try_from(get(vm, receiver, NEXT)?.as_i64()?)
        .map_err(|_| invalid("invalid load context snapshot position"))?;
    loop {
        let id = match vm.heap.get(snapshot)? {
            ObjectData::Array { elements, .. } => elements.get(next),
            _ => return Err(invalid("load context snapshot is not an array").into()),
        };
        let Some(id) = id else {
            put(vm, receiver, &[(SNAPSHOT, Value::Null)])?;
            return Ok(false);
        };
        work(vm, 1)?;
        next = next.checked_add(1).ok_or_else(|| {
            Error::ResourceLimit("load context snapshot position overflow".into())
        })?;
        let id = usize::try_from(id.as_i64()?)
            .map_err(|_| invalid("invalid load context snapshot identity"))?;
        let object = *vm
            .managed_loading
            .contexts
            .get(id)
            .ok_or_else(|| invalid("missing load context snapshot identity"))?;
        // The registry snapshot is weak, not a fresh enumeration on each call.
        // A context unloaded after the snapshot can still be yielded while
        // alive; a collected target is skipped, even if its heap slot is reused.
        if vm.heap.is_live(object) {
            let next = i64::try_from(next).map_err(|_| {
                Error::ResourceLimit("load context snapshot position overflow".into())
            })?;
            put(
                vm,
                receiver,
                &[
                    (NEXT, Value::I64(next)),
                    (CURRENT, Value::Object(object)),
                    (STATE, Value::I32(1)),
                ],
            )?;
            return Ok(true);
        }
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() {
        return None;
    }
    let owner = vm.base_type_name(&e.owner).ok()?;
    if !matches!(
        owner.as_str(),
        ITERATOR
            | "System.Collections.IEnumerable"
            | "System.Collections.Generic.IEnumerable`1"
            | "System.Collections.IEnumerator"
            | "System.Collections.Generic.IEnumerator`1"
            | "System.IDisposable"
    ) {
        return None;
    }
    let actual = args
        .first()
        .and_then(|value| vm.deref(value).ok())
        .and_then(|value| vm.value_type(&value).ok())?;
    if !actual.is_builtin()
        || !actual.generic_args.is_empty()
        || vm.base_type_name(&actual).ok()?.as_str() != ITERATOR
    {
        return None;
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = (|| {
        let bridge = e.assembly == usize::MAX
            && e.method_token.is_none()
            && e.name == "GetEnumerator"
            && e.signature.return_type == TypeSig::MVar(0)
            && e.method_args.len() == 1;
        if !e.signature.has_this
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 0
            || !e.signature.params.is_empty()
            || args.len() != 1
            || !e.method_args.is_empty() && !bridge
            || !vm.linq_signature_type_kind(e, &e.signature.return_type, 0)
        {
            return Err(unsupported(e));
        }
        let generic = matches!(
            owner.as_str(),
            "System.Collections.Generic.IEnumerable`1" | "System.Collections.Generic.IEnumerator`1"
        );
        if e.owner.generic_args.len() != usize::from(generic) {
            return Err(unsupported(e));
        }
        let element = vm.builtin_type(ALC);
        if generic && !vm.type_assignable(&element, &e.owner.generic_args[0])? {
            return Err(unsupported(e));
        }
        let returned = vm.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &e.method_args,
        )?;
        let receiver = &args[0];
        match (owner.as_str(), e.name.as_str()) {
            (
                "System.Collections.IEnumerable"
                | "System.Collections.Generic.IEnumerable`1"
                | ITERATOR,
                "GetEnumerator",
            ) => {
                let mut expected = vm.builtin_type(if owner == "System.Collections.IEnumerable" {
                    "System.Collections.IEnumerator"
                } else {
                    "System.Collections.Generic.IEnumerator`1"
                });
                if owner != "System.Collections.IEnumerable" {
                    expected.generic_args = if generic {
                        e.owner.generic_args.clone()
                    } else {
                        (vec![element]).into()
                    };
                }
                if returned != expected {
                    return Err(unsupported(e));
                }
                let reuse = get(vm, receiver, STATE)?.as_i32()? == -2
                    && u64::try_from(get(vm, receiver, CREATOR)?.as_i64()?).ok()
                        == Some(vm.thread_id);
                if reuse {
                    put(vm, receiver, &[(STATE, Value::I32(0))])?;
                    Ok(Some(vm.deref(receiver)?))
                } else {
                    Ok(Some(new(vm, 0)?))
                }
            }
            ("System.Collections.IEnumerator" | ITERATOR, "MoveNext")
                if returned == TypeHandle::builtin(2) =>
            {
                Ok(Some(Value::I32(i32::from(move_next(vm, receiver)?))))
            }
            ("System.Collections.IEnumerator" | ITERATOR, "Reset")
                if returned == TypeHandle::builtin(1) =>
            {
                Err(exception(
                    "System.NotSupportedException",
                    "Specified method is not supported.",
                ))
            }
            (
                "System.Collections.IEnumerator"
                | "System.Collections.Generic.IEnumerator`1"
                | ITERATOR,
                "get_Current",
            ) => {
                let expected = if owner == "System.Collections.IEnumerator" {
                    TypeHandle::builtin(28)
                } else if generic {
                    e.owner.generic_args[0].clone()
                } else {
                    element
                };
                if returned != expected {
                    return Err(unsupported(e));
                }
                Ok(Some(get(vm, receiver, CURRENT)?))
            }
            ("System.IDisposable" | ITERATOR, "Dispose") if returned == TypeHandle::builtin(1) => {
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    })();
    vm.transient_roots.truncate(mark);
    Some(result)
}
