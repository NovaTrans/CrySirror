//! GC-traced byte pipelines and source-backed asynchronous operations.
use super::buffers::{shape, write_value};
use super::*;
mod adapters;
mod as_stream;
mod base;
mod completions;
mod core;
mod crypto_stream;
mod loops;
mod operations;
mod options;
mod sequence_reader;
mod stream_bridge;
mod stream_copy;

const PIPE: &str = "System.IO.Pipelines.Pipe";
const OPTIONS: &str = "System.IO.Pipelines.PipeOptions";
const READER: &str = "System.IO.Pipelines.PipeReader";
const WRITER: &str = "System.IO.Pipelines.PipeWriter";
const SCHEDULER: &str = "System.IO.Pipelines.PipeScheduler";
const INLINE: &str = "System.IO.Pipelines.InlineScheduler";
const POOL_SCHEDULER: &str = "System.IO.Pipelines.ThreadPoolScheduler";
const READ_RESULT: &str = "System.IO.Pipelines.ReadResult";
const FLUSH_RESULT: &str = "System.IO.Pipelines.FlushResult";
const STREAM_READER_OPTIONS: &str = "System.IO.Pipelines.StreamPipeReaderOptions";
const STREAM_WRITER_OPTIONS: &str = "System.IO.Pipelines.StreamPipeWriterOptions";
const PIPE_READER: &str = "System.IO.Pipelines.Pipe+DefaultPipeReader";
const PIPE_WRITER: &str = "System.IO.Pipelines.Pipe+DefaultPipeWriter";
const SEGMENT: &str = "System.IO.Pipelines.BufferSegment";
const SEQUENCE_READER: &str = "System.IO.Pipelines.SequencePipeReader";

const O_POOL: u32 = 0xfe12_0001;
const O_READER: u32 = 0xfe12_0002;
const O_WRITER: u32 = 0xfe12_0003;
const O_PAUSE: u32 = 0xfe12_0004;
const O_RESUME: u32 = 0xfe12_0005;
const O_MINIMUM: u32 = 0xfe12_0006;
const O_SYNC: u32 = 0xfe12_0007;
const O_LEAVE: u32 = 0xfe12_0008;
const O_ZERO: u32 = 0xfe12_0009;
const O_READ_MIN: u32 = 0xfe12_000a;
const SINGLETON: u32 = 0xfe12_000f;
const R_BUFFER: u32 = 0xfe12_0011;
const R_CANCELED: u32 = 0xfe12_0012;
const R_COMPLETE: u32 = 0xfe12_0013;

