//! Non-generic `System.Collections.Stack` and `Queue` (used by Unity's
//! GUILayoutUtility and older game code). Elements live in a traced
//! `object[]` field in logical order (stack bottom first, queue head first);
//! enumerators are versioned like the .NET Framework implementations
//! (a stack enumerates from its top).
use super::array_list::{collect, modified};
use super::*;

const STACK: &str = "System.Collections.Stack";
const QUEUE: &str = "System.Collections.Queue";
const STACK_ENUM: &str = "System.Collections.Stack+StackEnumerator";
const QUEUE_ENUM: &str = "System.Collections.Queue+QueueEnumerator";
const ITEMS: u32 = 0xfcc0_0001;
const COUNT: u32 = 0xfcc0_0002;
const VERSION: u32 = 0xfcc0_0003;
const SOURCE: u32 = 0xfcc0_0010;
const INDEX: u32 = 0xfcc0_0011;
const EXPECTED: u32 = 0xfcc0_0012;
const CURRENT: u32 = 0xfcc0_0013;

fn get(vm: &Runtime, o: ObjectRef, t: u32) -> Result<Value> {
    match vm.heap.get(o)? {
        ObjectData::Instance { ty, fields } => Ok(fields.get(&field(ty, t)).cloned().unwrap_or(Value::Null)),
        _ => Err(invalid("collection receiver")),
    }
}

fn put(vm: &mut Runtime, o: ObjectRef, t: u32, v: Value) -> Result<()> {
    match vm.heap.get_mut(o)? {
        ObjectData::Instance { ty, fields } => {
            fields.insert(field(ty, t), v);
            Ok(())
        }
        _ => Err(invalid("collection receiver")),
    }
}

fn number(vm: &Runtime, o: ObjectRef, t: u32) -> Result<i32> {
    match get(vm, o, t)? {
        Value::Null => Ok(0),
        v => v.as_i32(),
    }
}

fn values(vm: &Runtime, o: ObjectRef) -> Result<Vec<Value>> {
    let n = number(vm, o, COUNT)? as usize;
    match get(vm, o, ITEMS)? {
        Value::Null => Ok(Vec::new()),
        Value::Object(a) => match vm.heap.get(a)? {
            ObjectData::Array { elements, .. } => Ok(elements.iter().take(n).collect()),
            _ => Err(invalid("collection storage")),
        },
        _ => Err(invalid("collection storage")),
    }
}

fn store(vm: &mut Runtime, o: ObjectRef, items: Vec<Value>, bump: bool) -> Result<()> {
    let n = count(items.len())?;
    let array = vm.make_array(TypeHandle::builtin(28), items)?;
    put(vm, o, ITEMS, Value::Object(array))?;
    put(vm, o, COUNT, Value::I32(n))?;
    if bump {
        let v = number(vm, o, VERSION)?.wrapping_add(1);
        put(vm, o, VERSION, Value::I32(v))?;
    }
    Ok(())
}

fn empty(stack: bool) -> Trap {
    managed("System.InvalidOperationException", if stack { "Stack empty." } else { "Queue empty." }).into()
}

/// Values in enumeration order.
fn ordered(vm: &Runtime, o: ObjectRef, stack: bool) -> Result<Vec<Value>> {
    let mut v = values(vm, o)?;
    if stack {
        v.reverse();
    }
    Ok(v)
}

fn param_is(vm: &mut Runtime, e: &ExternalMethod, index: usize, ty: TypeHandle) -> bool {
    e.signature
        .params
        .get(index)
        .and_then(|p| vm.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args).ok())
        .is_some_and(|t| t == ty)
}

