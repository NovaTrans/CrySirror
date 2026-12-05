//! Collection<T> and observable wrappers. Sources and notification listeners
//! live in traced fields; user overrides execute through the normal virtual slot.
use super::*;

const COLLECTION: &str = "System.Collections.ObjectModel.Collection`1";
const OBSERVABLE: &str = "System.Collections.ObjectModel.ObservableCollection`1";
const READONLY: &str = "System.Collections.ObjectModel.ReadOnlyCollection`1";
const READONLY_OBSERVABLE: &str = "System.Collections.ObjectModel.ReadOnlyObservableCollection`1";
const CHANGED_ARGS: &str = "System.Collections.Specialized.NotifyCollectionChangedEventArgs";
const CHANGED_HANDLER: &str = "System.Collections.Specialized.NotifyCollectionChangedEventHandler";
const PROPERTY_ARGS: &str = "System.ComponentModel.PropertyChangedEventArgs";
const PROPERTY_HANDLER: &str = "System.ComponentModel.PropertyChangedEventHandler";
const ACTION: &str = "System.Collections.Specialized.NotifyCollectionChangedAction";
const MONITOR: &str = "System.Collections.ObjectModel.ObservableCollection`1+SimpleMonitor";
const SOURCE: u32 = 0xfb30_0010; // Shared ReadOnlyCollection backing identity.
const CHANGED: u32 = 0xfca0_0001;
const PROPERTY: u32 = 0xfca0_0002;
const BUSY: u32 = 0xfca0_0003;
const MONITOR_REF: u32 = 0xfca0_0004;
const ACTION_FIELD: u32 = 0xfca0_0010;
const NEW_ITEMS: u32 = 0xfca0_0011;
const OLD_ITEMS: u32 = 0xfca0_0012;
const NEW_INDEX: u32 = 0xfca0_0013;
const OLD_INDEX: u32 = 0xfca0_0014;
const PROPERTY_NAME: u32 = 0xfca0_0015;

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "object-model collection member {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn named(vm: &mut Runtime, name: &str, args: &[TypeHandle]) -> TypeHandle {
    let mut ty = vm.builtin_type(name);
    ty.generic_args = (args.to_vec()).into();
    ty
}
fn get(vm: &Runtime, object: ObjectRef, token: u32) -> Result<Value> {
    match vm.heap.get(object)? {
        ObjectData::Instance { ty, fields } => Ok(fields
            .get(&field(ty, token))
            .cloned()
            .unwrap_or(Value::Null)),
        _ => Err(invalid("object-model receiver")),
    }
}
fn put(vm: &mut Runtime, object: ObjectRef, token: u32, value: Value) -> Result<()> {
    match vm.heap.get_mut(object)? {
        ObjectData::Instance { ty, fields } => {
            fields.insert(field(ty, token), value);
            Ok(())
        }
        _ => Err(invalid("object-model receiver")),
    }
}
fn signature(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[TypeHandle],
    result: &TypeHandle,
) -> bool {
    if vm.collection_internal_signature(e, args, params, result) {
        return true;
    }
    e.owner.is_builtin()
        && e.signature.has_this
        && !e.signature.explicit_this
        && e.signature.generic_arity == 0
        && e.method_args.is_empty()
        && e.signature.calling_convention == 0
        && e.signature.sentinel.is_none()
        && args.len() == params.len() + 1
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
fn checked(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[TypeHandle],
    result: &TypeHandle,
) -> VmResult<()> {
    if signature(vm, e, args, params, result) {
        Ok(())
    } else {
        Err(unsupported(e))
    }
}
fn param(vm: &mut Runtime, kind: &str, name: &str) -> Trap {
    vm.completion_parameter_error(kind, name)
}
fn source(vm: &Runtime, object: ObjectRef) -> Result<Value> {
    let value = get(vm, object, SOURCE)?;
    if value == Value::Null {
        Err(invalid("collection has not been constructed"))
    } else {
        Ok(value)
    }
}
fn interface(
    vm: &mut Runtime,
    receiver: Value,
    owner: &str,
    element: &TypeHandle,
    method: &str,
    params: &[TypeHandle],
    result: TypeHandle,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let owner = named(
        vm,
        owner,
        if owner.contains('`') {
            std::slice::from_ref(element)
        } else {
            &[]
        },
    );
    vm.async_interface_call(receiver, owner, method, params, result, args)
}
fn count(vm: &mut Runtime, object: ObjectRef, element: &TypeHandle) -> VmResult<i32> {
    interface(
        vm,
        source(vm, object)?,
        "System.Collections.Generic.ICollection`1",
        element,
        "get_Count",
        &[],
        TypeHandle::builtin(8),
        &[],
    )?
    .ok_or_else(|| invalid("Count returned void"))?
    .as_i32()
    .map_err(Into::into)
}
fn item(vm: &mut Runtime, object: ObjectRef, element: &TypeHandle, index: i32) -> VmResult<Value> {
    interface(
        vm,
        source(vm, object)?,
        "System.Collections.Generic.IList`1",
        element,
        "get_Item",
        &[TypeHandle::builtin(8)],
        element.clone(),
        &[Value::I32(index)],
    )?
    .ok_or_else(|| invalid("indexer returned void").into())
}
fn readonly(vm: &mut Runtime, object: ObjectRef, element: &TypeHandle) -> VmResult<bool> {
    Ok(interface(
        vm,
        source(vm, object)?,
        "System.Collections.Generic.ICollection`1",
        element,
        "get_IsReadOnly",
        &[],
        TypeHandle::builtin(2),
        &[],
    )?
    .ok_or_else(|| invalid("IsReadOnly returned void"))?
    .as_i32()?
        != 0)
}
fn writable(vm: &mut Runtime, object: ObjectRef, element: &TypeHandle) -> VmResult<()> {
    if readonly(vm, object, element)? {
        Err(managed("System.NotSupportedException", "Collection is read-only.").into())
    } else {
        Ok(())
    }
}
fn object_value(
    vm: &mut Runtime,
    value: &Value,
    element: &TypeHandle,
    required: bool,
) -> VmResult<Option<Value>> {
    if *value == Value::Null {
        if !vm.is_value_type(element)? || vm.nullable_inner(element)?.is_some() {
            return Ok(Some(vm.default_value(element)?));
        }
        return if required {
            Err(param(vm, "System.ArgumentNullException", "value"))
        } else {
            Ok(None)
        };
    }
    if vm.assignable(value, element)? {
        return Ok(Some(vm.unbox_for_type(value.clone(), element)?));
    }
    if required {
        Err(param(vm, "System.ArgumentException", "value"))
    } else {
        Ok(None)
    }
}
fn array_values(vm: &Runtime, value: &Value) -> Result<Vec<Value>> {
    if *value == Value::Null {
        return Ok(Vec::new());
    }
    match vm.heap.get(value.as_object()?)? {
        ObjectData::Array { elements, .. } => Ok(elements.to_vec()),
        _ => Err(invalid("notification listener array")),
    }
}
fn add_listener(
    vm: &mut Runtime,
    object: ObjectRef,
    token: u32,
    value: Value,
    remove: bool,
) -> VmResult<()> {
    if value == Value::Null {
        return Ok(());
    }
    let mut values = array_values(vm, &get(vm, object, token)?)?;
    let additions = match vm.heap.get(value.as_object()?)? {
        ObjectData::Delegate { ty, invocations } => {
            let ty = ty.clone();
            let entries = invocations.clone();
            let mut out = Vec::new();
            for invocation in entries {
                out.push(Value::Object(vm.heap.allocate(ObjectData::Delegate {
                    ty: ty.clone(),
                    invocations: vec![invocation],
                })?));
            }
            out
        }
        _ => vec![value], // The read-only wrapper contributes one forwarding listener.
    };
    if remove {
        if additions.len() <= values.len() {
            let equal = |a: &Value, b: &Value| -> bool {
                if a == b {
                    true
                } else {
                    match (a, b) {
                        (Value::Object(a), Value::Object(b)) => {
                            vm.heap.get(*a).ok() == vm.heap.get(*b).ok()
                        }
                        _ => false,
                    }
                }
            };
            if let Some(at) = values
                .windows(additions.len())
                .rposition(|s| s.iter().zip(&additions).all(|(a, b)| equal(a, b)))
            {
                values.drain(at..at + additions.len());
            }
        }
    } else {
        values.extend(additions);
    }
    let next = if values.is_empty() {
        Value::Null
    } else {
        Value::Object(vm.make_array(TypeHandle::builtin(28), values)?)
    };
    put(vm, object, token, next)?;
    Ok(())
}
fn busy(vm: &Runtime, object: ObjectRef) -> Result<i32> {
    match get(vm, object, BUSY)? {
        Value::Null => Ok(0),
        v => v.as_i32(),
    }
}
fn reentrancy(vm: &mut Runtime, object: ObjectRef) -> VmResult<()> {
    if busy(vm, object)? > 0 && array_values(vm, &get(vm, object, CHANGED)?)?.len() > 1 {
        Err(managed(
            "System.InvalidOperationException",
            "Cannot change ObservableCollection during a CollectionChanged event.",
        )
        .into())
    } else {
        Ok(())
    }
}
fn hook(
    vm: &mut Runtime,
    object: ObjectRef,
    ty: &TypeHandle,
    name: &str,
    params: &[TypeHandle],
    args: &[Value],
) -> VmResult<()> {
    let owner = if vm.base_type_name(ty)? == OBSERVABLE {
        OBSERVABLE
    } else if vm.base_type_name(ty)? == READONLY_OBSERVABLE {
        READONLY_OBSERVABLE
    } else {
        COLLECTION
    };
    let owner = named(vm, owner, &ty.generic_args);
    vm.async_interface_call(
        Value::Object(object),
        owner,
        name,
        params,
        TypeHandle::builtin(1),
        args,
    )?;
    Ok(())
}
fn deliver(vm: &mut Runtime, object: ObjectRef, token: u32, event: Value) -> VmResult<()> {
    let listeners = get(vm, object, token)?;
    let values = array_values(vm, &listeners)?;
    if values.is_empty() {
        return Ok(());
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots
        .extend([listeners, event.clone(), Value::Object(object)]);
    if token == CHANGED {
        let n = busy(vm, object)?;
        put(vm, object, BUSY, Value::I32(n.wrapping_add(1)))?;
    }
    let result = (|| {
        for listener in values {
            let target = listener.as_object()?;
            if matches!(vm.heap.get(target)?, ObjectData::Delegate { .. }) {
                vm.async_invoke_delegate(listener, vec![Value::Object(object), event.clone()])?;
            } else {
                let actual = vm.value_type(&listener)?;
                let ty = vm.collection_native_base(&actual)?;
                let event_type = vm.builtin_type(if token == CHANGED {
                    CHANGED_ARGS
                } else {
                    PROPERTY_ARGS
                });
                hook(
                    vm,
                    target,
                    &ty,
                    if token == CHANGED {
                        "OnCollectionChanged"
                    } else {
                        "OnPropertyChanged"
                    },
                    &[event_type],
                    std::slice::from_ref(&event),
                )?;
            }
        }
        Ok(())
    })();
    if token == CHANGED {
        let n = busy(vm, object)?;
        put(vm, object, BUSY, Value::I32(n.wrapping_sub(1)))?;
    }
    vm.transient_roots.truncate(mark);
    result
}
fn property(vm: &mut Runtime, object: ObjectRef, ty: &TypeHandle, name: &str) -> VmResult<()> {
    let event_ty = vm.builtin_type(PROPERTY_ARGS);
    let event = vm.new_object(&event_ty)?;
    let text = Value::Object(vm.string(name)?);
    put(vm, event, PROPERTY_NAME, text)?;
    let root = vm.heap.root(event)?;
    let result = hook(
        vm,
        object,
        ty,
        "OnPropertyChanged",
        &[event_ty],
        &[Value::Object(event)],
    );
    drop(root);
    result
}
fn change(
    vm: &mut Runtime,
    object: ObjectRef,
    ty: &TypeHandle,
    action: i32,
    new: Value,
    old: Value,
    new_index: i32,
    old_index: i32,
) -> VmResult<()> {
    let event_ty = vm.builtin_type(CHANGED_ARGS);
    let event = vm.new_object(&event_ty)?;
    for (token, value) in [
        (ACTION_FIELD, Value::I32(action)),
        (NEW_ITEMS, new),
        (OLD_ITEMS, old),
        (NEW_INDEX, Value::I32(new_index)),
        (OLD_INDEX, Value::I32(old_index)),
    ] {
        put(vm, event, token, value)?;
    }
    let root = vm.heap.root(event)?;
    let result = hook(
        vm,
        object,
        ty,
        "OnCollectionChanged",
        &[event_ty],
        &[Value::Object(event)],
    );
    drop(root);
    result
}
fn one(vm: &mut Runtime, value: Value, element: &TypeHandle) -> VmResult<Value> {
    let value = vm.box_for_type(value, element)?;
    super::array_list::readonly_values(vm, vec![value])
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let owner = vm.base_type_name(&e.owner).ok()?;
    let known = matches!(
        owner.as_str(),
        COLLECTION | OBSERVABLE | READONLY_OBSERVABLE | CHANGED_ARGS | PROPERTY_ARGS | MONITOR
    );
    if !e.signature.has_this {
        return if known {
            Some(Err(unsupported(e)))
        } else {
            None
        };
    }
    let actual = args
        .first()
        .and_then(|v| vm.deref(v).ok())
        .and_then(|v| vm.value_type(&v).ok())
        .and_then(|t| vm.collection_native_base(&t).ok());
    let name = actual.as_ref().and_then(|t| vm.base_type_name(t).ok());
    if !known
        && !name.as_deref().is_some_and(|n| {
            matches!(
                n,
                COLLECTION
                    | OBSERVABLE
                    | READONLY_OBSERVABLE
                    | CHANGED_ARGS
                    | PROPERTY_ARGS
                    | MONITOR
            )
        })
    {
        return None;
    }
    if matches!(owner.as_str(), "System.Object" | "System.ValueType") {
        return None;
    }
    Some((|| {
        let ty = actual.ok_or_else(|| unsupported(e))?;
        let mark = vm.transient_roots.len();
        vm.transient_roots.extend_from_slice(args);
        let result = (|| match name.as_deref() {
            Some(PROPERTY_ARGS | CHANGED_ARGS) => event_args(vm, e, args, &ty),
            Some(MONITOR) => {
                let void = TypeHandle::builtin(1);
                if e.name != "Dispose" || !matches!(owner.as_str(), MONITOR | "System.IDisposable")
                {
                    Err(unsupported(e))
                } else {
                    checked(vm, e, args, &[], &void)?;
                    let collection = get(vm, args[0].as_object()?, SOURCE)?.as_object()?;
                    let n = busy(vm, collection)?;
                    put(vm, collection, BUSY, Value::I32(n.wrapping_sub(1)))?;
                    Ok(None)
                }
            }
            Some(COLLECTION | OBSERVABLE | READONLY_OBSERVABLE) => collection(vm, e, args, &ty),
            _ => Err(unsupported(e)),
        })();
        vm.transient_roots.truncate(mark);
        result
    })())
}

fn collection(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    ty: &TypeHandle,
) -> VmResult<Option<Value>> {
    if ty.generic_args.len() != 1 {
        return Err(unsupported(e));
    }
    let owner = vm.base_type_name(&e.owner)?;
    let actual = vm.base_type_name(ty)?;
    let element = &ty.generic_args[0];
    let object = args[0].as_object()?;
    let void = TypeHandle::builtin(1);
    let boolean = TypeHandle::builtin(2);
    let int = TypeHandle::builtin(8);
    let obj = TypeHandle::builtin(28);
    let concrete = matches!(
        owner.as_str(),
        COLLECTION | OBSERVABLE | READONLY_OBSERVABLE | READONLY
    ) && e.owner.generic_args == ty.generic_args;
    let generic = e.owner.generic_args == ty.generic_args;
    let gl = generic && owner == "System.Collections.Generic.IList`1";
    let gc = generic && owner == "System.Collections.Generic.ICollection`1";
    let rl = generic && owner == "System.Collections.Generic.IReadOnlyList`1";
    let rc = generic && owner == "System.Collections.Generic.IReadOnlyCollection`1";
    let ge = generic && owner == "System.Collections.Generic.IEnumerable`1";
    let nl = owner == "System.Collections.IList" && e.owner.generic_args.is_empty();
    let nc = owner == "System.Collections.ICollection" && e.owner.generic_args.is_empty();
    let ne = owner == "System.Collections.IEnumerable" && e.owner.generic_args.is_empty();
    let notify = matches!(
        owner.as_str(),
        "System.Collections.Specialized.INotifyCollectionChanged"
            | "System.ComponentModel.INotifyPropertyChanged"
    ) && e.owner.generic_args.is_empty();
    if !(concrete || gl || gc || rl || rc || ge || nl || nc || ne || notify) {
        return Err(unsupported(e));
    }
    if !vm.type_assignable(ty, &e.owner)? {
        return Err(unsupported(e));
    }
    if e.name == ".ctor" && concrete {
        if owner == READONLY_OBSERVABLE {
            let source_ty = named(vm, OBSERVABLE, &ty.generic_args);
            checked(vm, e, args, &[source_ty], &void)?;
            if args[1] == Value::Null {
                return Err(param(vm, "System.ArgumentNullException", "list"));
            }
            put(vm, object, SOURCE, args[1].clone())?;
            let src = args[1].as_object()?;
            add_listener(vm, src, CHANGED, Value::Object(object), false)?;
            add_listener(vm, src, PROPERTY, Value::Object(object), false)?;
        } else {
            let list_ty = named(vm, "System.Collections.Generic.List`1", &ty.generic_args);
            let values = if args.len() == 1 {
                checked(vm, e, args, &[], &void)?;
                Value::Object(vm.list_new_values(&list_ty, Vec::new(), 0)?)
            } else if owner == COLLECTION {
                let ilist = named(vm, "System.Collections.Generic.IList`1", &ty.generic_args);
                checked(vm, e, args, &[ilist], &void)?;
                if args[1] == Value::Null {
                    return Err(param(vm, "System.ArgumentNullException", "list"));
                }
                args[1].clone()
            } else if owner == OBSERVABLE {
                let enumerable = named(
                    vm,
                    "System.Collections.Generic.IEnumerable`1",
                    &ty.generic_args,
                );
                if !signature(vm, e, args, std::slice::from_ref(&list_ty), &void)
                    && !signature(vm, e, args, std::slice::from_ref(&enumerable), &void)
                {
                    return Err(unsupported(e));
                }
                if args[1] == Value::Null {
                    let name = if signature(vm, e, args, std::slice::from_ref(&list_ty), &void) {
                        "list"
                    } else {
                        "collection"
                    };
                    return Err(param(vm, "System.ArgumentNullException", name));
                }
                let list = Value::Object(vm.new_object(&list_ty)?);
                vm.transient_roots.push(list.clone());
                vm.async_interface_call(
                    list.clone(),
                    list_ty,
                    ".ctor",
                    &[enumerable],
                    void.clone(),
                    &[args[1].clone()],
                )?;
                list
            } else {
                return Err(unsupported(e));
            };
            put(vm, object, SOURCE, values)?;
        }
        return Ok(None);
    }
    let observable = matches!(actual.as_str(), OBSERVABLE | READONLY_OBSERVABLE);
    if observable
        && matches!(
            e.name.as_str(),
            "add_CollectionChanged"
                | "remove_CollectionChanged"
                | "add_PropertyChanged"
                | "remove_PropertyChanged"
        )
    {
        let changed = e.name.ends_with("CollectionChanged");
        let expected_owner = if changed {
            "System.Collections.Specialized.INotifyCollectionChanged"
        } else {
            "System.ComponentModel.INotifyPropertyChanged"
        };
        if !(owner == actual || owner == expected_owner) {
            return Err(unsupported(e));
        }
        let handler = vm.builtin_type(if changed {
            CHANGED_HANDLER
        } else {
            PROPERTY_HANDLER
        });
        checked(vm, e, args, &[handler], &void)?;
        add_listener(
            vm,
            object,
            if changed { CHANGED } else { PROPERTY },
            args[1].clone(),
            e.name.starts_with("remove_"),
        )?;
        return Ok(None);
    }
    if observable
        && matches!(e.name.as_str(), "OnCollectionChanged" | "OnPropertyChanged")
        && owner == actual
    {
        let changed = e.name == "OnCollectionChanged";
        let event = vm.builtin_type(if changed { CHANGED_ARGS } else { PROPERTY_ARGS });
        checked(vm, e, args, &[event], &void)?;
        deliver(
            vm,
            object,
            if changed { CHANGED } else { PROPERTY },
            args[1].clone(),
        )?;
        return Ok(None);
    }
    if actual == OBSERVABLE && owner == OBSERVABLE {
        match e.name.as_str() {
            "BlockReentrancy" => {
                let disposable = vm.builtin_type("System.IDisposable");
                checked(vm, e, args, &[], &disposable)?;
                let monitor = match get(vm, object, MONITOR_REF)? {
                    Value::Null => {
                        let monitor_ty = named(vm, MONITOR, &ty.generic_args);
                        let monitor = vm.new_object(&monitor_ty)?;
                        put(vm, monitor, SOURCE, Value::Object(object))?;
                        put(vm, object, MONITOR_REF, Value::Object(monitor))?;
                        Value::Object(monitor)
                    }
                    v => v,
                };
                let n = busy(vm, object)?;
                put(vm, object, BUSY, Value::I32(n.wrapping_add(1)))?;
                return Ok(Some(monitor));
            }
            "CheckReentrancy" => {
                checked(vm, e, args, &[], &void)?;
                reentrancy(vm, object)?;
                return Ok(None);
            }
            "Move" => {
                checked(vm, e, args, &[int.clone(), int.clone()], &void)?;
                hook(
                    vm,
                    object,
                    ty,
                    "MoveItem",
                    &[int.clone(), int.clone()],
                    &args[1..],
                )?;
                return Ok(None);
            }
            _ => {}
        }
    }
    if actual == READONLY_OBSERVABLE {
        let ro = named(vm, READONLY, &ty.generic_args);
        let mut forwarded = e.clone();
        if owner == READONLY_OBSERVABLE {
            forwarded.owner = ro.clone();
        }
        return vm.list_readonly_call(&forwarded, args, &ro);
    }
    let arg = if nl { obj.clone() } else { element.clone() };
    let public = concrete && owner != READONLY;
    match e.name.as_str() {
        "get_Items" if public => {
            let list = named(vm, "System.Collections.Generic.IList`1", &ty.generic_args);
            checked(vm, e, args, &[], &list)?;
            Ok(Some(source(vm, object)?))
        }
        "get_Count" if public || gc || rc || nc => {
            checked(vm, e, args, &[], &int)?;
            Ok(Some(Value::I32(count(vm, object, element)?)))
        }
        "get_Item" if public || gl || rl || nl => {
            checked(vm, e, args, &[int], &arg)?;
            let value = item(vm, object, element, args[1].as_i32()?)?;
            Ok(Some(if nl {
                vm.box_for_type(value, element)?
            } else {
                value
            }))
        }
        "get_IsReadOnly" if gc || nl => {
            checked(vm, e, args, &[], &boolean)?;
            Ok(Some(Value::I32(i32::from(readonly(vm, object, element)?))))
        }
        "get_IsFixedSize" if nl => {
            checked(vm, e, args, &[], &boolean)?;
            let src = source(vm, object)?;
            let ilist = vm.builtin_type("System.Collections.IList");
            if vm.assignable(&src, &ilist)? {
                vm.async_interface_call(src, ilist, "get_IsFixedSize", &[], boolean, &[])
            } else {
                Ok(Some(Value::I32(i32::from(readonly(vm, object, element)?))))
            }
        }
        "get_IsSynchronized" if nc => {
            checked(vm, e, args, &[], &boolean)?;
            Ok(Some(Value::I32(0)))
        }
        "get_SyncRoot" if nc => {
            checked(vm, e, args, &[], &obj)?;
            let src = source(vm, object)?;
            let ic = vm.builtin_type("System.Collections.ICollection");
            if vm.assignable(&src, &ic)? {
                vm.async_interface_call(src, ic, "get_SyncRoot", &[], obj, &[])
            } else {
                Ok(Some(Value::Object(object)))
            }
        }
        "GetEnumerator" if public || ge || ne => {
            let result = named(
                vm,
                if ne {
                    "System.Collections.IEnumerator"
                } else {
                    "System.Collections.Generic.IEnumerator`1"
                },
                if ne { &[] } else { &ty.generic_args },
            );
            checked(vm, e, args, &[], &result)?;
            interface(
                vm,
                source(vm, object)?,
                if ne {
                    "System.Collections.IEnumerable"
                } else {
                    "System.Collections.Generic.IEnumerable`1"
                },
                element,
                "GetEnumerator",
                &[],
                result,
                &[],
            )
        }
        "Contains" | "IndexOf"
            if public || nl || gc && e.name == "Contains" || gl && e.name == "IndexOf" =>
        {
            let result = if e.name == "Contains" { boolean } else { int };
            checked(vm, e, args, &[arg], &result)?;
            let value = if nl {
                object_value(vm, &args[1], element, false)?
            } else {
                Some(args[1].clone())
            };
            let Some(value) = value else {
                return Ok(Some(Value::I32(if e.name == "Contains" { 0 } else { -1 })));
            };
            interface(
                vm,
                source(vm, object)?,
                if e.name == "Contains" {
                    "System.Collections.Generic.ICollection`1"
                } else {
                    "System.Collections.Generic.IList`1"
                },
                element,
                &e.name,
                std::slice::from_ref(element),
                result,
                &[value],
            )
        }
        "CopyTo" if public || gc || nc => {
            let array = if nc {
                vm.builtin_type("System.Array")
            } else {
                vm.compound_type(element.clone(), CompoundTypeKind::Vector)?
            };
            checked(vm, e, args, &[array, int], &void)?;
            if nc {
                vm.list_readonly_copy(source(vm, object)?, ty, &args[1], args[2].as_i32()?, true)?;
                Ok(None)
            } else {
                let arr = vm.compound_type(element.clone(), CompoundTypeKind::Vector)?;
                interface(
                    vm,
                    source(vm, object)?,
                    "System.Collections.Generic.ICollection`1",
                    element,
                    "CopyTo",
                    &[arr, TypeHandle::builtin(8)],
                    void,
                    &args[1..],
                )
            }
        }
        "Add" if public || gc || nl => {
            checked(vm, e, args, &[arg], if nl { &int } else { &void })?;
            let value = if nl {
                object_value(vm, &args[1], element, true)?.unwrap()
            } else {
                args[1].clone()
            };
            writable(vm, object, element)?;
            let index = count(vm, object, element)?;
            hook(
                vm,
                object,
                ty,
                "InsertItem",
                &[int, element.clone()],
                &[Value::I32(index), value],
            )?;
            Ok(if nl {
                Some(Value::I32(count(vm, object, element)? - 1))
            } else {
                None
            })
        }
        "Insert" if public || gl || nl => {
            checked(vm, e, args, &[int.clone(), arg], &void)?;
            let value = if nl {
                object_value(vm, &args[2], element, true)?.unwrap()
            } else {
                args[2].clone()
            };
            writable(vm, object, element)?;
            let index = args[1].as_i32()?;
            if index < 0 || index > count(vm, object, element)? {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
            }
            hook(
                vm,
                object,
                ty,
                "InsertItem",
                &[int, element.clone()],
                &[args[1].clone(), value],
            )?;
            Ok(None)
        }
        "set_Item" if public || gl || nl => {
            checked(vm, e, args, &[int.clone(), arg], &void)?;
            let value = if nl {
                object_value(vm, &args[2], element, true)?.unwrap()
            } else {
                args[2].clone()
            };
            writable(vm, object, element)?;
            let index = args[1].as_i32()?;
            if index < 0 || index >= count(vm, object, element)? {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
            }
            hook(
                vm,
                object,
                ty,
                "SetItem",
                &[int, element.clone()],
                &[args[1].clone(), value],
            )?;
            Ok(None)
        }
        "Remove" if public || gc || nl => {
            checked(vm, e, args, &[arg], if nl { &void } else { &boolean })?;
            let value = if nl {
                object_value(vm, &args[1], element, false)?
            } else {
                Some(args[1].clone())
            };
            let Some(value) = value else { return Ok(None) };
            writable(vm, object, element)?;
            let index = interface(
                vm,
                source(vm, object)?,
                "System.Collections.Generic.IList`1",
                element,
                "IndexOf",
                std::slice::from_ref(element),
                int.clone(),
                &[value],
            )?
            .ok_or_else(|| invalid("IndexOf returned void"))?
            .as_i32()?;
            if index >= 0 {
                hook(vm, object, ty, "RemoveItem", &[int], &[Value::I32(index)])?;
            }
            Ok(if nl {
                None
            } else {
                Some(Value::I32(i32::from(index >= 0)))
            })
        }
        "RemoveAt" if public || gl || nl => {
            checked(vm, e, args, std::slice::from_ref(&int), &void)?;
            writable(vm, object, element)?;
            let index = args[1].as_i32()?;
            if index < 0 || index >= count(vm, object, element)? {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
            }
            hook(vm, object, ty, "RemoveItem", &[int], &args[1..])?;
            Ok(None)
        }
        "Clear" if public || gc || nl => {
            checked(vm, e, args, &[], &void)?;
            writable(vm, object, element)?;
            hook(vm, object, ty, "ClearItems", &[], &[])?;
            Ok(None)
        }
        "InsertItem" | "SetItem" | "RemoveItem" | "ClearItems" | "MoveItem" if concrete => {
            let params = match e.name.as_str() {
                "InsertItem" | "SetItem" => vec![int.clone(), element.clone()],
                "RemoveItem" => vec![int.clone()],
                "MoveItem" => vec![int.clone(), int.clone()],
                _ => vec![],
            };
            checked(vm, e, args, &params, &void)?;
            let notify = owner == OBSERVABLE;
            if e.name == "MoveItem" && !notify {
                return Err(unsupported(e));
            }
            if notify {
                reentrancy(vm, object)?;
            }
            let old = if notify && matches!(e.name.as_str(), "SetItem" | "RemoveItem" | "MoveItem")
            {
                Some(item(vm, object, element, args[1].as_i32()?)?)
            } else {
                None
            };
            let mark = vm.transient_roots.len();
            vm.transient_roots.extend(old.iter().cloned());
            let result = (|| {
                let operation = match e.name.as_str() {
                    "InsertItem" => "Insert",
                    "SetItem" => "set_Item",
                    "RemoveItem" => "RemoveAt",
                    "ClearItems" => "Clear",
                    _ => "RemoveAt",
                };
                let interface_name = if e.name == "ClearItems" {
                    "System.Collections.Generic.ICollection`1"
                } else {
                    "System.Collections.Generic.IList`1"
                };
                interface(
                    vm,
                    source(vm, object)?,
                    interface_name,
                    element,
                    operation,
                    if e.name == "MoveItem" {
                        &params[..1]
                    } else {
                        &params
                    },
                    void.clone(),
                    if e.name == "MoveItem" {
                        &args[1..2]
                    } else {
                        &args[1..]
                    },
                )?;
                if e.name == "MoveItem" {
                    let index = args[2].as_i32()?;
                    if index < 0 || index > count(vm, object, element)? {
                        return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
                    }
                    interface(
                        vm,
                        source(vm, object)?,
                        "System.Collections.Generic.IList`1",
                        element,
                        "Insert",
                        &[int.clone(), element.clone()],
                        void.clone(),
                        &[args[2].clone(), old.clone().unwrap()],
                    )?;
                }
                if notify {
                    if matches!(e.name.as_str(), "InsertItem" | "RemoveItem" | "ClearItems") {
                        property(vm, object, ty, "Count")?;
                    }
                    property(vm, object, ty, "Item[]")?;
                    let (action, new, old_items, new_index, old_index) = match e.name.as_str() {
                        "InsertItem" => (
                            0,
                            one(vm, args[2].clone(), element)?,
                            Value::Null,
                            args[1].as_i32()?,
                            -1,
                        ),
                        "SetItem" => (
                            2,
                            one(vm, args[2].clone(), element)?,
                            one(vm, old.clone().unwrap(), element)?,
                            args[1].as_i32()?,
                            args[1].as_i32()?,
                        ),
                        "RemoveItem" => (
                            1,
                            Value::Null,
                            one(vm, old.clone().unwrap(), element)?,
                            -1,
                            args[1].as_i32()?,
                        ),
                        "MoveItem" => {
                            let both = one(vm, old.clone().unwrap(), element)?;
                            (3, both.clone(), both, args[2].as_i32()?, args[1].as_i32()?)
                        }
                        _ => (4, Value::Null, Value::Null, -1, -1),
                    };
                    change(vm, object, ty, action, new, old_items, new_index, old_index)?;
                }
                Ok(None)
            })();
            vm.transient_roots.truncate(mark);
            result
        }
        _ => Err(unsupported(e)),
    }
}

fn event_args(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    ty: &TypeHandle,
) -> VmResult<Option<Value>> {
    let name = vm.base_type_name(ty)?;
    let owner = vm.base_type_name(&e.owner)?;
    if owner != name || !e.owner.generic_args.is_empty() {
        return Err(unsupported(e));
    }
    let object = args[0].as_object()?;
    let void = TypeHandle::builtin(1);
    let obj = TypeHandle::builtin(28);
    let int = TypeHandle::builtin(8);
    if name == PROPERTY_ARGS {
        let string = TypeHandle::builtin(14);
        return match e.name.as_str() {
            ".ctor" => {
                checked(vm, e, args, &[string], &void)?;
                put(vm, object, PROPERTY_NAME, args[1].clone())?;
                Ok(None)
            }
            "get_PropertyName" => {
                checked(vm, e, args, &[], &string)?;
                Ok(Some(get(vm, object, PROPERTY_NAME)?))
            }
            _ => Err(unsupported(e)),
        };
    }
    let action_type = vm.builtin_type(ACTION);
    let ilist = vm.builtin_type("System.Collections.IList");
    if e.name != ".ctor" {
        let (token, result) = match e.name.as_str() {
            "get_Action" => (ACTION_FIELD, action_type),
            "get_NewItems" => (NEW_ITEMS, ilist),
            "get_OldItems" => (OLD_ITEMS, ilist),
            "get_NewStartingIndex" => (NEW_INDEX, int),
            "get_OldStartingIndex" => (OLD_INDEX, int),
            _ => return Err(unsupported(e)),
        };
        checked(vm, e, args, &[], &result)?;
        return Ok(Some(get(vm, object, token)?));
    }
    let resolved = e
        .signature
        .params
        .iter()
        .map(|s| vm.resolve_sig(e.assembly, s, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    checked(vm, e, args, &resolved, &void)?;
    if resolved.first() != Some(&action_type) {
        return Err(unsupported(e));
    }
    let action = args[1].as_i32()?;
    let mut new = Value::Null;
    let mut old = Value::Null;
    let mut ni = -1;
    let mut oi = -1;
    match resolved.as_slice() {
        [_] => {
            if action != 4 {
                return Err(param(vm, "System.ArgumentException", "action"));
            }
        }
        [_, item] | [_, item, _]
            if (*item == obj || *item == ilist) && (resolved.len() == 2 || resolved[2] == int) =>
        {
            if resolved.len() == 3 && resolved[2] != int {
                return Err(unsupported(e));
            }
            if !matches!(action, 0 | 1 | 4) {
                return Err(param(vm, "System.ArgumentException", "action"));
            }
            let index = if args.len() == 4 {
                args[3].as_i32()?
            } else {
                -1
            };
            if action == 4 {
                if args[2] != Value::Null {
                    return Err(param(vm, "System.ArgumentException", "action"));
                }
                if index != -1 {
                    return Err(param(vm, "System.ArgumentException", "action"));
                }
            } else {
                if *item == ilist && args[2] == Value::Null {
                    return Err(param(vm, "System.ArgumentNullException", "changedItems"));
                }
                if *item == ilist && index < -1 {
                    return Err(param(
                        vm,
                        "System.ArgumentOutOfRangeException",
                        "startingIndex",
                    ));
                }
                let values = if *item == ilist {
                    super::array_list::readonly_source(vm, args[2].clone())?
                } else {
                    super::array_list::readonly_values(vm, vec![args[2].clone()])?
                };
                if action == 0 {
                    new = values;
                    ni = index;
                } else {
                    old = values;
                    oi = index;
                }
            }
        }
        [_, a, b] | [_, a, b, _] if (*a == obj && *b == obj) || (*a == ilist && *b == ilist) => {
            if resolved.len() == 4 && resolved[3] != int {
                return Err(unsupported(e));
            }
            if action != 2 {
                return Err(param(vm, "System.ArgumentException", "action"));
            }
            if *a == ilist {
                if args[2] == Value::Null {
                    return Err(param(vm, "System.ArgumentNullException", "newItems"));
                }
                if args[3] == Value::Null {
                    return Err(param(vm, "System.ArgumentNullException", "oldItems"));
                }
            }
            new = if *a == ilist {
                super::array_list::readonly_source(vm, args[2].clone())?
            } else {
                super::array_list::readonly_values(vm, vec![args[2].clone()])?
            };
            old = if *a == ilist {
                super::array_list::readonly_source(vm, args[3].clone())?
            } else {
                super::array_list::readonly_values(vm, vec![args[3].clone()])?
            };
            if args.len() == 5 {
                ni = args[4].as_i32()?;
                oi = ni;
            }
        }
        [_, a, b, c] if (*a == obj || *a == ilist) && *b == int && *c == int => {
            if action != 3 {
                return Err(param(vm, "System.ArgumentException", "action"));
            }
            ni = args[3].as_i32()?;
            oi = args[4].as_i32()?;
            if ni < 0 {
                return Err(param(vm, "System.ArgumentOutOfRangeException", "index"));
            }
            new = if *a == ilist {
                if args[2] == Value::Null {
                    Value::Null
                } else {
                    super::array_list::readonly_source(vm, args[2].clone())?
                }
            } else {
                super::array_list::readonly_values(vm, vec![args[2].clone()])?
            };
            old = new.clone();
        }
        _ => return Err(unsupported(e)),
    }
    for (token, value) in [
        (ACTION_FIELD, Value::I32(action)),
        (NEW_ITEMS, new),
        (OLD_ITEMS, old),
        (NEW_INDEX, Value::I32(ni)),
        (OLD_INDEX, Value::I32(oi)),
    ] {
        put(vm, object, token, value)?;
    }
    Ok(None)
}