fn invalid_operation(message: &str) -> Trap {
    managed("System.InvalidOperationException", message).into()
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("Pipelines signature {} {:?}", e.name, e.signature)).into()
}
fn get(vm: &Runtime, owner: &Value, field: u32) -> Result<Value> {
    vm.async_get(owner, field)
}
fn put(vm: &mut Runtime, owner: &Value, field: u32, value: Value) -> Result<()> {
    let receiver = vm.deref(owner)?;
    if let Value::Object(object) = receiver {
        vm.heap.mutate_data(object, |data| {
            let ObjectData::Instance { ty, fields } = data else {
                return Err(invalid("Pipe state is not an instance"));
            };
            fields
                .try_reserve(usize::from(!fields.contains_key(&super::field(ty, field))))
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            fields.insert(super::field(ty, field), value);
            Ok(())
        })
    } else {
        vm.async_set(owner, field, value)
    }
}
fn number(vm: &Runtime, owner: &Value, field: u32) -> Result<i32> {
    vm.async_i32(owner, field, 0)
}
fn wide(vm: &Runtime, owner: &Value, field: u32) -> Result<i64> {
    match get(vm, owner, field)? {
        Value::Null => Ok(0),
        value => value.as_i64(),
    }
}
fn object(vm: &mut Runtime, ty: TypeHandle, values: &[(u32, Value)]) -> Result<Value> {
    Ok(Value::Object(
        vm.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: values
                .iter()
                .map(|(key, value)| (field(&ty, *key), value.clone()))
                .collect(),
        })?,
    ))
}
fn roots(vm: &Runtime, value: &Value) -> Result<Vec<RootedObject>> {
    let mut objects = Vec::new();
    value.visit_object_refs(|object| objects.push(object));
    objects
        .into_iter()
        .map(|object| vm.heap.root(object))
        .collect()
}
fn sequence_type(vm: &mut Runtime) -> TypeHandle {
    vm.async_named_type(
        "System.Buffers.ReadOnlySequence`1",
        &[TypeHandle::builtin(5)],
    )
}
fn memory_type(vm: &mut Runtime, readonly: bool) -> TypeHandle {
    vm.async_named_type(
        if readonly {
            "System.ReadOnlyMemory`1"
        } else {
            "System.Memory`1"
        },
        &[TypeHandle::builtin(5)],
    )
}
fn value_task(vm: &mut Runtime, result: TypeHandle, value: Value) -> Value {
    let ty = vm.async_named_type("System.Threading.Tasks.ValueTask`1", &[result]);
    vm.async_struct(ty, &[(RESULT, value)])
}
fn read_result(vm: &mut Runtime, sequence: Value, canceled: bool, complete: bool) -> Value {
    let ty = vm.builtin_type(READ_RESULT);
    vm.async_struct(
        ty,
        &[
            (R_BUFFER, sequence),
            (R_CANCELED, Value::I32(i32::from(canceled))),
            (R_COMPLETE, Value::I32(i32::from(complete))),
        ],
    )
}
fn flush_result(vm: &mut Runtime, canceled: bool, complete: bool) -> Value {
    let ty = vm.builtin_type(FLUSH_RESULT);
    vm.async_struct(
        ty,
        &[
            (R_CANCELED, Value::I32(i32::from(canceled))),
            (R_COMPLETE, Value::I32(i32::from(complete))),
        ],
    )
}

