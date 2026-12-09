//! Thread-bound values, independent of logical ExecutionContext flow.
//!
//! Each wrapper owns managed slot objects. Live native-thread attachments also
//! root their slots, while exited tracked values remain reachable only through
//! the wrapper. The side table contains identities, not hidden strong references
//! to wrappers; an unreachable wrapper can therefore release its registration.
use super::*;

const FACTORY: u32 = 0xf960_0001;
const SLOTS: u32 = 0xf960_0002;
const SLOT_VALUE: u32 = 0xf960_0003;

#[derive(Default)]
pub(super) struct ThreadLocalState {
    records: HashMap<ObjectRef, LocalRecord>,
}

struct LocalRecord {
    track_all: bool,
    disposed: bool,
    // New slots are appended; Values returns the linked-list order used by the
    // selected reference runtime, newest first. The API does not promise order.
    slots: Vec<ThreadSlot>,
}

struct ThreadSlot {
    thread: u64,
    active: bool,
    object: ObjectRef,
}

impl ThreadLocalState {
    pub(super) fn roots(&self, roots: &mut Vec<Value>) {
        for record in self.records.values() {
            roots.extend(
                record
                    .slots
                    .iter()
                    .filter(|slot| slot.active)
                    .map(|slot| Value::Object(slot.object)),
            );
        }
    }

    pub(super) fn release_unreachable(&mut self, heap: &Heap) {
        self.records.retain(|wrapper, _| heap.is_live(*wrapper));
    }

    fn live_record(&self, object: ObjectRef) -> Result<&LocalRecord> {
        let record = self.records.get(&object).ok_or_else(|| disposed())?;
        if record.disposed {
            return Err(disposed());
        }
        Ok(record)
    }
}

fn local_field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

fn disposed() -> Error {
    managed(
        "System.ObjectDisposedException",
        "ThreadLocal has been disposed",
    )
}

fn unsupported(method: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "ThreadLocal intrinsic {} {:?}",
        method.name, method.signature
    ))
    .into()
}

impl Runtime {
    pub(crate) fn thread_local_virtual_target(
        &mut self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        if self.base_type_name(actual)? != "System.Threading.ThreadLocal`1"
            || actual.generic_args.len() != 1
        {
            return Ok(None);
        }
        let CallTarget::External(method) = target else {
            return Ok(None);
        };
        if self.base_type_name(&method.owner)? == "System.Object"
            && method.name == "ToString"
            && method.signature.has_this
            && !method.signature.explicit_this
            && method.signature.calling_convention == 0
            && method.signature.sentinel.is_none()
            && method.signature.generic_arity == 0
            && method.method_args.is_empty()
            && method.signature.params.is_empty()
            && method.signature.return_type == TypeSig::String
        {
            let mut method = method.clone();
            std::sync::Arc::make_mut(&mut method).owner = actual.clone();
            return Ok(Some(CallTarget::External(method)));
        }
        Ok(None)
    }

    pub(crate) fn thread_local_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let name = self.base_type_name(&method.owner).ok()?;
        let local_owner = name == "System.Threading.ThreadLocal`1";
        let disposable = name == "System.IDisposable" && method.name == "Dispose";
        if !local_owner && !disposable {
            return None;
        }
        if disposable {
            let value = self.deref(args.first()?).ok()?;
            let ty = self.value_type(&value).ok()?;
            if !ty.is_builtin()
                || self.base_type_name(&ty).ok().as_deref()
                    != Some("System.Threading.ThreadLocal`1")
            {
                return None;
            }
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = self.thread_local_call_inner(method, args, local_owner);
        self.transient_roots.truncate(mark);
        Some(result)
    }

