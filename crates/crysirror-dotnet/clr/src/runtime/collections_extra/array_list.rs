//! Non-generic ArrayList and live read-only/fixed-size/range adapters.
//! Normal storage is the existing traced List<object>; wrapper sources remain
//! managed references, so notifications and aliases never retain detached copies.
use super::*;
const ARRAYLIST: &str = "System.Collections.ArrayList";
const READONLY: &str = "System.Collections.ArrayList+ReadOnlyArrayList";
const FIXED: &str = "System.Collections.ArrayList+FixedSizeArrayList";
const SYNC: &str = "System.Collections.ArrayList+SyncArrayList";
const ADAPTER: &str = "System.Collections.ArrayList+IListWrapper";
const RANGE: &str = "System.Collections.ArrayList+Range";
const ENUM: &str = "System.Collections.ArrayList+ArrayListEnumeratorSimple";
const RANGE_ENUM: &str = "System.Collections.ArrayList+ArrayListEnumerator";
const EVENT_LIST: &str = "System.Collections.Specialized.ReadOnlyList";
const EVENT_SINGLE: &str = "System.Collections.Specialized.SingleItemReadOnlyList";
const SOURCE: u32 = 0xfcb0_0001;
const VERSION: u32 = 0xfcb0_0002;
const START: u32 = 0xfcb0_0003;
const LENGTH: u32 = 0xfcb0_0004;
const EXPECTED: u32 = 0xfcb0_0005;
const POSITION: u32 = 0xfcb0_0006;
const CURRENT: u32 = 0xfcb0_0007;
const VALID: u32 = 0xfcb0_0008;
const SYNC_ROOT: u32 = 0xfcb0_0009;
fn kind(name: &str) -> bool {
    matches!(
        name,
        ARRAYLIST
            | READONLY
            | FIXED
            | SYNC
            | ADAPTER
            | RANGE
            | EVENT_LIST
            | EVENT_SINGLE
            | "System.Collections.ArrayList+ReadOnlyList"
            | "System.Collections.ArrayList+FixedSizeList"
            | "System.Collections.ArrayList+SyncIList"
    )
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("ArrayList member {} {:?}", e.name, e.signature)).into()
}
fn get(vm: &Runtime, o: ObjectRef, t: u32) -> Result<Value> {
    match vm.heap.get(o)? {
        ObjectData::Instance { ty, fields } => {
            Ok(fields.get(&field(ty, t)).cloned().unwrap_or(Value::Null))
        }
        _ => Err(invalid("ArrayList receiver")),
    }
}
fn put(vm: &mut Runtime, o: ObjectRef, t: u32, v: Value) -> Result<()> {
    match vm.heap.get_mut(o)? {
        ObjectData::Instance { ty, fields } => {
            fields.insert(field(ty, t), v);
            Ok(())
        }
        _ => Err(invalid("ArrayList receiver")),
    }
}
fn number(vm: &Runtime, o: ObjectRef, t: u32) -> Result<i32> {
    match get(vm, o, t)? {
        Value::Null => Ok(0),
        v => v.as_i32(),
    }
}
fn source(vm: &Runtime, o: ObjectRef) -> Result<Value> {
    let v = get(vm, o, SOURCE)?;
    if v == Value::Null {
        Err(invalid("ArrayList not constructed"))
    } else {
        Ok(v)
    }
}
fn name(vm: &Runtime, o: ObjectRef) -> Result<String> {
    let ty = vm.object_type_data(vm.heap.get(o)?);
    if ty.is_builtin() {
        vm.base_type_name(&ty).map(Into::into)
    } else {
        Ok(ARRAYLIST.into())
    }
}
fn param(vm: &mut Runtime, k: &str, n: &str) -> Trap {
    vm.completion_parameter_error(k, n)
}
fn work(vm: &mut Runtime, n: usize) -> VmResult<()> {
    vm.steps = vm
        .steps
        .checked_add(n as u64)
        .ok_or_else(|| Error::ResourceLimit("ArrayList work counter overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit("ArrayList exhausted execution budget".into()).into());
    }
    vm.thread_safepoint()?;
    Ok(())
}
fn repeat(vm: &mut Runtime, element: &TypeHandle, value: Value, n: usize) -> VmResult<Vec<Value>> {
    vm.heap
        .check_array_allocation_for_type(element, n, 1, &value)?;
    work(vm, n)?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(n)
        .map_err(|_| managed("System.OutOfMemoryException", "ArrayList allocation"))?;
    values.resize(n, value);
    Ok(values)
}
fn monitor(vm: &mut Runtime, value: Value, enter: bool) -> VmResult<()> {
    let owner = vm.builtin_type("System.Threading.Monitor");
    let method = ExternalMethod {
        owner,
        name: if enter { "Enter" } else { "Exit" }.into(),
        assembly: usize::MAX,
        method_token: None,
        method_args: vec![],
        signature: MethodSig {
            has_this: false,
            explicit_this: false,
            generic_arity: 0,
            return_type: TypeSig::Void,
            params: vec![TypeSig::Object],
            calling_convention: 0,
            sentinel: None,
        },
    };
    vm.monitor_call(&method, &[value])?;
    Ok(())
}
pub(super) fn modified() -> Trap {
    managed(
        "System.InvalidOperationException",
        "Collection was modified; enumeration operation may not execute.",
    )
    .into()
}
fn signature(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[TypeHandle],
    result: &TypeHandle,
    instance: bool,
) -> bool {
    if instance && vm.collection_internal_signature(e, args, params, result) {
        return true;
    }
    e.owner.is_builtin()
        && e.signature.has_this == instance
        && !e.signature.explicit_this
        && e.signature.generic_arity == 0
        && e.method_args.is_empty()
        && e.signature.calling_convention == 0
        && e.signature.sentinel.is_none()
        && args.len() == params.len() + usize::from(instance)
        && e.signature.params.len() == params.len()
        && vm.linq_signature_type_kind(e, &e.signature.return_type, 0)
        && e.signature
            .params
            .iter()
            .all(|s| vm.linq_signature_type_kind(e, s, 0))
        && e.signature.params.iter().zip(params).all(|(s, t)| {
            vm.resolve_sig(e.assembly, s, &e.owner.generic_args, &[])
                .ok()
                .as_ref()
                == Some(t)
        })
        && vm
            .resolve_sig(
                e.assembly,
                &e.signature.return_type,
                &e.owner.generic_args,
                &[],
            )
            .ok()
            .as_ref()
            == Some(result)
}
fn check(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[TypeHandle],
    result: &TypeHandle,
) -> VmResult<()> {
    if signature(vm, e, args, params, result, e.signature.has_this) {
        Ok(())
    } else {
        Err(unsupported(e))
    }
}
fn invoke(
    vm: &mut Runtime,
    receiver: Value,
    owner: &str,
    method: &str,
    params: &[TypeHandle],
    result: TypeHandle,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let mut owner = vm.builtin_type(owner);
    if vm.base_type_name(&owner)?.contains('`') {
        owner.generic_args = (vec![TypeHandle::builtin(28)]).into();
    }
    vm.async_interface_call(receiver, owner, method, params, result, args)
}
fn flag(vm: &mut Runtime, o: ObjectRef, property: &str) -> VmResult<bool> {
    let n = name(vm, o)?;
    Ok(match property {
        "get_IsReadOnly"
            if matches!(
                n.as_str(),
                READONLY | EVENT_LIST | EVENT_SINGLE | "System.Collections.ArrayList+ReadOnlyList"
            ) =>
        {
            true
        }
        "get_IsFixedSize"
            if matches!(
                n.as_str(),
                READONLY
                    | FIXED
                    | EVENT_LIST
                    | EVENT_SINGLE
                    | "System.Collections.ArrayList+ReadOnlyList"
                    | "System.Collections.ArrayList+FixedSizeList"
            ) =>
        {
            true
        }
        "get_IsSynchronized"
            if matches!(n.as_str(), SYNC | "System.Collections.ArrayList+SyncIList") =>
        {
            true
        }
        _ if n == ARRAYLIST => false,
        _ => {
            invoke(
                vm,
                source(vm, o)?,
                if property == "get_IsSynchronized" {
                    "System.Collections.ICollection"
                } else {
                    "System.Collections.IList"
                },
                property,
                &[],
                TypeHandle::builtin(2),
                &[],
            )?
            .ok_or_else(|| invalid("ArrayList flag returned void"))?
            .as_i32()?
                != 0
        }
    })
}
fn writable(vm: &mut Runtime, o: ObjectRef, resize: bool) -> VmResult<()> {
    if flag(vm, o, "get_IsReadOnly")? || resize && flag(vm, o, "get_IsFixedSize")? {
        Err(managed(
            "System.NotSupportedException",
            "Collection is read-only or has a fixed size.",
        )
        .into())
    } else {
        Ok(())
    }
}
fn version(vm: &Runtime, o: ObjectRef) -> Result<i32> {
    let n = name(vm, o)?;
    if matches!(n.as_str(), READONLY | FIXED | SYNC | RANGE) {
        version(vm, source(vm, o)?.as_object()?)
    } else {
        number(vm, o, VERSION)
    }
}
fn range_check(vm: &Runtime, o: ObjectRef) -> VmResult<()> {
    if name(vm, o)? == RANGE
        && number(vm, o, EXPECTED)? != version(vm, source(vm, o)?.as_object()?)?
    {
        Err(modified())
    } else {
        Ok(())
    }
}
fn bump(vm: &mut Runtime, o: ObjectRef) -> Result<()> {
    let n = number(vm, o, VERSION)?.wrapping_add(1);
    put(vm, o, VERSION, Value::I32(n))
}
fn count(vm: &mut Runtime, o: ObjectRef) -> VmResult<i32> {
    range_check(vm, o)?;
    if name(vm, o)? == RANGE {
        return Ok(number(vm, o, LENGTH)?);
    }
    invoke(
        vm,
        source(vm, o)?,
        "System.Collections.ICollection",
        "get_Count",
        &[],
        TypeHandle::builtin(8),
        &[],
    )?
    .ok_or_else(|| invalid("ArrayList Count returned void"))?
    .as_i32()
    .map_err(Into::into)
}
fn at(vm: &mut Runtime, o: ObjectRef, index: i32) -> VmResult<Value> {
    let n = count(vm, o)?;
    if index < 0 || index >= n {
        return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
    }
    let index = index
        + if name(vm, o)? == RANGE {
            number(vm, o, START)?
        } else {
            0
        };
    invoke(
        vm,
        source(vm, o)?,
        "System.Collections.IList",
        "get_Item",
        &[TypeHandle::builtin(8)],
        TypeHandle::builtin(28),
        &[Value::I32(index)],
    )?
    .ok_or_else(|| invalid("ArrayList item returned void").into())
}
fn update(
    vm: &mut Runtime,
    o: ObjectRef,
    method: &str,
    args: &[Value],
    resize: bool,
) -> VmResult<Option<Value>> {
    range_check(vm, o)?;
    writable(vm, o, resize)?;
    let is_range = name(vm, o)? == RANGE;
    let int = TypeHandle::builtin(8);
    let obj = TypeHandle::builtin(28);
    let void = TypeHandle::builtin(1);
    let mut arguments = args.to_vec();
    if is_range && matches!(method, "Insert" | "RemoveAt" | "set_Item") {
        arguments[0] = Value::I32(args[0].as_i32()? + number(vm, o, START)?);
    }
    let (params, result) = match method {
        "Insert" | "set_Item" => (vec![int, obj], void),
        "RemoveAt" => (vec![int], void),
        "Clear" => (vec![], void),
        "Add" => (vec![obj], int),
        _ => return Err(invalid("ArrayList mutation").into()),
    };
    let result = invoke(
        vm,
        source(vm, o)?,
        "System.Collections.IList",
        method,
        &params,
        result,
        &arguments,
    )?;
    bump(vm, o)?;
    if is_range {
        let delta = match method {
            "Insert" | "Add" => 1,
            "RemoveAt" => -1,
            "Clear" => -number(vm, o, LENGTH)?,
            _ => 0,
        };
        let len = number(vm, o, LENGTH)? + delta;
        put(vm, o, LENGTH, Value::I32(len))?;
        let ver = version(vm, source(vm, o)?.as_object()?)?;
        put(vm, o, EXPECTED, Value::I32(ver))?;
    }
    Ok(result)
}
pub(super) fn collect(vm: &mut Runtime, value: Value) -> VmResult<Vec<Value>> {
    if value == Value::Null {
        return Err(param(vm, "System.ArgumentNullException", "c"));
    }
    let count = invoke(
        vm,
        value.clone(),
        "System.Collections.ICollection",
        "get_Count",
        &[],
        TypeHandle::builtin(8),
        &[],
    )?
    .ok_or_else(|| invalid("ICollection Count returned void"))?
    .as_i32()?;
    if count < 0 {
        return Err(managed("System.ArgumentException", "negative collection count").into());
    }
    let values = repeat(vm, &TypeHandle::builtin(28), Value::Null, count as usize)?;
    let array = vm.make_array(TypeHandle::builtin(28), values)?;
    let root = vm.heap.root(array)?;
    let arr_ty = vm.builtin_type("System.Array");
    invoke(
        vm,
        value,
        "System.Collections.ICollection",
        "CopyTo",
        &[arr_ty, TypeHandle::builtin(8)],
        TypeHandle::builtin(1),
        &[Value::Object(array), Value::I32(0)],
    )?;
    let values = vm.array_elements(&Value::Object(array))?;
    // A custom source may manufacture objects in CopyTo, and a subsequent
    // target Count/getter callback can collect before these are published.
    // Keep them in the surrounding call's roots until success or failure.
    vm.transient_roots.extend_from_slice(&values);
    drop(root);
    Ok(values)
}
fn new_values(vm: &mut Runtime, values: Vec<Value>, capacity: usize) -> VmResult<Value> {
    let ty = vm.builtin_type(ARRAYLIST);
    let object = vm.new_object(&ty)?;
    let root = vm.heap.root(object)?;
    let mut list = vm.builtin_type("System.Collections.Generic.List`1");
    list.generic_args = (vec![TypeHandle::builtin(28)]).into();
    let data = vm.list_new_values(&list, values, capacity)?;
    put(vm, object, SOURCE, Value::Object(data))?;
    put(vm, object, VERSION, Value::I32(0))?;
    drop(root);
    Ok(Value::Object(object))
}
fn wrapper(vm: &mut Runtime, kind: &str, source: Value) -> VmResult<Value> {
    let ty = vm.builtin_type(kind);
    let o = vm.new_object(&ty)?;
    let root = vm.heap.root(o)?;
    put(vm, o, SOURCE, source.clone())?;
    if matches!(kind, SYNC | "System.Collections.ArrayList+SyncIList") {
        let sync = invoke(
            vm,
            source,
            "System.Collections.ICollection",
            "get_SyncRoot",
            &[],
            TypeHandle::builtin(28),
            &[],
        )?
        .ok_or_else(|| invalid("SyncRoot returned void"))?;
        put(vm, o, SYNC_ROOT, sync)?;
    }
    drop(root);
    Ok(Value::Object(o))
}
pub(super) fn readonly_values(vm: &mut Runtime, values: Vec<Value>) -> VmResult<Value> {
    let length = values.len();
    let source = new_values(vm, values, length)?;
    wrapper(
        vm,
        if length == 1 {
            EVENT_SINGLE
        } else {
            EVENT_LIST
        },
        source,
    )
}
pub(super) fn readonly_source(vm: &mut Runtime, source: Value) -> VmResult<Value> {
    wrapper(vm, EVENT_LIST, source)
}
// The outer `call` frame owns cleanup, including failure after a later getter.
fn slice_values(vm: &mut Runtime, o: ObjectRef, index: i32, length: i32) -> VmResult<Vec<Value>> {
    let mut values = Vec::new();
    for offset in 0..length {
        let value = at(vm, o, index + offset)?;
        vm.transient_roots.push(value.clone());
        values.push(value);
    }
    Ok(values)
}
fn arraylist_values(vm: &mut Runtime, o: ObjectRef) -> VmResult<Vec<Value>> {
    let n = count(vm, o)?;
    slice_values(vm, o, 0, n)
}
fn range(vm: &mut Runtime, o: ObjectRef, index: i32, length: i32) -> VmResult<()> {
    if index < 0 {
        return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
    }
    if length < 0 {
        return Err(param(vm, "System.ArgumentOutOfRangeException", "count"));
    }
    let total = count(vm, o)?;
    if index > total || length > total - index {
        return Err(managed(
            "System.ArgumentException",
            "Offset and length were out of bounds.",
        )
        .into());
    }
    Ok(())
}
fn compare(vm: &mut Runtime, a: &Value, b: &Value, comparer: &Value) -> VmResult<i32> {
    if *comparer == Value::Null {
        vm.linq_compare(&TypeHandle::builtin(28), a, b, &Value::Null)
    } else {
        invoke(
            vm,
            comparer.clone(),
            "System.Collections.IComparer",
            "Compare",
            &[TypeHandle::builtin(28), TypeHandle::builtin(28)],
            TypeHandle::builtin(8),
            &[a.clone(), b.clone()],
        )?
        .ok_or_else(|| invalid("IComparer returned void"))?
        .as_i32()
        .map_err(Into::into)
    }
}
fn sift(
    vm: &mut Runtime,
    values: &mut [Value],
    mut root: usize,
    end: usize,
    comparer: &Value,
) -> VmResult<()> {
    loop {
        let child = root * 2 + 1;
        if child >= end {
            return Ok(());
        }
        let mut greatest = child;
        if child + 1 < end && compare(vm, &values[child], &values[child + 1], comparer)? < 0 {
            greatest = child + 1;
        }
        if compare(vm, &values[root], &values[greatest], comparer)? >= 0 {
            return Ok(());
        }
        values.swap(root, greatest);
        root = greatest;
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let owner = vm.base_type_name(&e.owner).ok()?;
    let actual = if e.signature.has_this {
        args.first()
            .and_then(|v| vm.deref(v).ok())
            .and_then(|v| vm.value_type(&v).ok())
            .and_then(|t| vm.collection_native_base(&t).ok())
    } else {
        Some(e.owner.clone())
    };
    let actual_name = actual.as_ref().and_then(|t| vm.base_type_name(t).ok());
    if !kind(&owner)
        && !matches!(owner.as_str(), ENUM | RANGE_ENUM)
        && !actual_name
            .as_deref()
            .is_some_and(|n| kind(n) || matches!(n, ENUM | RANGE_ENUM))
    {
        return None;
    }
    if matches!(owner.as_str(), "System.Object" | "System.ValueType") {
        return None;
    }
    Some((|| {
        let ty = actual.ok_or_else(|| unsupported(e))?;
        if !ty.generic_args.is_empty() {
            return Err(unsupported(e));
        }
        let mark = vm.transient_roots.len();
        vm.transient_roots.extend_from_slice(args);
        let result = (|| {
            if e.signature.has_this
                && matches!(
                    actual_name.as_deref(),
                    Some(SYNC | "System.Collections.ArrayList+SyncIList")
                )
            {
                let root = get(vm, args[0].as_object()?, SYNC_ROOT)?;
                vm.transient_roots.push(root.clone());
                monitor(vm, root.clone(), true)?;
                let result = api(vm, e, args, &ty);
                let release = monitor(vm, root, false);
                match result {
                    Err(error) => Err(error),
                    Ok(value) => {
                        release?;
                        Ok(value)
                    }
                }
            } else if matches!(actual_name.as_deref(), Some(ENUM | RANGE_ENUM)) {
                enumerator(vm, e, args)
            } else {
                api(vm, e, args, &ty)
            }
        })();
        vm.transient_roots.truncate(mark);
        result
    })())
}
fn api(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    ty: &TypeHandle,
) -> VmResult<Option<Value>> {
    let owner = vm.base_type_name(&e.owner)?;
    let public = kind(&owner) && !matches!(owner.as_str(), EVENT_LIST | EVENT_SINGLE);
    let nl = owner == "System.Collections.IList";
    let nc = owner == "System.Collections.ICollection";
    let ne = owner == "System.Collections.IEnumerable";
    let void = TypeHandle::builtin(1);
    let boolean = TypeHandle::builtin(2);
    let int = TypeHandle::builtin(8);
    let obj = TypeHandle::builtin(28);
    let al = vm.builtin_type(ARRAYLIST);
    let ilist = vm.builtin_type("System.Collections.IList");
    let ic = vm.builtin_type("System.Collections.ICollection");
    let array = vm.builtin_type("System.Array");
    if !e.signature.has_this {
        if owner != ARRAYLIST {
            return Err(unsupported(e));
        }
        match e.name.as_str() {
            "Repeat" => {
                check(vm, e, args, &[obj, int], &al)?;
                let n = args[1].as_i32()?;
                if n < 0 {
                    return Err(param(vm, "System.ArgumentOutOfRangeException", "count"));
                }
                vm.heap.check_array_allocation_for_type(
                    &TypeHandle::builtin(28),
                    (n as usize).max(4),
                    1,
                    &Value::Null,
                )?;
                let values = repeat(vm, &TypeHandle::builtin(28), args[0].clone(), n as usize)?;
                return new_values(vm, values, (n as usize).max(4)).map(Some);
            }
            "Adapter" => {
                check(vm, e, args, &[ilist], &al)?;
                if args[0] == Value::Null {
                    return Err(param(vm, "System.ArgumentNullException", "list"));
                }
                return wrapper(vm, ADAPTER, args[0].clone()).map(Some);
            }
            "ReadOnly" | "FixedSize" | "Synchronized" => {
                let is_list = signature(vm, e, args, std::slice::from_ref(&ilist), &ilist, false);
                if !is_list && !signature(vm, e, args, std::slice::from_ref(&al), &al, false) {
                    return Err(unsupported(e));
                }
                if args[0] == Value::Null {
                    return Err(param(vm, "System.ArgumentNullException", "list"));
                }
                let name = match (e.name.as_str(), is_list) {
                    ("ReadOnly", false) => READONLY,
                    ("FixedSize", false) => FIXED,
                    ("Synchronized", false) => SYNC,
                    ("ReadOnly", true) => "System.Collections.ArrayList+ReadOnlyList",
                    ("FixedSize", true) => "System.Collections.ArrayList+FixedSizeList",
                    _ => "System.Collections.ArrayList+SyncIList",
                };
                return wrapper(vm, name, args[0].clone()).map(Some);
            }
            _ => return Err(unsupported(e)),
        }
    }
    if !(public || nl || nc || ne || owner == "System.ICloneable") {
        return Err(unsupported(e));
    }
    if !vm.type_assignable(ty, &e.owner)? {
        return Err(unsupported(e));
    }
    let o = args[0].as_object()?;
    let actual = name(vm, o)?;
    if e.name == ".ctor" && owner == ARRAYLIST {
        let (values, capacity) = if args.len() == 1 {
            check(vm, e, args, &[], &void)?;
            (Vec::new(), 0)
        } else if signature(vm, e, args, std::slice::from_ref(&int), &void, true) {
            let n = args[1].as_i32()?;
            if n < 0 {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "capacity"));
            }
            (Vec::new(), n as usize)
        } else {
            check(vm, e, args, &[ic], &void)?;
            let values = collect(vm, args[1].clone())?;
            let n = values.len();
            (values, n)
        };
        let mut list = vm.builtin_type("System.Collections.Generic.List`1");
        list.generic_args = (vec![obj]).into();
        let source = vm.list_new_values(&list, values, capacity)?;
        put(vm, o, SOURCE, Value::Object(source))?;
        put(vm, o, VERSION, Value::I32(0))?;
        return Ok(None);
    }
    match e.name.as_str() {
        "get_Count" if public || nc => {
            check(vm, e, args, &[], &int)?;
            Ok(Some(Value::I32(count(vm, o)?)))
        }
        "get_Item" if public || nl => {
            check(vm, e, args, &[int], &obj)?;
            Ok(Some(at(vm, o, args[1].as_i32()?)?))
        }
        "set_Item" if public || nl => {
            check(vm, e, args, &[int, obj], &void)?;
            writable(vm, o, false)?;
            let index = args[1].as_i32()?;
            if index < 0 || index >= count(vm, o)? {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
            }
            update(vm, o, "set_Item", &args[1..], false)
        }
        "get_IsReadOnly" | "get_IsFixedSize" if public || nl => {
            check(vm, e, args, &[], &boolean)?;
            Ok(Some(Value::I32(i32::from(flag(vm, o, &e.name)?))))
        }
        "get_IsSynchronized" if public || nc => {
            check(vm, e, args, &[], &boolean)?;
            Ok(Some(Value::I32(i32::from(flag(vm, o, &e.name)?))))
        }
        "get_SyncRoot" if public || nc => {
            check(vm, e, args, &[], &obj)?;
            if actual == ARRAYLIST {
                Ok(Some(Value::Object(o)))
            } else if matches!(
                actual.as_str(),
                SYNC | "System.Collections.ArrayList+SyncIList"
            ) {
                Ok(Some(get(vm, o, SYNC_ROOT)?))
            } else {
                invoke(
                    vm,
                    source(vm, o)?,
                    "System.Collections.ICollection",
                    "get_SyncRoot",
                    &[],
                    obj,
                    &[],
                )
            }
        }
        "get_Capacity" if public => {
            check(vm, e, args, &[], &int)?;
            if actual == ARRAYLIST {
                invoke(
                    vm,
                    source(vm, o)?,
                    "System.Collections.Generic.List`1",
                    "get_Capacity",
                    &[],
                    int,
                    &[],
                )
            } else if matches!(actual.as_str(), ADAPTER | RANGE) {
                Ok(Some(Value::I32(count(vm, o)?)))
            } else {
                invoke(vm, source(vm, o)?, ARRAYLIST, "get_Capacity", &[], int, &[])
            }
        }
        "set_Capacity" if public => {
            check(vm, e, args, std::slice::from_ref(&int), &void)?;
            writable(vm, o, true)?;
            if args[1].as_i32()? < count(vm, o)? {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "value"));
            }
            if actual == ADAPTER || actual == RANGE {
                Ok(None)
            } else {
                invoke(
                    vm,
                    source(vm, o)?,
                    if actual == ARRAYLIST {
                        "System.Collections.Generic.List`1"
                    } else {
                        ARRAYLIST
                    },
                    "set_Capacity",
                    &[int],
                    void,
                    &args[1..],
                )
            }
        }
        "Add" if public || nl => {
            check(vm, e, args, &[obj], &int)?;
            let at = count(vm, o)?;
            if actual == RANGE {
                update(vm, o, "Insert", &[Value::I32(at), args[1].clone()], true)?;
                Ok(Some(Value::I32(at)))
            } else {
                update(vm, o, "Add", &args[1..], true)
            }
        }
        "Insert" if public || nl => {
            check(vm, e, args, &[int, obj], &void)?;
            writable(vm, o, true)?;
            let index = args[1].as_i32()?;
            if index < 0 || index > count(vm, o)? {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
            }
            update(vm, o, "Insert", &args[1..], true)
        }
        "Clear" if public || nl => {
            check(vm, e, args, &[], &void)?;
            writable(vm, o, true)?;
            if actual == RANGE {
                let n = count(vm, o)?;
                for _ in 0..n {
                    update(vm, o, "RemoveAt", &[Value::I32(0)], true)?;
                }
                Ok(None)
            } else {
                update(vm, o, "Clear", &[], true)
            }
        }
        "RemoveAt" if public || nl => {
            check(vm, e, args, &[int], &void)?;
            writable(vm, o, true)?;
            let index = args[1].as_i32()?;
            if index < 0 || index >= count(vm, o)? {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
            }
            update(vm, o, "RemoveAt", &args[1..], true)
        }
        "Remove" if public || nl => {
            check(vm, e, args, &[obj], &void)?;
            writable(vm, o, true)?;
            let n = count(vm, o)?;
            for i in 0..n {
                let value = at(vm, o, i)?;
                if vm.linq_equal(&TypeHandle::builtin(28), &value, &args[1], &Value::Null)? {
                    update(vm, o, "RemoveAt", &[Value::I32(i)], true)?;
                    break;
                }
            }
            Ok(None)
        }
        "Contains" | "IndexOf" | "LastIndexOf" if public || nl => {
            if nl && args.len() != 2 {
                return Err(unsupported(e));
            }
            let reverse = e.name == "LastIndexOf";
            let mut params = vec![obj];
            params.extend(std::iter::repeat_n(
                int.clone(),
                args.len().saturating_sub(2),
            ));
            let result = if e.name == "Contains" { boolean } else { int };
            if !(2..=4).contains(&args.len()) || e.name == "Contains" && args.len() != 2 {
                return Err(unsupported(e));
            }
            check(vm, e, args, &params, &result)?;
            let n = count(vm, o)?;
            let start = if args.len() > 2 {
                args[2].as_i32()?
            } else if reverse {
                n - 1
            } else {
                0
            };
            let length = if args.len() > 3 {
                args[3].as_i32()?
            } else if reverse {
                start + 1
            } else {
                n - start
            };
            if reverse && n == 0 {
                return Ok(Some(Value::I32(-1)));
            }
            if start < 0 || start > n || reverse && start == n {
                return Err(param(
                    vm,
                    "System.ArgumentOutOfRangeException",
                    "startIndex",
                ));
            }
            if length < 0
                || if reverse {
                    length > start + 1
                } else {
                    length > n - start
                }
            {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "count"));
            }
            for offset in 0..length {
                let i = if reverse {
                    start - offset
                } else {
                    start + offset
                };
                let v = at(vm, o, i)?;
                if vm.linq_equal(&TypeHandle::builtin(28), &v, &args[1], &Value::Null)? {
                    return Ok(Some(Value::I32(if e.name == "Contains" { 1 } else { i })));
                }
            }
            Ok(Some(Value::I32(if e.name == "Contains" { 0 } else { -1 })))
        }
        "AddRange" | "InsertRange" | "SetRange" if public => {
            let index = if e.name == "AddRange" {
                check(vm, e, args, std::slice::from_ref(&ic), &void)?;
                count(vm, o)?
            } else {
                check(vm, e, args, &[int, ic], &void)?;
                args[1].as_i32()?
            };
            writable(vm, o, e.name != "SetRange")?;
            let values = collect(vm, args.last().unwrap().clone())?;
            let size = count(vm, o)?;
            if index < 0
                || index > size
                || e.name == "SetRange" && values.len() > ((size - index) as usize)
            {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
            }
            let mark = vm.transient_roots.len();
            vm.transient_roots.extend_from_slice(&values);
            let result = (|| {
                for (offset, value) in values.into_iter().enumerate() {
                    update(
                        vm,
                        o,
                        if e.name == "SetRange" {
                            "set_Item"
                        } else {
                            "Insert"
                        },
                        &[Value::I32(index + offset as i32), value],
                        e.name != "SetRange",
                    )?;
                }
                Ok(None)
            })();
            vm.transient_roots.truncate(mark);
            result
        }
        "RemoveRange" if public => {
            check(vm, e, args, &[int.clone(), int], &void)?;
            writable(vm, o, true)?;
            let index = args[1].as_i32()?;
            let length = args[2].as_i32()?;
            range(vm, o, index, length)?;
            for _ in 0..length {
                update(vm, o, "RemoveAt", &[Value::I32(index)], true)?;
            }
            Ok(None)
        }
        "GetRange" if public => {
            check(vm, e, args, &[int.clone(), int], &al)?;
            let index = args[1].as_i32()?;
            let length = args[2].as_i32()?;
            range(vm, o, index, length)?;
            let result = wrapper(vm, RANGE, Value::Object(o))?;
            let range = result.as_object()?;
            put(vm, range, START, Value::I32(index))?;
            put(vm, range, LENGTH, Value::I32(length))?;
            put(vm, range, EXPECTED, Value::I32(version(vm, o)?))?;
            Ok(Some(result))
        }
        "Clone" if public || owner == "System.ICloneable" => {
            check(vm, e, args, &[], &obj)?;
            if matches!(actual.as_str(), READONLY | FIXED | SYNC) {
                let cloned = invoke(vm, source(vm, o)?, ARRAYLIST, "Clone", &[], obj, &[])?
                    .ok_or_else(|| invalid("ArrayList Clone returned void"))?;
                wrapper(vm, &actual, cloned).map(Some)
            } else {
                let values = arraylist_values(vm, o)?;
                let length = values.len();
                new_values(vm, values, length).map(Some)
            }
        }
        "ToArray" if public => {
            let element = if args.len() == 1 {
                let vector = vm.compound_type(obj.clone(), CompoundTypeKind::Vector)?;
                check(vm, e, args, &[], &vector)?;
                obj
            } else {
                let typ = vm.builtin_type("System.Type");
                check(vm, e, args, &[typ], &array)?;
                if args[1] == Value::Null {
                    return Err(param(vm, "System.ArgumentNullException", "type"));
                }
                vm.reflected_type(&args[1])?
            };
            let n = count(vm, o)?;
            let default = vm.default_value(&element)?;
            let values = repeat(vm, &element, default, n as usize)?;
            let result = vm.make_array(element.clone(), values)?;
            let root = vm.heap.root(result)?;
            let values = arraylist_values(vm, o)?;
            let source = vm.make_array(TypeHandle::builtin(28), values)?;
            vm.array_copy_slice(&Value::Object(source), 0, &Value::Object(result), 0, n)?;
            drop(root);
            Ok(Some(Value::Object(result)))
        }
        "CopyTo" if public || nc => {
            let (index, target, destination, length) = match args.len() {
                2 if public => {
                    check(vm, e, args, std::slice::from_ref(&array), &void)?;
                    (0, args[1].clone(), 0, count(vm, o)?)
                }
                3 => {
                    check(vm, e, args, &[array, int], &void)?;
                    (0, args[1].clone(), args[2].as_i32()?, count(vm, o)?)
                }
                5 if public => {
                    check(vm, e, args, &[int.clone(), array, int.clone(), int], &void)?;
                    (
                        args[1].as_i32()?,
                        args[2].clone(),
                        args[3].as_i32()?,
                        args[4].as_i32()?,
                    )
                }
                _ => return Err(unsupported(e)),
            };
            range(vm, o, index, length)?;
            let values = arraylist_values(vm, o)?;
            let src = vm.make_array(obj, values)?;
            vm.array_copy_slice(&Value::Object(src), index, &target, destination, length)?;
            Ok(None)
        }
        "Reverse" | "Sort" if public => {
            writable(vm, o, false)?;
            let comparer_ty = vm.builtin_type("System.Collections.IComparer");
            let (index, length, comparer) = match (e.name.as_str(), args.len()) {
                ("Reverse", 1) | ("Sort", 1) => {
                    check(vm, e, args, &[], &void)?;
                    (0, count(vm, o)?, Value::Null)
                }
                ("Reverse", 3) => {
                    check(vm, e, args, &[int.clone(), int], &void)?;
                    (args[1].as_i32()?, args[2].as_i32()?, Value::Null)
                }
                ("Sort", 2) => {
                    check(vm, e, args, &[comparer_ty], &void)?;
                    (0, count(vm, o)?, args[1].clone())
                }
                ("Sort", 4) => {
                    check(vm, e, args, &[int.clone(), int, comparer_ty], &void)?;
                    (args[1].as_i32()?, args[2].as_i32()?, args[3].clone())
                }
                _ => return Err(unsupported(e)),
            };
            range(vm, o, index, length)?;
            let mut values = slice_values(vm, o, index, length)?;
            let mark = vm.transient_roots.len();
            vm.transient_roots.extend_from_slice(&values);
            let result = (|| {
                if e.name == "Reverse" {
                    values.reverse();
                } else {
                    let n = values.len();
                    for root in (0..n / 2).rev() {
                        sift(vm, &mut values, root, n, &comparer)?;
                    }
                    for end in (1..n).rev() {
                        values.swap(0, end);
                        sift(vm, &mut values, 0, end, &comparer)?;
                    }
                }
                for (i, value) in values.into_iter().enumerate() {
                    update(
                        vm,
                        o,
                        "set_Item",
                        &[Value::I32(index + i as i32), value],
                        false,
                    )?;
                }
                if length == 0 {
                    bump(vm, o)?;
                }
                Ok(None)
            })();
            vm.transient_roots.truncate(mark);
            result
        }
        "BinarySearch" if public => {
            let comparer_ty = vm.builtin_type("System.Collections.IComparer");
            let (index, length, value, comparer) = match args.len() {
                2 => {
                    check(vm, e, args, &[obj], &int)?;
                    (0, count(vm, o)?, args[1].clone(), Value::Null)
                }
                3 => {
                    check(vm, e, args, &[obj, comparer_ty], &int)?;
                    (0, count(vm, o)?, args[1].clone(), args[2].clone())
                }
                5 => {
                    check(
                        vm,
                        e,
                        args,
                        &[int.clone(), int.clone(), obj, comparer_ty],
                        &int,
                    )?;
                    (
                        args[1].as_i32()?,
                        args[2].as_i32()?,
                        args[3].clone(),
                        args[4].clone(),
                    )
                }
                _ => return Err(unsupported(e)),
            };
            range(vm, o, index, length)?;
            let (mut low, mut high) = (index, index + length - 1);
            while low <= high {
                let middle = low + (high - low) / 2;
                let item = at(vm, o, middle)?;
                let c = compare(vm, &item, &value, &comparer)?;
                if c == 0 {
                    return Ok(Some(Value::I32(middle)));
                }
                if c < 0 {
                    low = middle + 1
                } else {
                    high = middle - 1
                }
            }
            Ok(Some(Value::I32(!low)))
        }
        "TrimToSize" if public => {
            check(vm, e, args, &[], &void)?;
            writable(vm, o, true)?;
            if actual == ADAPTER || actual == RANGE {
                Ok(None)
            } else {
                let n = count(vm, o)?;
                invoke(
                    vm,
                    source(vm, o)?,
                    if actual == ARRAYLIST {
                        "System.Collections.Generic.List`1"
                    } else {
                        ARRAYLIST
                    },
                    "set_Capacity",
                    &[int],
                    void,
                    &[Value::I32(n)],
                )
            }
        }
        "GetEnumerator" if public || ne => {
            let result = vm.builtin_type("System.Collections.IEnumerator");
            let (start, length) = if args.len() == 1 {
                check(vm, e, args, &[], &result)?;
                (0, count(vm, o)?)
            } else if public {
                check(vm, e, args, &[int.clone(), int], &result)?;
                let a = args[1].as_i32()?;
                let b = args[2].as_i32()?;
                range(vm, o, a, b)?;
                (a, b)
            } else {
                return Err(unsupported(e));
            };
            let enum_ty = vm.builtin_type(if args.len() == 1 { ENUM } else { RANGE_ENUM });
            let en = vm.new_object(&enum_ty)?;
            for (t, v) in [
                (SOURCE, Value::Object(o)),
                (START, Value::I32(start)),
                (LENGTH, Value::I32(length)),
                (POSITION, Value::I32(-1)),
                (EXPECTED, Value::I32(version(vm, o)?)),
                (CURRENT, Value::Null),
                (VALID, Value::I32(0)),
            ] {
                put(vm, en, t, v)?;
            }
            Ok(Some(Value::Object(en)))
        }
        _ => Err(unsupported(e)),
    }
}
fn enumerator(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let owner = vm.base_type_name(&e.owner)?;
    let own = matches!(owner.as_str(), ENUM | RANGE_ENUM);
    if !(own || owner == "System.Collections.IEnumerator" || owner == "System.ICloneable") {
        return Err(unsupported(e));
    }
    let o = args[0].as_object()?;
    let source = get(vm, o, SOURCE)?.as_object()?;
    match e.name.as_str() {
        "Clone" if own || owner == "System.ICloneable" => {
            check(vm, e, args, &[], &TypeHandle::builtin(28))?;
            let data = vm.heap.get(o)?.clone();
            Ok(Some(Value::Object(vm.heap.allocate(data)?)))
        }
        "get_Current" if own || owner == "System.Collections.IEnumerator" => {
            check(vm, e, args, &[], &TypeHandle::builtin(28))?;
            if number(vm, o, VALID)? == 0 {
                return Err(managed(
                    "System.InvalidOperationException",
                    "Enumeration has not started or has already finished.",
                )
                .into());
            }
            Ok(Some(get(vm, o, CURRENT)?))
        }
        "MoveNext" | "Reset" if own || owner == "System.Collections.IEnumerator" => {
            let moving = e.name == "MoveNext";
            check(
                vm,
                e,
                args,
                &[],
                &TypeHandle::builtin(if moving { 2 } else { 1 }),
            )?;
            if number(vm, o, EXPECTED)? != version(vm, source)? {
                return Err(modified());
            }
            range_check(vm, source)?;
            if !moving {
                put(vm, o, POSITION, Value::I32(-1))?;
                put(vm, o, VALID, Value::I32(0))?;
                put(vm, o, CURRENT, Value::Null)?;
                return Ok(None);
            }
            let position = number(vm, o, POSITION)? + 1;
            let length = number(vm, o, LENGTH)?;
            put(vm, o, POSITION, Value::I32(position.min(length)))?;
            if position < length {
                let value = at(vm, source, number(vm, o, START)? + position)?;
                put(vm, o, CURRENT, value)?;
                put(vm, o, VALID, Value::I32(1))?;
                Ok(Some(Value::I32(1)))
            } else {
                put(vm, o, CURRENT, Value::Null)?;
                put(vm, o, VALID, Value::I32(0))?;
                Ok(Some(Value::I32(0)))
            }
        }
        _ => Err(unsupported(e)),
    }
}