pub(super) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    match name {
        INLINE | POOL_SCHEDULER => vec![(SCHEDULER, vec![])],
        PIPE_READER | SEQUENCE_READER | adapters::STREAM_READER => vec![(READER, vec![])],
        PIPE_WRITER | adapters::STREAM_WRITER => vec![(WRITER, vec![])],
        as_stream::READER_STREAM | as_stream::WRITER_STREAM => vec![("System.IO.Stream", vec![])],
        as_stream::APM_RESULT | crypto_stream::APM_RESULT => vec![("System.IAsyncResult", vec![])],
        WRITER => vec![(
            "System.Buffers.IBufferWriter`1",
            vec![TypeHandle::builtin(5)],
        )],
        SEGMENT => vec![(
            "System.Buffers.ReadOnlySequenceSegment`1",
            vec![TypeHandle::builtin(5)],
        )],
        operations::SOURCE_TYPE if ty.generic_args.len() == 1 => vec![(
            "System.Threading.Tasks.Sources.IValueTaskSource`1",
            (ty.generic_args.clone()).into(),
        )],
        _ => vec![],
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let name = vm.base_type_name(&e.owner).ok()?;
    let actual = if e.signature.has_this && !args.is_empty() {
        vm.value_type(&args[0])
            .ok()
            .and_then(|ty| vm.base_type_name(&ty).ok())
    } else {
        None
    };
    let source = actual.as_deref() == Some(operations::SOURCE_TYPE);
    if matches!(
        actual.as_deref(),
        Some(as_stream::READER_STREAM | as_stream::WRITER_STREAM)
    ) && matches!(
        name.as_str(),
        "System.IO.Stream" | "System.IDisposable" | "System.IAsyncDisposable"
    ) {
        return Some(as_stream::call(
            vm,
            e,
            args,
            actual.as_deref() == Some(as_stream::READER_STREAM),
        ));
    }
    if matches!(
        actual.as_deref(),
        Some(as_stream::APM_RESULT | crypto_stream::APM_RESULT)
    ) && name == "System.IAsyncResult"
    {
        return Some(as_stream::apm_call(vm, e, args));
    }
    let buffer_writer = if name == "System.Buffers.IBufferWriter`1"
        && e.owner.generic_args == [TypeHandle::builtin(5)]
        && !args.is_empty()
    {
        let actual_type = vm.value_type(&args[0]).ok()?;
        let writer = vm.builtin_type(WRITER);
        vm.type_assignable(&actual_type, &writer).ok()?
    } else {
        false
    };
    if !name.starts_with("System.IO.Pipelines.") && !source && !buffer_writer {
        return None;
    }
    Some((|| {
        if !e.owner.is_builtin() || !source && !buffer_writer && !e.owner.generic_args.is_empty() {
            return Err(unsupported(e));
        }
        let params = e
            .signature
            .params
            .iter()
            .map(|sig| vm.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args))
            .collect::<Result<Vec<_>>>()?;
        let returned = vm.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &e.method_args,
        )?;
        if source {
            return operations::call(vm, e, args, &params, &returned);
        }
        if buffer_writer
            && !matches!(
                actual.as_deref(),
                Some(PIPE_WRITER | adapters::STREAM_WRITER)
            )
        {
            if !matches!(e.name.as_str(), "GetMemory" | "GetSpan" | "Advance") {
                return Err(unsupported(e));
            }
            base::validate(vm, e, args, false, &params, &returned)?;
            return base::invoke(
                vm,
                args[0].clone(),
                false,
                &e.name,
                &params,
                returned,
                &args[1..],
            )
            .map(|value| {
                if matches!(value, Value::Null) {
                    None
                } else {
                    Some(value)
                }
            });
        }
        if matches!(
            name.as_str(),
            OPTIONS
                | STREAM_READER_OPTIONS
                | STREAM_WRITER_OPTIONS
                | SCHEDULER
                | INLINE
                | POOL_SCHEDULER
        ) {
            return options::call(vm, e, args, &name, &params, &returned);
        }
        if matches!(name.as_str(), READ_RESULT | FLUSH_RESULT) {
            return results(vm, e, args, &name, &params, &returned);
        }
        if name == READER && e.name == "Create" && !e.signature.has_this {
            let sequence = sequence_type(vm);
            let result = vm.builtin_type(READER);
            if shape(vm, e, args, false, 0, &[sequence], &result) {
                return sequence_reader::create(vm, args[0].clone())
                    .map(Some)
                    .map_err(Into::into);
            }
        }
        if matches!(name.as_str(), READER | WRITER) && e.name == "Create" && !e.signature.has_this {
            let stream = vm.builtin_type("System.IO.Stream");
            let options = vm.builtin_type(if name == READER {
                STREAM_READER_OPTIONS
            } else {
                STREAM_WRITER_OPTIONS
            });
            let result = vm.builtin_type(&name);
            if !shape(vm, e, args, false, 0, &[stream, options], &result) {
                return Err(unsupported(e));
            }
            return adapters::create(vm, args[0].clone(), args[1].clone(), name == READER)
                .map(Some);
        }
        if name == "System.IO.Pipelines.StreamPipeExtensions" && e.name == "CopyToAsync" {
            let stream = vm.builtin_type("System.IO.Stream");
            let writer = vm.builtin_type(WRITER);
            let token = base::token_type(vm);
            let task = vm.builtin_type("System.Threading.Tasks.Task");
            if !shape(
                vm,
                e,
                args,
                false,
                0,
                &[stream.clone(), writer, token.clone()],
                &task,
            ) {
                return Err(unsupported(e));
            }
            for (value, name) in [(&args[0], "source"), (&args[1], "destination")] {
                if matches!(value, Value::Null) {
                    return Err(vm.completion_parameter_error("System.ArgumentNullException", name));
                }
            }
            if vm.async_token_cancelled(&args[2])? {
                return base::canceled_task(vm, args[2].clone()).map(Some);
            }
            return base::invoke(
                vm,
                args[1].clone(),
                false,
                "CopyFromAsync",
                &[stream, token],
                task,
                &[args[0].clone(), args[2].clone()],
            )
            .map(Some);
        }
        if actual.as_deref() == Some(SEQUENCE_READER) {
            return sequence_reader::call(vm, e, args, &params, &returned);
        }
        if matches!(
            actual.as_deref(),
            Some(adapters::STREAM_READER | adapters::STREAM_WRITER)
        ) {
            return adapters::call(
                vm,
                e,
                args,
                actual.as_deref() == Some(adapters::STREAM_READER),
                &params,
                &returned,
            );
        }
        if e.signature.has_this && matches!(name.as_str(), READER | WRITER) && e.name != ".ctor" {
            if matches!(
                e.name.as_str(),
                "AsStream" | "CopyToAsync" | "CopyFromAsync"
            ) || !matches!(actual.as_deref(), Some(PIPE_READER | PIPE_WRITER))
            {
                return base::call(vm, e, args, name == READER, &params, &returned);
            }
        }
        core::call(vm, e, args, &name, &params, &returned)
    })())
}

