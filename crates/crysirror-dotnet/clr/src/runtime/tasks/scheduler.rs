//! Managed TaskScheduler dispatch. Scheduler identity belongs to the task,
//! while custom queues remain ordinary managed state owned by user code.
use super::*;

pub(super) const TASK_SCHEDULER: u32 = 0xfe0b_0001;
const SCHEDULER_ID: u32 = 0xfe0b_0002;
const SCHEDULER_CONTEXT: u32 = 0xfe0b_0003;
pub(super) const CONTINUATION_ANTECEDENT: u32 = 0xfe0b_0004;
pub(super) const CONTINUATION_OPTIONS: u32 = 0xfe0b_0005;
pub(super) const EXECUTION_WORK: u32 = 0xfe0b_0006;
const CAPTURED_SCHEDULER: u32 = 0xfe0b_0007;
const YIELD_CONTINUATION: u32 = 0xfe0b_0008;
pub(super) const ACTIVATE_CONTINUATION: i32 = 23;

pub(super) fn current(vm: &mut Runtime) -> Result<ObjectRef> {
    let active = vm
        .task_scheduler
        .active_tasks
        .get(&vm.thread_id)
        .and_then(|stack| stack.last())
        .map(|entry| (entry.root.object(), entry.proxy_id));
    if let Some((task, None)) = active {
        let task = Value::Object(task);
        if vm.async_i32(&task, lifecycle::CREATION_OPTIONS, 0)? & 16 == 0 {
            if let Value::Object(scheduler) = vm.async_get(&task, TASK_SCHEDULER)? {
                return Ok(scheduler);
            }
        }
    }
    vm.lifecycle_default_scheduler()
}

pub(super) fn validate(vm: &mut Runtime, value: &Value) -> VmResult<ObjectRef> {
    if matches!(value, Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "scheduler"));
    }
    let definition = vm.builtin_type("System.Threading.Tasks.TaskScheduler");
    let actual = vm.value_type(value)?;
    if !vm.type_assignable(&actual, &definition)? {
        return Err(arg_error("scheduler must derive from TaskScheduler").into());
    }
    Ok(value.as_object()?)
}

fn receiver(vm: &mut Runtime, value: &Value) -> VmResult<ObjectRef> {
    if matches!(value, Value::Null) {
        return Err(managed("System.NullReferenceException", "null TaskScheduler").into());
    }
    validate(vm, value)
}

fn scheduler_id(vm: &mut Runtime, object: ObjectRef) -> Result<i32> {
    // CoreCLR constructs the default scheduler first and eagerly gives it an ID.
    let default = vm.lifecycle_default_scheduler()?;
    for scheduler in [default, object] {
        let value = Value::Object(scheduler);
        if vm.async_i32(&value, SCHEDULER_ID, 0)? == 0 {
            let id = vm
                .task_scheduler
                .next_scheduler_id
                .checked_add(1)
                .ok_or_else(|| Error::ResourceLimit("TaskScheduler ID space exhausted".into()))?;
            vm.async_set(&value, SCHEDULER_ID, Value::I32(id))?;
            vm.task_scheduler.next_scheduler_id = id;
        }
    }
    vm.async_i32(&Value::Object(object), SCHEDULER_ID, 0)
}

fn virtual_call(
    vm: &mut Runtime,
    scheduler: ObjectRef,
    name: &str,
    task: ObjectRef,
    previous: Option<bool>,
    returns_bool: bool,
) -> VmResult<Option<Value>> {
    let task_type = vm.builtin_type("System.Threading.Tasks.Task");
    let method = ExternalMethod {
        owner: vm.builtin_type("System.Threading.Tasks.TaskScheduler"),
        name: name.into(),
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            return_type: if returns_bool {
                TypeSig::Bool
            } else {
                TypeSig::Void
            },
            params: if previous.is_some() {
                vec![TypeSig::MVar(0), TypeSig::Bool]
            } else {
                vec![TypeSig::MVar(0)]
            },
            calling_convention: 0,
            sentinel: None,
        },
        assembly: usize::MAX,
        method_args: vec![task_type],
        method_token: None,
    };
    let target = vm.async_bridge_target(method, &Value::Object(scheduler))?;
    if matches!(&target, CallTarget::External(method)
        if method.owner.is_builtin() && method.name == "TryDequeue")
    {
        return Ok(Some(Value::I32(0)));
    }
    let mut args = vec![Value::Object(scheduler), Value::Object(task)];
    if let Some(previous) = previous {
        args.push(Value::I32(i32::from(previous)));
    }
    vm.with_exception_boundary(|vm| vm.invoke_target(target, args))
}

