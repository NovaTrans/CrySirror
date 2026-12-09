//! Source-backed ValueTask and the mutable, versioned manual-reset core.
//! Storage is ordinary traced fields. Completion is committed before invoking
//! arbitrary managed code; no interior borrow survives a callback or a wait.
use super::*;

const CORE_CONTINUATION: u32 = 0xfe03_0001;
const CORE_STATE: u32 = 0xfe03_0002;
const CORE_COMPLETE: u32 = 0xfe03_0003;
const CORE_ERROR_DISPATCH: u32 = 0xfe03_0004;

impl Runtime {
    pub(super) fn value_source_callback_error(&mut self) -> Result<ObjectRef> {
        let ty = self.builtin_type("System.ArgumentOutOfRangeException");
        let parameter = self.string("state")?;
        let message = self.string("Unexpected state supplied to the ValueTask source callback")?;
        let mut fields = HashMap::default();
        fields.insert(field(&ty, EXCEPTION_MESSAGE), Value::Object(message));
        fields.insert(field(&ty, 0xff00_0024), Value::Object(parameter));
        self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })
    }

    pub(super) fn async_named_type(&mut self, name: &str, args: &[TypeHandle]) -> TypeHandle {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (args.to_vec()).into();
        ty
    }

    pub(super) fn async_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        instance: bool,
        arity: usize,
        parameters: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        if instance
            && self
                .value_type(&args.first().cloned().unwrap_or(Value::Null))
                .ok()
                .as_ref()
                != Some(&e.owner)
        {
            return false;
        }
        self.async_signature_shape(e, args, instance, arity, parameters, result)
    }

    pub(crate) fn async_signature_shape(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        instance: bool,
        arity: usize,
        parameters: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        let s = &e.signature;
        if s.has_this != instance
            || s.explicit_this
            || s.calling_convention != 0
            || s.sentinel.is_some()
            || s.generic_arity as usize != arity
            || e.method_args.len() != arity
            || s.params.len() != parameters.len()
            || args.len() != parameters.len() + usize::from(instance)
        {
            return false;
        }
        if !s
            .params
            .iter()
            .chain(std::iter::once(&s.return_type))
            .all(|signature| self.async_signature_type_kind(e, signature, 0))
        {
            return false;
        }
        let actual = s
            .params
            .iter()
            .map(|p| self.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args))
            .collect::<Result<Vec<_>>>();
        let returned = self.resolve_sig(
            e.assembly,
            &s.return_type,
            &e.owner.generic_args,
            &e.method_args,
        );
        actual.as_deref() == Ok(parameters) && returned.as_ref() == Ok(result)
    }

    fn async_signature_type_kind(
        &mut self,
        e: &ExternalMethod,
        sig: &TypeSig,
        depth: usize,
    ) -> bool {
        if depth > 64 {
            return false;
        }
        match sig {
            TypeSig::Class(_) | TypeSig::ValueType(_) => {
                let Ok(ty) =
                    self.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args)
                else {
                    return false;
                };
                self.is_value_type(&ty).ok() == Some(matches!(sig, TypeSig::ValueType(_)))
            }
            TypeSig::GenericInst {
                is_value_type,
                args,
                ..
            } => {
                let Ok(ty) =
                    self.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args)
                else {
                    return false;
                };
                self.is_value_type(&ty).ok() == Some(*is_value_type)
                    && args
                        .iter()
                        .all(|arg| self.async_signature_type_kind(e, arg, depth + 1))
            }
            TypeSig::ByRef(inner) | TypeSig::Ptr(inner) | TypeSig::SzArray(inner) => {
                self.async_signature_type_kind(e, inner, depth + 1)
            }
            TypeSig::Array(element, _) => self.async_signature_type_kind(e, element, depth + 1),
            TypeSig::Modified { ty, .. } => self.async_signature_type_kind(e, ty, depth + 1),
            TypeSig::Pinned(_) | TypeSig::FnPtr(_) => false,
            _ => true,
        }
    }

    /// Synthetic interface calls carry already resolved types in the method
    /// substitution vector. Public entry points validate their real signature
    /// independently before they can reach this private dispatch bridge.
    pub(in crate::runtime) fn async_interface_call(
        &mut self,
        receiver: Value,
        owner: TypeHandle,
        name: &str,
        parameters: &[TypeHandle],
        returned: TypeHandle,
        arguments: &[Value],
    ) -> VmResult<Option<Value>> {
        let actual = self.deref(&receiver)?;
        if matches!(actual, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "Object reference not set to an instance of an object",
            )
            .into());
        }
        let actual_type = self.value_type(&actual)?;
        let receiver = if self.is_value_type(&actual_type)? {
            receiver
        } else {
            actual
        };
        let mut substitutions = parameters.to_vec();
        substitutions.push(returned);
        let method = ExternalMethod {
            owner,
            name: name.into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                return_type: TypeSig::MVar(parameters.len() as u32),
                params: (0..parameters.len())
                    .map(|i| TypeSig::MVar(i as u32))
                    .collect(),
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: substitutions,
            method_token: None,
        };
        let target = self.async_bridge_target(method, &receiver)?;
        let receiver = match &receiver {
            Value::Object(object)
                if matches!(self.heap.get(*object)?, ObjectData::Boxed { .. }) =>
            {
                Value::ByRef(ManagedByRef::Boxed(*object))
            }
            _ => receiver,
        };
        let mut values = vec![receiver];
        values.extend_from_slice(arguments);
        self.invoke_target(target, values)
    }

    pub(super) fn async_work_delegate(
        &mut self,
        work: ObjectRef,
        state_parameter: bool,
    ) -> Result<Value> {
        let ty = if state_parameter {
            self.async_named_type("System.Action`1", &[TypeHandle::builtin(28)])
        } else {
            self.builtin_type("System.Action")
        };
        Ok(Value::Object(self.heap.allocate(ObjectData::Delegate {
            ty,
            invocations: vec![DelegateTarget {
                method: MethodHandle::new(
                    usize::MAX,
                    if state_parameter {
                        CONTINUATION_BRIDGE
                    } else {
                        CONTINUATION_NO_STATE_BRIDGE
                    },
                ),
                target: Value::Object(work),
            }],
        })?))
    }

    fn source_core_validate_token(&self, receiver: &Value, token: i32) -> Result<()> {
        if token as i16 as i32 != self.async_i32(receiver, VALUE_TASK_TOKEN, 0)? {
            return Err(state_error("The ValueTask source token is no longer valid"));
        }
        Ok(())
    }

    fn source_core_status(&mut self, receiver: &Value) -> Result<i32> {
        if self.async_i32(receiver, CORE_COMPLETE, 0)? == 0 {
            return Ok(0);
        }
        let error = self.async_get(receiver, ERROR)?;
        if matches!(error, Value::Null) {
            return Ok(1);
        }
        let actual = self.value_type(&error)?;
        let cancellation = self.builtin_type("System.OperationCanceledException");
        Ok(if self.type_assignable(&actual, &cancellation)? {
            3
        } else {
            2
        })
    }

    fn source_core_dispatch(
        &mut self,
        continuation: Value,
        state: Value,
        execution: Value,
        synchronization: Value,
        asynchronous: bool,
    ) -> VmResult<()> {
        if !matches!(synchronization, Value::Null) {
            let actual = self.value_type(&synchronization)?;
            let scheduler_type = self.builtin_type("System.Threading.Tasks.TaskScheduler");
            if self.type_assignable(&actual, &scheduler_type)? {
                let scheduler = synchronization.as_object()?;
                // ManualResetValueTaskSourceCore schedules a real DenyChildAttach
                // task. Its QueueTask call also runs in the captured EC.
                let dispatch = |runtime: &mut Runtime| {
                    scheduler::dispatch_value_source(runtime, continuation, state, scheduler)
                        .map(|_| None)
                };
                return if matches!(execution, Value::Null) {
                    dispatch(self).map(|_| ())
                } else {
                    self.with_execution_context(execution, dispatch).map(|_| ())
                };
            }
        }
        let work = self.async_work(ACTION, continuation, state, Value::Null)?;
        let _root = self.heap.root(work)?;
        let receiver = Value::Object(work);
        self.async_set(&receiver, HAS_STATE, Value::I32(1))?;
        self.async_set(&receiver, EXECUTION_CONTEXT, execution.clone())?;
        self.async_set(&receiver, SYNCHRONIZATION_CONTEXT, synchronization.clone())?;
        self.async_set(&receiver, POOL_DISPATCH, Value::I32(1))?;
        if !matches!(synchronization, Value::Null) {
            // CoreCLR 8 runs Post under the captured EC. The synchronization
            // context itself decides how its later callback flows that EC.
            self.async_set(&receiver, EXECUTION_CONTEXT, Value::Null)?;
            if !matches!(execution, Value::Null) {
                self.with_execution_context(execution, |runtime| {
                    runtime.async_enqueue(work).map(|_| None)
                })
                .map(|_| ())
            } else {
                self.async_enqueue(work)
            }
        } else if asynchronous {
            self.async_enqueue(work)
        } else {
            self.async_execute_work(work)
        }
    }

    pub(super) fn value_source_core_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if !e.owner.is_builtin() || e.owner.generic_args.len() != 1 {
            return Err(unsupported(e));
        }
        let result_type = e.owner.generic_args[0].clone();
        let void = TypeHandle::builtin(1);
        let boolean = TypeHandle::builtin(2);
        let short = TypeHandle::builtin(6);
        let object = TypeHandle::builtin(28);
        let status = self.builtin_type("System.Threading.Tasks.Sources.ValueTaskSourceStatus");
        let flags =
            self.builtin_type("System.Threading.Tasks.Sources.ValueTaskSourceOnCompletedFlags");
        let exception = self.builtin_type("System.Exception");
        let callback = self.async_named_type("System.Action`1", &[object.clone()]);
        let valid = match e.name.as_str() {
            "get_RunContinuationsAsynchronously" => {
                self.async_signature(e, args, true, 0, &[], &boolean)
            }
            "set_RunContinuationsAsynchronously" => {
                self.async_signature(e, args, true, 0, &[boolean], &void)
            }
            "get_Version" => self.async_signature(e, args, true, 0, &[], &short),
            "Reset" => self.async_signature(e, args, true, 0, &[], &void),
            "SetResult" => self.async_signature(e, args, true, 0, &[result_type.clone()], &void),
            "SetException" => self.async_signature(e, args, true, 0, &[exception], &void),
            "GetStatus" => self.async_signature(e, args, true, 0, &[short.clone()], &status),
            "GetResult" => self.async_signature(e, args, true, 0, &[short.clone()], &result_type),
            "OnCompleted" => {
                self.async_signature(e, args, true, 0, &[callback, object, short, flags], &void)
            }
            _ => false,
        };
        if !valid || self.value_type(&args[0])? != e.owner {
            return Err(unsupported(e));
        }
        let receiver = &args[0];
        match e.name.as_str() {
            "get_RunContinuationsAsynchronously" => Ok(Some(Value::I32(self.async_i32(
                receiver,
                ASYNC_CONTINUATIONS,
                0,
            )?))),
            "set_RunContinuationsAsynchronously" => {
                self.async_set(
                    receiver,
                    ASYNC_CONTINUATIONS,
                    Value::I32(i32::from(args[1].as_i32()? != 0)),
                )?;
                Ok(None)
            }
            "get_Version" => Ok(Some(Value::I32(self.async_i32(
                receiver,
                VALUE_TASK_TOKEN,
                0,
            )?))),
            "Reset" => {
                let next = (self.async_i32(receiver, VALUE_TASK_TOKEN, 0)? as i16).wrapping_add(1);
                self.async_set(receiver, VALUE_TASK_TOKEN, Value::I32(next as i32))?;
                for token in [
                    CORE_CONTINUATION,
                    CORE_STATE,
                    EXECUTION_CONTEXT,
                    SYNCHRONIZATION_CONTEXT,
                    ERROR,
                    CORE_ERROR_DISPATCH,
                    RESULT,
                ] {
                    self.async_set(receiver, token, Value::Null)?;
                }
                self.async_set(receiver, CORE_COMPLETE, Value::I32(0))?;
                Ok(None)
            }
            "GetStatus" | "GetResult" => {
                self.source_core_validate_token(receiver, args[1].as_i32()?)?;
                let status = self.source_core_status(receiver)?;
                if e.name == "GetStatus" {
                    return Ok(Some(Value::I32(status)));
                }
                if status == 0 {
                    return Err(state_error("The ValueTask source has not completed").into());
                }
                let error = self.async_get(receiver, ERROR)?;
                if !matches!(error, Value::Null) {
                    let dispatch = self.async_get(receiver, CORE_ERROR_DISPATCH)?;
                    return self.async_throw_exception_dispatch(&dispatch);
                }
                self.async_value_task_result(receiver, &e.owner)
            }
            "SetResult" | "SetException" => {
                if e.name == "SetException" && matches!(args[1], Value::Null) {
                    return Err(null_error("source").into());
                }
                if e.name == "SetException" {
                    let dispatch = self.async_capture_exception_dispatch(args[1].clone())?;
                    self.async_set(receiver, CORE_ERROR_DISPATCH, dispatch)?;
                }
                self.async_set(
                    receiver,
                    if e.name == "SetResult" { RESULT } else { ERROR },
                    args[1].clone(),
                )?;
                if self.async_i32(receiver, CORE_COMPLETE, 0)? != 0 {
                    return Err(state_error("The ValueTask source has already completed").into());
                }
                self.async_set(receiver, CORE_COMPLETE, Value::I32(1))?;
                let continuation = self.async_get(receiver, CORE_CONTINUATION)?;
                if !matches!(continuation, Value::Null) {
                    self.source_core_dispatch(
                        continuation,
                        self.async_get(receiver, CORE_STATE)?,
                        self.async_get(receiver, EXECUTION_CONTEXT)?,
                        self.async_get(receiver, SYNCHRONIZATION_CONTEXT)?,
                        self.async_i32(receiver, ASYNC_CONTINUATIONS, 0)? != 0,
                    )?;
                }
                Ok(None)
            }
            "OnCompleted" => {
                if matches!(args[1], Value::Null) {
                    return Err(null_error("continuation").into());
                }
                self.source_core_validate_token(receiver, args[3].as_i32()?)?;
                if !matches!(self.async_get(receiver, CORE_CONTINUATION)?, Value::Null) {
                    return Err(state_error(
                        "Only one continuation may be registered per operation",
                    )
                    .into());
                }
                let flags = args[4].as_i32()?;
                let execution = if flags & 2 != 0 {
                    self.capture_execution_context()?
                } else {
                    Value::Null
                };
                let mut synchronization = if flags & 1 != 0 {
                    let current = self.synchronization_context.clone();
                    if matches!(current, Value::Null) {
                        Value::Null
                    } else {
                        let ty = self.value_type(&current)?;
                        if ty.is_builtin()
                            && self.base_type_name(&ty)?
                                == "System.Threading.SynchronizationContext"
                        {
                            Value::Null
                        } else {
                            current
                        }
                    }
                } else {
                    Value::Null
                };
                if flags & 1 != 0 && matches!(synchronization, Value::Null) {
                    let scheduler = scheduler::current(self)?;
                    if scheduler != self.lifecycle_default_scheduler()? {
                        synchronization = Value::Object(scheduler);
                    }
                }
                if self.async_i32(receiver, CORE_COMPLETE, 0)? != 0 {
                    self.source_core_dispatch(
                        args[1].clone(),
                        args[2].clone(),
                        execution,
                        synchronization,
                        true,
                    )?;
                } else {
                    self.async_set(receiver, CORE_CONTINUATION, args[1].clone())?;
                    self.async_set(receiver, CORE_STATE, args[2].clone())?;
                    self.async_set(receiver, EXECUTION_CONTEXT, execution)?;
                    self.async_set(receiver, SYNCHRONIZATION_CONTEXT, synchronization)?;
                }
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }

    fn value_source_owner(&mut self, value_task_type: &TypeHandle) -> TypeHandle {
        self.async_named_type(
            if value_task_type.generic_args.is_empty() {
                "System.Threading.Tasks.Sources.IValueTaskSource"
            } else {
                "System.Threading.Tasks.Sources.IValueTaskSource`1"
            },
            &value_task_type.generic_args,
        )
    }

    pub(super) fn value_source_status(
        &mut self,
        receiver: &Value,
        owner: &TypeHandle,
    ) -> VmResult<i32> {
        let source = self.async_get(receiver, SOURCE)?;
        let token = Value::I32(self.async_i32(receiver, VALUE_TASK_TOKEN, 0)?);
        let interface = self.value_source_owner(owner);
        let status_type = self.builtin_type("System.Threading.Tasks.Sources.ValueTaskSourceStatus");
        let value = self
            .async_interface_call(
                source,
                interface,
                "GetStatus",
                &[TypeHandle::builtin(6)],
                status_type,
                &[token],
            )?
            .ok_or_else(|| invalid("IValueTaskSource.GetStatus returned void"))?
            .as_i32()?;
        if !(0..=3).contains(&value) {
            return Err(invalid("IValueTaskSource returned an invalid status").into());
        }
        Ok(value)
    }

    pub(super) fn value_source_result(
        &mut self,
        receiver: &Value,
        owner: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let source = self.async_get(receiver, SOURCE)?;
        let token = Value::I32(self.async_i32(receiver, VALUE_TASK_TOKEN, 0)?);
        let interface = self.value_source_owner(owner);
        let result = owner
            .generic_args
            .first()
            .cloned()
            .unwrap_or(TypeHandle::builtin(1));
        self.async_interface_call(
            source,
            interface,
            "GetResult",
            &[TypeHandle::builtin(6)],
            result,
            &[token],
        )
    }

    fn value_source_register(
        &mut self,
        receiver: &Value,
        owner: &TypeHandle,
        work: ObjectRef,
        flags: i32,
    ) -> VmResult<()> {
        let _work = self.heap.root(work)?;
        let task = self.async_get(&Value::Object(work), TASK)?;
        let ty = self.async_named_type("System.Action`1", &[TypeHandle::builtin(28)]);
        let callback = Value::Object(self.heap.allocate(ObjectData::Delegate {
            ty,
            invocations: vec![DelegateTarget {
                method: MethodHandle::new(usize::MAX, VALUE_SOURCE_TASK_BRIDGE),
                target: Value::Null,
            }],
        })?);
        self.async_set(&task, VALUE_SOURCE_WORK, Value::Object(work))?;
        self.value_source_on_completed(receiver, owner, callback, task, flags)
    }

    fn value_source_on_completed(
        &mut self,
        receiver: &Value,
        owner: &TypeHandle,
        callback: Value,
        state: Value,
        flags: i32,
    ) -> VmResult<()> {
        let _callback = self.heap.root(callback.as_object()?)?;
        let source = self.async_get(receiver, SOURCE)?;
        let interface = self.value_source_owner(owner);
        let callback_type = self.async_named_type("System.Action`1", &[TypeHandle::builtin(28)]);
        let flags_type =
            self.builtin_type("System.Threading.Tasks.Sources.ValueTaskSourceOnCompletedFlags");
        let token = Value::I32(self.async_i32(receiver, VALUE_TASK_TOKEN, 0)?);
        self.async_interface_call(
            source,
            interface,
            "OnCompleted",
            &[
                callback_type,
                TypeHandle::builtin(28),
                TypeHandle::builtin(6),
                flags_type,
            ],
            TypeHandle::builtin(1),
            &[callback, state, token, Value::I32(flags)],
        )?;
        Ok(())
    }

    pub(super) fn value_source_awaiter_register(
        &mut self,
        receiver: &Value,
        owner: &TypeHandle,
        continuation: Value,
        flow: bool,
    ) -> VmResult<()> {
        let flags = i32::from(self.async_i32(receiver, CONTINUE_ON_CONTEXT, 1)? != 0)
            | if flow { 2 } else { 0 };
        let ty = self.async_named_type("System.Action`1", &[TypeHandle::builtin(28)]);
        let callback = Value::Object(self.heap.allocate(ObjectData::Delegate {
            ty,
            invocations: vec![DelegateTarget {
                method: MethodHandle::new(usize::MAX, VALUE_TASK_ACTION_BRIDGE),
                target: Value::Null,
            }],
        })?);
        self.value_source_on_completed(receiver, owner, callback, continuation, flags)
    }

    pub(super) fn value_source_finish_task(&mut self, work: ObjectRef) -> VmResult<()> {
        let receiver = Value::Object(work);
        let value_task = self.async_get(&receiver, PAYLOAD)?;
        let _work = self.heap.root(work)?;
        let owner = self.value_type(&value_task)?;
        let task = self.async_get(&receiver, TASK)?.as_object()?;
        let known_status = self.async_i32(&receiver, STATUS, -1)?;
        let status = if known_status >= 0 {
            known_status
        } else {
            self.value_source_status(&value_task, &owner)?
        };
        let outcome = self
            .with_exception_boundary(|runtime| runtime.value_source_result(&value_task, &owner));
        let outcome = outcome.map_err(|error| self.normalize_trap(error));
        self.async_set(&receiver, PAYLOAD, Value::Null)?;
        match outcome {
            Ok(result) => {
                self.async_complete(task, SUCCEEDED, result.unwrap_or(Value::Null), Value::Null)?;
            }
            Err(Trap::Exception(error)) => {
                let actual = self.value_type(&Value::Object(error))?;
                let cancellation = self.builtin_type("System.OperationCanceledException");
                if status == 3 {
                    let error = if self.type_assignable(&actual, &cancellation)? {
                        Value::Object(error)
                    } else {
                        Value::Null
                    };
                    if matches!(error, Value::Null) {
                        let token_type = self.builtin_type("System.Threading.CancellationToken");
                        let token = self.async_struct(token_type, &[(CANCELED, Value::I32(1))]);
                        self.async_set(&Value::Object(task), CANCELLATION_TOKEN, token)?;
                    }
                    self.async_complete(task, CANCELLED, Value::Null, error)?;
                } else {
                    self.async_complete(task, FAULTED, Value::Null, Value::Object(error))?;
                }
            }
            Err(other) => return Err(other),
        }
        Ok(())
    }

    pub(super) fn value_source_as_task(
        &mut self,
        receiver: &Value,
        owner: &TypeHandle,
    ) -> VmResult<Value> {
        let source = self.async_get(receiver, SOURCE)?;
        let _source_root = self.heap.root(source.as_object()?)?;
        let status = self.value_source_status(receiver, owner)?;
        let task = self.async_new_task(owner.generic_args.first().cloned())?;
        let _task = self.heap.root(task)?;
        let value_task_type = self.async_named_type(
            if owner.generic_args.is_empty() {
                "System.Threading.Tasks.ValueTask"
            } else {
                "System.Threading.Tasks.ValueTask`1"
            },
            &owner.generic_args,
        );
        let value_task = self.async_struct(
            value_task_type,
            &[
                (SOURCE, source),
                (
                    VALUE_TASK_TOKEN,
                    Value::I32(self.async_i32(receiver, VALUE_TASK_TOKEN, 0)?),
                ),
            ],
        );
        let work = self.async_work(
            VALUE_SOURCE_COMPLETE,
            value_task.clone(),
            Value::Null,
            Value::Object(task),
        )?;
        let _work = self.heap.root(work)?;
        if status == 0 {
            self.value_source_register(&value_task, owner, work, 0)?;
        } else {
            self.async_set(&Value::Object(work), STATUS, Value::I32(status))?;
            self.value_source_finish_task(work)?;
        }
        Ok(Value::Object(task))
    }

    pub(super) fn value_source_constructor(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if e.owner.generic_args.len() > 1 {
            return Err(unsupported(e));
        }
        let source_type = self.value_source_owner(&e.owner);
        if !self.async_signature(
            e,
            args,
            true,
            0,
            &[source_type.clone(), TypeHandle::builtin(6)],
            &TypeHandle::builtin(1),
        ) {
            return Err(unsupported(e));
        }
        if matches!(args[1], Value::Null) {
            return Err(null_error("source").into());
        }
        let actual = self.value_type(&args[1])?;
        if !self.type_assignable(&actual, &source_type)? {
            return Err(unsupported(e));
        }
        self.async_set(&args[0], TASK, Value::Null)?;
        self.async_set(&args[0], RESULT, Value::Null)?;
        self.async_set(&args[0], SOURCE, args[1].clone())?;
        self.async_set(
            &args[0],
            VALUE_TASK_TOKEN,
            Value::I32(args[2].as_i32()? as i16 as i32),
        )?;
        Ok(None)
    }

    pub(super) fn value_source_value_task_validate(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<()> {
        let generic = &e.owner.generic_args;
        if generic.len() > 1 {
            return Err(unsupported(e));
        }
        let boolean = TypeHandle::builtin(2);
        let returned = match e.name.as_str() {
            "get_Result" if generic.len() == 1 => generic[0].clone(),
            "get_IsCompleted"
            | "get_IsCompletedSuccessfully"
            | "get_IsCanceled"
            | "get_IsFaulted" => boolean.clone(),
            "GetAwaiter" => self.async_named_type(
                if generic.is_empty() {
                    "System.Runtime.CompilerServices.ValueTaskAwaiter"
                } else {
                    "System.Runtime.CompilerServices.ValueTaskAwaiter`1"
                },
                generic,
            ),
            "ConfigureAwait" => self.async_named_type(
                if generic.is_empty() {
                    "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable"
                } else {
                    "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable`1"
                },
                generic,
            ),
            "AsTask" => self.async_task_type(generic.first().cloned()),
            "Preserve" => e.owner.clone(),
            _ => return Err(unsupported(e)),
        };
        let parameters = if e.name == "ConfigureAwait" {
            vec![boolean]
        } else {
            vec![]
        };
        if !self.async_signature(e, args, true, 0, &parameters, &returned) {
            return Err(unsupported(e));
        }
        Ok(())
    }

    pub(super) fn value_source_awaiter_validate(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        name: &str,
    ) -> VmResult<()> {
        let generic = &e.owner.generic_args;
        if generic.len() > 1 {
            return Err(unsupported(e));
        }
        let void = TypeHandle::builtin(1);
        let awaitable = name == "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable"
            || name == "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable`1";
        let (parameters,returned) = match e.name.as_str() {
            "GetAwaiter" if awaitable => (vec![],self.async_named_type(if generic.is_empty() {"System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable+ConfiguredValueTaskAwaiter"} else {"System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable`1+ConfiguredValueTaskAwaiter"},generic)),
            "get_IsCompleted" if !awaitable => (vec![],TypeHandle::builtin(2)),
            "GetResult" if !awaitable => (vec![],generic.first().cloned().unwrap_or(void)),
            "OnCompleted" | "UnsafeOnCompleted" if !awaitable => (vec![self.builtin_type("System.Action")],void),
            _ => return Err(unsupported(e)),
        };
        if !self.async_signature(e, args, true, 0, &parameters, &returned) {
            return Err(unsupported(e));
        }
        Ok(())
    }

    pub(super) fn async_suspend(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if args.len() != 3 || e.method_args.len() != 2 {
            return Err(unsupported(e));
        }
        let awaiter_type = e.method_args[0].clone();
        let state_type = e.method_args[1].clone();
        let awaiter_byref = self.compound_type(awaiter_type.clone(), CompoundTypeKind::ByRef)?;
        let state_byref = self.compound_type(state_type.clone(), CompoundTypeKind::ByRef)?;
        if !self.async_signature(
            e,
            args,
            true,
            2,
            &[awaiter_byref, state_byref],
            &TypeHandle::builtin(1),
        ) {
            return Err(unsupported(e));
        }
        let notify = self.builtin_type(if e.name == "AwaitUnsafeOnCompleted" {
            "System.Runtime.CompilerServices.ICriticalNotifyCompletion"
        } else {
            "System.Runtime.CompilerServices.INotifyCompletion"
        });
        let machine = self.builtin_type("System.Runtime.CompilerServices.IAsyncStateMachine");
        if !self.type_assignable(&awaiter_type, &notify)?
            || !self.type_assignable(&state_type, &machine)?
        {
            return Err(unsupported(e));
        }
        let awaiter = self.deref(&args[1])?;
        let name = self.base_type_name(&awaiter_type)?;
        let state = match self.deref(&args[2])? {
            Value::Struct(s) => Value::Object(self.heap.allocate(ObjectData::Boxed {
                ty: s.ty.clone(),
                value: Value::Struct(s),
            })?),
            value @ Value::Object(_) => value,
            _ => {
                return Err(invalid("async state machine must be a managed struct or class").into())
            }
        };
        let work = self.async_work(MOVE_NEXT, state, Value::Null, Value::Null)?;
        let _work = self.heap.root(work)?;
        if awaiter_type.is_builtin()
            && (name.contains("TaskAwaiter") || name.ends_with("+YieldAwaiter"))
        {
            if name.contains("ValueTask")
                && !matches!(self.async_get(&awaiter, SOURCE)?, Value::Null)
            {
                let continuation = self.async_work_delegate(work, false)?;
                self.value_source_awaiter_register(&awaiter, &awaiter_type, continuation, false)?;
            } else {
                self.async_capture_synchronization_context(work, &awaiter)?;
                if !name.contains("ValueTask")
                    && self.async_i32(&awaiter, CONFIGURE_OPTIONS, 0)? & 4 != 0
                {
                    self.async_set(&Value::Object(work), POOL_DISPATCH, Value::I32(1))?;
                }
                if name.ends_with("+YieldAwaiter") {
                    scheduler::mark_yield(self, work)?;
                    self.async_enqueue(work)?;
                } else {
                    let task = self.async_get(&awaiter, TASK)?;
                    let task = self.async_task_object(&task)?;
                    self.async_add_waiter(task, work)?;
                }
            }
        } else {
            let continuation = self.async_work_delegate(work, false)?;
            let _continuation = self.heap.root(continuation.as_object()?)?;
            let action = self.builtin_type("System.Action");
            self.async_interface_call(
                args[1].clone(),
                notify,
                if e.name == "AwaitUnsafeOnCompleted" {
                    "UnsafeOnCompleted"
                } else {
                    "OnCompleted"
                },
                &[action],
                TypeHandle::builtin(1),
                &[continuation],
            )?;
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(
        owner: TypeHandle,
        name: &str,
        params: Vec<TypeSig>,
        returned: TypeSig,
    ) -> ExternalMethod {
        ExternalMethod {
            owner,
            name: name.into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                return_type: returned,
                params,
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        }
    }

    fn mutate(method: &mut ExternalMethod, mutation: usize) {
        match mutation {
            0 => method.signature.has_this = false,
            1 => method.signature.explicit_this = true,
            2 => method.signature.calling_convention = 5,
            3 => method.signature.sentinel = Some(0),
            4 => method.signature.generic_arity = 1,
            5 => method.method_args.push(TypeHandle::builtin(8)),
            6 => method.signature.return_type = TypeSig::I4,
            7 => method.signature.params = vec![TypeSig::I8],
            _ => unreachable!(),
        }
    }

    #[test]
    fn malformed_core_signatures_reject_before_completion_or_payload_mutation() {
        let mut runtime = Runtime::new();
        let ty = runtime.async_named_type(
            "System.Threading.Tasks.Sources.ManualResetValueTaskSourceCore`1",
            &[TypeHandle::builtin(8)],
        );
        let value = runtime.async_struct(ty.clone(), &[]);
        let object = runtime
            .heap
            .allocate(ObjectData::Boxed {
                ty: ty.clone(),
                value,
            })
            .unwrap();
        let _root = runtime.heap.root(object).unwrap();
        let receiver = Value::ByRef(ManagedByRef::Boxed(object));
        let valid = method(ty, "SetResult", vec![TypeSig::Var(0)], TypeSig::Void);
        for mutation in 0..8 {
            let mut forged = valid.clone();
            mutate(&mut forged, mutation);
            assert!(
                matches!(
                    runtime.value_source_core_call(&forged, &[receiver.clone(), Value::I32(99)]),
                    Err(Trap::Error(Error::Unsupported(_)))
                ),
                "mutation {mutation}"
            );
            assert_eq!(runtime.source_core_status(&receiver).unwrap(), 0);
            assert_eq!(runtime.async_get(&receiver, RESULT).unwrap(), Value::Null);
        }
        runtime
            .value_source_core_call(&valid, &[receiver.clone(), Value::I32(23)])
            .unwrap();
        assert_eq!(runtime.source_core_status(&receiver).unwrap(), 1);
        assert_eq!(
            runtime.async_get(&receiver, RESULT).unwrap(),
            Value::I32(23)
        );
    }

    #[test]
    fn source_value_task_and_configured_wrapper_reject_wrong_contracts() {
        let mut runtime = Runtime::new();
        let ty = runtime.async_named_type(
            "System.Threading.Tasks.ValueTask`1",
            &[TypeHandle::builtin(8)],
        );
        let fake = runtime
            .heap
            .allocate(ObjectData::Instance {
                ty: TypeHandle::builtin(28),
                fields: crate::value::FieldMap::new(),
            })
            .unwrap();
        let value = runtime.async_struct(ty.clone(), &[(SOURCE, Value::Object(fake))]);
        let valid = method(ty, "get_IsCompleted", vec![], TypeSig::Bool);
        for mutation in 0..8 {
            let mut forged = valid.clone();
            mutate(&mut forged, mutation);
            assert!(
                matches!(
                    runtime.async_value_task_call(&forged, &[value.clone()]),
                    Err(Trap::Error(Error::Unsupported(_)))
                ),
                "mutation {mutation}"
            );
        }
        let ty = runtime.async_named_type(
            "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1",
            &[TypeHandle::builtin(8)],
        );
        let malformed = method(ty.clone(), "GetAsyncEnumerator", vec![], TypeSig::I4);
        let value = runtime.async_struct(ty, &[]);
        assert!(matches!(
            runtime.async_enumeration_call(
                &malformed,
                &[value],
                "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1"
            ),
            Err(Trap::Error(Error::Unsupported(_)))
        ));
    }

    #[test]
    fn invalid_builder_await_constraints_do_not_allocate_or_publish_work() {
        let mut runtime = Runtime::new();
        let ty = runtime.builtin_type("System.Runtime.CompilerServices.AsyncIteratorMethodBuilder");
        let value = runtime.async_struct(ty.clone(), &[]);
        let mut forged = method(
            ty,
            "AwaitOnCompleted",
            vec![
                TypeSig::ByRef(Box::new(TypeSig::MVar(0))),
                TypeSig::ByRef(Box::new(TypeSig::MVar(1))),
            ],
            TypeSig::Void,
        );
        forged.signature.generic_arity = 2;
        forged.method_args = vec![TypeHandle::builtin(8), TypeHandle::builtin(8)];
        let before = runtime.heap.stats().live_objects;
        assert!(matches!(
            runtime.async_suspend(&forged, &[value, Value::I32(1), Value::I32(2)]),
            Err(Trap::Error(Error::Unsupported(_)))
        ));
        assert_eq!(runtime.heap.stats().live_objects, before);
        assert!(runtime.task_scheduler.ready.is_empty());
    }

    #[test]
    fn malformed_class_and_value_type_polarities_reject_before_core_mutation() {
        let mut runtime = Runtime::new();
        let assembly = runtime
            .load_assembly(include_bytes!(
                "../../../tests/fixtures/AsyncEnumeration.dll"
            ))
            .unwrap();
        let find = |name: &str| {
            let image = runtime.assembly(assembly).unwrap();
            image
                .type_refs
                .iter()
                .find(|row| image.type_name(row.token).unwrap() == name)
                .unwrap()
                .token
        };
        let exception_token = find("System.Exception");
        let core_token = find("System.Threading.Tasks.Sources.ManualResetValueTaskSourceCore`1");
        let ty = runtime.async_named_type(
            "System.Threading.Tasks.Sources.ManualResetValueTaskSourceCore`1",
            &[TypeHandle::builtin(8)],
        );
        let value = runtime.async_struct(ty.clone(), &[]);
        let object = runtime
            .heap
            .allocate(ObjectData::Boxed {
                ty: ty.clone(),
                value,
            })
            .unwrap();
        let _root = runtime.heap.root(object).unwrap();
        let receiver = Value::ByRef(ManagedByRef::Boxed(object));
        let mut forged = method(
            ty.clone(),
            "SetException",
            vec![TypeSig::ValueType(exception_token)],
            TypeSig::Void,
        );
        forged.assembly = assembly;
        assert!(matches!(
            runtime.value_source_core_call(&forged, &[receiver.clone(), Value::Null]),
            Err(Trap::Error(Error::Unsupported(_)))
        ));
        assert_eq!(runtime.source_core_status(&receiver).unwrap(), 0);
        assert_eq!(runtime.async_get(&receiver, ERROR).unwrap(), Value::Null);
        let good = TypeSig::GenericInst {
            is_value_type: true,
            base: core_token,
            args: vec![TypeSig::I4],
        };
        assert!(runtime.async_signature_type_kind(&forged, &good, 0));
        let bad = TypeSig::GenericInst {
            is_value_type: false,
            base: core_token,
            args: vec![TypeSig::I4],
        };
        for invalid_type in [
            TypeSig::Class(core_token),
            bad.clone(),
            TypeSig::SzArray(Box::new(bad.clone())),
            TypeSig::ByRef(Box::new(bad)),
        ] {
            assert!(!runtime.async_signature_type_kind(&forged, &invalid_type, 0));
        }
    }
}
