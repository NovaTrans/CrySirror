//! Attached tasks share their creator's completion lifetime. Graph edges and
//! deferred outcomes are ordinary traced heap fields; no native thread, clock,
//! pointer width or atomic-64 assumption is needed for this protocol.
use super::*;

const PARENT: u32 = 0xfe0a_0001;
const CHILD_ACTIVE: u32 = 0xfe0a_0005;
const CHILD_COUNT: u32 = 0xfe0a_0006;
const FAULT_HEAD: u32 = 0xfe0a_0007;
const FAULT_TAIL: u32 = 0xfe0a_0008;
const FAULT_NEXT: u32 = 0xfe0a_0009;
const OBSERVED_BY_PARENT: u32 = 0xfe0a_000a;
const BODY_STATUS: u32 = 0xfe0a_000b;
const WAITING_FOR_CHILDREN: i32 = 4;

fn reserve_one<T>(values: &mut Vec<T>) -> Result<()> {
    values
        .try_reserve(1)
        .map_err(|error| Error::ResourceLimit(error.to_string()))
}

fn reserve_fields(vm: &mut Runtime, task: ObjectRef, entries: &[(u32, Value)]) -> Result<()> {
    vm.heap.mutate_data(task, |data| {
        let ObjectData::Instance { ty, fields } = data else {
            return Err(invalid("attached Task storage is not an instance"));
        };
        fields
            .try_reserve(entries.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for (token, value) in entries {
            let key = field(ty, *token);
            if !fields.contains_key(&key) {
                fields.insert(key, value.clone());
            }
        }
        Ok(())
    })
}

fn current_task(vm: &Runtime) -> Option<ObjectRef> {
    vm.task_scheduler
        .active_tasks
        .get(&vm.thread_id)
        .and_then(|stack| stack.last())
        // Task.Run(Func<Task>) uses an internal DenyChildAttach task, not the
        // returned unwrap promise whose public CreationOptions are None.
        .filter(|entry| entry.proxy_id.is_none())
        .map(|entry| entry.root.object())
}

pub(super) fn attach_current(vm: &mut Runtime, task: ObjectRef, options: i32) -> Result<()> {
    if options & 4 == 0 {
        return Ok(());
    }
    let Some(parent) = current_task(vm) else {
        return Ok(());
    };
    let parent_value = Value::Object(parent);
    if vm.async_i32(&parent_value, lifecycle::CREATION_OPTIONS, 0)? & 8 != 0 {
        return Ok(());
    }
    let value = Value::Object(task);
    let count = vm
        .async_i32(&parent_value, CHILD_COUNT, 0)?
        .checked_add(1)
        .ok_or_else(|| Error::ResourceLimit("attached Task child count exhausted".into()))?;
    // CoreCLR counts active children without strongly retaining them. A child
    // retains its parent, while the parent retains only unobserved faulted
    // children. An abandoned, unstarted child may be collected without making
    // the parent's outstanding completion count disappear.
    // All potentially growing mutations precede publishing the graph edge.
    reserve_fields(
        vm,
        parent,
        &[
            (CHILD_COUNT, Value::I32(0)),
            (FAULT_HEAD, Value::Null),
            (FAULT_TAIL, Value::Null),
            (BODY_STATUS, Value::I32(0)),
        ],
    )?;
    reserve_fields(
        vm,
        task,
        &[
            (PARENT, Value::Null),
            (CHILD_ACTIVE, Value::I32(0)),
            (FAULT_NEXT, Value::Null),
            (OBSERVED_BY_PARENT, Value::I32(0)),
        ],
    )?;
    vm.async_set(&value, PARENT, parent_value.clone())?;
    vm.async_set(&value, CHILD_ACTIVE, Value::I32(1))?;
    vm.async_set(&parent_value, CHILD_COUNT, Value::I32(count))?;
    Ok(())
}

fn unlink_active(vm: &mut Runtime, task: ObjectRef) -> Result<Option<ObjectRef>> {
    let value = Value::Object(task);
    if vm.async_i32(&value, CHILD_ACTIVE, 0)? == 0 {
        return Ok(None);
    }
    let parent_value = vm.async_get(&value, PARENT)?;
    let parent = parent_value.as_object()?;
    let count = vm.async_i32(&parent_value, CHILD_COUNT, 0)?;
    if count <= 0 {
        return Err(invalid("attached Task child count is inconsistent"));
    }
    vm.async_set(&value, CHILD_ACTIVE, Value::I32(0))?;
    vm.async_set(&parent_value, CHILD_COUNT, Value::I32(count - 1))?;
    Ok(Some(parent))
}

/// Roll back an inaccessible child after constructor or factory admission
/// failure. Caller-owned Task.Start failures retain their existing retry policy.
pub(super) fn disregard_child(vm: &mut Runtime, task: ObjectRef) -> Result<()> {
    if unlink_active(vm, task)?.is_some() {
        vm.async_set(&Value::Object(task), PARENT, Value::Null)?;
    }
    Ok(())
}

/// Wait/Result and WaitAll mark a directly attached child's exception observed
/// only when the caller is its actual parent. Task.Exception and awaiters use a
/// different CoreCLR path and deliberately do not call this helper.
pub(super) fn observe_exception(vm: &mut Runtime, task: ObjectRef) -> Result<()> {
    let value = Value::Object(task);
    if let Value::Object(parent) = vm.async_get(&value, PARENT)? {
        if current_task(vm) == Some(parent) {
            vm.async_set(&value, OBSERVED_BY_PARENT, Value::I32(1))?;
        }
    }
    Ok(())
}

fn notify_parent(vm: &mut Runtime, task: ObjectRef) -> Result<Option<ObjectRef>> {
    let Some(parent) = unlink_active(vm, task)? else {
        return Ok(None);
    };
    let value = Value::Object(task);
    let parent_value = Value::Object(parent);
    if vm.async_status(task)? == FAULTED && vm.async_i32(&value, OBSERVED_BY_PARENT, 0)? == 0 {
        let tail = vm.async_get(&parent_value, FAULT_TAIL)?;
        if matches!(tail, Value::Null) {
            vm.async_set(&parent_value, FAULT_HEAD, value.clone())?;
        } else {
            vm.async_set(&tail, FAULT_NEXT, value.clone())?;
        }
        vm.async_set(&parent_value, FAULT_TAIL, value)?;
    }
    Ok((vm.async_i32(&parent_value, CHILD_COUNT, 0)? == 0
        && vm.async_i32(&parent_value, BODY_STATUS, 0)? != 0
        && vm.async_status(parent)? < SUCCEEDED)
        .then_some(parent))
}

fn prune_observed_faults(vm: &mut Runtime, task: ObjectRef) -> Result<()> {
    let parent = Value::Object(task);
    let mut previous = Value::Null;
    let mut child = vm.async_get(&parent, FAULT_HEAD)?;
    while let Value::Object(_) = child {
        let next = vm.async_get(&child, FAULT_NEXT)?;
        if vm.async_i32(&child, OBSERVED_BY_PARENT, 0)? != 0 {
            if matches!(previous, Value::Null) {
                vm.async_set(&parent, FAULT_HEAD, next.clone())?;
            } else {
                vm.async_set(&previous, FAULT_NEXT, next.clone())?;
            }
            if matches!(next, Value::Null) {
                vm.async_set(&parent, FAULT_TAIL, previous.clone())?;
            }
            vm.async_set(&child, FAULT_NEXT, Value::Null)?;
        } else {
            previous = child;
        }
        child = next;
    }
    Ok(())
}

fn collect_child_faults(vm: &mut Runtime, task: ObjectRef, status: i32) -> Result<i32> {
    let value = Value::Object(task);
    let mut child = vm.async_get(&value, FAULT_HEAD)?;
    if matches!(child, Value::Null) {
        return Ok(status);
    }
    let mut errors = if status == FAULTED {
        vm.async_errors(task)?
    } else {
        vec![]
    };
    let mut aggregate_roots = Vec::new();
    let mut children = Vec::new();
    while let Value::Object(object) = child {
        reserve_one(&mut children)?;
        children.push(object);
        if vm.async_i32(&Value::Object(object), OBSERVED_BY_PARENT, 0)? == 0 {
            reserve_one(&mut aggregate_roots)?;
            reserve_one(&mut errors)?;
            let exceptions = vm.async_errors(object)?;
            let aggregate = vm.async_aggregate_many(exceptions)?;
            aggregate_roots.push(vm.heap.root(aggregate)?);
            errors.push(aggregate);
        }
        child = vm.async_get(&Value::Object(object), FAULT_NEXT)?;
    }
    let outcome = if errors.is_empty() {
        status
    } else {
        let mut values = Vec::new();
        values
            .try_reserve_exact(errors.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        values.extend(errors.iter().copied().map(Value::Object));
        vm.async_set_list(&value, ERRORS, values)?;
        vm.async_set(&value, ERROR, Value::Object(errors[0]))?;
        FAULTED
    };
    // Completed tasks retain their parent identity, but not sibling list links.
    for child in children {
        vm.async_set(&Value::Object(child), FAULT_NEXT, Value::Null)?;
    }
    vm.async_set(&value, FAULT_HEAD, Value::Null)?;
    vm.async_set(&value, FAULT_TAIL, Value::Null)?;
    Ok(outcome)
}

struct CompletionDispatch {
    task: RootedObject,
    waiters: Vec<Value>,
    _waiters_root: Option<RootedObject>,
}

fn publish(vm: &mut Runtime, task: ObjectRef, status: i32) -> VmResult<CompletionDispatch> {
    let root = vm.heap.root(task)?;
    let value = Value::Object(task);
    let status = collect_child_faults(vm, task, status)?;
    vm.async_set(&value, STATUS, Value::I32(status))?;
    vm.lifecycle_release_capture(task)?;
    let waiters = vm.async_list(&value, WAITERS)?;
    let waiters_root = match vm.async_get(&value, WAITERS)? {
        Value::Object(array) => Some(vm.heap.root(array)?),
        _ => None,
    };
    vm.async_set(&value, WAITERS, Value::Null)?;
    vm.async_remove_timers_for(&value)?;
    let source = vm.async_get(&value, SOURCE)?;
    let cancellation_work = vm.async_get(&value, CANCELLATION_WORK)?;
    if !matches!(source, Value::Null) {
        let mut callbacks = vm.async_list(&source, CALLBACKS)?;
        callbacks.retain(|callback| callback != &cancellation_work);
        vm.async_set_list(&source, CALLBACKS, callbacks)?;
        vm.async_set(&value, SOURCE, Value::Null)?;
        vm.async_set(&value, CANCELLATION_WORK, Value::Null)?;
    }
    vm.async_detach_inputs(task)?;
    factory::signal_task_wait_handle(vm, task)?;
    vm.thread_notify();
    Ok(CompletionDispatch {
        task: root,
        waiters,
        _waiters_root: waiters_root,
    })
}

fn dispatch(vm: &mut Runtime, mut completed: CompletionDispatch) -> VmResult<()> {
    let can_inline = vm.async_i32(
        &Value::Object(completed.task.object()),
        ASYNC_CONTINUATIONS,
        0,
    )? == 0
        && vm.task_inline_depth < 32;
    // Queue ordinary ContinueWith entries before synchronous entries. Only the
    // first await continuation may inline; later awaits are queued first.
    if can_inline && completed.waiters.len() > 1 {
        let mut encountered_await = false;
        for waiter in &mut completed.waiters {
            let kind = vm.async_i32(waiter, KIND, -1)?;
            if kind == scheduler::ACTIVATE_CONTINUATION {
                if !scheduler::continuation_requests_inline(vm, waiter.as_object()?)? {
                    scheduler::activate_continuation(vm, waiter.as_object()?, false)?;
                    *waiter = Value::Null;
                }
            } else if matches!(
                kind,
                MOVE_NEXT | AWAIT_ACTION | pipelines::RESUME_LOOP | pipelines::APM_CALLBACK
            ) {
                if encountered_await {
                    if matches!(kind, pipelines::RESUME_LOOP | pipelines::APM_CALLBACK) {
                        vm.async_set(waiter, POOL_DISPATCH, Value::I32(1))?;
                    }
                    vm.async_enqueue(waiter.as_object()?)?;
                    *waiter = Value::Null;
                }
                encountered_await = true;
            }
        }
    }
    for waiter in completed.waiters {
        if matches!(waiter, Value::Null) {
            continue;
        }
        let kind = vm.async_i32(&waiter, KIND, -1)?;
        let sync = vm.async_get(&waiter, SYNCHRONIZATION_CONTEXT)?;
        if kind == scheduler::ACTIVATE_CONTINUATION {
            scheduler::activate_continuation(vm, waiter.as_object()?, can_inline)?;
            continue;
        }
        if matches!(
            kind,
            MOVE_NEXT | AWAIT_ACTION | pipelines::RESUME_LOOP | pipelines::APM_CALLBACK
        ) && scheduler::dispatch_await(vm, waiter.as_object()?, can_inline)?
        {
            continue;
        }
        let location = !matches!(
            kind,
            MOVE_NEXT | AWAIT_ACTION | pipelines::RESUME_LOOP | pipelines::APM_CALLBACK
        ) || !matches!(sync, Value::Null)
            || scheduler::default_await_inline_location(vm)?;
        if matches!(
            kind,
            MOVE_NEXT
                | AWAIT_ACTION
                | ALL
                | ANY
                | UNWRAP
                | WAIT_COMPLETE
                | factory::MULTI_ALL
                | factory::MULTI_ANY
                | pipelines::RESUME_LOOP
                | pipelines::APM_CALLBACK
        ) && can_inline
            && location
            && (matches!(sync, Value::Null) || sync == vm.synchronization_context)
        {
            vm.task_inline_depth += 1;
            let outcome = vm.async_execute_work(waiter.as_object()?);
            vm.task_inline_depth -= 1;
            outcome?;
        } else {
            if matches!(
                kind,
                factory::MULTI_ALL
                    | factory::MULTI_ANY
                    | pipelines::RESUME_LOOP
                    | pipelines::APM_CALLBACK
            ) {
                // CoreCLR completion actions that may run arbitrary code use
                // the pool when the source forbids inlining or depth is spent.
                // An explicit host pump must not silently turn RCAA into a
                // callback on the waiting caller's thread.
                vm.async_set(&waiter, POOL_DISPATCH, Value::I32(1))?;
            }
            vm.async_enqueue(waiter.as_object()?)?;
        }
    }
    Ok(())
}

pub(super) fn complete(
    vm: &mut Runtime,
    task: ObjectRef,
    status: i32,
    result: Value,
    error: Value,
) -> VmResult<bool> {
    let value = Value::Object(task);
    if vm.async_status(task)? >= SUCCEEDED || vm.async_i32(&value, BODY_STATUS, 0)? != 0 {
        return Ok(false);
    }
    let _root = vm.heap.root(task)?;
    vm.async_set(&value, RESULT, result)?;
    vm.async_set(&value, ERROR, error)?;
    if !matches!(vm.async_get(&value, CHILD_COUNT)?, Value::Null) {
        vm.async_set(&value, BODY_STATUS, Value::I32(status))?;
    }
    if vm.async_i32(&value, CHILD_COUNT, 0)? != 0 {
        vm.async_set(&value, STATUS, Value::I32(WAITING_FOR_CHILDREN))?;
        prune_observed_faults(vm, task)?;
        vm.thread_notify();
        return Ok(true);
    }
    // CoreCLR notifies the parent before executing the child's continuations.
    // An explicit stack preserves that ordering without recursive Rust calls
    // for an arbitrarily deep chain of completed attached parents.
    let mut deliveries = Vec::new();
    let mut current = task;
    let mut outcome = status;
    loop {
        reserve_one(&mut deliveries)?;
        deliveries.push(publish(vm, current, outcome)?);
        let Some(parent) = notify_parent(vm, current)? else {
            break;
        };
        current = parent;
        outcome = vm.async_i32(&Value::Object(parent), BODY_STATUS, 0)?;
    }
    for delivery in deliveries.into_iter().rev() {
        dispatch(vm, delivery)?;
    }
    Ok(true)
}

/// Await continuations run with no current Task, including while nested
/// RunSynchronously delegates are completing a promise. Keep the entire stack
/// rooted locally and restore it on every Result/Trap exit.
fn without_current_task(
    vm: &mut Runtime,
    callback: impl FnOnce(&mut Runtime) -> VmResult<()>,
) -> VmResult<()> {
    let thread = vm.thread_id;
    let previous = vm.task_scheduler.active_tasks.remove(&thread);
    let outcome = callback(vm);
    if let Some(previous) = previous {
        vm.task_scheduler.active_tasks.insert(thread, previous);
    }
    outcome
}

pub(super) fn await_outcome(vm: &mut Runtime, outcome: VmResult<()>) -> VmResult<()> {
    match outcome.map_err(|trap| vm.normalize_trap(trap)) {
        Err(Trap::Exception(error)) => Err(Error::Host(format!(
            "unhandled managed await continuation: {}",
            vm.public_error(Trap::Exception(error))
        ))
        .into()),
        other => other,
    }
}

pub(super) fn execute_await(
    vm: &mut Runtime,
    work: ObjectRef,
    context: Value,
    kind: i32,
) -> VmResult<()> {
    let outcome = without_current_task(vm, |vm| {
        if kind == MOVE_NEXT || !matches!(context, Value::Null) {
            vm.with_execution_context(context, |vm| {
                vm.async_execute_work_inner(work).map(|_| None)
            })
            .map(|_| ())
        } else {
            vm.async_execute_work_inner(work)
        }
    });
    await_outcome(vm, outcome)
}

/// The user Post override is itself inside CoreCLR's RunCallback boundary.
/// Manual OnCompleted flows its captured ExecutionContext around Post;
/// compiler state-machine boxes carry their own context only for MoveNext.
pub(super) fn post_await(
    vm: &mut Runtime,
    work: ObjectRef,
    sync: Value,
    method: &str,
    callback: ObjectRef,
) -> VmResult<()> {
    let value = Value::Object(work);
    let context = if vm.async_i32(&value, KIND, -1)? == AWAIT_ACTION {
        vm.async_get(&value, EXECUTION_CONTEXT)?
    } else {
        Value::Null
    };
    let outcome = without_current_task(vm, |vm| {
        let values = vec![Value::Object(callback), Value::Null];
        if matches!(context, Value::Null) {
            vm.async_context_method(sync, method, values)
        } else {
            vm.with_execution_context(context, |vm| {
                vm.async_context_method(sync, method, values).map(|_| None)
            })
            .map(|_| ())
        }
    });
    await_outcome(vm, outcome)
}

pub(super) fn tcs_construct(
    vm: &mut Runtime,
    method: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    if !method.owner.is_builtin() || method.owner.generic_args.len() != 1 {
        return Err(unsupported(method));
    }
    let options_type = vm.builtin_type("System.Threading.Tasks.TaskCreationOptions");
    let (parameters, state_index, options_index) = match method.signature.params.as_slice() {
        [] => (vec![], None, None),
        [TypeSig::Object] => (vec![TypeHandle::builtin(28)], Some(1), None),
        [_] => (vec![options_type.clone()], None, Some(1)),
        [TypeSig::Object, _] => (
            vec![TypeHandle::builtin(28), options_type.clone()],
            Some(1),
            Some(2),
        ),
        _ => return Err(unsupported(method)),
    };
    if !vm.async_signature_shape(method, args, true, 0, &parameters, &TypeHandle::builtin(1)) {
        return Err(unsupported(method));
    }
    let state = state_index
        .map(|index| args[index].clone())
        .unwrap_or(Value::Null);
    let options = options_index
        .map(|index| args[index].as_i32())
        .transpose()?
        .unwrap_or(0);
    if options & !(4 | 64) != 0 {
        return Err(
            vm.completion_parameter_error("System.ArgumentOutOfRangeException", "creationOptions")
        );
    }
    let task = vm.async_new_task(method.owner.generic_args.first().cloned())?;
    let _root = vm.heap.root(task)?;
    reserve_fields(
        vm,
        task,
        &[
            (OTHER, state.clone()),
            (lifecycle::CREATION_OPTIONS, Value::I32(options)),
            (
                ASYNC_CONTINUATIONS,
                Value::I32(i32::from(options & 64 != 0)),
            ),
        ],
    )?;
    // Receiver admission must succeed before adding the otherwise inaccessible
    // promise to its parent's graph. These later writes replace reserved slots.
    reserve_fields(
        vm,
        args[0].as_object()?,
        &[(OTHER, Value::Null), (TASK, Value::Null)],
    )?;
    attach_current(vm, task, options)?;
    vm.async_set(&args[0], OTHER, state)?;
    vm.async_set(&args[0], TASK, Value::Object(task))?;
    Ok(None)
}

#[cfg(test)]
mod tests;