fn bool_result(value: Option<Value>, method: &str) -> Result<bool> {
    value
        .ok_or_else(|| invalid(&format!("TaskScheduler.{method} returned void")))?
        .as_i32()
        .map(|value| value != 0)
}

pub(super) fn execute(vm: &mut Runtime, task: ObjectRef, scheduler: ObjectRef) -> VmResult<bool> {
    let value = Value::Object(task);
    if vm.async_get(&value, TASK_SCHEDULER)? != Value::Object(scheduler) {
        return Err(state_error("Task is not associated with this TaskScheduler").into());
    }
    let status = vm.async_status(task)?;
    // ExecuteEntry returns true for an already-canceled task, including repeat
    // dequeues. An invoked/running/faulted/successful task is never run twice.
    if status == CANCELLED {
        return Ok(true);
    }
    if status >= 3 {
        return Ok(false);
    }
    let _root = vm.heap.root(task)?;
    vm.lifecycle_execute(task)?;
    Ok(true)
}

fn queue(vm: &mut Runtime, task: ObjectRef, scheduler: ObjectRef) -> VmResult<()> {
    let value = Value::Object(task);
    if scheduler == vm.lifecycle_default_scheduler()? {
        let options = vm.async_i32(&value, lifecycle::CREATION_OPTIONS, 0)?;
        if options & 2 != 0 {
            vm.spawn_task_worker(&[value], move |runtime| {
                execute(runtime, task, scheduler)
                    .map(|_| ())
                    .map_err(|trap| runtime.public_error(trap))
            })?;
        } else {
            vm.queue_thread_pool(&[value], move |runtime| {
                execute(runtime, task, scheduler)
                    .map(|_| ())
                    .map_err(|trap| runtime.public_error(trap))
            })?;
        }
    } else {
        let context = vm.async_get(&Value::Object(scheduler), SCHEDULER_CONTEXT)?;
        if !matches!(context, Value::Null) {
            let ty = vm.builtin_type("System.Threading.SendOrPostCallback");
            let callback = vm.heap.allocate(ObjectData::Delegate {
                ty,
                invocations: vec![DelegateTarget {
                    method: MethodHandle::new(usize::MAX, TASK_SCHEDULER_BRIDGE),
                    target: Value::Null,
                }],
            })?;
            let _callback = vm.heap.root(callback)?;
            vm.async_context_method(context, "Post", vec![Value::Object(callback), value])?;
        } else {
            let returned = virtual_call(vm, scheduler, "QueueTask", task, None, false)?;
            if returned.is_some() {
                return Err(invalid("TaskScheduler.QueueTask returned a value").into());
            }
        }
    }
    Ok(())
}

fn try_inline(vm: &mut Runtime, task: ObjectRef, previously_queued: bool) -> VmResult<bool> {
    let value = Value::Object(task);
    let Value::Object(scheduler) = vm.async_get(&value, TASK_SCHEDULER)? else {
        return Ok(false);
    };
    if vm.async_status(task)? >= 3
        || vm.async_i32(&value, lifecycle::CONSTRUCTED, 0)? == 0
        || vm.task_inline_depth >= 32
    {
        return Ok(false);
    }
    if scheduler == vm.lifecycle_default_scheduler()? {
        // The existing pool has a shared queue, not an owned local work deque.
        // Already-queued work remains owned by its worker; unqueued work can run
        // inline without creating a native thread, even on restricted hosts.
        return if previously_queued {
            Ok(false)
        } else {
            execute(vm, task, scheduler)
        };
    }
    let context = vm.async_get(&Value::Object(scheduler), SCHEDULER_CONTEXT)?;
    if !matches!(context, Value::Null) {
        return if context == vm.synchronization_context {
            execute(vm, task, scheduler)
        } else {
            Ok(false)
        };
    }
    vm.task_inline_depth += 1;
    let outcome = virtual_call(
        vm,
        scheduler,
        "TryExecuteTaskInline",
        task,
        Some(previously_queued),
        true,
    );
    vm.task_inline_depth -= 1;
    let inlined = bool_result(outcome?, "TryExecuteTaskInline")?;
    if inlined && vm.async_status(task)? < 3 {
        return Err(state_error(
            "TaskScheduler reported inline execution without executing the task",
        )
        .into());
    }
    Ok(inlined)
}

