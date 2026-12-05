//! FromAsync's APM adapter. Promise state is separate from the end-method task:
//! begin/end overloads call End in the callback's context; existing-IAsyncResult
//! overloads run End through a real scheduler task with a captured context.
use super::*;

const TASK_WAIT_HANDLE: u32 = 0xfe0c_0010;
const CALLBACK_TAG: u32 = 0xfe0c_0011;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let parameters = e
        .signature
        .params
        .iter()
        .map(|p| vm.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    if parameters.len() < 2 {
        return Err(unsupported(e));
    }
    let iar_type = vm.builtin_type("System.IAsyncResult");
    let callback_type = vm.builtin_type("System.AsyncCallback");
    let creation_type = vm.builtin_type("System.Threading.Tasks.TaskCreationOptions");
    let scheduler_type = vm.builtin_type("System.Threading.Tasks.TaskScheduler");
    let object_type = TypeHandle::builtin(28);
    let from_result = parameters[0] == iar_type;
    let end_type = &parameters[1];
    let end_name = vm.base_type_name(end_type)?;
    let result = if end_type.is_builtin()
        && end_name == "System.Func`2"
        && end_type.generic_args.len() == 2
        && end_type.generic_args[0] == iar_type
    {
        Some(end_type.generic_args[1].clone())
    } else if end_type.is_builtin()
        && end_name == "System.Action`1"
        && end_type.generic_args == [iar_type.clone()]
        && e.owner.generic_args.is_empty()
    {
        None
    } else {
        return Err(unsupported(e));
    };
    let begin_arguments = if from_result {
        vec![]
    } else {
        let begin_type = &parameters[0];
        let arguments = &begin_type.generic_args;
        if !begin_type.is_builtin()
            || !(3..=6).contains(&arguments.len())
            || vm.base_type_name(begin_type)? != format!("System.Func`{}", arguments.len())
            || arguments[arguments.len() - 3..]
                != [callback_type.clone(), object_type.clone(), iar_type.clone()]
        {
            return Err(unsupported(e));
        }
        arguments[..arguments.len() - 3].to_vec()
    };
    let mut method_arguments = begin_arguments.clone();
    if e.owner.generic_args.is_empty() {
        method_arguments.extend(result.clone());
    } else if result.as_ref() != e.owner.generic_args.first() {
        return Err(unsupported(e));
    }
    if e.method_args != method_arguments {
        return Err(unsupported(e));
    }
    let (options_index, scheduler_index, state_index) = if from_result {
        match &parameters[2..] {
            [] => (None, None, None),
            [a] if *a == creation_type => (Some(3), None, None),
            [a, b] if *a == creation_type && *b == scheduler_type => (Some(3), Some(4), None),
            _ => return Err(unsupported(e)),
        }
    } else {
        let count = begin_arguments.len();
        if parameters.get(2..2 + count) != Some(begin_arguments.as_slice())
            || parameters.get(2 + count) != Some(&object_type)
        {
            return Err(unsupported(e));
        }
        let option = match &parameters[3 + count..] {
            [] => None,
            [a] if *a == creation_type => Some(count + 4),
            _ => return Err(unsupported(e)),
        };
        (option, None, Some(count + 3))
    };
    let public_result = vm.async_task_type(result.clone());
    if !vm.async_signature_shape(
        e,
        args,
        true,
        method_arguments.len(),
        &parameters,
        &public_result,
    ) {
        return Err(unsupported(e));
    }
    let factory = Value::Object(receiver(vm, e, args)?);
    if matches!(args[1], Value::Null) {
        return Err(vm.completion_parameter_error(
            "System.ArgumentNullException",
            if from_result {
                "asyncResult"
            } else {
                "beginMethod"
            },
        ));
    }
    if matches!(args[2], Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "endMethod"));
    }
    let scheduler = if from_result {
        let value = if let Some(index) = scheduler_index {
            args[index].clone()
        } else {
            let value = vm.async_get(&factory, FACTORY_SCHEDULER)?;
            if matches!(value, Value::Null) {
                Value::Object(scheduler::current(vm)?)
            } else {
                value
            }
        };
        Some(scheduler::validate(vm, &value)?)
    } else {
        None
    };
    let options = options_index
        .map(|i| args[i].as_i32())
        .transpose()?
        .unwrap_or(vm.async_i32(&factory, FACTORY_CREATION, 0)?);
    // CheckFromAsyncOptions rejects RCAA; the promise-style Task constructor
    // then narrows the remaining creation bits to AttachedToParent alone.
    if options & !4 != 0 {
        return Err(
            vm.completion_parameter_error("System.ArgumentOutOfRangeException", "creationOptions")
        );
    }
    for index in [1, 2] {
        if index == 1 && from_result {
            if !vm.assignable(&args[index], &iar_type)? {
                return Err(unsupported(e));
            }
        } else if !vm.assignable(&args[index], &parameters[index - 1])?
            || !matches!(
                vm.heap.get(args[index].as_object()?)?,
                ObjectData::Delegate { .. }
            )
        {
            return Err(
                arg_error("FromAsync callback must have the declared delegate type").into(),
            );
        }
    }
    let actual_result =
        result.unwrap_or_else(|| vm.builtin_type("System.Threading.Tasks.VoidTaskResult"));
    let promise = vm.async_new_task(Some(actual_result.clone()))?;
    let _promise = vm.heap.root(promise)?;
    let promise_value = Value::Object(promise);
    vm.async_set(
        &promise_value,
        lifecycle::CREATION_OPTIONS,
        Value::I32(options),
    )?;
    vm.async_set(
        &promise_value,
        OTHER,
        state_index.map(|i| args[i].clone()).unwrap_or(Value::Null),
    )?;
    attachment::attach_current(vm, promise, options)?;
    let outcome = if let Some(scheduler) = scheduler {
        existing_result(vm, promise, args[1].clone(), args[2].clone(), scheduler)
    } else {
        begin_end(
            vm,
            promise,
            args[1].clone(),
            args[2].clone(),
            &args[3..3 + begin_arguments.len()],
            args[state_index.unwrap()].clone(),
            &actual_result,
        )
    };
    if matches!(&outcome, Err(Trap::Error(_))) {
        attachment::disregard_child(vm, promise)?;
    }
    outcome?;
    Ok(Some(promise_value))
}