pub(super) fn call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> Option<VmResult<Option<Value>>> {
    let owner = vm.base_type_name(&e.owner).ok()?;
    let actual = if e.signature.has_this {
        // Managed subclasses (Unity's GenericStack) keep the native storage.
        let v = vm.deref(args.first()?).ok()?;
        let ty = vm.value_type(&v).ok()?;
        let ty = vm.collection_native_base(&ty).ok()?;
        if !ty.is_builtin() {
            return None;
        }
        vm.base_type_name(&ty).ok()?
    } else {
        owner.clone()
    };
    let which = match actual.as_str() {
        STACK | STACK_ENUM => true,
        QUEUE | QUEUE_ENUM => false,
        _ => return None,
    };
    if !matches!(
        owner.as_str(),
        STACK | QUEUE | STACK_ENUM | QUEUE_ENUM | "System.Collections.ICollection" | "System.Collections.IEnumerable"
            | "System.Collections.IEnumerator" | "System.ICloneable"
    ) {
        return None;
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = if actual.ends_with("Enumerator") { enumerator(vm, e, args) } else { member(vm, e, args, which) };
    vm.transient_roots.truncate(mark);
    Some(result)
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("non-generic collection member {} {:?}", e.name, e.signature)).into()
}

fn member(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], stack: bool) -> VmResult<Option<Value>> {
    if e.name == "Synchronized" && !e.signature.has_this {
        // Single-threaded guest execution: the wrapper is the collection.
        return Ok(Some(args.first().cloned().ok_or_else(|| unsupported(e))?));
    }
    let o = args.first().ok_or_else(|| unsupported(e))?.as_object()?;
    let n = e.signature.params.len();
    match (e.name.as_str(), n) {
        (".ctor", 0) => store(vm, o, Vec::new(), false)?,
        (".ctor", 1) if param_is(vm, e, 0, TypeHandle::builtin(8)) => {
            if args[1].as_i32()? < 0 {
                return Err(managed("System.ArgumentOutOfRangeException", "initialCapacity").into());
            }
            store(vm, o, Vec::new(), false)?;
        }
        // Queue(int capacity, float growFactor).
        (".ctor", 2) if !stack => {
            if args[1].as_i32()? < 0 {
                return Err(managed("System.ArgumentOutOfRangeException", "capacity").into());
            }
            store(vm, o, Vec::new(), false)?;
        }
        (".ctor", 1) => {
            let items = collect(vm, args[1].clone())?;
            store(vm, o, items, false)?;
        }
        ("get_Count", 0) => return Ok(Some(Value::I32(number(vm, o, COUNT)?))),
        ("get_IsSynchronized", 0) => return Ok(Some(Value::I32(0))),
        ("get_SyncRoot", 0) => return Ok(Some(Value::Object(o))),
        ("Push", 1) if stack => {
            let mut v = values(vm, o)?;
            v.push(args[1].clone());
            store(vm, o, v, true)?;
        }
        ("Enqueue", 1) if !stack => {
            let mut v = values(vm, o)?;
            v.push(args[1].clone());
            store(vm, o, v, true)?;
        }
        ("Pop", 0) if stack => {
            let mut v = values(vm, o)?;
            let top = v.pop().ok_or_else(|| empty(true))?;
            store(vm, o, v, true)?;
            return Ok(Some(top));
        }
        ("Dequeue", 0) if !stack => {
            let mut v = values(vm, o)?;
            if v.is_empty() {
                return Err(empty(false));
            }
            let head = v.remove(0);
            store(vm, o, v, true)?;
            return Ok(Some(head));
        }
        ("Peek", 0) => {
            let v = values(vm, o)?;
            let item = if stack { v.last() } else { v.first() };
            return Ok(Some(item.cloned().ok_or_else(|| empty(stack))?));
        }
        ("Clear", 0) => store(vm, o, Vec::new(), true)?,
        ("TrimToSize", 0) if !stack => {}
        ("Contains", 1) => {
            let wanted = args[1].clone();
            for v in values(vm, o)? {
                if vm.comparer_object_equal(&v, &wanted)? {
                    return Ok(Some(Value::I32(1)));
                }
            }
            return Ok(Some(Value::I32(0)));
        }
        ("ToArray", 0) => {
            let v = ordered(vm, o, stack)?;
            return Ok(Some(Value::Object(vm.make_array(TypeHandle::builtin(28), v)?)));
        }
        ("Clone", 0) => {
            let v = values(vm, o)?;
            let ty = vm.value_type(&Value::Object(o))?;
            let copy = vm.new_object(&ty)?;
            vm.transient_roots.push(Value::Object(copy));
            store(vm, copy, v, false)?;
            return Ok(Some(Value::Object(copy)));
        }
        ("CopyTo", 2) => {
            let Value::Object(array) = args[1] else {
                return Err(managed("System.ArgumentNullException", "array").into());
            };
            let index = args[2].as_i32()?;
            let v = ordered(vm, o, stack)?;
            let length = match vm.heap.get(array)? {
                ObjectData::Array { elements, .. } => elements.len(),
                _ => return Err(managed("System.ArgumentException", "array").into()),
            };
            if index < 0 {
                return Err(managed("System.ArgumentOutOfRangeException", "index").into());
            }
            if length - (index as usize).min(length) < v.len() {
                return Err(managed("System.ArgumentException", "Destination array was not long enough.").into());
            }
            for (k, item) in v.into_iter().enumerate() {
                vm.write_byref(&ManagedByRef::ArrayElement { array, index: index as usize + k }, item)?;
            }
        }
        ("GetEnumerator", 0) => {
            let ty = vm.builtin_type(if stack { STACK_ENUM } else { QUEUE_ENUM });
            let en = vm.new_object(&ty)?;
            vm.transient_roots.push(Value::Object(en));
            let expected = number(vm, o, VERSION)?;
            for (t, v) in [(SOURCE, Value::Object(o)), (INDEX, Value::I32(-1)), (EXPECTED, Value::I32(expected)), (CURRENT, Value::Null)] {
                put(vm, en, t, v)?;
            }
            return Ok(Some(Value::Object(en)));
        }
        _ => return Err(unsupported(e)),
    }
    Ok(None)
}