fn scheduler_exception(vm: &mut Runtime, trap: Trap) -> Trap {
    match vm.normalize_trap(trap) {
        Trap::Exception(inner) => {
            let _inner = match vm.heap.root(inner) {
                Ok(root) => root,
                Err(error) => return Trap::Error(error),
            };
            let ty = vm.builtin_type("System.Threading.Tasks.TaskSchedulerException");
            match vm.heap.allocate(ObjectData::Exception {
                ty,
                message: "An exception was thrown by a TaskScheduler.".into(),
                inner: Some(inner),
                stack_trace: vec![],
            }) {
                Ok(exception) => Trap::Exception(exception),
                Err(error) => Trap::Error(error),
            }
        }
        error => error,
    }
}

pub(super) fn start(
    vm: &mut Runtime,
    task: ObjectRef,
    scheduler: ObjectRef,
    synchronously: bool,
    continuation: bool,
) -> VmResult<()> {
    let value = Value::Object(task);
    let required = if continuation { WAITING } else { 0 };
    if vm.async_i32(&value, lifecycle::CONSTRUCTED, 0)? == 0
        || vm.async_status(task)? != required
        || (!continuation && !matches!(vm.async_get(&value, CONTINUATION_ANTECEDENT)?, Value::Null))
    {
        return Err(state_error("Task must be a newly constructed, unstarted task").into());
    }
    let _root = vm.heap.root(task)?;
    vm.async_set(&value, TASK_SCHEDULER, Value::Object(scheduler))?;
    vm.async_set(&value, STATUS, Value::I32(2))?;
    let scheduled = (|| {
        if !synchronously || !try_inline(vm, task, false)? {
            queue(vm, task, scheduler)?;
        }
        Ok(())
    })();
    if let Err(error) = scheduled {
        let error = scheduler_exception(vm, error);
        if let Trap::Exception(exception) = error {
            let _exception = vm.heap.root(exception)?;
            vm.async_complete(task, FAULTED, Value::Null, Value::Object(exception))?;
            return Err(Trap::Exception(exception));
        }
        // Host admission errors are interpreter capabilities/policies, not
        // managed scheduler exceptions. Preserve the existing retry contract.
        vm.async_set(&value, STATUS, Value::I32(required))?;
        vm.async_set(&value, TASK_SCHEDULER, Value::Null)?;
        return Err(error);
    }
    if synchronously && !continuation {
        // CoreCLR does not issue a second inline attempt after QueueTask here.
        while vm.async_status(task)? < SUCCEEDED {
            vm.async_progress_wait(None)?;
        }
    }
    Ok(())
}

pub(super) fn inline_for_wait(vm: &mut Runtime, task: ObjectRef) -> VmResult<bool> {
    try_inline(vm, task, true).map_err(|error| scheduler_exception(vm, error))
}

pub(super) fn context_callback(vm: &mut Runtime, value: &Value) -> VmResult<Option<Value>> {
    let task = vm.async_task_object(value)?;
    let scheduler = vm.async_get(value, TASK_SCHEDULER)?.as_object()?;
    execute(vm, task, scheduler)?;
    Ok(None)
}

pub(super) fn can_cancel(vm: &Runtime, token: Option<&Value>) -> Result<bool> {
    match token {
        Some(token) => Ok(!matches!(vm.async_get(token, SOURCE)?, Value::Null)
            || vm.async_i32(token, CANCELED, 0)? != 0),
        None => Ok(false),
    }
}

pub(super) fn capture_await(vm: &mut Runtime, work: ObjectRef) -> Result<()> {
    let scheduler = current(vm)?;
    if scheduler != vm.lifecycle_default_scheduler()? {
        vm.async_set(
            &Value::Object(work),
            CAPTURED_SCHEDULER,
            Value::Object(scheduler),
        )?;
    }
    Ok(())
}

pub(super) fn mark_yield(vm: &mut Runtime, work: ObjectRef) -> Result<()> {
    vm.async_set(&Value::Object(work), YIELD_CONTINUATION, Value::I32(1))
}