fn property(
    vm: &mut Runtime,
    receiver: Value,
    name: &str,
    returned: TypeHandle,
) -> VmResult<Value> {
    let owner = vm.builtin_type("System.IAsyncResult");
    vm.async_interface_call(receiver, owner, name, &[], returned, &[])?
        .ok_or_else(|| invalid("IAsyncResult property returned void").into())
}

fn begin_end(
    vm: &mut Runtime,
    promise: ObjectRef,
    begin: Value,
    end: Value,
    arguments: &[Value],
    state: Value,
    result_type: &TypeHandle,
) -> VmResult<()> {
    let work = vm.async_work(APM_END, end, Value::Null, Value::Object(promise))?;
    let _work = vm.heap.root(work)?;
    vm.async_set(&Value::Object(work), CALLBACK_TAG, Value::I32(1))?;
    let ty = vm.builtin_type("System.AsyncCallback");
    let callback = vm.heap.allocate(ObjectData::Delegate {
        ty,
        invocations: vec![DelegateTarget {
            method: MethodHandle::new(usize::MAX, APM_CALLBACK_BRIDGE),
            target: Value::Object(work),
        }],
    })?;
    let _callback = vm.heap.root(callback)?;
    let mut values = arguments.to_vec();
    values.push(Value::Object(callback));
    values.push(state);
    let outcome = (|| -> VmResult<()> {
        let iar = vm
            .async_invoke_delegate(begin, values)?
            .ok_or_else(|| invalid("APM begin method returned void"))?;
        let _iar = if let Value::Object(object) = iar {
            Some(vm.heap.root(object)?)
        } else {
            None
        };
        if property(
            vm,
            iar.clone(),
            "get_CompletedSynchronously",
            TypeHandle::builtin(2),
        )?
        .as_i32()?
            != 0
        {
            let end = vm.async_get(&Value::Object(work), PAYLOAD)?;
            end_core(vm, promise, end, iar)?;
        }
        Ok(())
    })();
    if outcome.is_err() {
        // A Begin exception is rethrown to its caller, but the hidden attached
        // promise is completed first so that its parent is never left waiting.
        let result = vm.default_value(result_type)?;
        vm.async_complete(promise, SUCCEEDED, result, Value::Null)?;
    }
    outcome
}

