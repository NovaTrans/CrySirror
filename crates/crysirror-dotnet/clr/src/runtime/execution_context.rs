//! Immutable, GC-traced logical execution contexts.
//!
//! A Runtime owns only its current context identity. Captures share an immutable
//! heap record; each AsyncLocal assignment creates a new record. Consequently
//! child tasks can inherit values without sharing their subsequent assignments.
//! SynchronizationContext is a separate thread property, as in CoreCLR.
use super::*;

const ENTRIES: u32 = 0xf940_0001;
const SUPPRESSED: u32 = 0xf940_0002;
const CHANGE_HANDLER: u32 = 0xf940_0003;
const DEFAULT_CAPTURE: u32 = 0xf940_0004;
const FLOW_THREAD: u32 = 0xf940_0005;
const PREVIOUS: u32 = 0xf940_0006;
const CURRENT: u32 = 0xf940_0007;
const CONTEXT_CHANGED: u32 = 0xf940_0008;

pub(super) fn is_context_value_type(name: &str) -> bool {
    matches!(
        name,
        "System.Threading.AsyncFlowControl" | "System.Threading.AsyncLocalValueChangedArgs`1"
    )
}

fn context_field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

fn context_unsupported(e: &ExternalMethod, name: &str) -> Trap {
    Error::Unsupported(format!(
        "execution context intrinsic {name}::{} {:?}",
        e.name, e.signature
    ))
    .into()
}

impl Runtime {
    /// Read a no-notification managed AsyncLocal slot used for flowing culture.
    pub(crate) fn globalization_context_get(&self, key: ObjectRef) -> Result<Value> {
        self.heap.get(key)?;
        Ok(self
            .context_entries(&self.execution_context)?
            .into_iter()
            .find(|(other, _)| *other == key)
            .map(|(_, value)| value)
            .unwrap_or(Value::Null))
    }

    /// Publish a new immutable context, preserving flow suppression and roots.
    pub(crate) fn globalization_context_set(
        &mut self,
        key: ObjectRef,
        current: Value,
    ) -> VmResult<()> {
        let receiver = Value::Object(key);
        if !matches!(self.context_get(&receiver, CHANGE_HANDLER)?, Value::Null) {
            return Err(invalid("culture context key cannot have a change callback").into());
        }
        let mut entries = self.context_entries(&self.execution_context)?;
        let index = entries.iter().position(|(other, _)| *other == key);
        let previous = index
            .map(|index| entries[index].1.clone())
            .unwrap_or(Value::Null);
        if previous == current {
            return Ok(());
        }
        let _roots = self.context_roots(&[previous, current.clone(), receiver])?;
        if matches!(current, Value::Null) {
            if let Some(index) = index {
                entries.remove(index);
            }
        } else if let Some(index) = index {
            entries[index].1 = current;
        } else {
            entries.push((key, current));
        }
        let suppressed = self.context_is_suppressed()?;
        self.execution_context = self.context_snapshot(entries, suppressed)?;
        Ok(())
    }

