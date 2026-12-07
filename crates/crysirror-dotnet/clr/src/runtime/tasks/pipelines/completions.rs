//! Obsolete completion callbacks remain an observable public contract: one
//! scheduler dispatch per batch, registration order, and aggregate failures.
use super::*;
pub(super) const WORK_KIND: i32 = 43;
pub(super) const ON_READER: u32 = 0xfe12_0141;
pub(super) const ON_WRITER: u32 = 0xfe12_0142;

pub(super) fn prepare(
    vm: &mut Runtime,
    pipe: &Value,
    reader_done: bool,
    error: Value,
) -> VmResult<Value> {
    let callbacks = get(vm, pipe, if reader_done { ON_READER } else { ON_WRITER })?;
    if matches!(callbacks, Value::Null) {
        return Ok(Value::Null);
    }
    let work = vm.async_work(WORK_KIND, callbacks, error, Value::Null)?;
    let _work = vm.heap.root(work)?;
    put(vm, &Value::Object(work), POOL_DISPATCH, Value::I32(0))?;
    operations::callback_operation(vm, pipe, !reader_done, Value::Object(work)).map_err(Into::into)
}
pub(super) fn register(
    vm: &mut Runtime,
    pipe: &Value,
    reader: bool,
    callback: Value,
    state: Value,
) -> VmResult<()> {
    if matches!(callback, Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "callback"));
    }
    let key = if reader { ON_WRITER } else { ON_READER };
    let done = number(
        vm,
        pipe,
        if reader {
            core::P_WRITER_DONE
        } else {
            core::P_READER_DONE
        },
    )? != 0;
    let mut values = if done {
        vec![]
    } else {
        vm.async_list(pipe, key)?
    };
    values
        .try_reserve(2)
        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
    values.extend([callback, state]);
    let array = vm.async_array(TypeHandle::builtin(28), values)?;
    let _array = vm.heap.root(array)?;
    if done {
        let error = get(
            vm,
            pipe,
            if reader {
                core::P_WRITER_ERROR
            } else {
                core::P_READER_ERROR
            },
        )?;
        let work = vm.async_work(WORK_KIND, Value::Object(array), error, Value::Null)?;
        let _work = vm.heap.root(work)?;
        put(vm, &Value::Object(work), POOL_DISPATCH, Value::I32(0))?;
        let operation = operations::callback_operation(vm, pipe, reader, Value::Object(work))?;
        let _operation = roots(vm, &operation)?;
        operations::ready(vm, &operation)
    } else {
        put(vm, pipe, key, Value::Object(array)).map_err(Into::into)
    }
}
pub(super) fn execute(vm: &mut Runtime, callbacks: Value, error: Value) -> VmResult<()> {
    let _callbacks = roots(vm, &callbacks)?;
    let _error = roots(vm, &error)?;
    let values = match vm.heap.get(callbacks.as_object()?)? {
        ObjectData::Array { elements, .. } => elements.to_vec(),
        _ => return Err(invalid("Pipe completion callbacks are not an array").into()),
    };
    if values.len() % 2 != 0 {
        return Err(invalid("Pipe completion callback/state pairs are corrupt").into());
    }
    let mut failures = Vec::new();
    let mut failure_roots = Vec::new();
    for pair in values.chunks_exact(2) {
        let outcome = vm.with_exception_boundary(|vm| {
            vm.async_invoke_delegate(pair[0].clone(), vec![error.clone(), pair[1].clone()])
        });
        if let Err(trap) = outcome {
            match vm.normalize_trap(trap) {
                Trap::Exception(error) => {
                    failure_roots.push(vm.heap.root(error)?);
                    failures.push(error);
                }
                error => return Err(error),
            }
        }
    }
    if !failures.is_empty() {
        return Err(Trap::Exception(vm.async_aggregate_many(failures)?));
    }
    Ok(())
}