fn end_core(vm: &mut Runtime, promise: ObjectRef, end: Value, iar: Value) -> VmResult<()> {
    let _promise = vm.heap.root(promise)?;
    let outcome = vm.with_exception_boundary(|vm| vm.async_invoke_delegate(end, vec![iar]));
    match outcome.map_err(|error| vm.normalize_trap(error)) {
        Ok(value) => {
            let result = if let Some(value) = value {
                value
            } else {
                let ty = vm.value_type(&Value::Object(promise))?.generic_args[0].clone();
                vm.default_value(&ty)?
            };
            vm.async_complete(promise, SUCCEEDED, result, Value::Null)?;
        }
        Err(Trap::Exception(error)) => {
            let _error = vm.heap.root(error)?;
            let actual = vm.value_type(&Value::Object(error))?;
            let oce = vm.builtin_type("System.OperationCanceledException");
            let canceled = vm.type_assignable(&actual, &oce)?;
            if canceled && vm.async_status(promise)? < SUCCEEDED {
                let token = vm.async_exception_token(error)?;
                vm.async_set(&Value::Object(promise), CANCELLATION_TOKEN, token)?;
            }
            vm.async_complete(
                promise,
                if canceled { CANCELLED } else { FAULTED },
                Value::Null,
                Value::Object(error),
            )?;
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

pub(super) fn execute_end_work(vm: &mut Runtime, work: ObjectRef) -> VmResult<()> {
    let value = Value::Object(work);
    let promise = vm.async_get(&value, TASK)?.as_object()?;
    let end = vm.async_get(&value, PAYLOAD)?;
    let iar = vm.async_get(&value, OTHER)?;
    end_core(vm, promise, end, iar)
}

fn schedule_end(
    vm: &mut Runtime,
    helper: ObjectRef,
    scheduler: ObjectRef,
    promise: ObjectRef,
) -> VmResult<()> {
    match scheduler::start(vm, helper, scheduler, true, true) {
        Ok(()) => Ok(()),
        Err(Trap::Exception(error)) => {
            vm.async_complete(promise, FAULTED, Value::Null, Value::Object(error))?;
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn existing_result(
    vm: &mut Runtime,
    promise: ObjectRef,
    iar: Value,
    end: Value,
    scheduler: ObjectRef,
) -> VmResult<()> {
    let task_type = vm.async_task_type(None);
    let helper = vm.new_object(&task_type)?;
    let _helper = vm.heap.root(helper)?;
    let token = vm.async_token_value(&Value::Null)?;
    vm.lifecycle_initialize(helper, Value::Null, None, token, 0, false)?;
    vm.async_set(&Value::Object(helper), STATUS, Value::I32(WAITING))?;
    let work = vm.async_work(APM_END, end, iar.clone(), Value::Object(promise))?;
    let _work = vm.heap.root(work)?;
    vm.async_set(
        &Value::Object(helper),
        scheduler::EXECUTION_WORK,
        Value::Object(work),
    )?;
    let outcome = (|| -> VmResult<()> {
        let completed =
            property(vm, iar.clone(), "get_IsCompleted", TypeHandle::builtin(2))?.as_i32()? != 0;
        if completed {
            return schedule_end(vm, helper, scheduler, promise);
        }
        let handle_type = vm.builtin_type("System.Threading.WaitHandle");
        let handle = property(vm, iar, "get_AsyncWaitHandle", handle_type)?;
        if matches!(handle, Value::Null) {
            return Err(vm.completion_parameter_error("System.ArgumentNullException", "waitObject"));
        }
        let object = handle.as_object()?;
        let _handle = vm.heap.root(object)?;
        let context = vm.capture_execution_context()?;
        let registration = vm.apm_wait_prepare(object)?;
        let roots = [
            Value::Object(helper),
            Value::Object(promise),
            handle,
            context.clone(),
        ];
        // A pending registration must not consume a ThreadPool callback slot:
        // a one-worker pool may itself contain the producer that sets the event.
        // The portable runtime-worker backend waits independently, then queues
        // the actual callback with its captured execution context.
        let queued = vm.check_pool_work_admission().and_then(|()| {
            vm.spawn_background_runtime_worker("unity-clr-apm-wait", &roots, move |runtime| {
                let ready = runtime.apm_wait_finish(registration);
                runtime.apm_wait_cancel(registration);
                ready.map_err(|error| runtime.public_error(error))?;
                let roots = [
                    Value::Object(helper),
                    Value::Object(promise),
                    context.clone(),
                ];
                runtime.queue_thread_pool(&roots, move |runtime| {
                    let result = runtime.with_execution_context(context, |runtime| {
                        schedule_end(runtime, helper, scheduler, promise)?;
                        Ok(None)
                    });
                    result
                        .map(|_| ())
                        .map_err(|error| runtime.public_error(error))
                })
            })
        });
        if let Err(error) = queued {
            vm.apm_wait_cancel(registration);
            return Err(error.into());
        }
        vm.apm_wait_commit(registration);
        Ok(())
    })();
    if outcome.is_err() {
        vm.lifecycle_release_capture(helper)?;
    }
    outcome
}

fn event_call(
    vm: &mut Runtime,
    object: ObjectRef,
    name: &str,
    state: Option<bool>,
) -> VmResult<()> {
    let owner = vm.builtin_type("System.Threading.ManualResetEvent");
    let method = ExternalMethod {
        owner,
        name: name.into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            return_type: if name == "Set" {
                TypeSig::Bool
            } else {
                TypeSig::Void
            },
            params: if state.is_some() {
                vec![TypeSig::Bool]
            } else {
                vec![]
            },
            calling_convention: 0,
            sentinel: None,
        },
    };
    let mut args = vec![Value::Object(object)];
    if let Some(value) = state {
        args.push(Value::I32(i32::from(value)));
    }
    vm.wait_handle_call(&method, &args)
        .ok_or_else(|| invalid("Task IAsyncResult event routing"))??;
    Ok(())
}

pub(super) fn task_interface(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let returned = match e.name.as_str() {
        "get_IsCompleted" | "get_CompletedSynchronously" => TypeHandle::builtin(2),
        "get_AsyncState" => TypeHandle::builtin(28),
        "get_AsyncWaitHandle" => vm.builtin_type("System.Threading.WaitHandle"),
        _ => return Err(unsupported(e)),
    };
    if !e.owner.is_builtin()
        || !e.owner.generic_args.is_empty()
        || !e.signature.has_this
        || !vm.completion_contract(e, args, &[], &returned)
    {
        return Err(unsupported(e));
    }
    let task = vm.async_task_object(&args[0])?;
    match e.name.as_str() {
        "get_IsCompleted" => Ok(Some(Value::I32(i32::from(
            vm.async_status(task)? >= SUCCEEDED,
        )))),
        "get_CompletedSynchronously" => Ok(Some(Value::I32(0))),
        "get_AsyncState" => Ok(Some(vm.async_get(&args[0], OTHER)?)),
        _ => {
            if vm.async_i32(&args[0], DISPOSED, 0)? != 0 {
                return Err(managed("System.ObjectDisposedException", "Task is disposed").into());
            }
            let current = vm.async_get(&args[0], TASK_WAIT_HANDLE)?;
            if !matches!(current, Value::Null) {
                return Ok(Some(current));
            }
            let ty = vm.builtin_type("System.Threading.ManualResetEvent");
            let handle = vm.new_object(&ty)?;
            let _handle = vm.heap.root(handle)?;
            let completed = vm.async_status(task)? >= SUCCEEDED;
            event_call(vm, handle, ".ctor", Some(completed))?;
            vm.async_set(&args[0], TASK_WAIT_HANDLE, Value::Object(handle))?;
            Ok(Some(Value::Object(handle)))
        }
    }
}

pub(super) fn signal_task_wait_handle(vm: &mut Runtime, task: ObjectRef) -> VmResult<()> {
    if let Value::Object(handle) = vm.async_get(&Value::Object(task), TASK_WAIT_HANDLE)? {
        if let Err(error) = event_call(vm, handle, "Set", None) {
            match error {
                Trap::Error(Error::Managed { type_name, .. })
                    if type_name == "System.ObjectDisposedException" => {}
                Trap::Exception(exception)
                    if vm.type_name(&vm.exception_details(exception)?.0)?
                        == "System.ObjectDisposedException" => {}
                other => return Err(other),
            }
        }
    }
    Ok(())
}

pub(super) fn dispose_task_wait_handle(vm: &mut Runtime, task: ObjectRef) -> VmResult<()> {
    signal_task_wait_handle(vm, task)?;
    if let Value::Object(handle) = vm.async_get(&Value::Object(task), TASK_WAIT_HANDLE)? {
        event_call(vm, handle, "Dispose", None)?;
        vm.async_set(&Value::Object(task), TASK_WAIT_HANDLE, Value::Null)?;
    }
    Ok(())
}

pub(super) fn callback_target(vm: &mut Runtime, assembly: usize, token: u32) -> Option<CallTarget> {
    if assembly != usize::MAX || token != APM_CALLBACK_BRIDGE {
        return None;
    }
    let owner = vm.builtin_type("UnityClr.ApmCallback");
    let iar = vm.builtin_type("System.IAsyncResult");
    Some(CallTarget::External(std::sync::Arc::new(ExternalMethod {
        owner,
        name: "Invoke".into(),
        assembly: usize::MAX,
        method_args: vec![iar],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            return_type: TypeSig::Void,
            params: vec![TypeSig::MVar(0)],
            calling_convention: 0,
            sentinel: None,
        },
    })))
}

pub(super) fn callback(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let iar = vm.builtin_type("System.IAsyncResult");
    if e.name != "Invoke"
        || e.assembly != usize::MAX
        || e.method_args != [iar]
        || !e.signature.has_this
        || e.signature.explicit_this
        || e.signature.generic_arity != 0
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.params != [TypeSig::MVar(0)]
        || e.signature.return_type != TypeSig::Void
        || args.len() != 2
    {
        return Err(unsupported(e));
    }
    if vm.async_i32(&args[0], CALLBACK_TAG, 0)? != 1 {
        return Err(unsupported(e));
    }
    if property(
        vm,
        args[1].clone(),
        "get_CompletedSynchronously",
        TypeHandle::builtin(2),
    )?
    .as_i32()?
        == 0
    {
        let promise = vm.async_get(&args[0], TASK)?.as_object()?;
        let end = vm.async_get(&args[0], PAYLOAD)?;
        end_core(vm, promise, end, args[1].clone())?;
    }
    Ok(None)
}
