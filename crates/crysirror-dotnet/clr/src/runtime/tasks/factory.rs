//! TaskFactory configuration and StartNew on the captured or explicit scheduler.
//!
//! Factories store defaults, not an execution-context snapshot. StartNew captures
//! the caller's context and never unwraps a function's returned Task. Keeping the
//! dispatch body outside `impl Runtime` also bounds per-object PPC32 GOT usage.
use super::*;

mod apm;
mod multi;

pub(super) const MULTI_ALL: i32 = 31;
pub(super) const MULTI_ANY: i32 = 32;
pub(super) const APM_END: i32 = 33;
const APM_CALLBACK_BRIDGE: u32 = 0xfe02_0009;

const FACTORY_TOKEN: u32 = 0xfe09_0001;
const FACTORY_CREATION: u32 = 0xfe09_0002;
const FACTORY_CONTINUATION: u32 = 0xfe09_0003;
const FACTORY_SCHEDULER: u32 = 0xfe09_0004;
const CACHED_FACTORY: u32 = 0xfe09_0005;

fn charge(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(count as u64)
        .ok_or_else(|| Error::ResourceLimit("TaskFactory execution budget overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit(
            "TaskFactory execution budget exhausted".into(),
        ));
    }
    Ok(())
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
) -> Option<VmResult<Option<Value>>> {
    if owner == "System.IAsyncResult" {
        return Some(apm::task_interface(vm, e, args));
    }
    if owner == "UnityClr.ApmCallback" {
        return Some(apm::callback(vm, e, args));
    }
    if matches!(
        owner,
        "System.Threading.Tasks.Task" | "System.Threading.Tasks.Task`1"
    ) && e.name == "get_Factory"
    {
        return Some(default_factory(vm, e, args, owner));
    }
    if !matches!(
        owner,
        "System.Threading.Tasks.TaskFactory" | "System.Threading.Tasks.TaskFactory`1"
    ) {
        return None;
    }
    Some(factory_call(vm, e, args, owner))
}

fn factory_type(vm: &mut Runtime, result: Option<TypeHandle>) -> TypeHandle {
    let mut ty = vm.builtin_type(if result.is_some() {
        "System.Threading.Tasks.TaskFactory`1"
    } else {
        "System.Threading.Tasks.TaskFactory"
    });
    ty.generic_args = result.into_iter().collect();
    ty
}

fn default_factory(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() || e.owner.generic_args.len() != usize::from(owner.ends_with("`1")) {
        return Err(unsupported(e));
    }
    let result = factory_type(vm, e.owner.generic_args.first().cloned());
    if !vm.async_signature_shape(e, args, false, 0, &[], &result) {
        return Err(unsupported(e));
    }
    let key = field(&e.owner, CACHED_FACTORY);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(Some(value.clone()));
    }
    let object = vm.new_object(&result)?;
    // The default fields need no allocations. Publishing this static roots the
    // factory independently for each closed Task<T> type and the ordinary Task.
    vm.statics.insert(key, Value::Object(object));
    Ok(Some(Value::Object(object)))
}

fn factory_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() || e.owner.generic_args.len() != usize::from(owner.ends_with("`1")) {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        ".ctor" => construct(vm, e, args),
        "StartNew" => start_new(vm, e, args),
        "ContinueWhenAll" | "ContinueWhenAny" => multi::call(vm, e, args),
        "FromAsync" => apm::call(vm, e, args),
        "get_CancellationToken"
        | "get_Scheduler"
        | "get_CreationOptions"
        | "get_ContinuationOptions" => property(vm, e, args),
        _ => Err(unsupported(e)),
    }
}

pub(super) fn prepare_continuation(
    vm: &mut Runtime,
    task: ObjectRef,
    antecedent: ObjectRef,
) -> VmResult<()> {
    multi::prepare_continuation(vm, task, antecedent)
}

pub(super) fn execute_work(vm: &mut Runtime, work: ObjectRef) -> VmResult<()> {
    match vm.async_i32(&Value::Object(work), KIND, -1)? {
        MULTI_ALL | MULTI_ANY => multi::signal(vm, work),
        APM_END => apm::execute_end_work(vm, work),
        _ => Err(invalid("unexpected TaskFactory work kind").into()),
    }
}

pub(super) fn callback_target(vm: &mut Runtime, assembly: usize, token: u32) -> Option<CallTarget> {
    apm::callback_target(vm, assembly, token)
}

pub(super) fn signal_task_wait_handle(vm: &mut Runtime, task: ObjectRef) -> VmResult<()> {
    apm::signal_task_wait_handle(vm, task)
}

pub(super) fn dispose_task_wait_handle(vm: &mut Runtime, task: ObjectRef) -> VmResult<()> {
    apm::dispose_task_wait_handle(vm, task)
}

