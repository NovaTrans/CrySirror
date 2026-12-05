//! TaskFactory's multi-antecedent completion promises. They wait for completion,
//! not successful results, and never observe/aggregate antecedent exceptions.
use super::*;

const MULTI_REMAINING: u32 = 0xfe0c_0001;
const MULTI_INPUTS: u32 = 0xfe0c_0002;
const MULTI_ARGUMENT: u32 = 0xfe0c_0003;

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
    let Some(array_type) = parameters.first() else {
        return Err(unsupported(e));
    };
    let Some((element, rank)) = vm.array_types.get(array_type).cloned() else {
        return Err(unsupported(e));
    };
    if rank != 1 || !vm.is_vector_type(array_type) || !element.is_builtin() {
        return Err(unsupported(e));
    }
    let element_name = vm.base_type_name(&element)?;
    let typed_input =
        element_name == "System.Threading.Tasks.Task`1" && element.generic_args.len() == 1;
    if !typed_input
        && (element_name != "System.Threading.Tasks.Task" || !element.generic_args.is_empty())
    {
        return Err(unsupported(e));
    }
    let all = e.name == "ContinueWhenAll";
    let argument_type = if all {
        array_type.clone()
    } else {
        element.clone()
    };
    let Some(callback_type) = parameters.get(1) else {
        return Err(unsupported(e));
    };
    let callback_name = vm.base_type_name(callback_type)?;
    let result = if callback_type.is_builtin()
        && callback_name == "System.Func`2"
        && callback_type.generic_args.len() == 2
        && callback_type.generic_args[0] == argument_type
    {
        Some(callback_type.generic_args[1].clone())
    } else if callback_type.is_builtin()
        && callback_name == "System.Action`1"
        && callback_type.generic_args == [argument_type.clone()]
        && e.owner.generic_args.is_empty()
    {
        None
    } else {
        return Err(unsupported(e));
    };
    let mut method_arguments = if typed_input {
        element.generic_args.clone()
    } else {
        (vec![]).into()
    };
    if e.owner.generic_args.is_empty() {
        method_arguments.extend(result.clone());
    } else if result.as_ref() != e.owner.generic_args.first() {
        return Err(unsupported(e));
    }
    if method_arguments != e.method_args {
        return Err(unsupported(e));
    }
    let token_type = vm.builtin_type("System.Threading.CancellationToken");
    let options_type = vm.builtin_type("System.Threading.Tasks.TaskContinuationOptions");
    let scheduler_type = vm.builtin_type("System.Threading.Tasks.TaskScheduler");
    let (token_index, options_index, scheduler_index) = match &parameters[2..] {
        [] => (None, None, None),
        [a] if *a == token_type => (Some(3), None, None),
        [a] if *a == options_type => (None, Some(3), None),
        [a, b, c] if *a == token_type && *b == options_type && *c == scheduler_type => {
            (Some(3), Some(4), Some(5))
        }
        _ => return Err(unsupported(e)),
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
    if matches!(args[2], Value::Null) {
        return Err(vm.completion_parameter_error(
            "System.ArgumentNullException",
            if result.is_some() {
                "continuationFunction"
            } else {
                "continuationAction"
            },
        ));
    }
    let options = options_index
        .map(|i| args[i].as_i32())
        .transpose()?
        .unwrap_or(vm.async_i32(&factory, FACTORY_CONTINUATION, 0)?);
    check_continuation(vm, options)?;
    if matches!(args[1], Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "tasks"));
    }
    if !vm.assignable(&args[1], array_type)? {
        return Err(unsupported(e));
    }
    let inputs = match vm.heap.get(args[1].as_object()?)? {
        ObjectData::Array {
            elements,
            lengths,
            lower_bounds,
            ..
        } if lengths.len() == 1 && lower_bounds == &[0] => {
            let mut copy = Vec::new();
            copy.try_reserve_exact(elements.len())
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            copy.extend(elements.iter());
            copy
        }
        _ => return Err(unsupported(e)),
    };
    if !all && inputs.is_empty() {
        return Err(vm.completion_parameter_error("System.ArgumentException", "tasks"));
    }
    let scheduler_value = if let Some(i) = scheduler_index {
        args[i].clone()
    } else {
        let value = vm.async_get(&factory, FACTORY_SCHEDULER)?;
        if matches!(value, Value::Null) {
            Value::Object(scheduler::current(vm)?)
        } else {
            value
        }
    };
    let scheduler = scheduler::validate(vm, &scheduler_value)?;
    if inputs.is_empty() {
        return Err(vm.completion_parameter_error("System.ArgumentException", "tasks"));
    }
    if !vm.assignable(&args[2], callback_type)?
        || !matches!(
            vm.heap.get(args[2].as_object()?)?,
            ObjectData::Delegate { .. }
        )
    {
        return Err(
            arg_error("multi-task continuation must have the declared delegate type").into(),
        );
    }
    let mut tasks = Vec::new();
    tasks
        .try_reserve_exact(inputs.len())
        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
    for input in &inputs {
        charge(vm, 1)?;
        if matches!(input, Value::Null) {
            return Err(vm.completion_parameter_error("System.ArgumentException", "tasks"));
        }
        if !vm.assignable(input, &element)? {
            return Err(unsupported(e));
        }
        tasks.push(vm.async_task_object(input)?);
    }
    let token = vm.async_token_value(
        &token_index
            .map(|i| args[i].clone())
            .unwrap_or(vm.async_get(&factory, FACTORY_TOKEN)?),
    )?;
    // The public Action overloads really return Task<VoidTaskResult> through
    // their Task result contract. This is visible through GetType/AsyncState.
    let actual_result =
        result.unwrap_or_else(|| vm.builtin_type("System.Threading.Tasks.VoidTaskResult"));
    let canceled = vm.async_token_cancelled(&token)? && options & 32 == 0;
    if all && canceled {
        return canceled_task(vm, actual_result, token, options).map(|o| Some(Value::Object(o)));
    }

    let copy = vm.async_array(element, inputs.clone())?;
    let _copy = vm.heap.root(copy)?;
    let starter = vm.async_new_task(Some(argument_type))?;
    let _starter = vm.heap.root(starter)?;
    let starter_value = Value::Object(starter);
    vm.async_set(&starter_value, MULTI_INPUTS, Value::Object(copy))?;
    vm.async_set(&starter_value, SOURCES, Value::Object(copy))?;
    vm.async_set(
        &starter_value,
        MULTI_REMAINING,
        Value::I32(
            i32::try_from(tasks.len()).map_err(|_| {
                Error::ResourceLimit("TaskFactory input count exceeds Int32".into())
            })?,
        ),
    )?;
    let setup = (|| -> VmResult<()> {
        for input in tasks {
            if !all && vm.async_status(starter)? >= SUCCEEDED {
                break;
            }
            let work = vm.async_work(
                if all { MULTI_ALL } else { MULTI_ANY },
                Value::Object(input),
                Value::Null,
                starter_value.clone(),
            )?;
            let _work = vm.heap.root(work)?;
            if vm.async_status(input)? >= SUCCEEDED {
                signal(vm, work)?;
            } else {
                vm.async_add_waiter(input, work)?;
            }
        }
        Ok(())
    })();
    if let Err(error) = setup {
        vm.async_detach_inputs(starter)?;
        return Err(error);
    }
    if canceled {
        let result = canceled_task(vm, actual_result, token, options);
        if result.is_err() {
            // Any creates its starter before the eager cancellation bailout.
            // If the returned canceled task cannot be admitted, the hidden
            // starter must not remain reachable from the input tasks.
            vm.async_detach_inputs(starter)?;
        }
        return result.map(|o| Some(Value::Object(o)));
    }
    match continuation(
        vm,
        starter,
        args[2].clone(),
        actual_result,
        token,
        options,
        scheduler,
    ) {
        Ok(task) => Ok(Some(Value::Object(task))),
        Err(error) => {
            vm.async_detach_inputs(starter)?;
            Err(error)
        }
    }
}

