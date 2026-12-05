//! Stream Task/ValueTask bridges used by the Pipe adapters. Managed overrides
//! remain virtual. Native file I/O executes on a dedicated worker outside the
//! domain gate; memory streams use their actual immediate operation.
use super::*;

// The base Stream memory overloads await their array overload before copying
// a non-array read destination. The loop state traces both the temporary array
// and the original manager-backed memory across an incomplete Task.
pub(super) const MEMORY_ARRAY_BRIDGE: i32 = 10;

fn rented_bytes(vm: &mut Runtime, count: usize) -> Result<Value> {
    let capacity = if count == 0 {
        0
    } else if count > 1 << 30 {
        count
    } else {
        count.max(16).next_power_of_two()
    };
    let mut values = Vec::new();
    values
        .try_reserve_exact(capacity)
        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
    values.resize(capacity, Value::I32(0));
    Ok(Value::Object(
        vm.make_array(TypeHandle::builtin(5), values)?,
    ))
}

pub(super) fn step(vm: &mut Runtime, state: &Value) -> VmResult<loops::Step> {
    if number(vm, state, loops::STAGE)? == 0 {
        return Ok(loops::Step::Await(get(vm, state, loops::RECEIVER)?, 1));
    }
    if number(vm, state, loops::FLAGS)? == 0 {
        return Ok(loops::Step::Return(Value::Null));
    }
    let result = get(vm, state, loops::VALUE)?.as_i32()?;
    let array = get(vm, state, loops::OTHER_VALUE)?;
    let readonly = vm.async_named_type("System.ReadOnlySpan`1", &[TypeHandle::builtin(5)]);
    let source = vm.span_from_array(&readonly, array, 0, Some(result))?;
    let _source = roots(vm, &source)?;
    let destination = vm.memory_span(&get(vm, state, loops::INPUT)?)?;
    vm.copy_span_values(&source, &destination, false)?;
    Ok(loops::Step::Return(Value::I32(result)))
}

fn immediate_span(vm: &mut Runtime, memory: &Value, read: bool) -> VmResult<Value> {
    if let Some((array, offset, count)) = vm.memory_try_get_array(memory)? {
        let ty = vm.async_named_type(
            if read {
                "System.Span`1"
            } else {
                "System.ReadOnlySpan`1"
            },
            &[TypeHandle::builtin(5)],
        );
        return Ok(vm.span_from_array(&ty, array, offset, Some(count))?);
    }
    vm.memory_span(memory)
}

