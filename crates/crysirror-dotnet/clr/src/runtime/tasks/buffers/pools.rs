//! Array-backed buffer writers and the shared memory pool. Capacity changes are
//! staged before publishing a new backing array; owners have real disposal.
use super::*;

const POOL: &str = "System.Buffers.MemoryPool`1";
const SHARED: &str = "System.Buffers.ArrayMemoryPool`1";
const RENTAL: &str = "System.Buffers.ArrayMemoryPool`1+ArrayMemoryPoolBuffer";
const OWNER: &str = "System.Buffers.IMemoryOwner`1";
const WRITER: &str = "System.Buffers.ArrayBufferWriter`1";
const CONTRACT: &str = "System.Buffers.IBufferWriter`1";
const BUFFER: u32 = 0xfe11_0501;
const WRITTEN: u32 = 0xfe11_0502;
const DISPOSED: u32 = 0xfe11_0503;
const SHARED_INSTANCE: u32 = 0xfe11_0504;
const MAX_ARRAY: i32 = 2147483591;

pub(super) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if ty.generic_args.len() != 1 {
        return vec![];
    }
    match name {
        SHARED => vec![(POOL, (ty.generic_args.clone()).into())],
        POOL => vec![("System.IDisposable", vec![])],
        RENTAL => vec![
            (OWNER, (ty.generic_args.clone()).into()),
            ("System.IDisposable", vec![]),
        ],
        WRITER => vec![(CONTRACT, (ty.generic_args.clone()).into())],
        _ => vec![],
    }
}

fn object(vm: &mut Runtime, ty: TypeHandle, values: &[(u32, Value)]) -> Result<ObjectRef> {
    vm.heap.allocate(ObjectData::Instance {
        ty: ty.clone(),
        fields: values
            .iter()
            .map(|(key, value)| (field(&ty, *key), value.clone()))
            .collect(),
    })
}
fn new_array(vm: &mut Runtime, element: &TypeHandle, count: usize) -> Result<ObjectRef> {
    let value = vm.default_value(element)?;
    vm.heap
        .check_array_allocation_for_type(element, count, 1, &value)?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
    values.resize(count, value);
    vm.async_array(element.clone(), values)
}
fn array(vm: &Runtime, object: &Value) -> Result<Value> {
    vm.async_get(object, BUFFER)
}
fn capacity(vm: &Runtime, value: &Value) -> Result<i32> {
    let value = array(vm, value)?;
    if matches!(value, Value::Null) {
        return Ok(0);
    }
    let ObjectData::Array { elements, .. } = vm.heap.get(value.as_object()?)? else {
        return Err(invalid("buffer writer backing storage is not an array"));
    };
    i32::try_from(elements.len()).map_err(|_| invalid("buffer writer capacity exceeds Int32"))
}
fn range(vm: &mut Runtime, name: &str) -> Trap {
    vm.completion_parameter_error("System.ArgumentException", name)
}
fn view_of(
    vm: &mut Runtime,
    object: &Value,
    element: &TypeHandle,
    written: bool,
    span: bool,
) -> Result<Value> {
    let count = vm.async_i32(object, WRITTEN, 0)?;
    let cap = capacity(vm, object)?;
    let (start, length) = if written {
        (0, count)
    } else {
        (count, cap - count)
    };
    let name = if span {
        if written {
            "System.ReadOnlySpan`1"
        } else {
            "System.Span`1"
        }
    } else if written {
        READ_ONLY
    } else {
        MEMORY
    };
    let ty = vm.async_named_type(name, std::slice::from_ref(element));
    if span {
        vm.span_from_array(&ty, array(vm, object)?, start, Some(length))
    } else {
        vm.memory_from_array(&ty, array(vm, object)?, start, Some(length))
    }
}