pub(super) fn default_await_inline_location(vm: &mut Runtime) -> Result<bool> {
    let sync = vm.synchronization_context.clone();
    if !matches!(sync, Value::Null) {
        let ty = vm.value_type(&sync)?;
        if !ty.is_builtin() || vm.base_type_name(&ty)? != "System.Threading.SynchronizationContext"
        {
            return Ok(false);
        }
    }
    Ok(current(vm)? == vm.lifecycle_default_scheduler()?)
}

pub(super) fn dispatch_await(
    vm: &mut Runtime,
    work: ObjectRef,
    can_inline: bool,
) -> VmResult<bool> {
    let value = Value::Object(work);
    let Value::Object(scheduler) = vm.async_get(&value, CAPTURED_SCHEDULER)? else {
        return Ok(false);
    };
    let _work = vm.heap.root(work)?;
    let yield_continuation = vm.async_i32(&value, YIELD_CONTINUATION, 0)? != 0;
    let inline = !yield_continuation
        && can_inline
        && (current(vm)? == scheduler || vm.is_thread_pool_thread());
    let task = vm.async_new_task(None)?;
    let _task = vm.heap.root(task)?;
    let callback = vm.async_work_delegate(work, false)?;
    let cancellation = vm.async_token_value(&Value::Null)?;
    vm.lifecycle_initialize(
        task,
        callback,
        None,
        cancellation,
        i32::from(yield_continuation),
        false,
    )?;
    let task_value = Value::Object(task);
    vm.async_set(&task_value, EXECUTION_WORK, value.clone())?;
    if !yield_continuation {
        // Task-scheduler await continuations use a wrapper task. The manual safe
        // awaiter flows its captured context in that task; compiler state-machine
        // boxes restore their own context while retaining the wrapper CurrentId.
        let context = if vm.async_i32(&value, KIND, -1)? == AWAIT_ACTION {
            vm.async_get(&value, EXECUTION_CONTEXT)?
        } else {
            Value::Null
        };
        vm.async_set(&task_value, EXECUTION_CONTEXT, context)?;
    }
    vm.async_set(&task_value, STATUS, Value::I32(WAITING))?;
    match start(vm, task, scheduler, inline, true) {
        Ok(()) | Err(Trap::Exception(_)) => Ok(true),
        Err(error) => Err(error),
    }
}

pub(super) fn dispatch_value_source(
    vm: &mut Runtime,
    continuation: Value,
    state: Value,
    scheduler: ObjectRef,
) -> VmResult<()> {
    let _callback = vm.heap.root(continuation.as_object()?)?;
    let task = vm.async_new_task(None)?;
    let _task = vm.heap.root(task)?;
    let cancellation = vm.async_token_value(&Value::Null)?;
    vm.lifecycle_initialize(task, continuation, Some(state), cancellation, 8, false)?;
    start(vm, task, scheduler, false, false)
}

pub(super) fn execute_work_body(vm: &mut Runtime, work: ObjectRef) -> VmResult<Option<Value>> {
    let _work = vm.heap.root(work)?;
    let value = Value::Object(work);
    let kind = vm.async_i32(&value, KIND, -1)?;
    let outcome = if kind == MOVE_NEXT {
        let context = vm.async_get(&value, EXECUTION_CONTEXT)?;
        vm.with_execution_context(context, |vm| {
            vm.async_execute_work_inner(work).map(|_| None)
        })
        .map(|_| ())
    } else {
        vm.async_execute_work_inner(work)
    };
    attachment::await_outcome(vm, outcome).map(|_| None)
}

fn continuation_options(vm: &mut Runtime, options: i32) -> VmResult<()> {
    if options & !0xf007f != 0 || options & 0x80002 == 0x80002 || options & 0x70000 == 0x70000 {
        return Err(vm.completion_parameter_error(
            "System.ArgumentOutOfRangeException",
            "continuationOptions",
        ));
    }
    Ok(())
}