    fn thread_local_call_inner(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        local_owner: bool,
    ) -> VmResult<Option<Value>> {
        if !method.signature.has_this
            || method.signature.explicit_this
            || method.signature.generic_arity != 0
            || !method.method_args.is_empty()
            || method.signature.calling_convention != 0
            || method.signature.sentinel.is_some()
            || args.len() != method.signature.params.len() + 1
            || (local_owner && method.owner.generic_args.len() != 1)
            || (!local_owner && !method.owner.generic_args.is_empty())
        {
            return Err(unsupported(method));
        }
        let receiver = self.deref(&args[0])?;
        if matches!(receiver, Value::Null) {
            return Err(
                managed("System.NullReferenceException", "null ThreadLocal receiver").into(),
            );
        }
        let object = receiver.as_object()?;
        let actual = self.value_type(&receiver)?;
        if !actual.is_builtin()
            || self.base_type_name(&actual)? != "System.Threading.ThreadLocal`1"
            || actual.generic_args.len() != 1
        {
            return Err(Error::Unsupported("derived ThreadLocal classes and protected Dispose(bool) overrides are not implemented".into()).into());
        }
        if local_owner && actual != method.owner {
            return Err(unsupported(method));
        }
        let element = actual.generic_args[0].clone();
        let parameters = method
            .signature
            .params
            .iter()
            .map(|sig| {
                self.resolve_sig(
                    method.assembly,
                    sig,
                    &method.owner.generic_args,
                    &method.method_args,
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let result_type = self.resolve_sig(
            method.assembly,
            &method.signature.return_type,
            &method.owner.generic_args,
            &method.method_args,
        )?;
        let void = self.builtin_type("System.Void");
        let boolean = self.builtin_type("System.Boolean");
        let string = self.builtin_type("System.String");
        let mut factory_type = self.builtin_type("System.Func`1");
        factory_type.generic_args = (vec![element.clone()]).into();
        let mut values_type = self.builtin_type("System.Collections.Generic.IList`1");
        values_type.generic_args = (vec![element.clone()]).into();
        match method.name.as_str() {
            ".ctor"
                if local_owner
                    && result_type == void
                    && (parameters.is_empty()
                        || parameters == [boolean.clone()]
                        || parameters == [factory_type.clone()]
                        || parameters == [factory_type.clone(), boolean.clone()]) =>
            {
                if self.thread_local.records.contains_key(&object) {
                    return Err(invalid("ThreadLocal has already been constructed").into());
                }
                let has_factory = parameters.first() == Some(&factory_type);
                let factory = if has_factory {
                    args[1].clone()
                } else {
                    Value::Null
                };
                if has_factory && matches!(factory, Value::Null) {
                    return Err(managed("System.ArgumentNullException", "valueFactory").into());
                }
                let track_all = if parameters.len() == 2 {
                    args[2].as_i32()? != 0
                } else if !has_factory && parameters.len() == 1 {
                    args[1].as_i32()? != 0
                } else {
                    false
                };
                let mut slot_type = self.builtin_type("UnityClr.ThreadLocalSlot`1");
                slot_type.generic_args = (vec![element]).into();
                let slots = self.make_array(slot_type, vec![])?;
                let ObjectData::Instance { ty, fields } = self.heap.get_mut(object)? else {
                    return Err(invalid("ThreadLocal receiver is not an instance").into());
                };
                fields.insert(local_field(ty, FACTORY), factory);
                fields.insert(local_field(ty, SLOTS), Value::Object(slots));
                self.thread_local.records.insert(
                    object,
                    LocalRecord {
                        track_all,
                        disposed: false,
                        slots: vec![],
                    },
                );
                Ok(None)
            }
            "get_Value" if local_owner && parameters.is_empty() && result_type == element => {
                Ok(Some(self.thread_local_value(object, &actual)?))
            }
            "set_Value" if local_owner && parameters == [element] && result_type == void => {
                self.thread_local_store(object, &actual, args[1].clone())?;
                Ok(None)
            }
            "get_IsValueCreated"
                if local_owner && parameters.is_empty() && result_type == boolean =>
            {
                let created = self.thread_local_slot(object)?.is_some();
                Ok(Some(Value::I32(i32::from(created))))
            }
            "get_Values" if local_owner && parameters.is_empty() && result_type == values_type => {
                let record = self
                    .thread_local
                    .records
                    .get(&object)
                    .ok_or_else(disposed)?;
                // Values checks tracking before disposed state in the selected
                // reference contract, unlike Value and IsValueCreated.
                if !record.track_all {
                    return Err(managed(
                        "System.InvalidOperationException",
                        "ThreadLocal was not configured to track all values",
                    )
                    .into());
                }
                let slots = self
                    .thread_local
                    .live_record(object)?
                    .slots
                    .iter()
                    .rev()
                    .map(|slot| slot.object)
                    .collect::<Vec<_>>();
                let values = slots
                    .into_iter()
                    .map(|slot| self.thread_local_slot_value(slot))
                    .collect::<Result<Vec<_>>>()?;
                let mut ty = self.builtin_type("System.Collections.Generic.List`1");
                ty.generic_args = (vec![actual.generic_args[0].clone()]).into();
                Ok(Some(Value::Object(
                    self.serialization_new_list(&ty, values)?,
                )))
            }
            "Dispose" if parameters.is_empty() && result_type == void => {
                if let Some(record) = self.thread_local.records.get_mut(&object) {
                    record.disposed = true;
                    record.slots.clear();
                }
                // The factory remains an ordinary field until wrapper collection,
                // matching the selected CLR implementation's retention contract.
                self.thread_local_clear_slot_array(object);
                Ok(None)
            }
            "ToString" if local_owner && parameters.is_empty() && result_type == string => {
                let value = self.thread_local_value(object, &actual)?;
                self.transient_roots.push(value.clone());
                let boxed = self.box_for_type(value, &actual.generic_args[0])?;
                if matches!(boxed, Value::Null) {
                    if self.nullable_inner(&actual.generic_args[0])?.is_some() {
                        return Ok(Some(Value::Object(self.string("")?)));
                    }
                    return Err(managed(
                        "System.NullReferenceException",
                        "ThreadLocal value is null",
                    )
                    .into());
                }
                self.transient_roots.push(boxed.clone());
                let target = CallTarget::External(std::sync::Arc::new(ExternalMethod {
                    owner: self.builtin_type("System.Object"),
                    name: "ToString".into(),
                    signature: MethodSig {
                        has_this: true,
                        explicit_this: false,
                        generic_arity: 0,
                        params: vec![],
                        return_type: TypeSig::String,
                        calling_convention: 0,
                        sentinel: None,
                    },
                    assembly: method.assembly,
                    method_args: vec![],
                    method_token: None,
                }));
                let target = self.virtual_target(target, &boxed)?;
                // Match the interpreter's callvirt entry conversion: a managed
                // struct override receives the address of the boxed copy.
                let owner = self.target_owner(&target)?;
                let receiver = if self.is_value_type(&owner)? {
                    let object = boxed.as_object()?;
                    if matches!(self.heap.get(object)?, ObjectData::Boxed { ty, .. } if *ty == owner)
                    {
                        Value::ByRef(ManagedByRef::Boxed(object))
                    } else {
                        boxed
                    }
                } else {
                    boxed
                };
                self.invoke_target(target, vec![receiver])
            }
            // Legal inherited member references can name ThreadLocal as owner.
            "GetType"
                if local_owner
                    && parameters.is_empty()
                    && result_type == self.builtin_type("System.Type") =>
            {
                self.object_call(method, args)
            }
            "GetHashCode"
                if local_owner
                    && parameters.is_empty()
                    && result_type == self.builtin_type("System.Int32") =>
            {
                self.object_call(method, args)
            }
            "Equals"
                if local_owner
                    && parameters == [self.builtin_type("System.Object")]
                    && result_type == boolean =>
            {
                self.object_call(method, args)
            }
            _ => Err(unsupported(method)),
        }
    }

    fn thread_local_slot(&self, object: ObjectRef) -> Result<Option<ObjectRef>> {
        Ok(self
            .thread_local
            .live_record(object)?
            .slots
            .iter()
            .find(|slot| slot.thread == self.thread_id && slot.active)
            .map(|slot| slot.object))
    }

    fn thread_local_slot_value(&self, object: ObjectRef) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&local_field(ty, SLOT_VALUE))
                .cloned()
                .ok_or_else(|| invalid("ThreadLocal slot has no value")),
            _ => Err(invalid("ThreadLocal slot is not an instance")),
        }
    }