fn token(vm: &mut Runtime) -> Result<Value> {
    let ty = base::token_type(vm);
    vm.default_value(&ty)
}
fn finish(vm: &mut Runtime, task: ObjectRef, outcome: VmResult<Value>) -> VmResult<()> {
    let outcome = outcome.map_err(|error| vm.normalize_trap(error));
    match outcome {
        Ok(value) => {
            vm.async_complete(task, SUCCEEDED, value, Value::Null)?;
        }
        Err(Trap::Exception(error)) => {
            let _error = vm.heap.root(error)?;
            let actual = vm.value_type(&Value::Object(error))?;
            let oce = vm.builtin_type("System.OperationCanceledException");
            let canceled = vm.type_assignable(&actual, &oce)?;
            if canceled {
                let token = vm.async_exception_token(error)?;
                put(vm, &Value::Object(task), CANCELLATION_TOKEN, token)?;
            }
            vm.async_complete(
                task,
                if canceled { CANCELLED } else { FAULTED },
                Value::Null,
                Value::Object(error),
            )?;
        }
        Err(error) => return Err(error),
    }
    Ok(())
}
fn result_type(read: bool) -> Option<TypeHandle> {
    read.then(|| TypeHandle::builtin(8))
}
fn wrap(vm: &mut Runtime, task: ObjectRef, read: bool, value_task: bool) -> Value {
    if value_task {
        loops::task_value(vm, task, result_type(read))
    } else {
        Value::Object(task)
    }
}
fn canceled(
    vm: &mut Runtime,
    cancellation: Value,
    read: bool,
    value_task: bool,
) -> VmResult<Value> {
    let task = vm.async_new_task(result_type(read))?;
    let _task = vm.heap.root(task)?;
    put(vm, &Value::Object(task), CANCELLATION_TOKEN, cancellation)?;
    vm.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
    Ok(wrap(vm, task, read, value_task))
}
fn immediate(
    vm: &mut Runtime,
    receiver: Value,
    memory: Value,
    cancellation: Value,
    kind: i32,
    value_task: bool,
) -> VmResult<Value> {
    if vm.async_token_cancelled(&cancellation)? {
        return canceled(vm, cancellation, kind == 0, value_task);
    }
    let task = vm.async_new_task(result_type(kind == 0))?;
    let _task = vm.heap.root(task)?;
    let outcome = vm.with_exception_boundary(|vm| -> VmResult<Value> {
        let object = receiver.as_object()?;
        if kind == 2 {
            vm.io_flush_stream(object)?;
            return Ok(Value::Null);
        }
        let span = immediate_span(vm, &memory, kind == 0)?;
        let _span = roots(vm, &span)?;
        let (_, _, _, count) = vm.span_parts(&span)?;
        if kind == 0 {
            let bytes = vm.io_stream_read(object, count as usize)?;
            if !bytes.is_empty() {
                let values = bytes
                    .iter()
                    .map(|byte| Value::I32(i32::from(*byte)))
                    .collect::<Vec<_>>();
                vm.span_write_values(&span, 0, &values)?;
            }
            Ok(Value::I32(bytes.len() as i32))
        } else {
            let values = vm.span_elements(&span)?.1;
            let bytes = values
                .iter()
                .map(|value| value.as_i32().map(|v| v as u8))
                .collect::<Result<Vec<_>>>()?;
            vm.io_stream_write(object, &bytes)?;
            Ok(Value::Null)
        }
    });
    finish(vm, task, outcome)?;
    Ok(wrap(vm, task, kind == 0, value_task))
}
fn native(
    vm: &mut Runtime,
    receiver: Value,
    memory: Value,
    cancellation: Value,
    kind: i32,
    value_task: bool,
    file: bool,
) -> VmResult<Value> {
    if file {
        vm.io_validate_file_operation(receiver.as_object()?, kind)?;
    }
    if vm.async_token_cancelled(&cancellation)? {
        return canceled(vm, cancellation, kind == 0, value_task);
    }
    crate::platform::require_native_threads()?;
    // Capture the owned descriptor before returning: disposing the managed
    // FileStream later must not invalidate an already issued operation.
    let prepared = if file {
        let count = if kind == 2 {
            0
        } else {
            vm.memory_parts(&memory)?.3 as usize
        };
        let bytes = if kind == 1 {
            vm.memory_elements(&memory)?
                .iter()
                .map(|value| value.as_i32().map(|v| v as u8))
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        Some(vm.io_prepare_file_operation(receiver.as_object()?, kind, bytes, count)?)
    } else {
        None
    };
    let task = vm.async_new_task(result_type(kind == 0))?;
    let _task = vm.heap.root(task)?;
    let execution = vm.capture_execution_context()?;
    let _execution = roots(vm, &execution)?;
    let captures = [
        receiver.clone(),
        memory.clone(),
        cancellation.clone(),
        execution.clone(),
        Value::Object(task),
    ];
    let work = move |runtime: &mut Runtime| {
        let outcome = runtime.run_in_execution_context(execution, |vm| {
            let outcome = vm.with_exception_boundary(|vm| {
                if vm.async_token_cancelled(&cancellation)? {
                    let error = vm.async_cancellation_exception(
                        "System.OperationCanceledException",
                        cancellation.clone(),
                        None,
                    )?;
                    return Err(Trap::Exception(error));
                }
                if file {
                    let destination = if kind == 0 {
                        Some(vm.memory_span(&memory)?)
                    } else {
                        None
                    };
                    let _destination = destination
                        .as_ref()
                        .map(|value| roots(vm, value))
                        .transpose()?;
                    let operation =
                        prepared.ok_or_else(|| invalid("missing prepared file operation"))?;
                    let bytes = vm.run_host_io_unlocked(|| operation.run())??;
                    if kind == 0 {
                        if !bytes.is_empty() {
                            let values = bytes
                                .iter()
                                .map(|byte| Value::I32(i32::from(*byte)))
                                .collect::<Vec<_>>();
                            vm.span_write_values(destination.as_ref().unwrap(), 0, &values)?;
                        }
                        return Ok(Value::I32(bytes.len() as i32));
                    }
                    return Ok(Value::Null);
                }
                let stream = vm.builtin_type("System.IO.Stream");
                if kind == 2 {
                    vm.async_interface_call(
                        receiver.clone(),
                        stream,
                        "Flush",
                        &[],
                        TypeHandle::builtin(1),
                        &[],
                    )?;
                    return Ok(Value::Null);
                }
                let (_, array, offset, count) = vm.memory_parts(&memory)?;
                let byte_array =
                    vm.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
                Ok(vm
                    .async_interface_call(
                        receiver.clone(),
                        stream,
                        if kind == 0 { "Read" } else { "Write" },
                        &[byte_array, TypeHandle::builtin(8), TypeHandle::builtin(8)],
                        if kind == 0 {
                            TypeHandle::builtin(8)
                        } else {
                            TypeHandle::builtin(1)
                        },
                        &[array, Value::I32(offset), Value::I32(count)],
                    )?
                    .unwrap_or(Value::Null))
            });
            finish(vm, task, outcome).map_err(|trap| vm.public_error(trap))
        });
        outcome
    };
    if file {
        vm.spawn_background_runtime_worker(".NET Stream I/O", &captures, work)?;
    } else {
        vm.queue_thread_pool(&captures, work)?;
    }
    Ok(wrap(vm, task, kind == 0, value_task))
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let name = vm.base_type_name(&e.owner).ok()?;
    if !matches!(
        name.as_str(),
        "System.IO.Stream"
            | "System.IO.MemoryStream"
            | "System.IO.FileStream"
            | "System.IDisposable"
            | "System.IAsyncDisposable"
    ) {
        return None;
    }
    if !e.signature.has_this || args.is_empty() {
        return None;
    }
    let method = e.name.as_str();
    if !matches!(
        method,
        "ReadAsync"
            | "WriteAsync"
            | "FlushAsync"
            | "DisposeAsync"
            | ".ctor"
            | "Dispose"
            | "Close"
            | "CopyToAsync"
            | "Read"
            | "Write"
    ) {
        return None;
    }
    let actual = vm.value_type(&args[0]).ok()?;
    if name == "System.IDisposable" {
        let stream = vm.builtin_type("System.IO.Stream");
        if method != "Dispose" || !vm.type_assignable(&actual, &stream).ok()? {
            return None;
        }
    }
    let actual_name = vm.base_type_name(&actual).ok()?;
    let memory = matches!(
        actual_name.as_str(),
        "System.IO.MemoryStream"
            | "System.IO.UnmanagedMemoryStreamWrapper"
            | "UnityClr.ManifestResourceStream"
    );
    let file = actual_name == "System.IO.FileStream";
    if actual.is_builtin() && !memory && !file {
        return None;
    }
    if matches!(method, ".ctor" | "Dispose" | "Close")
        && name != "System.IO.Stream"
        && !(method == "Dispose" && name == "System.IDisposable")
    {
        return None;
    }
    if matches!(method, "Dispose" | "Close") && (memory || file) {
        return None;
    }
    if method == "CopyToAsync" {
        return Some(stream_copy::call(vm, e, args));
    }
    if matches!(method, "Read" | "Write") && e.signature.params.len() != 1 {
        return None;
    }
    Some((|| {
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
        let void = TypeHandle::builtin(1);
        if matches!(method, "Read" | "Write") {
            let read = method == "Read";
            let span = vm.async_named_type(
                if read {
                    "System.Span`1"
                } else {
                    "System.ReadOnlySpan`1"
                },
                &[TypeHandle::builtin(5)],
            );
            let output = if read {
                TypeHandle::builtin(8)
            } else {
                void.clone()
            };
            if !shape(vm, e, args, true, 0, &[span], &output) {
                return Err(unsupported(e));
            }
            let (_, _, _, count) = vm.span_parts(&args[1])?;
            let _span = vm.span_root(&args[1])?;
            vm.span_validate(&args[1])?;
            if memory || file {
                if read {
                    let bytes = vm.io_stream_read(args[0].as_object()?, count as usize)?;
                    if !bytes.is_empty() {
                        let values = bytes
                            .iter()
                            .map(|byte| Value::I32(i32::from(*byte)))
                            .collect::<Vec<_>>();
                        vm.span_write_values(&args[1], 0, &values)?;
                    }
                    return Ok(Some(Value::I32(bytes.len() as i32)));
                }
                let bytes = vm
                    .span_elements(&args[1])?
                    .1
                    .iter()
                    .map(|value| value.as_i32().map(|v| v as u8))
                    .collect::<Result<Vec<_>>>()?;
                vm.io_stream_write(args[0].as_object()?, &bytes)?;
                return Ok(None);
            }
            // Stream's base Span overload uses a temporary byte array for
            // its virtual array overload. Only a successful, valid Read
            // copies back; a throwing override cannot partially mutate span.
            let array = rented_bytes(vm, count as usize)?;
            let _array = roots(vm, &array)?;
            if !read {
                let values = vm.span_elements(&args[1])?.1;
                let ObjectData::Array { elements, .. } = vm.heap.get_mut(array.as_object()?)?
                else {
                    return Err(invalid("Stream temporary buffer is not an array").into());
                };
                elements.write_range(0, &values[..count as usize])?;
            }
            let array_type = vm.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
            let stream = vm.builtin_type("System.IO.Stream");
            let result = vm.async_interface_call(
                args[0].clone(),
                stream,
                method,
                &[array_type, TypeHandle::builtin(8), TypeHandle::builtin(8)],
                output,
                &[array.clone(), Value::I32(0), Value::I32(count)],
            )?;
            if read {
                let read_count = result
                    .as_ref()
                    .ok_or_else(|| invalid("Stream.Read returned void"))?
                    .as_i32()?;
                if read_count < 0 || read_count > count {
                    return Err(managed("System.IO.IOException", "Stream was too long.").into());
                }
                let values = vm.array_elements(&array)?;
                vm.span_write_values(&args[1], 0, &values[..read_count as usize])?;
            }
            return Ok(result);
        }
        if method == ".ctor" || method == "Dispose" && params == [TypeHandle::builtin(2)] {
            let expected = if method == ".ctor" {
                vec![]
            } else {
                vec![TypeHandle::builtin(2)]
            };
            if !shape(vm, e, args, true, 0, &expected, &void) {
                return Err(unsupported(e));
            }
            return Ok(None);
        }
        if matches!(method, "Dispose" | "Close" | "DisposeAsync") {
            let vt = vm.builtin_type("System.Threading.Tasks.ValueTask");
            if !shape(
                vm,
                e,
                args,
                true,
                0,
                &[],
                if method == "DisposeAsync" { &vt } else { &void },
            ) {
                return Err(unsupported(e));
            }
            let stream = vm.builtin_type("System.IO.Stream");
            let outcome = vm.with_exception_boundary(|vm| {
                if memory || file {
                    vm.io_close_stream(args[0].as_object()?)?;
                } else {
                    vm.async_interface_call(
                        args[0].clone(),
                        stream,
                        "Dispose",
                        &[TypeHandle::builtin(2)],
                        void,
                        &[Value::I32(1)],
                    )?;
                }
                Ok(Value::Null)
            });
            if method != "DisposeAsync" {
                outcome?;
                return Ok(None);
            }
            return match outcome.map_err(|error| vm.normalize_trap(error)) {
                Ok(_) => vm.default_value(&vt).map(Some).map_err(Into::into),
                Err(Trap::Exception(error)) => {
                    let _error = vm.heap.root(error)?;
                    let task = vm.async_new_task(None)?;
                    let _task = vm.heap.root(task)?;
                    // Stream.DisposeAsync catches Exception and uses FromException;
                    // an OperationCanceledException is faulted here, not canceled.
                    vm.async_complete(task, FAULTED, Value::Null, Value::Object(error))?;
                    Ok(Some(wrap(vm, task, false, true)))
                }
                Err(error) => Err(error),
            };
        }
        let read = method == "ReadAsync";
        let kind = if read {
            0
        } else if method == "WriteAsync" {
            1
        } else {
            2
        };
        let ct = base::token_type(vm);
        let task = vm.async_task_type(result_type(read));
        if kind == 2 {
            if !shape(vm, e, args, true, 0, &params, &task)
                || !(params.is_empty() || params == [ct])
            {
                return Err(unsupported(e));
            }
            let cancellation = if args.len() == 2 {
                args[1].clone()
            } else {
                token(vm)?
            };
            if params.is_empty() && !memory && !file {
                let owner = vm.builtin_type("System.IO.Stream");
                let ct = base::token_type(vm);
                return vm.async_interface_call(
                    args[0].clone(),
                    owner,
                    "FlushAsync",
                    &[ct],
                    task,
                    &[cancellation],
                );
            }
            return if memory {
                immediate(vm, args[0].clone(), Value::Null, cancellation, kind, false)
            } else {
                native(
                    vm,
                    args[0].clone(),
                    Value::Null,
                    cancellation,
                    kind,
                    false,
                    file,
                )
            }
            .map(Some);
        }
        let mem_type = memory_type(vm, !read);
        let vt = if read {
            vm.async_named_type(
                "System.Threading.Tasks.ValueTask`1",
                &[TypeHandle::builtin(8)],
            )
        } else {
            vm.builtin_type("System.Threading.Tasks.ValueTask")
        };
        let byte_array = vm.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
        let integers = [TypeHandle::builtin(8), TypeHandle::builtin(8)];
        let is_memory = params == [mem_type.clone(), ct.clone()];
        let array_params = vec![
            byte_array.clone(),
            integers[0].clone(),
            integers[1].clone(),
            ct.clone(),
        ];
        if is_memory {
            if !shape(vm, e, args, true, 0, &params, &vt) {
                return Err(unsupported(e));
            }
        } else if params == array_params || params == array_params[..3] {
            if !shape(vm, e, args, true, 0, &params, &task) {
                return Err(unsupported(e));
            }
        } else {
            return Err(unsupported(e));
        }
        let cancellation = if is_memory {
            args[2].clone()
        } else if args.len() == 5 {
            args[4].clone()
        } else {
            token(vm)?
        };
        let region = if is_memory {
            args[1].clone()
        } else {
            if matches!(args[1], Value::Null) {
                return Err(vm.completion_parameter_error("System.ArgumentNullException", "buffer"));
            }
            let offset = args[2].as_i32()?;
            let count = args[3].as_i32()?;
            if offset < 0 {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "offset")
                );
            }
            if count < 0 {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "count")
                );
            }
            let length = match vm.heap.get(args[1].as_object()?)? {
                ObjectData::Array { elements, .. } => elements.len(),
                _ => return Err(invalid("Stream buffer is not an array").into()),
            };
            if offset as usize > length || count as usize > length - offset as usize {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "count")
                );
            }
            vm.memory_from_array(
                &mem_type,
                args[1].clone(),
                args[2].as_i32()?,
                Some(args[3].as_i32()?),
            )?
        };
        if memory {
            return immediate(vm, args[0].clone(), region, cancellation, kind, is_memory).map(Some);
        }
        if file {
            return native(
                vm,
                args[0].clone(),
                region,
                cancellation,
                kind,
                is_memory,
                true,
            )
            .map(Some);
        }
        if is_memory || params.len() == 3 {
            let count = vm.memory_parts(&region)?.3;
            let extracted = vm.memory_try_get_array(&region)?;
            let temporary = extracted.is_none();
            let (mut array, offset) = if let Some((array, offset, _)) = extracted {
                (array, offset)
            } else {
                (rented_bytes(vm, count as usize)?, 0)
            };
            if matches!(array, Value::Null) {
                array = Value::Object(vm.make_array(TypeHandle::builtin(5), Vec::new())?);
            }
            let _array = roots(vm, &array)?;
            if temporary && !read {
                let writable = memory_type(vm, false);
                let destination = vm.memory_from_array(&writable, array.clone(), 0, Some(count))?;
                vm.memory_copy(&region, &destination)?;
            }
            let stream = vm.builtin_type("System.IO.Stream");
            let output = vm
                .async_interface_call(
                    args[0].clone(),
                    stream,
                    method,
                    &array_params,
                    task,
                    &[
                        array.clone(),
                        Value::I32(offset),
                        Value::I32(count),
                        cancellation,
                    ],
                )?
                .ok_or_else(|| invalid("Stream async array operation returned void"))?;
            if temporary {
                // Invoke the virtual array overload above before creating the
                // continuation, preserving synchronous override exceptions.
                let cancellation = token(vm)?;
                let task = loops::start(
                    vm,
                    MEMORY_ARRAY_BRIDGE,
                    output,
                    array,
                    region,
                    cancellation,
                    0,
                    i32::from(read),
                    result_type(read),
                )?;
                return Ok(Some(wrap(vm, task, read, true)));
            }
            return Ok(Some(if is_memory {
                wrap(vm, output.as_object()?, read, true)
            } else {
                output
            }));
        }
        let _ = returned;
        native(
            vm,
            args[0].clone(),
            region,
            cancellation,
            kind,
            false,
            false,
        )
        .map(Some)
    })())
}
