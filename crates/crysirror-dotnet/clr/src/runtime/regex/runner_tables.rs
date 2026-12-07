//! Managed capture-map dictionaries used by generated Regex constructors.
//! This implements the Hashtable/IDictionary operations needed by capture
//! metadata; legacy comparer, serialization and synchronized variants remain
//! explicit unsupported overloads, not silently ignored options.
use super::*;
pub(super) const TABLE: &str = "System.Collections.Hashtable";
pub(super) const ITERATOR: &str = "UnityClr.RegexCaptureMapEnumerator";
pub(super) const VIEW: &str = "UnityClr.RegexCaptureMapView";
const VERSION: u32 = 0xfbb0_0301;
const ENUM_VERSION: u32 = 0xfbb0_0302;
const POSITION: u32 = 0xfbb0_0303;
const ENUM_KIND: u32 = 0xfbb0_0304;

pub(super) fn entries(vm: &Runtime, table: &Value) -> Result<Vec<Value>> {
    let data = get(vm, table, DATA)?;
    if matches!(data, Value::Null) {
        Ok(vec![])
    } else {
        vm.array_elements(&data)
    }
}
pub(super) fn integer(vm: &Runtime, value: &Value) -> Result<i32> {
    match vm.deref(value)? {
        Value::Null => Err(managed(
            "System.NullReferenceException",
            "capture map Int32 unboxing",
        )),
        Value::I32(value) => Ok(value),
        Value::Object(reference) => match vm.heap.get(reference)? {
            ObjectData::Boxed {
                ty,
                value: Value::I32(value),
            } if *ty == TypeHandle::builtin(8) => Ok(*value),
            _ => Err(managed(
                "System.InvalidCastException",
                "capture map value is not an Int32",
            )),
        },
        _ => Err(managed(
            "System.InvalidCastException",
            "capture map value is not an Int32",
        )),
    }
}
fn save(vm: &mut Runtime, table: &Value, entries: Vec<Value>) -> Result<()> {
    let array = array(vm, TypeHandle::builtin(28), entries)?;
    let version = number(vm, table, VERSION)?.wrapping_add(1);
    set(vm, table, DATA, array)?;
    set(vm, table, VERSION, Value::I32(version))
}
pub(super) fn from_entries(vm: &mut Runtime, entries: Vec<Value>) -> Result<Value> {
    let result = object(vm, TABLE, &[(VERSION, Value::I32(0))])?;
    save(vm, &result, entries)?;
    Ok(result)
}
fn position(vm: &mut Runtime, entries: &[Value], key: &Value) -> VmResult<Option<usize>> {
    if matches!(key, Value::Null) {
        return Err(null("key").into());
    }
    for (index, pair) in entries.chunks_exact(2).enumerate() {
        charge(vm, 1)?;
        if vm.arr_object_equal(pair[0].clone(), key)? {
            return Ok(Some(index * 2));
        }
    }
    Ok(None)
}
pub(super) fn lookup_present(
    vm: &mut Runtime,
    table: &Value,
    key: &Value,
) -> VmResult<Option<Value>> {
    let entries = entries(vm, table)?;
    Ok(position(vm, &entries, key)?.map(|at| entries[at + 1].clone()))
}
pub(super) fn lookup(vm: &mut Runtime, table: &Value, key: &Value) -> VmResult<Value> {
    let entries = entries(vm, table)?;
    Ok(position(vm, &entries, key)?
        .map(|at| entries[at + 1].clone())
        .unwrap_or(Value::Null))
}
fn insert(vm: &mut Runtime, table: &Value, key: &Value, value: &Value, add: bool) -> VmResult<()> {
    let mut entries = entries(vm, table)?;
    let version = number(vm, table, VERSION)?;
    if let Some(at) = position(vm, &entries, key)? {
        if add {
            return Err(argument("An item with the same key has already been added.").into());
        }
        entries[at + 1] = value.clone();
    } else {
        vm.heap.check_array_allocation(
            entries
                .len()
                .checked_add(2)
                .ok_or_else(|| managed("System.OutOfMemoryException", "capture map"))?,
            1,
            &Value::Null,
        )?;
        entries
            .try_reserve(2)
            .map_err(|_| managed("System.OutOfMemoryException", "capture map"))?;
        entries.extend([key.clone(), value.clone()]);
    }
    if number(vm, table, VERSION)? != version {
        return Err(managed(
            "System.InvalidOperationException",
            "capture map modified during key comparison",
        )
        .into());
    }
    save(vm, table, entries)?;
    Ok(())
}
pub(super) fn copy(vm: &mut Runtime, source: &Value) -> VmResult<Value> {
    let result = object(vm, TABLE, &[(VERSION, Value::I32(0))])?;
    let dictionary = vm.builtin_type("System.Collections.IDictionary");
    let enumerator_type = vm.builtin_type("System.Collections.IDictionaryEnumerator");
    let enumerator = vm
        .async_interface_call(
            source.clone(),
            dictionary,
            "GetEnumerator",
            &[],
            enumerator_type.clone(),
            &[],
        )?
        .ok_or_else(|| invalid("IDictionary.GetEnumerator returned void"))?;
    vm.transient_roots.push(enumerator.clone());
    while vm.linq_next(&enumerator)? {
        let key = vm
            .async_interface_call(
                enumerator.clone(),
                enumerator_type.clone(),
                "get_Key",
                &[],
                TypeHandle::builtin(28),
                &[],
            )?
            .ok_or_else(|| invalid("IDictionaryEnumerator.Key returned void"))?;
        vm.transient_roots.push(key.clone());
        let value = vm
            .async_interface_call(
                enumerator.clone(),
                enumerator_type.clone(),
                "get_Value",
                &[],
                TypeHandle::builtin(28),
                &[],
            )?
            .ok_or_else(|| invalid("IDictionaryEnumerator.Value returned void"))?;
        vm.transient_roots.push(value.clone());
        insert(vm, &result, &key, &value, true)?;
    }
    Ok(result)
}
fn entry(vm: &mut Runtime, key: Value, value: Value) -> Value {
    let ty = vm.builtin_type("System.Collections.DictionaryEntry");
    Value::Struct(Box::new(StructValue {
        fields: crate::value::FieldMap::from_iter([
            (field(&ty, 0xf960_0020), key),
            (field(&ty, 0xf960_0021), value),
        ]),
        ty,
    }))
}
fn enum_check(vm: &Runtime, receiver: &Value) -> Result<Value> {
    let owner = get(vm, receiver, OWNER)?;
    if number(vm, receiver, ENUM_VERSION)? != number(vm, &owner, VERSION)? {
        return Err(managed(
            "System.InvalidOperationException",
            "Collection was modified; enumeration operation may not execute.",
        ));
    }
    Ok(owner)
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
    p: &[&str],
    r: &str,
) -> VmResult<Option<Value>> {
    if !e.signature.has_this {
        return Err(unsupported(e));
    }
    let receiver = &args[0];
    let method = e.name.as_str();
    if owner == TABLE && method == ".ctor" && r == "System.Void" {
        if p.is_empty() || p == ["System.Int32"] {
            if !p.is_empty() && args[1].as_i32()? < 0 {
                return Err(range("capacity").into());
            }
            save(vm, receiver, vec![])?;
            return Ok(None);
        }
        if p == ["System.Collections.IDictionary"] {
            if matches!(args[1], Value::Null) {
                return Err(null("d").into());
            }
            let copied = copy(vm, &args[1])?;
            save(vm, receiver, entries(vm, &copied)?)?;
            return Ok(None);
        }
        return Err(unsupported(e));
    }
    if owner == ITERATOR && p.is_empty() {
        let table = enum_check(vm, receiver)?;
        let entries = entries(vm, &table)?;
        let current = number(vm, receiver, POSITION)?;
        if method == "MoveNext" && r == "System.Boolean" {
            let next = current.saturating_add(1);
            set(vm, receiver, POSITION, Value::I32(next))?;
            return Ok(Some(Value::I32(i32::from(
                (next as usize) < entries.len() / 2,
            ))));
        }
        if method == "Reset" && r == "System.Void" {
            set(vm, receiver, POSITION, Value::I32(-1))?;
            return Ok(None);
        }
        if method == "Dispose" && r == "System.Void" {
            return Ok(None);
        }
        if matches!(
            method,
            "get_Current" | "get_Entry" | "get_Key" | "get_Value"
        ) {
            if current < 0 || current as usize >= entries.len() / 2 {
                return Err(managed(
                    "System.InvalidOperationException",
                    "Enumeration has not started or has already finished.",
                )
                .into());
            }
            let key = entries[current as usize * 2].clone();
            let value = entries[current as usize * 2 + 1].clone();
            if method == "get_Key" && r == "System.Object" {
                return Ok(Some(key));
            }
            if method == "get_Value" && r == "System.Object" {
                return Ok(Some(value));
            }
            let item = match number(vm, receiver, ENUM_KIND)? {
                1 => key,
                2 => value,
                _ => entry(vm, key, value),
            };
            if method == "get_Entry" && r == "System.Collections.DictionaryEntry" {
                return Ok(Some(item));
            }
            if method == "get_Current" && r == "System.Object" {
                let ty = vm.value_type(&item)?;
                return Ok(Some(vm.box_for_type(item, &ty)?));
            }
        }
        return Err(unsupported(e));
    }
    let table = if owner == VIEW {
        get(vm, receiver, OWNER)?
    } else {
        receiver.clone()
    };
    let kind = if owner == VIEW {
        number(vm, receiver, ENUM_KIND)?
    } else {
        0
    };
    if p.is_empty() {
        match (method, r) {
            ("get_Count", "System.Int32") => {
                return Ok(Some(Value::I32((entries(vm, &table)?.len() / 2) as i32)))
            }
            ("get_IsReadOnly" | "get_IsFixedSize" | "get_IsSynchronized", "System.Boolean") => {
                return Ok(Some(Value::I32(0)))
            }
            ("get_SyncRoot", "System.Object") => return Ok(Some(table)),
            ("get_Keys" | "get_Values", "System.Collections.ICollection") if owner == TABLE => {
                return Ok(Some(object(
                    vm,
                    VIEW,
                    &[
                        (OWNER, table),
                        (
                            ENUM_KIND,
                            Value::I32(if method == "get_Keys" { 1 } else { 2 }),
                        ),
                    ],
                )?));
            }
            (
                "GetEnumerator",
                "System.Collections.IDictionaryEnumerator" | "System.Collections.IEnumerator",
            ) => {
                let version = number(vm, &table, VERSION)?;
                return Ok(Some(object(
                    vm,
                    ITERATOR,
                    &[
                        (OWNER, table),
                        (POSITION, Value::I32(-1)),
                        (ENUM_VERSION, Value::I32(version)),
                        (ENUM_KIND, Value::I32(kind)),
                    ],
                )?));
            }
            ("Clear", "System.Void") if owner == TABLE => {
                save(vm, &table, vec![])?;
                return Ok(None);
            }
            ("Clone", "System.Object") if owner == TABLE => {
                let cloned = object(vm, TABLE, &[])?;
                save(vm, &cloned, entries(vm, &table)?)?;
                return Ok(Some(cloned));
            }
            _ => {}
        }
    }
    if owner == TABLE && p == ["System.Object"] {
        if method == "get_Item" && r == "System.Object" {
            return Ok(Some(lookup(vm, receiver, &args[1])?));
        }
        let mut entries = entries(vm, receiver)?;
        if matches!(method, "Contains" | "ContainsKey") && r == "System.Boolean" {
            return Ok(Some(Value::I32(i32::from(
                position(vm, &entries, &args[1])?.is_some(),
            ))));
        }
        if method == "ContainsValue" && r == "System.Boolean" {
            for pair in entries.chunks_exact(2) {
                if vm.arr_object_equal(pair[1].clone(), &args[1])? {
                    return Ok(Some(Value::I32(1)));
                }
            }
            return Ok(Some(Value::I32(0)));
        }
        if method == "Remove" && r == "System.Void" {
            if let Some(at) = position(vm, &entries, &args[1])? {
                entries.drain(at..at + 2);
                save(vm, receiver, entries)?;
            }
            return Ok(None);
        }
    }
    if owner == TABLE
        && matches!(method, "set_Item" | "Add")
        && p == ["System.Object", "System.Object"]
        && r == "System.Void"
    {
        insert(vm, receiver, &args[1], &args[2], method == "Add")?;
        return Ok(None);
    }
    Err(unsupported(e))
}