    fn thread_local_value(&mut self, object: ObjectRef, ty: &TypeHandle) -> VmResult<Value> {
        if let Some(slot) = self.thread_local_slot(object)? {
            return Ok(self.thread_local_slot_value(slot)?);
        }
        let factory = match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&local_field(ty, FACTORY))
                .cloned()
                .unwrap_or(Value::Null),
            _ => return Err(invalid("ThreadLocal receiver is not an instance").into()),
        };
        let value = if matches!(factory, Value::Null) {
            self.default_value(&ty.generic_args[0])?
        } else {
            let owner = self.value_type(&factory)?;
            let method = ExternalMethod {
                owner,
                name: "Invoke".into(),
                signature: MethodSig {
                    has_this: true,
                    explicit_this: false,
                    generic_arity: 0,
                    params: vec![],
                    return_type: TypeSig::Var(0),
                    calling_convention: 0,
                    sentinel: None,
                },
                assembly: 0,
                method_args: vec![],
                method_token: None,
            };
            let result = self.delegate_call(&method, &[factory])?;
            let value = result.ok_or_else(|| invalid("ThreadLocal value factory returned void"))?;
            // The reference checks after the factory returns. A finite nested
            // Value call or explicit assignment initializes the inner slot; the
            // outer call then fails without overwriting that completed value.
            if self.thread_local_slot(object)?.is_some() {
                return Err(managed(
                    "System.InvalidOperationException",
                    "ThreadLocal value factory recursively initialized Value",
                )
                .into());
            }
            value
        };
        self.thread_local_store(object, ty, value.clone())?;
        Ok(value)
    }

    fn thread_local_store(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        value: Value,
    ) -> Result<()> {
        if let Some(slot) = self.thread_local_slot(object)? {
            let ObjectData::Instance { ty, fields } = self.heap.get_mut(slot)? else {
                return Err(invalid("ThreadLocal slot is not an instance"));
            };
            fields.insert(local_field(ty, SLOT_VALUE), value);
            return Ok(());
        }
        let mut slot_type = self.builtin_type("UnityClr.ThreadLocalSlot`1");
        slot_type.generic_args = ty.generic_args.clone();
        let slot = self.heap.allocate(ObjectData::Instance {
            ty: slot_type.clone(),
            fields: crate::value::FieldMap::from_iter([(local_field(&slot_type, SLOT_VALUE), value)]),
        })?;
        let slots = match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&local_field(ty, SLOTS))
                .cloned()
                .ok_or_else(|| invalid("ThreadLocal slot table is absent"))?
                .as_object()?,
            _ => return Err(invalid("ThreadLocal receiver is not an instance")),
        };
        let ObjectData::Array {
            elements, lengths, ..
        } = self.heap.get_mut(slots)?
        else {
            return Err(invalid("ThreadLocal slot table is not an array"));
        };
        elements.push(Value::Object(slot))?;
        lengths[0] = elements.len();
        let thread = self.thread_id;
        self.thread_local
            .records
            .get_mut(&object)
            .ok_or_else(disposed)?
            .slots
            .push(ThreadSlot {
                thread,
                active: true,
                object: slot,
            });
        Ok(())
    }

    fn thread_local_clear_slot_array(&mut self, wrapper: ObjectRef) {
        let array = match self.heap.get(wrapper) {
            Ok(ObjectData::Instance { ty, fields }) => fields
                .get(&local_field(ty, SLOTS))
                .and_then(|value| value.as_object().ok()),
            _ => None,
        };
        if let Some(array) = array {
            if let Ok(ObjectData::Array {
                elements, lengths, ..
            }) = self.heap.get_mut(array)
            {
                elements.clear();
                lengths[0] = 0;
            }
        }
    }

    pub(super) fn thread_local_thread_exited(&mut self, thread: u64) {
        let mut removed = Vec::new();
        for (wrapper, record) in &mut self.thread_local.records {
            for slot in record
                .slots
                .iter_mut()
                .filter(|slot| slot.thread == thread && slot.active)
            {
                slot.active = false;
                if !record.track_all {
                    removed.push((*wrapper, slot.object));
                }
            }
            if !record.track_all {
                record.slots.retain(|slot| slot.active);
            }
        }
        for (wrapper, slot) in removed {
            let array = match self.heap.get(wrapper) {
                Ok(ObjectData::Instance { ty, fields }) => fields
                    .get(&local_field(ty, SLOTS))
                    .and_then(|value| value.as_object().ok()),
                _ => None,
            };
            if let Some(array) = array {
                if let Ok(ObjectData::Array {
                    elements, lengths, ..
                }) = self.heap.get_mut(array)
                {
                    // Object arrays are never packed, so this cannot fail.
                    let _ = elements.retain(|value| value != &Value::Object(slot));
                    lengths[0] = elements.len();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(
        owner: &TypeHandle,
        name: &str,
        parameters: Vec<TypeSig>,
        result: TypeSig,
    ) -> ExternalMethod {
        ExternalMethod {
            owner: owner.clone(),
            name: name.into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: parameters,
                return_type: result,
                calling_convention: 0,
                sentinel: None,
            },
            assembly: 0,
            method_args: vec![],
            method_token: None,
        }
    }

    #[test]
    fn malformed_thread_local_signatures_cannot_change_slots_or_dispose() {
        let mut runtime = Runtime::new();
        let element = runtime.builtin_type("System.Int32");
        let mut ty = runtime.builtin_type("System.Threading.ThreadLocal`1");
        ty.generic_args = vec![element];
        let object = runtime.new_object(&ty).unwrap();
        let _root = runtime.root(object).unwrap();
        runtime
            .thread_local_call(
                &method(&ty, ".ctor", vec![TypeSig::Bool], TypeSig::Void),
                &[Value::Object(object), Value::I32(1)],
            )
            .unwrap()
            .unwrap();
        runtime
            .thread_local_call(
                &method(&ty, "set_Value", vec![TypeSig::Var(0)], TypeSig::Void),
                &[Value::Object(object), Value::I32(72)],
            )
            .unwrap()
            .unwrap();
        let getter = method(&ty, "get_Value", vec![], TypeSig::Var(0));
        let mut cases = vec![
            (
                method(&ty, "get_Value", vec![], TypeSig::Bool),
                vec![Value::Object(object)],
            ),
            (
                method(&ty, "get_Value", vec![TypeSig::I4], TypeSig::Var(0)),
                vec![Value::Object(object), Value::I32(3)],
            ),
            (
                method(&ty, "set_Value", vec![TypeSig::I8], TypeSig::Void),
                vec![Value::Object(object), Value::I64(90)],
            ),
            (
                method(&ty, "set_Value", vec![TypeSig::Var(0)], TypeSig::Bool),
                vec![Value::Object(object), Value::I32(90)],
            ),
            (
                method(&ty, "Dispose", vec![], TypeSig::Bool),
                vec![Value::Object(object)],
            ),
            (
                method(&ty, "Dispose", vec![TypeSig::Bool], TypeSig::Void),
                vec![Value::Object(object), Value::I32(1)],
            ),
            (
                method(&ty, "get_IsValueCreated", vec![], TypeSig::I4),
                vec![Value::Object(object)],
            ),
            (
                method(&ty, "get_Values", vec![], TypeSig::Object),
                vec![Value::Object(object)],
            ),
            (
                method(&ty, "ToString", vec![], TypeSig::I4),
                vec![Value::Object(object)],
            ),
        ];
        let mut changed = getter.clone();
        changed.signature.has_this = false;
        cases.push((changed, vec![]));
        let mut changed = getter.clone();
        changed.signature.explicit_this = true;
        cases.push((changed, vec![Value::Object(object)]));
        let mut changed = getter.clone();
        changed.signature.generic_arity = 1;
        cases.push((changed, vec![Value::Object(object)]));
        let mut changed = getter.clone();
        changed.signature.calling_convention = 5;
        cases.push((changed, vec![Value::Object(object)]));
        let mut changed = getter.clone();
        changed.signature.sentinel = Some(0);
        cases.push((changed, vec![Value::Object(object)]));
        let mut changed = getter.clone();
        changed.owner.generic_args[0] = runtime.builtin_type("System.Int64");
        cases.push((changed, vec![Value::Object(object)]));
        assert_eq!(cases.len(), 15);
        for (bad, args) in cases {
            let before = runtime.heap.stats();
            assert!(
                matches!(
                    runtime.thread_local_call(&bad, &args),
                    Some(Err(Trap::Error(Error::Unsupported(_))))
                ),
                "{} {:?}",
                bad.name,
                bad.signature
            );
            assert_eq!(runtime.heap.stats(), before);
            assert!(runtime.transient_roots.is_empty());
            assert_eq!(
                runtime
                    .thread_local_call(&getter, &[Value::Object(object)])
                    .unwrap()
                    .unwrap(),
                Some(Value::I32(72))
            );
            let record = runtime.thread_local.live_record(object).unwrap();
            assert!(record.track_all);
            assert_eq!(record.slots.len(), 1);
        }
    }
}