fn ensure(vm: &mut Runtime, object: &Value, element: &TypeHandle, hint: i32) -> VmResult<()> {
    if hint < 0 {
        return Err(managed("System.ArgumentException", "sizeHint cannot be negative").into());
    }
    let hint = hint.max(1);
    let count = vm.async_i32(object, WRITTEN, 0)?;
    let cap = capacity(vm, object)?;
    if hint <= cap - count {
        return Ok(());
    }
    let additional = hint.max(cap).max(if cap == 0 { 256 } else { 0 });
    let next = (cap as i64 + additional as i64).max(count as i64 + hint as i64);
    if next > MAX_ARRAY as i64 {
        return Err(managed(
            "System.OutOfMemoryException",
            "array buffer writer capacity overflow",
        )
        .into());
    }
    let old = array(vm, object)?;
    let _old = if let Value::Object(o) = old {
        Some(vm.heap.root(o)?)
    } else {
        None
    };
    let new = new_array(vm, element, next as usize)?;
    let _new = vm.heap.root(new)?;
    if count != 0 {
        let ObjectData::Array { elements, .. } = vm.heap.get(old.as_object()?)? else {
            return Err(invalid("buffer writer backing storage").into());
        };
        let values = elements.slice_vec(..count as usize)?;
        vm.heap.mutate_data(new, |data| {
            let ObjectData::Array { elements, .. } = data else {
                return Err(invalid("new buffer storage"));
            };
            elements.write_range(0, &values)?;
            Ok(())
        })?;
    }
    vm.async_set(object, BUFFER, Value::Object(new))?;
    Ok(())
}

fn default_count(vm: &mut Runtime, element: &TypeHandle) -> Result<i32> {
    let storage = vm
        .enum_storage_type(element)?
        .unwrap_or_else(|| element.clone());
    let width = if !vm.is_value_type(&storage)? {
        std::mem::size_of::<usize>()
    } else {
        match vm.base_type_name(&storage)?.as_str() {
            "System.Boolean" | "System.Byte" | "System.SByte" => 1,
            "System.Char" | "System.Int16" | "System.UInt16" | "System.Half" => 2,
            "System.Int32" | "System.UInt32" | "System.Single" => 4,
            "System.Int64" | "System.UInt64" | "System.Double" => 8,
            "System.Int128" | "System.UInt128" | "System.Decimal" => 16,
            "System.IntPtr" | "System.UIntPtr" => std::mem::size_of::<usize>(),
            _ => 1,
        }
    };
    // Rent(-1) does not promise a particular default capacity. Unknown managed
    // structs receive a conservative element count without inventing their ABI.
    Ok((4096 / width.max(1)).max(1) as i32)
}