    fn context_get(&self, receiver: &Value, token: u32) -> Result<Value> {
        match self.deref(receiver)? {
            Value::Null => Ok(Value::Null),
            Value::Struct(value) => Ok(value
                .fields
                .get(&context_field(&value.ty, token))
                .cloned()
                .unwrap_or(Value::Null)),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Instance { ty, fields } => Ok(fields
                    .get(&context_field(ty, token))
                    .cloned()
                    .unwrap_or(Value::Null)),
                ObjectData::Boxed { value, .. } => self.context_get(value, token),
                _ => Err(invalid("execution context storage is not an instance")),
            },
            _ => Err(invalid("execution context storage is not a managed value")),
        }
    }

    fn context_set(&mut self, receiver: &Value, token: u32, value: Value) -> Result<()> {
        let mut data = self.deref(receiver)?;
        match &mut data {
            Value::Struct(record) => {
                record
                    .fields
                    .insert(context_field(&record.ty, token), value);
                match receiver {
                    Value::ByRef(reference) => self.write_byref(reference, data),
                    Value::Object(object) => match self.heap.get_mut(*object)? {
                        ObjectData::Boxed { value, .. } => {
                            *value = data;
                            Ok(())
                        }
                        _ => Err(invalid("context value receiver requires an address")),
                    },
                    _ => Err(invalid("context value receiver requires an address")),
                }
            }
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Instance { ty, fields } => {
                    fields.insert(context_field(ty, token), value);
                    Ok(())
                }
                ObjectData::Boxed { value: boxed, .. } => match boxed {
                    Value::Struct(record) => {
                        record
                            .fields
                            .insert(context_field(&record.ty, token), value);
                        Ok(())
                    }
                    _ => Err(invalid("context box does not contain a value type")),
                },
                _ => Err(invalid("context receiver is not an instance")),
            },
            _ => Err(invalid("context receiver has no fields")),
        }
    }

    fn context_entries(&self, context: &Value) -> Result<Vec<(ObjectRef, Value)>> {
        let entries = self.context_get(context, ENTRIES)?;
        if matches!(entries, Value::Null) {
            return Ok(Vec::new());
        }
        let ObjectData::Array { elements, .. } = self.heap.get(entries.as_object()?)? else {
            return Err(invalid("execution context entries are not an array"));
        };
        if elements.len() % 2 != 0 {
            return Err(invalid("execution context entry pair is incomplete"));
        }
        elements
            .to_vec()
            .chunks_exact(2)
            .map(|pair| Ok((pair[0].as_object()?, pair[1].clone())))
            .collect()
    }

    fn context_is_suppressed(&self) -> Result<bool> {
        Ok(matches!(
            self.context_get(&self.execution_context, SUPPRESSED)?,
            Value::I32(1)
        ))
    }

    fn context_snapshot(
        &mut self,
        entries: Vec<(ObjectRef, Value)>,
        suppressed: bool,
    ) -> Result<Value> {
        if entries.is_empty() && !suppressed {
            return Ok(Value::Null);
        }
        let ty = self.builtin_type("System.Threading.ExecutionContext");
        let elements = entries
            .into_iter()
            .flat_map(|(key, value)| [Value::Object(key), value])
            .collect();
        let entries = self.context_array(elements)?;
        Ok(Value::Object(self.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (context_field(&ty, ENTRIES), Value::Object(entries)),
                (
                    context_field(&ty, SUPPRESSED),
                    Value::I32(i32::from(suppressed)),
                ),
            ]),
        })?))
    }

    /// Capture for a new asynchronous operation. Null denotes suppressed flow.
    pub(crate) fn capture_execution_context(&mut self) -> Result<Value> {
        if self.context_is_suppressed()? {
            return Ok(Value::Null);
        }
        if !matches!(self.execution_context, Value::Null) {
            return Ok(self.execution_context.clone());
        }
        let ty = self.builtin_type("System.Threading.ExecutionContext");
        let key = context_field(&ty, DEFAULT_CAPTURE);
        if let Some(value) = self.statics.get(&key) {
            return Ok(value.clone());
        }
        let object = self.new_object(&ty)?;
        let value = Value::Object(object);
        self.statics.insert(key, value.clone());
        Ok(value)
    }

    fn normalize_execution_context(&mut self, context: Value) -> Result<Value> {
        if matches!(context, Value::Null) {
            return Ok(context);
        }
        let ty = self.value_type(&context)?;
        if !ty.is_builtin() || self.base_type_name(&ty)? != "System.Threading.ExecutionContext" {
            return Err(managed(
                "System.ArgumentException",
                "executionContext must be a captured ExecutionContext",
            ));
        }
        if self.context_entries(&context)?.is_empty()
            && !matches!(self.context_get(&context, SUPPRESSED)?, Value::I32(1))
        {
            Ok(Value::Null)
        } else {
            Ok(context)
        }
    }

    fn context_roots(&self, values: &[Value]) -> Result<Vec<RootedObject>> {
        let mut objects = Vec::new();
        for value in values {
            value.visit_object_refs(|object| objects.push(object));
        }
        objects
            .into_iter()
            .map(|object| self.heap.root(object))
            .collect()
    }

    fn context_array(&mut self, elements: Vec<Value>) -> Result<ObjectRef> {
        self.heap.allocate(ObjectData::Array {
            element_type: TypeHandle::builtin(28),
            lengths: vec![elements.len()],
            lower_bounds: vec![0],
            elements: elements.into(),
        })
    }

    fn context_notify(
        &mut self,
        key: ObjectRef,
        previous: Value,
        current: Value,
        changed: bool,
    ) -> VmResult<()> {
        let callback = self.context_get(&Value::Object(key), CHANGE_HANDLER)?;
        if matches!(callback, Value::Null) {
            return Ok(());
        }
        let local_type = self.value_type(&Value::Object(key))?;
        let element = local_type
            .generic_args
            .first()
            .cloned()
            .ok_or_else(|| invalid("AsyncLocal needs one type argument"))?;
        let mut ty = self.builtin_type("System.Threading.AsyncLocalValueChangedArgs`1");
        ty.generic_args.push(element.clone());
        let previous = self.unbox_for_type(previous, &element)?;
        let current = self.unbox_for_type(current, &element)?;
        let value = Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (context_field(&ty, PREVIOUS), previous),
                (context_field(&ty, CURRENT), current),
                (
                    context_field(&ty, CONTEXT_CHANGED),
                    Value::I32(i32::from(changed)),
                ),
            ]),
        }));
        self.async_invoke_delegate(callback, vec![value])
            .map(|_| ())
    }

    fn install_execution_context(&mut self, context: Value) -> VmResult<()> {
        let context = self.normalize_execution_context(context)?;
        if context == self.execution_context {
            return Ok(());
        }
        let previous = std::mem::replace(&mut self.execution_context, context.clone());
        let _roots = self.context_roots(&[previous.clone(), context.clone()])?;
        let old = self.context_entries(&previous)?;
        let new = self.context_entries(&context)?;
        let mut changes = Vec::new();
        for (key, value) in &old {
            let next = new
                .iter()
                .find(|(other, _)| key == other)
                .map(|(_, value)| value.clone())
                .unwrap_or(Value::Null);
            if value != &next {
                changes.push((*key, value.clone(), next));
            }
        }
        for (key, value) in &new {
            if !old.iter().any(|(other, _)| key == other) && !matches!(value, Value::Null) {
                changes.push((*key, Value::Null, value.clone()));
            }
        }
        for (key, previous, current) in changes {
            let outcome = self.with_exception_boundary(|runtime| {
                runtime.context_notify(key, previous, current, true)
            });
            if let Err(error) = outcome {
                // CoreCLR FailFast terminates the process here. An embedding
                // library closes this domain and reports a non-guest Host error.
                let message = format!(
                    "AsyncLocal context-change notification failed; managed domain is closed: {}",
                    self.public_error(error)
                );
                self.poison_domain(message.clone());
                return Err(Error::Host(message).into());
            }
        }
        Ok(())
    }

    pub(crate) fn with_execution_context(
        &mut self,
        context: Value,
        action: impl FnOnce(&mut Runtime) -> VmResult<Option<Value>>,
    ) -> VmResult<Option<Value>> {
        let previous = self.execution_context.clone();
        let sync = self.synchronization_context.clone();
        let _saved = self.context_roots(&[previous.clone(), sync.clone(), context.clone()])?;
        self.install_execution_context(context)?;
        // Run catches before restoring: caller filters must observe the caller's
        // context, not the temporary callback context.
        let outcome = self
            .with_exception_boundary(action)
            .map_err(|error| self.normalize_trap(error));
        let result_roots = match &outcome {
            Ok(Some(value)) => vec![value.clone()],
            Err(Trap::Exception(object)) => vec![Value::Object(*object)],
            _ => Vec::new(),
        };
        let _result = self.context_roots(&result_roots)?;
        self.synchronization_context = sync;
        self.install_execution_context(previous)?;
        outcome
    }

    pub(crate) fn with_context_flow_suppressed(
        &mut self,
        action: impl FnOnce(&mut Runtime) -> VmResult<Option<Value>>,
    ) -> VmResult<Option<Value>> {
        let previously_suppressed = self.context_is_suppressed()?;
        if !previously_suppressed {
            self.execution_context =
                self.context_snapshot(self.context_entries(&self.execution_context)?, true)?;
        }
        let outcome = self
            .with_exception_boundary(action)
            .map_err(|error| self.normalize_trap(error));
        let values = match &outcome {
            Ok(Some(value)) => vec![value.clone()],
            Err(Trap::Exception(error)) => vec![Value::Object(*error)],
            _ => Vec::new(),
        };
        let _result_roots = self.context_roots(&values)?;
        if !previously_suppressed {
            self.restore_context_flow()?;
        }
        outcome
    }

    pub(crate) fn run_in_execution_context(
        &mut self,
        context: Value,
        action: impl FnOnce(&mut Runtime) -> Result<()>,
    ) -> Result<()> {
        let outcome = self.with_execution_context(context, |runtime| {
            action(runtime).map(|_| None).map_err(Trap::from)
        });
        outcome
            .map(|_| ())
            .map_err(|error| self.public_error(error))
    }

    pub(crate) fn run_pool_execution_context(
        &mut self,
        context: Value,
        action: impl FnOnce(&mut Runtime) -> Result<()>,
    ) -> Result<()> {
        let previous = self.synchronization_context.clone();
        let _root = self.context_roots(std::slice::from_ref(&previous))?;
        self.synchronization_context = Value::Null;
        let outcome = self.run_in_execution_context(context, action);
        self.synchronization_context = previous;
        outcome
    }

    pub(crate) fn with_async_method_context(
        &mut self,
        action: impl FnOnce(&mut Runtime) -> VmResult<()>,
    ) -> VmResult<()> {
        let previous = self.execution_context.clone();
        let sync = self.synchronization_context.clone();
        let _saved = self.context_roots(&[previous.clone(), sync.clone()])?;
        let outcome = action(self);
        self.complete_with_cleanup(outcome, &[previous.clone(), sync.clone()], |runtime| {
            runtime.synchronization_context = sync;
            runtime.install_execution_context(previous)
        })
    }

    fn restore_context_flow(&mut self) -> Result<()> {
        if !self.context_is_suppressed()? {
            return Err(managed(
                "System.InvalidOperationException",
                "execution context flow is not suppressed",
            ));
        }
        self.execution_context =
            self.context_snapshot(self.context_entries(&self.execution_context)?, false)?;
        Ok(())
    }

    /// The thirty supported overload contracts are checked after resolving
    /// types in the declaring method's generic environment. Internal async
    /// bridges use MVar plus method_args for their concrete callback type.
    fn context_signature_allowed(
        &mut self,
        declared: &ExternalMethod,
        intrinsic_owner: &TypeHandle,
        name: &str,
        argument_count: usize,
    ) -> bool {
        let signature = &declared.signature;
        let type_arity = usize::from(matches!(
            name,
            "System.Threading.AsyncLocal`1" | "System.Threading.AsyncLocalValueChangedArgs`1"
        ));
        if intrinsic_owner.generic_args.len() != type_arity
            || signature.generic_arity != 0
            || signature.explicit_this
            || signature.calling_convention != 0
            || signature.sentinel.is_some()
            || argument_count != signature.params.len() + usize::from(signature.has_this)
        {
            return false;
        }
        let parameters = signature
            .params
            .iter()
            .map(|parameter| {
                self.resolve_sig(
                    declared.assembly,
                    parameter,
                    &declared.owner.generic_args,
                    &declared.method_args,
                )
            })
            .collect::<Result<Vec<_>>>();
        let result = self.resolve_sig(
            declared.assembly,
            &signature.return_type,
            &declared.owner.generic_args,
            &declared.method_args,
        );
        let (Ok(parameters), Ok(result)) = (parameters, result) else {
            return false;
        };
        let matches = |has_this: bool, expected: &[TypeHandle], returned: &TypeHandle| {
            signature.has_this == has_this && parameters == expected && &result == returned
        };
        let void = TypeHandle::builtin(1);
        let boolean = TypeHandle::builtin(2);
        let integer = TypeHandle::builtin(8);
        let object = TypeHandle::builtin(28);
        match (name, declared.name.as_str()) {
            ("System.Threading.ExecutionContext", "Capture") => {
                matches(false, &[], intrinsic_owner)
            }
            ("System.Threading.ExecutionContext", "Run") => {
                let callback = self.builtin_type("System.Threading.ContextCallback");
                matches(false, &[intrinsic_owner.clone(), callback, object], &void)
            }
            ("System.Threading.ExecutionContext", "SuppressFlow") => {
                let control = self.builtin_type("System.Threading.AsyncFlowControl");
                matches(false, &[], &control)
            }
            ("System.Threading.ExecutionContext", "RestoreFlow") => matches(false, &[], &void),
            ("System.Threading.ExecutionContext", "IsFlowSuppressed") => {
                matches(false, &[], &boolean)
            }
            ("System.Threading.ExecutionContext", "CreateCopy") => {
                matches(true, &[], intrinsic_owner)
            }
            ("System.Threading.ExecutionContext", "Dispose") => matches(true, &[], &void),
            ("System.Threading.AsyncFlowControl", "Undo" | "Dispose") => matches(true, &[], &void),
            ("System.Threading.AsyncFlowControl", "Equals") => {
                matches(true, std::slice::from_ref(intrinsic_owner), &boolean)
                    || matches(true, &[object], &boolean)
            }
            ("System.Threading.AsyncFlowControl", "op_Equality" | "op_Inequality") => matches(
                false,
                &[intrinsic_owner.clone(), intrinsic_owner.clone()],
                &boolean,
            ),
            ("System.Threading.AsyncFlowControl", "GetHashCode") => matches(true, &[], &integer),
            ("System.Threading.AsyncLocal`1", ".ctor") => {
                let mut arguments =
                    self.builtin_type("System.Threading.AsyncLocalValueChangedArgs`1");
                arguments.generic_args = intrinsic_owner.generic_args.clone();
                let mut callback = self.builtin_type("System.Action`1");
                callback.generic_args = (vec![arguments]).into();
                matches(true, &[], &void) || matches(true, &[callback], &void)
            }
            ("System.Threading.AsyncLocal`1", "get_Value") => {
                matches(true, &[], &intrinsic_owner.generic_args[0])
            }
            ("System.Threading.AsyncLocal`1", "set_Value") => {
                matches(true, &intrinsic_owner.generic_args, &void)
            }
            (
                "System.Threading.AsyncLocalValueChangedArgs`1",
                "get_PreviousValue" | "get_CurrentValue",
            ) => matches(true, &[], &intrinsic_owner.generic_args[0]),
            ("System.Threading.AsyncLocalValueChangedArgs`1", "get_ThreadContextChanged") => {
                matches(true, &[], &boolean)
            }
            (
                "System.Threading.SynchronizationContext",
                ".ctor" | "OperationStarted" | "OperationCompleted",
            ) => matches(true, &[], &void),
            ("System.Threading.SynchronizationContext", "get_Current") => {
                matches(false, &[], intrinsic_owner)
            }
            ("System.Threading.SynchronizationContext", "SetSynchronizationContext") => {
                matches(false, std::slice::from_ref(intrinsic_owner), &void)
            }
            ("System.Threading.SynchronizationContext", "CreateCopy") => {
                matches(true, &[], intrinsic_owner)
            }
            ("System.Threading.SynchronizationContext", "IsWaitNotificationRequired") => {
                matches(true, &[], &boolean)
            }
            ("System.Threading.SynchronizationContext", "Post" | "Send") => {
                let callback = self.builtin_type("System.Threading.SendOrPostCallback");
                matches(true, &[callback, object], &void)
            }
            _ => false,
        }
    }

    fn execution_context_dispatch(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        name: &str,
    ) -> VmResult<Option<Value>> {
        if !self.context_signature_allowed(e, &e.owner, name, args.len()) {
            return Err(context_unsupported(e, name));
        }
        self.execution_context_dispatch_body(e, args, name)
    }

    fn execution_context_dispatch_body(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        name: &str,
    ) -> VmResult<Option<Value>> {
        let unsupported = || {
            Error::Unsupported(format!(
                "execution context intrinsic {name}::{} {:?}",
                e.name, e.signature
            ))
        };
        match name {
            "System.Threading.ExecutionContext" => match (e.name.as_str(), args.len()) {
                ("Capture", 0) => Ok(Some(self.capture_execution_context()?)),
                ("Run", 3) => {
                    if matches!(args[0], Value::Null) {
                        return Err(managed(
                            "System.InvalidOperationException",
                            "executionContext must not be null",
                        )
                        .into());
                    }
                    self.with_execution_context(args[0].clone(), |runtime| {
                        if matches!(args[1], Value::Null) {
                            return Err(managed(
                                "System.NullReferenceException",
                                "null ContextCallback",
                            )
                            .into());
                        }
                        runtime.async_invoke_delegate(args[1].clone(), vec![args[2].clone()])
                    })
                }
                ("SuppressFlow", 0) => {
                    let ty = self.builtin_type("System.Threading.AsyncFlowControl");
                    let mut value = StructValue::new(ty.clone());
                    if !self.context_is_suppressed()? {
                        self.execution_context = self.context_snapshot(
                            self.context_entries(&self.execution_context)?,
                            true,
                        )?;
                        value.fields.insert(
                            context_field(&ty, FLOW_THREAD),
                            Value::I64(self.thread_id as i64),
                        );
                    }
                    Ok(Some(Value::Struct(Box::new(value))))
                }
                ("RestoreFlow", 0) => {
                    self.restore_context_flow()?;
                    Ok(None)
                }
                ("IsFlowSuppressed", 0) => {
                    Ok(Some(Value::I32(i32::from(self.context_is_suppressed()?))))
                }
                ("CreateCopy", 1) => Ok(Some(args[0].clone())),
                ("Dispose", 1) => Ok(None),
                _ => Err(unsupported().into()),
            },
            "System.Threading.AsyncFlowControl" => match (e.name.as_str(), args.len()) {
                ("Undo" | "Dispose", 1) => {
                    let thread = match self.context_get(&args[0], FLOW_THREAD)? {
                        Value::I64(id) => id as u64,
                        _ => 0,
                    };
                    if thread != 0 {
                        if thread != self.thread_id {
                            return Err(managed(
                                "System.InvalidOperationException",
                                "AsyncFlowControl must be undone on its originating thread",
                            )
                            .into());
                        }
                        if !self.context_is_suppressed()? {
                            return Err(managed(
                                "System.InvalidOperationException",
                                "AsyncFlowControl context is no longer suppressed",
                            )
                            .into());
                        }
                        self.context_set(&args[0], FLOW_THREAD, Value::I64(0))?;
                        self.restore_context_flow()?;
                    }
                    Ok(None)
                }
                ("Equals", 2) | ("op_Equality", 2) | ("op_Inequality", 2) => {
                    let rhs = self.deref(&args[1])?;
                    if matches!(rhs, Value::Null) {
                        return Ok(Some(Value::I32(i32::from(e.name == "op_Inequality"))));
                    }
                    let actual = self.value_type(&rhs)?;
                    let left_thread = match self.context_get(&args[0], FLOW_THREAD)? {
                        Value::I64(id) => id,
                        _ => 0,
                    };
                    let right_thread = if actual == e.owner {
                        match self.context_get(&rhs, FLOW_THREAD)? {
                            Value::I64(id) => id,
                            _ => 0,
                        }
                    } else {
                        -1
                    };
                    let equal = left_thread == right_thread;
                    Ok(Some(Value::I32(i32::from(
                        equal != (e.name == "op_Inequality"),
                    ))))
                }
                ("GetHashCode", 1) => Ok(Some(Value::I32(
                    match self.context_get(&args[0], FLOW_THREAD)? {
                        Value::I64(id) => id as i32,
                        _ => 0,
                    },
                ))),
                _ => Err(unsupported().into()),
            },
            "System.Threading.AsyncLocal`1" if e.owner.generic_args.len() == 1 => {
                match (e.name.as_str(), args.len()) {
                    (".ctor", 1) => Ok(None),
                    (".ctor", 2) => {
                        self.context_set(&args[0], CHANGE_HANDLER, args[1].clone())?;
                        Ok(None)
                    }
                    ("get_Value", 1) => {
                        let key = args[0].as_object()?;
                        let value = self
                            .context_entries(&self.execution_context)?
                            .into_iter()
                            .find(|(other, _)| *other == key)
                            .map(|(_, value)| value)
                            .unwrap_or(Value::Null);
                        Ok(Some(self.unbox_for_type(value, &e.owner.generic_args[0])?))
                    }
                    ("set_Value", 2) => {
                        let key = args[0].as_object()?;
                        let current =
                            self.box_for_type(args[1].clone(), &e.owner.generic_args[0])?;
                        let mut entries = self.context_entries(&self.execution_context)?;
                        let index = entries.iter().position(|(other, _)| *other == key);
                        let previous = index
                            .map(|index| entries[index].1.clone())
                            .unwrap_or(Value::Null);
                        if previous == current {
                            return Ok(None);
                        }
                        let _values = self.context_roots(&[
                            previous.clone(),
                            current.clone(),
                            args[0].clone(),
                        ])?;
                        let notify =
                            !matches!(self.context_get(&args[0], CHANGE_HANDLER)?, Value::Null);
                        if matches!(current, Value::Null) && !notify {
                            if let Some(index) = index {
                                entries.remove(index);
                            }
                        } else if let Some(index) = index {
                            entries[index].1 = current.clone();
                        } else {
                            entries.push((key, current.clone()));
                        }
                        self.execution_context =
                            self.context_snapshot(entries, self.context_is_suppressed()?)?;
                        self.context_notify(key, previous, current, false)?;
                        Ok(None)
                    }
                    _ => Err(unsupported().into()),
                }
            }
            "System.Threading.AsyncLocalValueChangedArgs`1" if args.len() == 1 => {
                let value = match e.name.as_str() {
                    "get_PreviousValue" => self.context_get(&args[0], PREVIOUS)?,
                    "get_CurrentValue" => self.context_get(&args[0], CURRENT)?,
                    "get_ThreadContextChanged" => self.context_get(&args[0], CONTEXT_CHANGED)?,
                    _ => return Err(unsupported().into()),
                };
                Ok(Some(if matches!(value, Value::Null) {
                    if e.name == "get_ThreadContextChanged" {
                        Value::I32(0)
                    } else {
                        self.default_value(&e.owner.generic_args[0])?
                    }
                } else {
                    value
                }))
            }
            "System.Threading.SynchronizationContext" => {
                match (e.name.as_str(), args.len()) {
                    (".ctor", 1) | ("OperationStarted" | "OperationCompleted", 1) => Ok(None),
                    ("get_Current", 0) => Ok(Some(self.synchronization_context.clone())),
                    ("SetSynchronizationContext", 1) => {
                        self.synchronization_context = args[0].clone();
                        Ok(None)
                    }
                    ("CreateCopy", 1) => {
                        let ty = self.builtin_type(name);
                        Ok(Some(Value::Object(self.new_object(&ty)?)))
                    }
                    ("IsWaitNotificationRequired", 1) => Ok(Some(Value::I32(0))),
                    ("Send", 3) => {
                        if matches!(args[1], Value::Null) {
                            return Err(managed(
                                "System.NullReferenceException",
                                "null SendOrPostCallback",
                            )
                            .into());
                        }
                        self.async_invoke_delegate(args[1].clone(), vec![args[2].clone()])
                    }
                    ("Post", 3) => {
                        if matches!(args[1], Value::Null) {
                            return Err(managed("System.ArgumentNullException", "d").into());
                        }
                        let context = self.capture_execution_context()?;
                        let callback = args[1].clone();
                        let state = args[2].clone();
                        self.queue_thread_pool(&[context.clone(), callback.clone(), state.clone()], move |runtime| {
                        let outcome = runtime.with_execution_context(context, |runtime| runtime.async_invoke_delegate(callback, vec![state]));
                        outcome.map(|_| ()).map_err(|error| {
                            let error = runtime.public_error(error);
                            match error { Error::Managed { .. } => Error::Host(format!("unhandled SynchronizationContext.Post callback: {error}")), other => other }
                        })
                    })?;
                        Ok(None)
                    }
                    _ => Err(unsupported().into()),
                }
            }
            _ => Err(unsupported().into()),
        }
    }

    pub(crate) fn execution_context_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let name = match self.base_type_name(&e.owner) {
            Ok(name) => name,
            Err(error) => return Some(Err(error.into())),
        };
        if matches!(
            name.as_str(),
            "System.Threading.ExecutionContext"
                | "System.Threading.AsyncFlowControl"
                | "System.Threading.AsyncLocal`1"
                | "System.Threading.AsyncLocalValueChangedArgs`1"
                | "System.Threading.SynchronizationContext"
        ) {
            return Some(self.execution_context_dispatch(e, args, &name));
        }
        if e.signature.has_this
            && !args.is_empty()
            && matches!(
                name.as_str(),
                "System.IDisposable" | "System.IEquatable`1" | "System.Object" | "System.ValueType"
            )
        {
            let actual = match self.value_type(&args[0]) {
                Ok(actual) => actual,
                Err(_) => return None,
            };
            if actual.is_builtin() {
                let actual_name = match self.base_type_name(&actual) {
                    Ok(name) => name,
                    Err(_) => return None,
                };
                if (actual_name == "System.Threading.AsyncFlowControl"
                    && matches!(e.name.as_str(), "Dispose" | "Equals" | "GetHashCode"))
                    || (actual_name == "System.Threading.ExecutionContext" && e.name == "Dispose")
                {
                    let declared_slot = match name.as_str() {
                        "System.IDisposable" => {
                            e.owner.generic_args.is_empty() && e.name == "Dispose"
                        }
                        "System.IEquatable`1" => {
                            e.owner.generic_args == [actual.clone()] && e.name == "Equals"
                        }
                        "System.Object" | "System.ValueType" => {
                            e.owner.generic_args.is_empty()
                                && (e.name == "GetHashCode"
                                    || (e.name == "Equals"
                                        && e.signature.params.len() == 1
                                        && self
                                            .resolve_sig(
                                                e.assembly,
                                                &e.signature.params[0],
                                                &e.owner.generic_args,
                                                &e.method_args,
                                            )
                                            .ok()
                                            == Some(TypeHandle::builtin(28))))
                        }
                        _ => false,
                    };
                    if !declared_slot
                        || !self.context_signature_allowed(e, &actual, &actual_name, args.len())
                    {
                        return Some(Err(context_unsupported(e, &actual_name)));
                    }
                    let mut actual_method = e.clone();
                    actual_method.owner = actual;
                    return Some(self.execution_context_dispatch_body(
                        &actual_method,
                        args,
                        &actual_name,
                    ));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(
        owner: TypeHandle,
        name: &str,
        has_this: bool,
        params: Vec<TypeSig>,
        result: TypeSig,
    ) -> ExternalMethod {
        ExternalMethod {
            owner,
            name: name.into(),
            signature: MethodSig {
                has_this,
                explicit_this: false,
                generic_arity: 0,
                params,
                return_type: result,
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        }
    }

    fn reject_without_effect(runtime: &mut Runtime, method: &ExternalMethod, args: &[Value]) {
        let context = runtime.execution_context.clone();
        let sync = runtime.synchronization_context.clone();
        let statics = runtime.statics.clone();
        let heap = runtime.heap.stats();
        let result = runtime.execution_context_call(method, args);
        assert!(
            matches!(result, Some(Err(Trap::Error(Error::Unsupported(_))))),
            "{method:?}: {result:?}"
        );
        assert_eq!(runtime.execution_context, context);
        assert_eq!(runtime.synchronization_context, sync);
        assert_eq!(runtime.statics, statics);
        assert_eq!(runtime.heap.stats(), heap);
    }

    #[test]
    fn invalid_context_signatures_preserve_ambient_state() {
        let mut runtime = Runtime::new();
        let execution = runtime.builtin_type("System.Threading.ExecutionContext");
        let sync = runtime.builtin_type("System.Threading.SynchronizationContext");
        runtime.synchronization_context = Value::Object(runtime.new_object(&sync).unwrap());
        for method in [
            method(execution.clone(), "Capture", false, vec![], TypeSig::I4),
            method(
                execution.clone(),
                "SuppressFlow",
                false,
                vec![],
                TypeSig::Void,
            ),
            method(
                execution.clone(),
                "Run",
                false,
                vec![TypeSig::Object, TypeSig::Object, TypeSig::Object],
                TypeSig::Void,
            ),
            method(
                sync.clone(),
                "SetSynchronizationContext",
                false,
                vec![TypeSig::Object],
                TypeSig::Void,
            ),
        ] {
            let args = vec![Value::Null; method.signature.params.len()];
            reject_without_effect(&mut runtime, &method, &args);
        }
        runtime.execution_context = runtime.context_snapshot(vec![], true).unwrap();
        let restore = method(execution, "RestoreFlow", false, vec![], TypeSig::I4);
        reject_without_effect(&mut runtime, &restore, &[]);
        assert!(runtime.context_is_suppressed().unwrap());

        let mut current = method(sync.clone(), "get_Current", false, vec![], TypeSig::MVar(0));
        current.method_args.push(sync);
        for variation in 0..7 {
            let mut malformed = current.clone();
            let mut args = vec![];
            match variation {
                0 => {
                    malformed.signature.has_this = true;
                    args.push(Value::Null);
                }
                1 => malformed.signature.generic_arity = 1,
                2 => malformed.signature.explicit_this = true,
                3 => malformed.signature.calling_convention = 5,
                4 => malformed.signature.sentinel = Some(0),
                5 => malformed.owner.generic_args.push(TypeHandle::builtin(8)),
                6 => args.push(Value::Null),
                _ => unreachable!(),
            }
            reject_without_effect(&mut runtime, &malformed, &args);
        }
    }

    #[test]
    fn invalid_async_local_and_flow_signatures_do_not_mutate_receivers() {
        let mut runtime = Runtime::new();
        let mut local = runtime.builtin_type("System.Threading.AsyncLocal`1");
        local.generic_args.push(TypeHandle::builtin(8));
        let receiver = Value::Object(runtime.new_object(&local).unwrap());
        let set = method(
            local.clone(),
            "set_Value",
            true,
            vec![TypeSig::Var(0)],
            TypeSig::Void,
        );
        assert!(matches!(
            runtime.execution_context_call(&set, &[receiver.clone(), Value::I32(17)]),
            Some(Ok(None))
        ));
        runtime
            .context_set(&receiver, CHANGE_HANDLER, Value::I32(91))
            .unwrap();
        for method in [
            method(
                local.clone(),
                "set_Value",
                true,
                vec![TypeSig::Object],
                TypeSig::Void,
            ),
            method(
                local.clone(),
                "set_Value",
                true,
                vec![TypeSig::Var(0)],
                TypeSig::I4,
            ),
            method(
                local.clone(),
                ".ctor",
                true,
                vec![TypeSig::Object],
                TypeSig::Void,
            ),
        ] {
            reject_without_effect(&mut runtime, &method, &[receiver.clone(), Value::Null]);
        }
        let get = method(local, "get_Value", true, vec![], TypeSig::Var(0));
        assert!(matches!(
            runtime.execution_context_call(&get, std::slice::from_ref(&receiver)),
            Some(Ok(Some(Value::I32(17))))
        ));
        assert_eq!(
            runtime.context_get(&receiver, CHANGE_HANDLER).unwrap(),
            Value::I32(91)
        );

        let flow = runtime.builtin_type("System.Threading.AsyncFlowControl");
        let value = Value::Struct(Box::new(StructValue {
            ty: flow.clone(),
            fields: crate::value::FieldMap::from_iter([(
                context_field(&flow, FLOW_THREAD),
                Value::I64(runtime.thread_id as i64),
            )]),
        }));
        let receiver = Value::Object(
            runtime
                .heap
                .allocate(ObjectData::Boxed {
                    ty: flow.clone(),
                    value,
                })
                .unwrap(),
        );
        runtime.execution_context = runtime.context_snapshot(vec![], true).unwrap();
        let undo = method(flow.clone(), "Undo", true, vec![], TypeSig::I4);
        reject_without_effect(&mut runtime, &undo, std::slice::from_ref(&receiver));
        let dispose = method(flow, "Dispose", false, vec![], TypeSig::Void);
        reject_without_effect(&mut runtime, &dispose, &[]);
        assert_eq!(
            runtime.context_get(&receiver, FLOW_THREAD).unwrap(),
            Value::I64(runtime.thread_id as i64)
        );
        assert!(runtime.context_is_suppressed().unwrap());
    }

    #[test]
    fn changed_arguments_require_their_resolved_element_type() {
        let mut runtime = Runtime::new();
        let mut arguments = runtime.builtin_type("System.Threading.AsyncLocalValueChangedArgs`1");
        arguments.generic_args.push(TypeHandle::builtin(8));
        let receiver = Value::Struct(Box::new(StructValue::new(arguments.clone())));
        let mut get = method(arguments, "get_CurrentValue", true, vec![], TypeSig::I8);
        reject_without_effect(&mut runtime, &get, std::slice::from_ref(&receiver));
        get.signature.return_type = TypeSig::Var(0);
        assert!(matches!(
            runtime.execution_context_call(&get, std::slice::from_ref(&receiver)),
            Some(Ok(Some(Value::I32(0))))
        ));
        get.owner.generic_args.clear();
        reject_without_effect(&mut runtime, &get, &[receiver]);
    }

    #[test]
    fn aliases_and_async_bridges_keep_the_declaring_generic_environment() {
        let mut runtime = Runtime::new();
        let flow = runtime.builtin_type("System.Threading.AsyncFlowControl");
        let value = Value::Struct(Box::new(StructValue::new(flow.clone())));
        let receiver = Value::Object(
            runtime
                .heap
                .allocate(ObjectData::Boxed {
                    ty: flow.clone(),
                    value: value.clone(),
                })
                .unwrap(),
        );
        let mut equatable = runtime.builtin_type("System.IEquatable`1");
        equatable.generic_args.push(flow);
        let equals = method(
            equatable,
            "Equals",
            true,
            vec![TypeSig::Var(0)],
            TypeSig::Bool,
        );
        assert!(matches!(
            runtime.execution_context_call(&equals, &[receiver.clone(), value]),
            Some(Ok(Some(Value::I32(1))))
        ));
        let mut wrong = equals;
        wrong.owner.generic_args[0] = TypeHandle::builtin(28);
        reject_without_effect(&mut runtime, &wrong, &[receiver.clone(), Value::Null]);
        let wrong = method(
            TypeHandle::builtin(28),
            "Equals",
            true,
            vec![TypeSig::I4],
            TypeSig::Bool,
        );
        reject_without_effect(&mut runtime, &wrong, &[receiver.clone(), Value::I32(0)]);
        let wrong = method(
            TypeHandle::builtin(28),
            "Dispose",
            true,
            vec![],
            TypeSig::Void,
        );
        reject_without_effect(&mut runtime, &wrong, std::slice::from_ref(&receiver));
        let disposable = runtime.builtin_type("System.IDisposable");
        let dispose = method(disposable, "Dispose", true, vec![], TypeSig::Void);
        assert!(matches!(
            runtime.execution_context_call(&dispose, &[receiver]),
            Some(Ok(None))
        ));

        let sync = runtime.builtin_type("System.Threading.SynchronizationContext");
        let callback = runtime.builtin_type("System.Threading.SendOrPostCallback");
        for name in ["Post", "Send"] {
            let mut bridge = method(
                sync.clone(),
                name,
                true,
                vec![TypeSig::MVar(0), TypeSig::Object],
                TypeSig::Void,
            );
            bridge.method_args.push(callback.clone());
            assert!(runtime.context_signature_allowed(
                &bridge,
                &sync,
                "System.Threading.SynchronizationContext",
                3
            ));
            bridge.method_args[0] = TypeHandle::builtin(28);
            reject_without_effect(
                &mut runtime,
                &bridge,
                &[Value::Null, Value::Null, Value::Null],
            );
        }
    }
}
