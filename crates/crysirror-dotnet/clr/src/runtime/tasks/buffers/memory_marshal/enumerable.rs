//! Lazy iterator state and original parameters live in traced managed fields.
use super::*;

const ITERATOR: &str = "System.Runtime.InteropServices.MemoryMarshal+Enumerable`1";
const MEMORY_VALUE: u32 = 0xfe11_0200;
const STATE: u32 = 0xfe11_0201;
const INDEX: u32 = 0xfe11_0202;
const CURRENT: u32 = 0xfe11_0203;
const THREAD: u32 = 0xfe11_0204;
const KIND: u32 = 0xfe11_0205;

pub(in super::super) fn parents(
    name: &str,
    ty: &TypeHandle,
) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if name == ITERATOR && ty.generic_args.len() == 1 {
        vec![
            (
                "System.Collections.Generic.IEnumerable`1",
                (ty.generic_args.clone()).into(),
            ),
            (
                "System.Collections.Generic.IEnumerator`1",
                (ty.generic_args.clone()).into(),
            ),
        ]
    } else {
        vec![]
    }
}

fn iterator(
    vm: &mut Runtime,
    ty: TypeHandle,
    memory: Value,
    kind: i32,
    state: i32,
) -> Result<Value> {
    let current = vm.default_value(&ty.generic_args[0])?;
    let fields = [
        (MEMORY_VALUE, memory),
        (STATE, Value::I32(state)),
        (INDEX, Value::I32(0)),
        (CURRENT, current),
        (THREAD, Value::I64(vm.managed_thread_id() as i64)),
        (KIND, Value::I32(kind)),
    ];
    Ok(Value::Object(
        vm.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: fields
                .into_iter()
                .map(|(token, value)| (field(&ty, token), value))
                .collect(),
        })?,
    ))
}