pub(super) fn shared(vm: &mut Runtime, element: &TypeHandle) -> Result<Value> {
    let ty = vm.async_named_type(POOL, std::slice::from_ref(element));
    let key = field(&ty, SHARED_INSTANCE);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    let actual = vm.async_named_type(SHARED, std::slice::from_ref(element));
    let object = object(vm, actual, &[])?;
    let value = Value::Object(object);
    vm.statics.insert(key, value.clone());
    Ok(value)
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> Option<VmResult<Option<Value>>> {
    let actual = if e.signature.has_this && !args.is_empty() {
        vm.value_type(&args[0]).ok()
    } else {
        None
    };
    let actual_name = actual.as_ref().and_then(|ty| vm.base_type_name(ty).ok());
    if name == CONTRACT && actual_name.as_deref() != Some(WRITER) {
        return None;
    }
    let interface = name == "System.IDisposable"
        && e.name == "Dispose"
        && actual_name
            .as_deref()
            .is_some_and(|n| n == RENTAL || n == SHARED);
    if !matches!(name, POOL | OWNER | WRITER | CONTRACT | SHARED | RENTAL) && !interface {
        return None;
    }
    Some(invoke(
        vm,
        e,
        args,
        name,
        actual.as_ref(),
        actual_name.as_deref(),
    ))
}

fn invoke(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
    actual: Option<&TypeHandle>,
    actual_name: Option<&str>,
) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() {
        return Err(unsupported(e));
    }
    let element = if name == "System.IDisposable" {
        actual.and_then(|ty| ty.generic_args.first()).cloned()
    } else {
        e.owner.generic_args.first().cloned()
    }
    .ok_or_else(|| unsupported(e))?;
    if name != "System.IDisposable" && e.owner.generic_args.len() != 1 {
        return Err(unsupported(e));
    }
    let void = TypeHandle::builtin(1);
    let integer = TypeHandle::builtin(8);
    let memory = vm.async_named_type(MEMORY, std::slice::from_ref(&element));
    let readonly = vm.async_named_type(READ_ONLY, std::slice::from_ref(&element));
    let span = vm.async_named_type("System.Span`1", std::slice::from_ref(&element));
    let readspan = vm.async_named_type("System.ReadOnlySpan`1", std::slice::from_ref(&element));
    let pool = vm.async_named_type(POOL, std::slice::from_ref(&element));
    let owner = vm.async_named_type(OWNER, std::slice::from_ref(&element));
    if matches!(name, POOL | SHARED) {
        let (instance, params, result) = match e.name.as_str() {
            "get_Shared" => (false, vec![], pool.clone()),
            ".ctor" | "Dispose" => (true, vec![], void.clone()),
            "get_MaxBufferSize" => (true, vec![], integer.clone()),
            "Rent" => (true, vec![integer.clone()], owner),
            _ => return Err(unsupported(e)),
        };
        if !shape(vm, e, args, instance, 0, &params, &result) {
            return Err(unsupported(e));
        }
        match e.name.as_str() {
            "get_Shared" => return shared(vm, &element).map(Some).map_err(Into::into),
            ".ctor" => return Ok(None),
            "Dispose" => {
                if actual_name != Some(SHARED) {
                    vm.async_interface_call(
                        args[0].clone(),
                        pool,
                        "Dispose",
                        &[TypeHandle::builtin(2)],
                        void.clone(),
                        &[Value::I32(1)],
                    )?;
                }
                let gc = ExternalMethod {
                    owner: vm.builtin_type("System.GC"),
                    name: "SuppressFinalize".into(),
                    signature: MethodSig {
                        has_this: false,
                        explicit_this: false,
                        calling_convention: 0,
                        generic_arity: 0,
                        params: vec![TypeSig::Object],
                        return_type: TypeSig::Void,
                        sentinel: None,
                    },
                    assembly: usize::MAX,
                    method_args: vec![],
                    method_token: None,
                };
                vm.gc_call(&gc, &[args[0].clone()])?;
                return Ok(None);
            }
            _ if actual_name != Some(SHARED) => return Err(unsupported(e)),
            "get_MaxBufferSize" => return Ok(Some(Value::I32(MAX_ARRAY))),
            "Rent" => {
                let requested = args[1].as_i32()?;
                if requested < -1 || requested > MAX_ARRAY {
                    return Err(vm.completion_parameter_error(
                        "System.ArgumentOutOfRangeException",
                        "minimumBufferSize",
                    ));
                }
                let minimum = if requested < 0 {
                    default_count(vm, &element)?
                } else {
                    requested
                } as usize;
                let count = if minimum == 0 {
                    0
                } else if minimum > 1 << 30 {
                    minimum
                } else {
                    minimum.max(16).next_power_of_two()
                };
                let array = if count == 0 {
                    vm.arr_empty(&element)?.as_object()?
                } else {
                    new_array(vm, &element, count)?
                };
                let _array = vm.heap.root(array)?;
                let ty = vm.async_named_type(RENTAL, std::slice::from_ref(&element));
                let rental = object(
                    vm,
                    ty,
                    &[(BUFFER, Value::Object(array)), (DISPOSED, Value::I32(0))],
                )?;
                return Ok(Some(Value::Object(rental)));
            }
            _ => return Err(unsupported(e)),
        }
    }
    if actual_name == Some(RENTAL) {
        let result = if e.name == "get_Memory" {
            memory
        } else if e.name == "Dispose" {
            void
        } else {
            return Err(unsupported(e));
        };
        if !shape(vm, e, args, true, 0, &[], &result) {
            return Err(unsupported(e));
        }
        if e.name == "Dispose" {
            vm.async_set(&args[0], DISPOSED, Value::I32(1))?;
            vm.async_set(&args[0], BUFFER, Value::Null)?;
            return Ok(None);
        }
        if vm.async_i32(&args[0], DISPOSED, 0)? != 0 {
            return Err(managed(
                "System.ObjectDisposedException",
                "The memory owner has been disposed.",
            )
            .into());
        }
        return Ok(Some(vm.memory_from_array(
            &result,
            array(vm, &args[0])?,
            0,
            None,
        )?));
    }
    if name == "System.IDisposable" && actual_name == Some(SHARED) {
        if !shape(vm, e, args, true, 0, &[], &void) {
            return Err(unsupported(e));
        }
        return Ok(None);
    }
    if name != WRITER && actual_name != Some(WRITER) {
        return Err(unsupported(e));
    }
    let params = e
        .signature
        .params
        .iter()
        .map(|sig| vm.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    let result = match (e.name.as_str(), params.as_slice()) {
        (".ctor", []) | ("Clear" | "ResetWrittenCount", []) => void.clone(),
        (".ctor" | "Advance", [a]) if *a == integer => void.clone(),
        ("get_Capacity" | "get_FreeCapacity" | "get_WrittenCount", []) => integer.clone(),
        ("get_WrittenMemory", []) => readonly,
        ("get_WrittenSpan", []) => readspan,
        ("GetMemory", [a]) if *a == integer => memory,
        ("GetSpan", [a]) if *a == integer => span,
        _ => return Err(unsupported(e)),
    };
    if !shape(vm, e, args, true, 0, &params, &result) {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        ".ctor" => {
            let count = if args.len() == 1 {
                0
            } else {
                let count = args[1].as_i32()?;
                if count <= 0 {
                    return Err(range(vm, "initialCapacity"));
                }
                count
            };
            let backing = if count == 0 {
                vm.arr_empty(&element)?
            } else {
                Value::Object(new_array(vm, &element, count as usize)?)
            };
            vm.async_set(&args[0], BUFFER, backing)?;
            vm.async_set(&args[0], WRITTEN, Value::I32(0))?;
            Ok(None)
        }
        "get_Capacity" => Ok(Some(Value::I32(capacity(vm, &args[0])?))),
        "get_FreeCapacity" => Ok(Some(Value::I32(
            capacity(vm, &args[0])? - vm.async_i32(&args[0], WRITTEN, 0)?,
        ))),
        "get_WrittenCount" => Ok(Some(Value::I32(vm.async_i32(&args[0], WRITTEN, 0)?))),
        "get_WrittenMemory" | "get_WrittenSpan" => {
            view_of(vm, &args[0], &element, true, e.name == "get_WrittenSpan")
                .map(Some)
                .map_err(Into::into)
        }
        "GetMemory" | "GetSpan" => {
            ensure(vm, &args[0], &element, args[1].as_i32()?)?;
            view_of(vm, &args[0], &element, false, e.name == "GetSpan")
                .map(Some)
                .map_err(Into::into)
        }
        "Advance" => {
            let count = args[1].as_i32()?;
            if count < 0 {
                return Err(range(vm, "count"));
            }
            let used = vm.async_i32(&args[0], WRITTEN, 0)?;
            if count > capacity(vm, &args[0])? - used {
                return Err(managed(
                    "System.InvalidOperationException",
                    "Cannot advance past the end of the buffer.",
                )
                .into());
            }
            vm.async_set(&args[0], WRITTEN, Value::I32(used + count))?;
            Ok(None)
        }
        "Clear" | "ResetWrittenCount" => {
            let used = vm.async_i32(&args[0], WRITTEN, 0)?;
            if e.name == "Clear" && used != 0 {
                let value = vm.default_value(&element)?;
                let backing = array(vm, &args[0])?.as_object()?;
                vm.heap.mutate_data(backing, |data| {
                    let ObjectData::Array { elements, .. } = data else {
                        return Err(invalid("buffer backing storage"));
                    };
                    elements.fill(0, used as usize, &value)?;
                    Ok(())
                })?;
            }
            vm.async_set(&args[0], WRITTEN, Value::I32(0))?;
            Ok(None)
        }
        _ => Err(unsupported(e)),
    }
}