fn canceled_task(
    vm: &mut Runtime,
    result: TypeHandle,
    token: Value,
    options: i32,
) -> VmResult<ObjectRef> {
    let task = vm.async_new_task(Some(result))?;
    let _task = vm.heap.root(task)?;
    vm.async_set(
        &Value::Object(task),
        lifecycle::CREATION_OPTIONS,
        Value::I32(options & 0x5f),
    )?;
    vm.async_set(&Value::Object(task), CANCELLATION_TOKEN, token)?;
    vm.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
    Ok(task)
}

fn continuation(
    vm: &mut Runtime,
    starter: ObjectRef,
    callback: Value,
    result: TypeHandle,
    token: Value,
    options: i32,
    scheduler: ObjectRef,
) -> VmResult<ObjectRef> {
    let task_type = vm.async_task_type(Some(result));
    let task = vm.new_object(&task_type)?;
    let _task = vm.heap.root(task)?;
    let lazy = options & 32 != 0;
    let initialization = if lazy {
        vm.async_token_value(&Value::Null)?
    } else {
        token.clone()
    };
    vm.lifecycle_initialize(
        task,
        callback.clone(),
        None,
        initialization,
        options & 0x5f,
        false,
    )?;
    let value = Value::Object(task);
    let admission = (|| -> VmResult<()> {
        vm.async_set(&value, OTHER, callback)?;
        vm.async_set(&value, MULTI_ARGUMENT, Value::I32(1))?;
        vm.async_set(
            &value,
            scheduler::CONTINUATION_ANTECEDENT,
            Value::Object(starter),
        )?;
        vm.async_set(&value, scheduler::CONTINUATION_OPTIONS, Value::I32(options))?;
        vm.async_set(&value, CANCELLATION_TOKEN, token.clone())?;
        if vm.async_status(task)? >= SUCCEEDED {
            return Ok(());
        }
        vm.async_set(&value, STATUS, Value::I32(WAITING))?;
        let work = vm.async_work(
            scheduler::ACTIVATE_CONTINUATION,
            Value::Object(starter),
            Value::Object(scheduler),
            value.clone(),
        )?;
        let _work = vm.heap.root(work)?;
        vm.async_set_list(&value, SOURCES, vec![Value::Object(starter)])?;
        if !lazy && scheduler::can_cancel(vm, Some(&token))? {
            let source = vm.async_get(&token, SOURCE)?;
            let cancel_work = vm.async_work(
                lifecycle::CANCEL_CREATED_TASK,
                value.clone(),
                Value::Null,
                Value::Null,
            )?;
            let _cancel = vm.heap.root(cancel_work)?;
            vm.async_set(&value, SOURCE, source.clone())?;
            vm.async_set(&value, CANCELLATION_WORK, Value::Object(cancel_work))?;
            vm.async_register_work(&token, cancel_work)?;
            vm.semaphore_promote_cancellation(&source)?;
        }
        if vm.async_status(starter)? >= SUCCEEDED {
            scheduler::activate_continuation(vm, work, true)?;
        } else {
            vm.async_add_waiter(starter, work)?;
        }
        Ok(())
    })();
    if let Err(error) = admission {
        vm.async_detach_inputs(task)?;
        let source = vm.async_get(&value, SOURCE)?;
        if let Value::Object(work) = vm.async_get(&value, CANCELLATION_WORK)? {
            scheduler::remove_registered_work(vm, &source, CALLBACKS, work)?;
        }
        attachment::disregard_child(vm, task)?;
        vm.lifecycle_release_capture(task)?;
        return Err(error);
    }
    Ok(task)
}