pub(super) fn continue_with(
    vm: &mut Runtime,
    method: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    if !method.owner.is_builtin() || method.method_args.len() > 1 {
        return Err(unsupported(method));
    }
    let owner = vm.base_type_name(&method.owner)?;
    if !matches!(
        owner.as_str(),
        "System.Threading.Tasks.Task" | "System.Threading.Tasks.Task`1"
    ) || method.owner.generic_args.len() != usize::from(owner.ends_with("`1"))
    {
        return Err(unsupported(method));
    }
    let result_type = method.method_args.first().cloned();
    let callback_type = vm.resolve_sig(
        method.assembly,
        method
            .signature
            .params
            .first()
            .ok_or_else(|| unsupported(method))?,
        &method.owner.generic_args,
        &method.method_args,
    )?;
    let mut plain = vm.builtin_type(if result_type.is_some() {
        "System.Func`2"
    } else {
        "System.Action`1"
    });
    plain.generic_args = (vec![method.owner.clone()]).into();
    plain.generic_args.extend(result_type.clone());
    let mut stateful = vm.builtin_type(if result_type.is_some() {
        "System.Func`3"
    } else {
        "System.Action`2"
    });
    stateful.generic_args = (vec![method.owner.clone(), TypeHandle::builtin(28)]).into();
    stateful.generic_args.extend(result_type.clone());
    let has_state = callback_type == stateful;
    if callback_type != plain && !has_state {
        return Err(unsupported(method));
    }
    let mut parameters = vec![callback_type.clone()];
    if has_state {
        parameters.push(TypeHandle::builtin(28));
    }
    let offset = parameters.len();
    if !matches!(
        method.signature.params.len().checked_sub(offset),
        Some(0 | 1 | 3)
    ) {
        return Err(unsupported(method));
    }
    let tail = method
        .signature
        .params
        .iter()
        .skip(offset)
        .map(|sig| {
            vm.resolve_sig(
                method.assembly,
                sig,
                &method.owner.generic_args,
                &method.method_args,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let token_type = vm.builtin_type("System.Threading.CancellationToken");
    let option_type = vm.builtin_type("System.Threading.Tasks.TaskContinuationOptions");
    let scheduler_type = vm.builtin_type("System.Threading.Tasks.TaskScheduler");
    let (token_index, options_index, scheduler_index) = match tail.as_slice() {
        [] => (None, None, None),
        [a] if *a == token_type => (Some(offset + 1), None, None),
        [a] if *a == option_type => (None, Some(offset + 1), None),
        [a] if *a == scheduler_type => (None, None, Some(offset + 1)),
        [a, b, c] if *a == token_type && *b == option_type && *c == scheduler_type => {
            (Some(offset + 1), Some(offset + 2), Some(offset + 3))
        }
        _ => return Err(unsupported(method)),
    };
    parameters.extend(tail);
    let output_type = vm.async_task_type(result_type);
    if !vm.async_signature_shape(
        method,
        args,
        true,
        usize::from(!method.method_args.is_empty()),
        &parameters,
        &output_type,
    ) {
        return Err(unsupported(method));
    }
    if matches!(args[1], Value::Null) {
        return Err(vm.completion_parameter_error(
            "System.ArgumentNullException",
            if method.method_args.is_empty() {
                "continuationAction"
            } else {
                "continuationFunction"
            },
        ));
    }
    let scheduler = if let Some(index) = scheduler_index {
        validate(vm, &args[index])?
    } else {
        current(vm)?
    };
    let options = options_index
        .map(|index| args[index].as_i32())
        .transpose()?
        .unwrap_or(0);
    continuation_options(vm, options)?;
    if !vm.assignable(&args[1], &callback_type)?
        || !matches!(
            vm.heap.get(args[1].as_object()?)?,
            ObjectData::Delegate { .. }
        )
    {
        return Err(arg_error("continuation must have its declared delegate type").into());
    }
    let antecedent = vm.async_task_object(&args[0])?;
    let cancellation = vm.async_token_value(
        token_index
            .map(|index| &args[index])
            .unwrap_or(&Value::Null),
    )?;
    let lazy = options & 32 != 0;
    let initialization_token = if lazy {
        vm.async_token_value(&Value::Null)?
    } else {
        cancellation.clone()
    };
    let task = vm.new_object(&output_type)?;
    let _task = vm.heap.root(task)?;
    vm.lifecycle_initialize(
        task,
        args[1].clone(),
        has_state.then(|| args[2].clone()),
        initialization_token,
        options & 0x5f,
        false,
    )?;
    let task_value = Value::Object(task);
    let mut activation = None;
    let admission = (|| {
        vm.async_set(&task_value, CONTINUATION_ANTECEDENT, args[0].clone())?;
        vm.async_set(&task_value, CONTINUATION_OPTIONS, Value::I32(options))?;
        vm.async_set(&task_value, CANCELLATION_TOKEN, cancellation.clone())?;
        if vm.async_status(task)? >= SUCCEEDED {
            return Ok(Some(task_value.clone()));
        }
        vm.async_set(&task_value, STATUS, Value::I32(WAITING))?;
        let work = vm.async_work(
            ACTIVATE_CONTINUATION,
            args[0].clone(),
            Value::Object(scheduler),
            task_value.clone(),
        )?;
        activation = Some(vm.heap.root(work)?);
        vm.async_set_list(&task_value, SOURCES, vec![args[0].clone()])?;
        if !lazy && can_cancel(vm, Some(&cancellation))? {
            let source = vm.async_get(&cancellation, SOURCE)?;
            let cancel_work = vm.async_work(
                lifecycle::CANCEL_CREATED_TASK,
                task_value.clone(),
                Value::Null,
                Value::Null,
            )?;
            let _cancel_work = vm.heap.root(cancel_work)?;
            vm.async_set(&task_value, SOURCE, source.clone())?;
            vm.async_set(&task_value, CANCELLATION_WORK, Value::Object(cancel_work))?;
            vm.async_register_work(&cancellation, cancel_work)?;
            vm.semaphore_promote_cancellation(&source)?;
        }
        if vm.async_status(antecedent)? >= SUCCEEDED {
            activate_continuation(vm, work, true)?;
        } else {
            vm.async_add_waiter(antecedent, work)?;
        }
        Ok(Some(task_value.clone()))
    })();
    if admission.is_err() {
        // An unpublished continuation must not retain an attached parent, an
        // antecedent waiter, or a cancellation callback after heap/queue refusal.
        // Removing list elements in place cannot require another heap admission.
        if let Some(work) = activation {
            remove_registered_work(vm, &args[0], WAITERS, work.object())?;
        }
        let source = vm.async_get(&task_value, SOURCE)?;
        if let Value::Object(work) = vm.async_get(&task_value, CANCELLATION_WORK)? {
            remove_registered_work(vm, &source, CALLBACKS, work)?;
        }
        attachment::disregard_child(vm, task)?;
        vm.lifecycle_release_capture(task)?;
        for token in [SOURCE, CANCELLATION_WORK, SOURCES, CONTINUATION_ANTECEDENT] {
            if !matches!(vm.async_get(&task_value, token)?, Value::Null) {
                vm.async_set(&task_value, token, Value::Null)?;
            }
        }
    }
    admission
}

pub(super) fn remove_registered_work(
    vm: &mut Runtime,
    owner: &Value,
    token: u32,
    work: ObjectRef,
) -> Result<()> {
    if matches!(owner, Value::Null) {
        return Ok(());
    }
    if let Value::Object(array) = vm.async_get(owner, token)? {
        let empty = vm.heap.mutate_data(array, |data| {
            let ObjectData::Array {
                elements, lengths, ..
            } = data
            else {
                return Err(invalid("Task registration list is not an array"));
            };
            if lengths.len() != 1 {
                return Err(invalid("Task registration list is not one-dimensional"));
            }
            elements.retain(|entry| *entry != Value::Object(work))?;
            lengths[0] = elements.len();
            Ok(elements.is_empty())
        })?;
        if empty {
            vm.async_set(owner, token, Value::Null)?;
        }
    }
    Ok(())
}

pub(super) fn activate_continuation(
    vm: &mut Runtime,
    work: ObjectRef,
    can_inline: bool,
) -> VmResult<()> {
    let value = Value::Object(work);
    let task = vm.async_get(&value, TASK)?.as_object()?;
    if vm.async_status(task)? >= SUCCEEDED {
        return Ok(());
    }
    let _task = vm.heap.root(task)?;
    let antecedent = vm.async_get(&value, PAYLOAD)?.as_object()?;
    let scheduler = vm.async_get(&value, OTHER)?.as_object()?;
    let options = vm.async_i32(&Value::Object(task), CONTINUATION_OPTIONS, 0)?;
    let status_filter = match vm.async_status(antecedent)? {
        SUCCEEDED => 0x10000,
        FAULTED => 0x20000,
        CANCELLED => 0x40000,
        _ => return Err(invalid("continuation antecedent has not completed").into()),
    };
    if options & status_filter != 0 {
        vm.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
        return Ok(());
    }
    let inline = can_inline && options & 0x80000 != 0;
    factory::prepare_continuation(vm, task, antecedent)?;
    match start(vm, task, scheduler, inline, true) {
        Ok(()) | Err(Trap::Exception(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) fn continuation_requests_inline(vm: &Runtime, work: ObjectRef) -> Result<bool> {
    let task = vm.async_get(&Value::Object(work), TASK)?;
    Ok(vm.async_i32(&task, CONTINUATION_OPTIONS, 0)? & 0x80000 != 0)
}

pub(super) fn cancel(vm: &mut Runtime, task: ObjectRef) -> VmResult<()> {
    let status = vm.async_status(task)?;
    if status >= 3 {
        return Ok(());
    }
    let value = Value::Object(task);
    if status <= WAITING {
        vm.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
    } else if let Value::Object(scheduler) = vm.async_get(&value, TASK_SCHEDULER)? {
        if scheduler != vm.lifecycle_default_scheduler()? {
            let result = virtual_call(vm, scheduler, "TryDequeue", task, None, true)
                .map_err(|error| scheduler_exception(vm, error))?;
            if bool_result(result, "TryDequeue")? && vm.async_status(task)? < 3 {
                vm.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
            }
        }
    }
    Ok(())
}

pub(super) fn call(
    vm: &mut Runtime,
    method: &ExternalMethod,
    args: &[Value],
    owner: &str,
) -> Option<VmResult<Option<Value>>> {
    if !matches!(
        owner,
        "System.Threading.Tasks.TaskScheduler"
            | "System.Threading.Tasks.ThreadPoolTaskScheduler"
            | "System.Threading.Tasks.SynchronizationContextTaskScheduler"
    ) {
        return None;
    }
    Some((|| {
        if !method.owner.is_builtin() || !method.owner.generic_args.is_empty() {
            return Err(unsupported(method));
        }
        let scheduler_type = vm.builtin_type("System.Threading.Tasks.TaskScheduler");
        match method.name.as_str() {
            "get_Default" | "get_Current" | "FromCurrentSynchronizationContext" => {
                if !vm.async_signature_shape(method, args, false, 0, &[], &scheduler_type) {
                    return Err(unsupported(method));
                }
                let object = match method.name.as_str() {
                    "get_Default" => vm.lifecycle_default_scheduler()?,
                    "get_Current" => current(vm)?,
                    _ => {
                        let context = vm.synchronization_context.clone();
                        if matches!(context, Value::Null) {
                            return Err(state_error(
                                "Current SynchronizationContext cannot be used as a TaskScheduler",
                            )
                            .into());
                        }
                        let ty = vm.builtin_type(
                            "System.Threading.Tasks.SynchronizationContextTaskScheduler",
                        );
                        let object = vm.new_object(&ty)?;
                        vm.async_set(&Value::Object(object), SCHEDULER_CONTEXT, context)?;
                        object
                    }
                };
                Ok(Some(Value::Object(object)))
            }
            ".ctor" => {
                if !vm.async_signature_shape(method, args, true, 0, &[], &TypeHandle::builtin(1)) {
                    return Err(unsupported(method));
                }
                receiver(vm, &args[0])?;
                Ok(None)
            }
            "get_Id" | "get_MaximumConcurrencyLevel" => {
                if !vm.async_signature_shape(method, args, true, 0, &[], &TypeHandle::builtin(8)) {
                    return Err(unsupported(method));
                }
                let object = receiver(vm, &args[0])?;
                Ok(Some(Value::I32(if method.name == "get_Id" {
                    scheduler_id(vm, object)?
                } else if !matches!(vm.async_get(&args[0], SCHEDULER_CONTEXT)?, Value::Null) {
                    1
                } else {
                    i32::MAX
                })))
            }
            "TryExecuteTask" | "TryDequeue" => {
                let task_type = vm.builtin_type("System.Threading.Tasks.Task");
                if !vm.async_signature_shape(
                    method,
                    args,
                    true,
                    0,
                    &[task_type],
                    &TypeHandle::builtin(2),
                ) {
                    return Err(unsupported(method));
                }
                let scheduler = receiver(vm, &args[0])?;
                if method.name == "TryDequeue" {
                    return Ok(Some(Value::I32(0)));
                }
                let task = vm.async_task_object(&args[1])?;
                Ok(Some(Value::I32(i32::from(execute(vm, task, scheduler)?))))
            }
            _ => Err(unsupported(method)),
        }
    })())
}

#[cfg(test)]
mod tests;