pub(super) fn create(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() || !e.owner.generic_args.is_empty() || e.method_args.len() != 1 {
        return Err(unsupported(e));
    }
    let element = e.method_args[0].clone();
    let memory_type = vm.async_named_type(READ_ONLY, std::slice::from_ref(&element));
    let returned = vm.async_named_type(
        "System.Collections.Generic.IEnumerable`1",
        std::slice::from_ref(&element),
    );
    if !shape(vm, e, args, false, 1, &[memory_type.clone()], &returned) {
        return Err(unsupported(e));
    }
    let (actual, owner, mut start, length) = vm.memory_parts(&args[0])?;
    if actual != memory_type {
        return Err(unsupported(e));
    }
    if length == 0 || matches!(owner, Value::Null) {
        return Ok(Some(vm.arr_empty(&element)?));
    }
    let _root = vm.heap.root(owner.as_object()?)?;
    let (kind, full) = match vm.heap.get(owner.as_object()?)? {
        ObjectData::String(text) if element == TypeHandle::builtin(3) => {
            (1, start == 0 && length as usize == text.len())
        }
        ObjectData::Array { elements, .. } => {
            start &= i32::MAX;
            (0, start == 0 && length as usize == elements.len())
        }
        _ => (2, false),
    };
    if full {
        return Ok(Some(owner));
    }
    let memory = view(vm, &memory_type, owner, start, length);
    let ty = vm.async_named_type(ITERATOR, &[element]);
    Ok(Some(iterator(vm, ty, memory, kind, -2)?))
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> Option<VmResult<Option<Value>>> {
    if !e.signature.has_this
        || args.is_empty()
        || !matches!(
            name,
            "System.Collections.Generic.IEnumerable`1"
                | "System.Collections.IEnumerable"
                | "System.Collections.Generic.IEnumerator`1"
                | "System.Collections.IEnumerator"
                | "System.IDisposable"
        )
    {
        return None;
    }
    let actual = vm.value_type(&args[0]).ok()?;
    if !actual.is_builtin()
        || vm.base_type_name(&actual).ok()?.as_str() != ITERATOR
        || actual.generic_args.len() != 1
    {
        return None;
    }
    Some(invoke(vm, e, args, name, actual))
}

fn invoke(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
    actual: TypeHandle,
) -> VmResult<Option<Value>> {
    if !vm.type_assignable(&actual, &e.owner)? {
        return Err(unsupported(e));
    }
    let element = actual.generic_args[0].clone();
    let returned = match e.name.as_str() {
        "GetEnumerator" if name == "System.Collections.Generic.IEnumerable`1" => vm
            .async_named_type(
                "System.Collections.Generic.IEnumerator`1",
                &e.owner.generic_args,
            ),
        "GetEnumerator" if name == "System.Collections.IEnumerable" => {
            vm.builtin_type("System.Collections.IEnumerator")
        }
        "get_Current" if name == "System.Collections.Generic.IEnumerator`1" => {
            e.owner.generic_args[0].clone()
        }
        "get_Current" if name == "System.Collections.IEnumerator" => TypeHandle::builtin(28),
        "MoveNext" if name == "System.Collections.IEnumerator" => TypeHandle::builtin(2),
        "Reset" if name == "System.Collections.IEnumerator" => TypeHandle::builtin(1),
        "Dispose" if name == "System.IDisposable" => TypeHandle::builtin(1),
        _ => return Err(unsupported(e)),
    };
    if !shape(vm, e, args, true, 0, &[], &returned) {
        return Err(unsupported(e));
    }
    let receiver = &args[0];
    let _root = vm.heap.root(receiver.as_object()?)?;
    match e.name.as_str() {
        "GetEnumerator" => {
            let state = vm.async_i32(receiver, STATE, -2)?;
            let thread = vm.async_get(receiver, THREAD)?.as_i64()? as u64;
            if state == -2 && thread == vm.managed_thread_id() {
                vm.async_set(receiver, STATE, Value::I32(0))?;
                return Ok(Some(receiver.clone()));
            }
            let memory = vm.async_get(receiver, MEMORY_VALUE)?;
            let kind = vm.async_i32(receiver, KIND, 0)?;
            Ok(Some(iterator(vm, actual, memory, kind, 0)?))
        }
        "get_Current" => {
            let value = vm.async_get(receiver, CURRENT)?;
            Ok(Some(if name == "System.Collections.IEnumerator" {
                vm.box_for_type(value, &element)?
            } else {
                value
            }))
        }
        "Reset" => Err(managed(
            "System.NotSupportedException",
            "Enumerator reset is not supported",
        )
        .into()),
        "Dispose" => Ok(None),
        "MoveNext" => {
            let state = vm.async_i32(receiver, STATE, -2)?;
            if !matches!(state, 0 | 1) {
                return Ok(Some(Value::I32(0)));
            }
            vm.async_set(receiver, STATE, Value::I32(-1))?;
            let index = if state == 0 {
                0
            } else {
                vm.async_i32(receiver, INDEX, 0)?
                    .checked_add(1)
                    .ok_or_else(|| invalid("MemoryMarshal iterator index overflow"))?
            };
            vm.async_set(receiver, INDEX, Value::I32(index))?;
            let memory = vm.async_get(receiver, MEMORY_VALUE)?;
            let (_, owner, start, length) = vm.memory_parts(&memory)?;
            if index >= length {
                return Ok(Some(Value::I32(0)));
            }
            charge(vm, 1)?;
            let kind = vm.async_i32(receiver, KIND, 0)?;
            let value = if kind == 2 {
                let span = vm.memory_span(&memory)?;
                let _span = vm.span_root(&span)?;
                let address = vm.span_element_address(&span, index)?;
                vm.read_byref(&address)?
            } else if kind == 1 {
                vm.read_byref(&ManagedByRef::StringElement {
                    string: owner.as_object()?,
                    index: (start + index) as usize,
                })?
            } else {
                vm.read_byref(&ManagedByRef::ArrayElement {
                    array: owner.as_object()?,
                    index: (start + index) as usize,
                })?
            };
            vm.async_set(receiver, CURRENT, value)?;
            vm.async_set(receiver, STATE, Value::I32(1))?;
            Ok(Some(Value::I32(1)))
        }
        _ => Err(unsupported(e)),
    }
}