fn receiver(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<ObjectRef> {
    let value = args.first().ok_or_else(|| unsupported(e))?;
    if matches!(value, Value::Null) {
        return Err(managed("System.NullReferenceException", "null TaskFactory").into());
    }
    let actual = vm.value_type(value)?;
    if !vm.type_assignable(&actual, &e.owner)? {
        return Err(unsupported(e));
    }
    Ok(value.as_object()?)
}

fn check_creation(vm: &mut Runtime, options: i32) -> VmResult<()> {
    if options & !0x5f != 0 {
        return Err(
            vm.completion_parameter_error("System.ArgumentOutOfRangeException", "creationOptions")
        );
    }
    Ok(())
}

fn check_continuation(vm: &mut Runtime, options: i32) -> VmResult<()> {
    // Factory defaults use CheckMultiTaskContinuationOptions, not the wider
    // single-Task ContinueWith mask. In particular bit 64 and status filters are
    // invalid even though some are valid for other continuation entry points.
    if options & !0x8003f != 0 || options & 0x80002 == 0x80002 {
        return Err(vm.completion_parameter_error(
            "System.ArgumentOutOfRangeException",
            "continuationOptions",
        ));
    }
    Ok(())
}

fn construct(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let token_ty = vm.builtin_type("System.Threading.CancellationToken");
    let creation_ty = vm.builtin_type("System.Threading.Tasks.TaskCreationOptions");
    let continuation_ty = vm.builtin_type("System.Threading.Tasks.TaskContinuationOptions");
    let scheduler_ty = vm.builtin_type("System.Threading.Tasks.TaskScheduler");
    let parameters = e
        .signature
        .params
        .iter()
        .map(|p| vm.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    let (token, creation, continuation, scheduler) = match parameters.as_slice() {
        [] => (None, None, None, None),
        [a] if *a == token_ty => (Some(1), None, None, None),
        [a] if *a == scheduler_ty => (None, None, None, Some(1)),
        [a, b] if *a == creation_ty && *b == continuation_ty => (None, Some(1), Some(2), None),
        [a, b, c, d]
            if *a == token_ty
                && *b == creation_ty
                && *c == continuation_ty
                && *d == scheduler_ty =>
        {
            (Some(1), Some(2), Some(3), Some(4))
        }
        _ => return Err(unsupported(e)),
    };
    if !vm.async_signature_shape(e, args, true, 0, &parameters, &TypeHandle::builtin(1)) {
        return Err(unsupported(e));
    }
    let object = receiver(vm, e, args)?;
    let creation = creation.map(|i| args[i].as_i32()).transpose()?.unwrap_or(0);
    let continuation = continuation
        .map(|i| args[i].as_i32())
        .transpose()?
        .unwrap_or(0);
    // Constructor chaining checks continuation defaults before creation defaults.
    check_continuation(vm, continuation)?;
    check_creation(vm, creation)?;
    let token = vm.async_token_value(token.map(|i| &args[i]).unwrap_or(&Value::Null))?;
    let scheduler = scheduler.map(|i| args[i].clone()).unwrap_or(Value::Null);
    vm.heap.mutate_data(object, |record| {
        let ObjectData::Instance { ty, fields } = record else {
            return Err(invalid("TaskFactory storage is not an instance"));
        };
        fields
            .try_reserve(4)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for (key, value) in [
            (FACTORY_TOKEN, token),
            (FACTORY_CREATION, Value::I32(creation)),
            (FACTORY_CONTINUATION, Value::I32(continuation)),
            (FACTORY_SCHEDULER, scheduler),
        ] {
            fields.insert(field(ty, key), value);
        }
        Ok(())
    })?;
    Ok(None)
}

fn property(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let (token, type_name) = match e.name.as_str() {
        "get_CancellationToken" => (FACTORY_TOKEN, "System.Threading.CancellationToken"),
        "get_Scheduler" => (FACTORY_SCHEDULER, "System.Threading.Tasks.TaskScheduler"),
        "get_CreationOptions" => (
            FACTORY_CREATION,
            "System.Threading.Tasks.TaskCreationOptions",
        ),
        "get_ContinuationOptions" => (
            FACTORY_CONTINUATION,
            "System.Threading.Tasks.TaskContinuationOptions",
        ),
        _ => return Err(unsupported(e)),
    };
    let result = vm.builtin_type(type_name);
    if !vm.async_signature_shape(e, args, true, 0, &[], &result) {
        return Err(unsupported(e));
    }
    let object = receiver(vm, e, args)?;
    let value = vm.async_get(&Value::Object(object), token)?;
    Ok(Some(match token {
        FACTORY_TOKEN => vm.async_token_value(&value)?,
        FACTORY_CREATION | FACTORY_CONTINUATION if matches!(value, Value::Null) => Value::I32(0),
        _ => value,
    }))
}

fn start_new(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let typed_factory = !e.owner.generic_args.is_empty();
    let result = if typed_factory {
        e.owner.generic_args.first().cloned()
    } else {
        e.method_args.first().cloned()
    };
    let arity = usize::from(!typed_factory && result.is_some());
    let mut plain = vm.builtin_type(if result.is_some() {
        "System.Func`1"
    } else {
        "System.Action"
    });
    plain.generic_args = result.clone().into_iter().collect();
    let mut stateful = vm.builtin_type(if result.is_some() {
        "System.Func`2"
    } else {
        "System.Action`1"
    });
    stateful.generic_args = (vec![TypeHandle::builtin(28)]).into();
    stateful.generic_args.extend(result.clone());
    let Some(first) = e.signature.params.first() else {
        return Err(unsupported(e));
    };
    let callback = vm.resolve_sig(e.assembly, first, &e.owner.generic_args, &e.method_args)?;
    let has_state = callback == stateful;
    if callback != plain && !has_state {
        return Err(unsupported(e));
    }
    let token_ty = vm.builtin_type("System.Threading.CancellationToken");
    let creation_ty = vm.builtin_type("System.Threading.Tasks.TaskCreationOptions");
    let scheduler_ty = vm.builtin_type("System.Threading.Tasks.TaskScheduler");
    let mut parameters = vec![callback.clone()];
    if has_state {
        parameters.push(TypeHandle::builtin(28));
    }
    let offset = parameters.len();
    let tail = e
        .signature
        .params
        .iter()
        .skip(offset)
        .map(|p| vm.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    let (token_index, creation_index, scheduler_index) = match tail.as_slice() {
        [] => (None, None, None),
        [a] if *a == token_ty => (Some(offset + 1), None, None),
        [a] if *a == creation_ty => (None, Some(offset + 1), None),
        [a, b, c] if *a == token_ty && *b == creation_ty && *c == scheduler_ty => {
            (Some(offset + 1), Some(offset + 2), Some(offset + 3))
        }
        _ => return Err(unsupported(e)),
    };
    parameters.extend(tail);
    let task_type = vm.async_task_type(result.clone());
    if !vm.async_signature_shape(e, args, true, arity, &parameters, &task_type) {
        return Err(unsupported(e));
    }
    let factory = Value::Object(receiver(vm, e, args)?);
    let scheduler = if let Some(index) = scheduler_index {
        args[index].clone()
    } else {
        let default = vm.async_get(&factory, FACTORY_SCHEDULER)?;
        if matches!(default, Value::Null) {
            Value::Object(scheduler::current(vm)?)
        } else {
            default
        }
    };
    // Task's action path checks scheduler first; Task<T>'s function path checks
    // the function first. Preserve the selected CoreCLR overload precedence.
    if result.is_some() && matches!(args[1], Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "function"));
    }
    if matches!(scheduler, Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "scheduler"));
    }
    if matches!(args[1], Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "action"));
    }
    let options = match creation_index {
        Some(index) => args[index].as_i32()?,
        None => vm.async_i32(&factory, FACTORY_CREATION, 0)?,
    };
    check_creation(vm, options)?;
    let scheduler = scheduler::validate(vm, &scheduler)?;
    let actual_callback = vm.value_type(&args[1])?;
    if !vm.type_assignable(&actual_callback, &callback)?
        || !matches!(
            vm.heap.get(args[1].as_object()?)?,
            ObjectData::Delegate { .. }
        )
    {
        return Err(arg_error("TaskFactory callback must have the declared delegate type").into());
    }
    let token = match token_index {
        Some(index) => args[index].clone(),
        None => vm.async_get(&factory, FACTORY_TOKEN)?,
    };
    let token = vm.async_token_value(&token)?;
    let task = vm.new_object(&task_type)?;
    let _root = vm.heap.root(task)?;
    // QueuedByRuntime tasks observe cancellation when their worker runs; they
    // do not register an extra CTS callback. This also prevents an inaccessible
    // task from remaining rooted by a CTS when native queue admission fails.
    let initialization_token = if scheduler == vm.lifecycle_default_scheduler()? {
        token.clone()
    } else {
        // QueuedByRuntime does not pre-cancel before a custom scheduler sees
        // QueueTask. Its cancellation token is checked by the execution entry.
        vm.async_token_value(&Value::Null)?
    };
    let initialized = vm.lifecycle_initialize(
        task,
        args[1].clone(),
        has_state.then(|| args[2].clone()),
        initialization_token,
        options,
        false,
    );
    if let Err(error) = initialized {
        vm.lifecycle_release_capture(task)?;
        return Err(error);
    }
    vm.async_set(&Value::Object(task), CANCELLATION_TOKEN, token)?;
    if vm.async_status(task)? < SUCCEEDED {
        if let Err(error) = scheduler::start(vm, task, scheduler, false, false) {
            attachment::disregard_child(vm, task)?;
            vm.lifecycle_release_capture(task)?;
            return Err(error);
        }
    }
    Ok(Some(Value::Object(task)))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod completion_tests;