fn enumerator(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let o = args.first().ok_or_else(|| unsupported(e))?.as_object()?;
    let source = get(vm, o, SOURCE)?.as_object()?;
    let ty = vm.value_type(&Value::Object(o))?;
    let stack = vm.base_type_name(&ty)? == STACK_ENUM;
    let check = |vm: &Runtime| -> VmResult<()> {
        if number(vm, o, EXPECTED)? != number(vm, source, VERSION)? {
            return Err(modified());
        }
        Ok(())
    };
    match e.name.as_str() {
        "MoveNext" => {
            check(vm)?;
            let items = ordered(vm, source, stack)?;
            let next = number(vm, o, INDEX)? + 1;
            if (next as usize) < items.len() {
                put(vm, o, INDEX, Value::I32(next))?;
                put(vm, o, CURRENT, items[next as usize].clone())?;
                Ok(Some(Value::I32(1)))
            } else {
                put(vm, o, INDEX, Value::I32(items.len() as i32))?;
                put(vm, o, CURRENT, Value::Null)?;
                Ok(Some(Value::I32(0)))
            }
        }
        "get_Current" => {
            let index = number(vm, o, INDEX)?;
            let n = number(vm, source, COUNT)?;
            if index < 0 || index >= n {
                return Err(managed("System.InvalidOperationException", "Enumeration has not started or has already finished.").into());
            }
            Ok(Some(get(vm, o, CURRENT)?))
        }
        "Reset" => {
            check(vm)?;
            put(vm, o, INDEX, Value::I32(-1))?;
            put(vm, o, CURRENT, Value::Null)?;
            Ok(None)
        }
        "Clone" => {
            let data = vm.heap.get(o)?.clone();
            Ok(Some(Value::Object(vm.heap.allocate(data)?)))
        }
        _ => Err(unsupported(e)),
    }
}