pub(super) fn signal(vm: &mut Runtime, work: ObjectRef) -> VmResult<()> {
    let receiver = Value::Object(work);
    let starter = vm.async_get(&receiver, TASK)?.as_object()?;
    if vm.async_status(starter)? >= SUCCEEDED {
        return Ok(());
    }
    let value = Value::Object(starter);
    let all = vm.async_i32(&receiver, KIND, -1)? == MULTI_ALL;
    if all {
        let remaining = vm
            .async_i32(&value, MULTI_REMAINING, 0)?
            .checked_sub(1)
            .ok_or_else(|| invalid("TaskFactory countdown underflow"))?;
        vm.async_set(&value, MULTI_REMAINING, Value::I32(remaining))?;
        if remaining != 0 {
            return Ok(());
        }
    }
    let result = vm.async_get(
        if all { &value } else { &receiver },
        if all { MULTI_INPUTS } else { PAYLOAD },
    )?;
    vm.async_complete(starter, SUCCEEDED, result, Value::Null)?;
    // An Any promise no longer needs the whole input array after choosing its
    // winner; All's Result deliberately retains the defensive callback array.
    vm.async_set(&value, MULTI_INPUTS, Value::Null)?;
    Ok(())
}

pub(super) fn prepare_continuation(
    vm: &mut Runtime,
    task: ObjectRef,
    antecedent: ObjectRef,
) -> VmResult<()> {
    let value = Value::Object(task);
    if vm.async_i32(&value, MULTI_ARGUMENT, 0)? == 0 {
        return Ok(());
    }
    let argument = vm.async_get(&Value::Object(antecedent), RESULT)?;
    vm.async_set(&value, scheduler::CONTINUATION_ANTECEDENT, argument)?;
    vm.async_set(&value, MULTI_ARGUMENT, Value::I32(0))?;
    Ok(())
}