impl Runtime {
    /// An inherited ArrayList interface slot dispatches through the class's
    /// virtual member. Only real slots with exact resolved signatures map.
    pub(crate) fn arraylist_intrinsic_interface_body(
        &mut self,
        target: &CallTarget,
        owner: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(e) = target else {
            return Ok(None);
        };
        if !owner.is_builtin()
            || !owner.generic_args.is_empty()
            || self.base_type_name(owner)? != ARRAYLIST
            || !e.owner.is_builtin()
            || !e.owner.generic_args.is_empty()
            || !e.signature.has_this
        {
            return Ok(None);
        }
        let iface = self.base_type_name(&e.owner)?;
        let int = TypeHandle::builtin(8);
        let obj = TypeHandle::builtin(28);
        let void = TypeHandle::builtin(1);
        let boolean = TypeHandle::builtin(2);
        let contract = match (iface.as_str(), e.name.as_str()) {
            ("System.Collections.IList", "get_Item") => Some((vec![int], obj)),
            ("System.Collections.IList", "set_Item" | "Insert") => Some((vec![int, obj], void)),
            ("System.Collections.IList", "get_IsReadOnly" | "get_IsFixedSize") => {
                Some((vec![], boolean))
            }
            ("System.Collections.IList", "Add" | "IndexOf") => Some((vec![obj], int)),
            ("System.Collections.IList", "Contains") => Some((vec![obj], boolean)),
            ("System.Collections.IList", "Clear") => Some((vec![], void)),
            ("System.Collections.IList", "Remove") => Some((vec![obj], void)),
            ("System.Collections.IList", "RemoveAt") => Some((vec![int], void)),
            ("System.Collections.ICollection", "get_Count") => Some((vec![], int)),
            ("System.Collections.ICollection", "get_IsSynchronized") => Some((vec![], boolean)),
            ("System.Collections.ICollection", "get_SyncRoot") | ("System.ICloneable", "Clone") => {
                Some((vec![], obj))
            }
            ("System.Collections.ICollection", "CopyTo") => {
                Some((vec![self.builtin_type("System.Array"), int], void))
            }
            ("System.Collections.IEnumerable", "GetEnumerator") => {
                Some((vec![], self.builtin_type("System.Collections.IEnumerator")))
            }
            _ => None,
        };
        let Some((params, result)) = contract else {
            return Ok(None);
        };
        let arguments = vec![Value::Null; params.len() + 1];
        if !signature(self, e, &arguments, &params, &result, true) {
            return Ok(None);
        }
        let mut mapped = e.clone();
        std::sync::Arc::make_mut(&mut mapped).owner = owner.clone();
        Ok(Some(CallTarget::External(mapped)))
    }
}