pub(super) const CANCEL_OPERATION: i32 = operations::CANCEL_OPERATION;
pub(super) fn cancel(vm: &mut Runtime, value: Value) -> VmResult<()> {
    operations::cancel(vm, value)
}
pub(super) const COMPLETION_CALLBACKS: i32 = completions::WORK_KIND;
pub(super) const RESUME_LOOP: i32 = loops::WORK_KIND;
pub(super) fn resume_loop(vm: &mut Runtime, state: Value) -> VmResult<()> {
    loops::resume(vm, state)
}

impl Runtime {
    pub(in crate::runtime) fn crypto_stream_async_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[String],
        returned: &str,
    ) -> Option<VmResult<Option<Value>>> {
        crypto_stream::call(self, e, args, parameters, returned)
    }

    pub(in crate::runtime) fn io_async_bridge_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        stream_bridge::call(self, e, args)
    }
}
pub(super) fn execute_callbacks(vm: &mut Runtime, callbacks: Value, error: Value) -> VmResult<()> {
    completions::execute(vm, callbacks, error)
}

fn results(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
    params: &[TypeHandle],
    returned: &TypeHandle,
) -> VmResult<Option<Value>> {
    let boolean = TypeHandle::builtin(2);
    let void = TypeHandle::builtin(1);
    let sequence = sequence_type(vm);
    let valid = match e.name.as_str() {
        ".ctor" if name == READ_RESULT => {
            params == [sequence.clone(), boolean.clone(), boolean.clone()] && *returned == void
        }
        ".ctor" => params == [boolean.clone(), boolean.clone()] && *returned == void,
        "get_IsCanceled" | "get_IsCompleted" => params.is_empty() && *returned == boolean,
        "get_Buffer" => name == READ_RESULT && params.is_empty() && *returned == sequence,
        _ => false,
    };
    if !valid || !shape(vm, e, args, true, 0, params, returned) {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        ".ctor" => {
            let value = if name == READ_RESULT {
                read_result(
                    vm,
                    args[1].clone(),
                    args[2].as_i32()? != 0,
                    args[3].as_i32()? != 0,
                )
            } else {
                flush_result(vm, args[1].as_i32()? != 0, args[2].as_i32()? != 0)
            };
            write_value(vm, &args[0], value)?;
            Ok(None)
        }
        "get_Buffer" => {
            let value = get(vm, &args[0], R_BUFFER)?;
            Ok(Some(if matches!(value, Value::Null) {
                vm.default_value(&sequence)?
            } else {
                value
            }))
        }
        _ => Ok(Some(Value::I32(number(
            vm,
            &args[0],
            if e.name == "get_IsCanceled" {
                R_CANCELED
            } else {
                R_COMPLETE
            },
        )?))),
    }
}

pub(super) const APM_CALLBACK: i32 = as_stream::APM_CALLBACK;
pub(super) fn apm_callback(vm: &mut Runtime, work: &Value) -> VmResult<()> {
    as_stream::callback(vm, work)
}
