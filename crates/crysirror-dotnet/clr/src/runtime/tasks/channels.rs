//! Channels with GC-traced FIFO storage and suspended Task-backed ValueTasks.
//! No reader or writer occupies a worker while waiting. The domain gate owns
//! queue commits; managed continuations and drop callbacks run after commits.
use super::*;

mod enumeration;
mod exceptions;
mod operations;
#[cfg(test)]
mod tests;

pub(super) const CANCEL_OPERATION: i32 = 40;
pub(super) const RESUME_LOOP: i32 = 41;

const CHANNEL: &str = "System.Threading.Channels.Channel";
const CHANNEL1: &str = "System.Threading.Channels.Channel`1";
const CHANNEL2: &str = "System.Threading.Channels.Channel`2";
const READER: &str = "System.Threading.Channels.ChannelReader`1";
const WRITER: &str = "System.Threading.Channels.ChannelWriter`1";
const OPTIONS: &str = "System.Threading.Channels.ChannelOptions";
const BOUNDED_OPTIONS: &str = "System.Threading.Channels.BoundedChannelOptions";
const UNBOUNDED_OPTIONS: &str = "System.Threading.Channels.UnboundedChannelOptions";
const FULL_MODE: &str = "System.Threading.Channels.BoundedChannelFullMode";
const CLOSED_EXCEPTION: &str = "System.Threading.Channels.ChannelClosedException";
const BOUNDED: &str = "System.Threading.Channels.BoundedChannel`1";
const UNBOUNDED: &str = "System.Threading.Channels.UnboundedChannel`1";
const SINGLE: &str = "System.Threading.Channels.SingleConsumerUnboundedChannel`1";
const BOUNDED_READER: &str = "System.Threading.Channels.BoundedChannel`1+BoundedChannelReader";
const BOUNDED_WRITER: &str = "System.Threading.Channels.BoundedChannel`1+BoundedChannelWriter";
const UNBOUNDED_READER: &str =
    "System.Threading.Channels.UnboundedChannel`1+UnboundedChannelReader";
const UNBOUNDED_WRITER: &str =
    "System.Threading.Channels.UnboundedChannel`1+UnboundedChannelWriter";
const SINGLE_READER: &str =
    "System.Threading.Channels.SingleConsumerUnboundedChannel`1+UnboundedChannelReader";
const SINGLE_WRITER: &str =
    "System.Threading.Channels.SingleConsumerUnboundedChannel`1+UnboundedChannelWriter";
const ITERATOR: &str = "UnityClr.ChannelReadAll`1";
const LOOP: &str = "UnityClr.ChannelAsyncLoop`1";

const CH_READER: u32 = 0xfe10_0001;
const CH_WRITER: u32 = 0xfe10_0002;
const CH_CAPACITY: u32 = 0xfe10_0003;
const CH_MODE: u32 = 0xfe10_0004;
const CH_SINGLE_READER: u32 = 0xfe10_0005;
const CH_SINGLE_WRITER: u32 = 0xfe10_0006;
const CH_ALLOW_SYNC: u32 = 0xfe10_0007;
const CH_DROPPED: u32 = 0xfe10_0008;
const CH_CLOSED: u32 = 0xfe10_0009;
const CH_ERROR: u32 = 0xfe10_000a;
const CH_COMPLETION: u32 = 0xfe10_000b;
const CH_COUNT: u32 = 0xfe10_000c;
const CH_HEAD: u32 = 0xfe10_000d;
const CH_TAIL: u32 = 0xfe10_000e;
const CH_OWNER: u32 = 0xfe10_000f;
const CH_VALUE: u32 = 0xfe10_0010;
const CH_NEXT: u32 = 0xfe10_0011;
const CH_PREV: u32 = 0xfe10_0012;
const CH_KIND: u32 = 0xfe10_0013;
const CH_PHASE: u32 = 0xfe10_0014;
const CH_TOKEN: u32 = 0xfe10_0015;
const CH_KEEPALIVE: u32 = 0xfe10_0016;
const CH_NEVER: u32 = 0xfe10_0017;
const CH_WAIT_BASE: u32 = 0xfe10_0020;

const READ: i32 = 0;
const WRITE: i32 = 1;
const WAIT_READ: i32 = 2;
const WAIT_WRITE: i32 = 3;

fn charge(vm: &mut Runtime, amount: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(amount as u64)
        .ok_or_else(|| Error::ResourceLimit("channel execution budget overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit(
            "channel execution budget exhausted".into(),
        ));
    }
    Ok(())
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("channel signature {} {:?}", e.name, e.signature)).into()
}

fn shape(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    instance: bool,
    arity: usize,
    parameters: &[TypeHandle],
    returned: &TypeHandle,
) -> bool {
    // The existing async interface bridge uses an internal substitution vector
    // instead of inventing guest TypeRefs. It is never a public MemberRef.
    if e.assembly == usize::MAX
        && e.method_token.is_none()
        && arity == 0
        && e.signature.generic_arity == 0
        && !e.method_args.is_empty()
    {
        return e.signature.has_this == instance
            && !e.signature.explicit_this
            && e.signature.calling_convention == 0
            && e.signature.sentinel.is_none()
            && args.len() == parameters.len() + usize::from(instance)
            && e.signature.params
                == (0..parameters.len())
                    .map(|i| TypeSig::MVar(i as u32))
                    .collect::<Vec<_>>()
            && e.signature.return_type == TypeSig::MVar(parameters.len() as u32)
            && e.method_args
                == parameters
                    .iter()
                    .cloned()
                    .chain(std::iter::once(returned.clone()))
                    .collect::<Vec<_>>();
    }
    vm.async_signature_shape(e, args, instance, arity, parameters, returned)
}

fn get(vm: &Runtime, object: ObjectRef, key: u32) -> Result<Value> {
    vm.async_get(&Value::Object(object), key)
}
fn put(vm: &mut Runtime, object: ObjectRef, key: u32, value: Value) -> Result<()> {
    vm.async_set(&Value::Object(object), key, value)
}
fn number(vm: &Runtime, object: ObjectRef, key: u32) -> Result<i32> {
    vm.async_i32(&Value::Object(object), key, 0)
}
fn link(vm: &Runtime, object: ObjectRef, key: u32) -> Result<Option<ObjectRef>> {
    match get(vm, object, key)? {
        Value::Null => Ok(None),
        value => value.as_object().map(Some),
    }
}
fn object(vm: &mut Runtime, ty: TypeHandle, values: &[(u32, Value)]) -> Result<ObjectRef> {
    let mut fields = HashMap::default();
    fields
        .try_reserve(values.len())
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    for (key, value) in values {
        fields.insert(field(&ty, *key), value.clone());
    }
    vm.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })
}
fn generic(vm: &mut Runtime, name: &str, args: &[TypeHandle]) -> TypeHandle {
    vm.async_named_type(name, args)
}

fn roots(vm: &Runtime, value: &Value) -> Result<Vec<RootedObject>> {
    let mut objects = Vec::new();
    value.visit_object_refs(|object| objects.push(object));
    objects
        .into_iter()
        .map(|object| vm.heap.root(object))
        .collect()
}

pub(super) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    let args = &ty.generic_args;
    match name {
        CHANNEL1 if args.len() == 1 => vec![(CHANNEL2, vec![args[0].clone(), args[0].clone()])],
        BOUNDED | UNBOUNDED | SINGLE if args.len() == 1 => vec![(CHANNEL1, (args.clone()).into())],
        BOUNDED_READER | UNBOUNDED_READER | SINGLE_READER if args.len() == 1 => {
            vec![(READER, (args.clone()).into())]
        }
        BOUNDED_WRITER | UNBOUNDED_WRITER | SINGLE_WRITER if args.len() == 1 => {
            vec![(WRITER, (args.clone()).into())]
        }
        BOUNDED_OPTIONS | UNBOUNDED_OPTIONS => vec![(OPTIONS, vec![])],
        CLOSED_EXCEPTION => vec![("System.InvalidOperationException", vec![])],
        ITERATOR if args.len() == 1 => vec![
            (
                "System.Collections.Generic.IAsyncEnumerable`1",
                (args.clone()).into(),
            ),
            (
                "System.Collections.Generic.IAsyncEnumerator`1",
                (args.clone()).into(),
            ),
            ("System.IAsyncDisposable", vec![]),
        ],
        _ => vec![],
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let name = vm.base_type_name(&e.owner).ok()?;
    if let Some(result) = exceptions::inherited(vm, e, args, &name) {
        return Some(result);
    }
    let public = matches!(
        name.as_str(),
        CHANNEL
            | CHANNEL1
            | CHANNEL2
            | READER
            | WRITER
            | OPTIONS
            | BOUNDED_OPTIONS
            | UNBOUNDED_OPTIONS
            | CLOSED_EXCEPTION
    );
    let interface = matches!(
        name.as_str(),
        "System.Collections.Generic.IAsyncEnumerable`1"
            | "System.Collections.Generic.IAsyncEnumerator`1"
            | "System.IAsyncDisposable"
    );
    if interface && e.signature.has_this && !args.is_empty() {
        let actual = match vm.value_type(&args[0]) {
            Ok(actual) => actual,
            Err(error) => return Some(Err(error.into())),
        };
        if actual.is_builtin() && vm.base_type_name(&actual).ok().as_deref() == Some(ITERATOR) {
            return Some(enumeration::call(vm, e, args, &name, &actual));
        }
    }
    if !public {
        return None;
    }
    Some((|| {
        if !e.owner.is_builtin() {
            return Err(unsupported(e));
        }
        charge(vm, 1)?;
        match name.as_str() {
            CHANNEL => create(vm, e, args),
            OPTIONS | BOUNDED_OPTIONS | UNBOUNDED_OPTIONS => options(vm, e, args, &name),
            CHANNEL1 | CHANNEL2 => endpoints(vm, e, args, &name),
            CLOSED_EXCEPTION => exception(vm, e, args),
            READER | WRITER => endpoint_call(vm, e, args, &name),
            _ => Err(unsupported(e)),
        }
    })())
}

fn receiver(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<ObjectRef> {
    let value = args.first().ok_or_else(|| unsupported(e))?;
    if matches!(value, Value::Null) {
        return Err(managed("System.NullReferenceException", "null channel receiver").into());
    }
    let actual = vm.value_type(value)?;
    if !vm.type_assignable(&actual, &e.owner)? {
        return Err(unsupported(e));
    }
    Ok(value.as_object()?)
}

fn options(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> VmResult<Option<Value>> {
    if !e.owner.generic_args.is_empty() {
        return Err(unsupported(e));
    }
    let void = TypeHandle::builtin(1);
    let boolean = TypeHandle::builtin(2);
    let int = TypeHandle::builtin(8);
    let mode = vm.builtin_type(FULL_MODE);
    let (key, ty) = match e.name.as_str() {
        "get_SingleReader" | "set_SingleReader" if name == OPTIONS => {
            (CH_SINGLE_READER, boolean.clone())
        }
        "get_SingleWriter" | "set_SingleWriter" if name == OPTIONS => {
            (CH_SINGLE_WRITER, boolean.clone())
        }
        "get_AllowSynchronousContinuations" | "set_AllowSynchronousContinuations"
            if name == OPTIONS =>
        {
            (CH_ALLOW_SYNC, boolean.clone())
        }
        "get_Capacity" | "set_Capacity" if name == BOUNDED_OPTIONS => (CH_CAPACITY, int.clone()),
        "get_FullMode" | "set_FullMode" if name == BOUNDED_OPTIONS => (CH_MODE, mode),
        ".ctor" => (0, void.clone()),
        _ => return Err(unsupported(e)),
    };
    let constructor = e.name == ".ctor";
    let setter = e.name.starts_with("set_");
    let parameters = if constructor && name == BOUNDED_OPTIONS {
        vec![int]
    } else if setter {
        vec![ty.clone()]
    } else {
        vec![]
    };
    if !shape(
        vm,
        e,
        args,
        true,
        0,
        &parameters,
        if constructor || setter { &void } else { &ty },
    ) {
        return Err(unsupported(e));
    }
    let target = receiver(vm, e, args)?;
    if constructor {
        if name == BOUNDED_OPTIONS {
            let capacity = args[1].as_i32()?;
            if capacity < 1 {
                return Err(
                    vm.completion_parameter_error("System.ArgumentOutOfRangeException", "capacity")
                );
            }
            put(vm, target, CH_CAPACITY, Value::I32(capacity))?;
        }
        return Ok(None);
    }
    if setter {
        let mut value = args[1].as_i32()?;
        if key == CH_CAPACITY && value < 1 || key == CH_MODE && !(0..=3).contains(&value) {
            return Err(
                vm.completion_parameter_error("System.ArgumentOutOfRangeException", "value")
            );
        }
        if ty == boolean {
            value = i32::from(value != 0);
        }
        put(vm, target, key, Value::I32(value))?;
        Ok(None)
    } else {
        Ok(Some(Value::I32(number(vm, target, key)?)))
    }
}

fn promise(vm: &mut Runtime, result: Option<TypeHandle>, allow_sync: bool) -> Result<ObjectRef> {
    let task = vm.async_new_task(result)?;
    let _root = vm.heap.root(task)?;
    for (key, value) in [
        (ASYNC_CONTINUATIONS, Value::I32(i32::from(!allow_sync))),
        (
            POOL_DISPATCH,
            Value::I32(i32::from(crate::platform::supports_native_threads())),
        ),
        (RESULT, Value::Null),
        (ERROR, Value::Null),
        (WAITERS, Value::Null),
        (CH_KEEPALIVE, Value::Null),
        (CANCELLATION_TOKEN, Value::Null),
    ] {
        put(vm, task, key, value)?;
    }
    Ok(task)
}

fn value_task(
    vm: &mut Runtime,
    result: Option<TypeHandle>,
    task: Option<ObjectRef>,
    value: Value,
) -> Value {
    let ty = generic(
        vm,
        if result.is_some() {
            "System.Threading.Tasks.ValueTask`1"
        } else {
            "System.Threading.Tasks.ValueTask"
        },
        &result.into_iter().collect::<Vec<_>>(),
    );
    vm.async_struct(
        ty,
        &[
            (TASK, task.map(Value::Object).unwrap_or(Value::Null)),
            (RESULT, value),
        ],
    )
}

fn fault_value(
    vm: &mut Runtime,
    result: Option<TypeHandle>,
    error: ObjectRef,
    canceled: bool,
    token: Value,
    retain_error: bool,
) -> VmResult<Value> {
    let task = promise(vm, result.clone(), false)?;
    let _root = vm.heap.root(task)?;
    if canceled {
        put(vm, task, CANCELLATION_TOKEN, token)?;
    }
    vm.async_complete(
        task,
        if canceled { CANCELLED } else { FAULTED },
        Value::Null,
        if retain_error {
            Value::Object(error)
        } else {
            Value::Null
        },
    )?;
    Ok(value_task(vm, result, Some(task), Value::Null))
}

fn canceled_value(vm: &mut Runtime, result: Option<TypeHandle>, token: Value) -> VmResult<Value> {
    let task = promise(vm, result.clone(), false)?;
    let _root = vm.heap.root(task)?;
    put(vm, task, CANCELLATION_TOKEN, token)?;
    vm.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
    Ok(value_task(vm, result, Some(task), Value::Null))
}

fn cancellation(vm: &mut Runtime, error: &Value) -> Result<bool> {
    if matches!(error, Value::Null) {
        return Ok(false);
    }
    let actual = vm.value_type(error)?;
    let oce = vm.builtin_type("System.OperationCanceledException");
    vm.type_assignable(&actual, &oce)
}

fn closed_error(vm: &mut Runtime, error: Value) -> Result<ObjectRef> {
    if cancellation(vm, &error)? {
        return error.as_object();
    }
    let ty = vm.builtin_type(CLOSED_EXCEPTION);
    let inner = if matches!(error, Value::Null) {
        None
    } else {
        Some(error.as_object()?)
    };
    vm.heap.allocate(ObjectData::Exception {
        ty,
        message: "The channel has been closed.".into(),
        inner,
        stack_trace: vec![],
    })
}

fn create(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    if !e.owner.generic_args.is_empty() || e.method_args.len() != 1 {
        return Err(unsupported(e));
    }
    let element = e.method_args[0].clone();
    let returned = generic(vm, CHANNEL1, std::slice::from_ref(&element));
    let bounded_options = vm.builtin_type(BOUNDED_OPTIONS);
    let unbounded_options = vm.builtin_type(UNBOUNDED_OPTIONS);
    let action = generic(vm, "System.Action`1", std::slice::from_ref(&element));
    let parameters = e
        .signature
        .params
        .iter()
        .map(|p| vm.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    let bounded = e.name == "CreateBounded";
    let option_index = match (e.name.as_str(), parameters.as_slice()) {
        ("CreateUnbounded", []) => None,
        ("CreateUnbounded", [p]) if *p == unbounded_options => Some(0),
        ("CreateBounded", [p]) if *p == TypeHandle::builtin(8) => None,
        ("CreateBounded", [p]) if *p == bounded_options => Some(0),
        ("CreateBounded", [p, d]) if *p == bounded_options && *d == action => Some(0),
        _ => return Err(unsupported(e)),
    };
    if !shape(vm, e, args, false, 1, &parameters, &returned) {
        return Err(unsupported(e));
    }
    let option = if let Some(index) = option_index {
        if matches!(args[index], Value::Null) {
            return Err(vm.completion_parameter_error("System.ArgumentNullException", "options"));
        }
        Some(args[index].as_object()?)
    } else {
        None
    };
    let capacity = if bounded {
        if let Some(option) = option {
            number(vm, option, CH_CAPACITY)?
        } else {
            args[0].as_i32()?
        }
    } else {
        -1
    };
    if bounded && capacity < 1 {
        return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "capacity"));
    }
    let read_option = |key| {
        option
            .map(|o| number(vm, o, key))
            .transpose()
            .map(|v| v.unwrap_or(0))
    };
    let single_reader = read_option(CH_SINGLE_READER)?;
    let single_writer = read_option(CH_SINGLE_WRITER)?;
    let allow_sync = read_option(CH_ALLOW_SYNC)?;
    let mode = read_option(CH_MODE)?;
    if !(0..=3).contains(&mode) {
        return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "value"));
    }
    let dropped = if parameters.len() == 2 {
        args[1].clone()
    } else {
        Value::Null
    };
    if !matches!(dropped, Value::Null) && !vm.assignable(&dropped, &action)? {
        return Err(unsupported(e));
    }
    let (channel_name, reader_name, writer_name) = if bounded {
        (BOUNDED, BOUNDED_READER, BOUNDED_WRITER)
    } else if single_reader != 0 {
        (SINGLE, SINGLE_READER, SINGLE_WRITER)
    } else {
        (UNBOUNDED, UNBOUNDED_READER, UNBOUNDED_WRITER)
    };
    let completion = promise(vm, None, allow_sync != 0)?;
    let _completion = vm.heap.root(completion)?;
    let ty = generic(vm, channel_name, std::slice::from_ref(&element));
    let mut values = vec![
        (CH_READER, Value::Null),
        (CH_WRITER, Value::Null),
        (CH_CAPACITY, Value::I32(capacity)),
        (CH_MODE, Value::I32(mode)),
        (CH_SINGLE_READER, Value::I32(single_reader)),
        (CH_SINGLE_WRITER, Value::I32(single_writer)),
        (CH_ALLOW_SYNC, Value::I32(allow_sync)),
        (CH_DROPPED, dropped),
        (CH_CLOSED, Value::I32(0)),
        (CH_ERROR, Value::Null),
        (CH_COMPLETION, Value::Object(completion)),
        (CH_COUNT, Value::I32(0)),
        (CH_HEAD, Value::Null),
        (CH_TAIL, Value::Null),
    ];
    values.extend((0..8).map(|i| (CH_WAIT_BASE + i, Value::Null)));
    let channel = object(vm, ty, &values)?;
    let _channel = vm.heap.root(channel)?;
    let reader_ty = generic(vm, reader_name, std::slice::from_ref(&element));
    let reader = object(vm, reader_ty, &[(CH_OWNER, Value::Object(channel))])?;
    let _reader = vm.heap.root(reader)?;
    let writer_ty = generic(vm, writer_name, std::slice::from_ref(&element));
    let writer = object(vm, writer_ty, &[(CH_OWNER, Value::Object(channel))])?;
    put(vm, channel, CH_READER, Value::Object(reader))?;
    put(vm, channel, CH_WRITER, Value::Object(writer))?;
    Ok(Some(Value::Object(channel)))
}

fn endpoints(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> VmResult<Option<Value>> {
    let expected = if name == CHANNEL1 { 1 } else { 2 };
    if e.owner.generic_args.len() != expected {
        return Err(unsupported(e));
    }
    let read_type = e.owner.generic_args[expected - 1].clone();
    let write_type = e.owner.generic_args[0].clone();
    let reader = generic(vm, READER, &[read_type]);
    let writer = generic(vm, WRITER, &[write_type]);
    let void = TypeHandle::builtin(1);
    if e.name == ".ctor" {
        if !shape(vm, e, args, true, 0, &[], &void) {
            return Err(unsupported(e));
        }
        receiver(vm, e, args)?;
        return Ok(None);
    }
    if name != CHANNEL2 {
        return Err(unsupported(e));
    }
    let (key, ty) = match e.name.as_str() {
        "get_Reader" | "set_Reader" => (CH_READER, reader.clone()),
        "get_Writer" | "set_Writer" => (CH_WRITER, writer.clone()),
        "op_Implicit" => {
            let returned = vm.resolve_sig(
                e.assembly,
                &e.signature.return_type,
                &e.owner.generic_args,
                &e.method_args,
            )?;
            if returned == reader {
                (CH_READER, reader)
            } else if returned == writer {
                (CH_WRITER, writer)
            } else {
                return Err(unsupported(e));
            }
        }
        _ => return Err(unsupported(e)),
    };
    let setter = e.name.starts_with("set_");
    let implicit = e.name == "op_Implicit";
    let parameters = if implicit {
        vec![e.owner.clone()]
    } else if setter {
        vec![ty.clone()]
    } else {
        vec![]
    };
    if !shape(
        vm,
        e,
        args,
        !implicit,
        0,
        &parameters,
        if setter { &void } else { &ty },
    ) {
        return Err(unsupported(e));
    }
    let channel = receiver(vm, e, args)?;
    if setter {
        if !vm.assignable(&args[1], &ty)? {
            return Err(unsupported(e));
        }
        put(vm, channel, key, args[1].clone())?;
        Ok(None)
    } else {
        Ok(Some(get(vm, channel, key)?))
    }
}

fn exception(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let string = TypeHandle::builtin(14);
    let ex = vm.builtin_type("System.Exception");
    let void = TypeHandle::builtin(1);
    let params = e
        .signature
        .params
        .iter()
        .map(|p| vm.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args))
        .collect::<Result<Vec<_>>>()?;
    let info = vm.builtin_type("System.Runtime.Serialization.SerializationInfo");
    let context = vm.builtin_type("System.Runtime.Serialization.StreamingContext");
    if params == [info, context] {
        if e.name != ".ctor"
            || !e.owner.generic_args.is_empty()
            || !shape(vm, e, args, true, 0, &params, &void)
        {
            return Err(unsupported(e));
        }
        let target = receiver(vm, e, args)?;
        return exceptions::restore(vm, target, &args[1]);
    }
    let (message_index, inner_index) = match params.as_slice() {
        [] => (None, None),
        [a] if *a == ex => (None, Some(1)),
        [a] if *a == string => (Some(1), None),
        [a, b] if *a == string && *b == ex => (Some(1), Some(2)),
        _ => return Err(unsupported(e)),
    };
    if e.name != ".ctor"
        || !e.owner.generic_args.is_empty()
        || !shape(vm, e, args, true, 0, &params, &void)
    {
        return Err(unsupported(e));
    }
    let target = receiver(vm, e, args)?;
    let message = if let Some(index) = message_index {
        if matches!(args[index], Value::Null) {
            format!("Exception of type '{CLOSED_EXCEPTION}' was thrown.")
        } else {
            String::from_utf16_lossy(&vm.string_value(&args[index])?)
        }
    } else {
        "The channel has been closed.".into()
    };
    let inner = inner_index
        .filter(|&i| !matches!(args[i], Value::Null))
        .map(|i| args[i].as_object())
        .transpose()?;
    match vm.heap.get_mut(target)? {
        ObjectData::Exception {
            message: destination,
            inner: stored,
            ..
        } => {
            *destination = message;
            *stored = inner;
        }
        ObjectData::Instance { .. } => {
            let text = vm.string(&message)?;
            put(vm, target, EXCEPTION_MESSAGE, Value::Object(text))?;
            put(
                vm,
                target,
                EXCEPTION_INNER,
                inner.map(Value::Object).unwrap_or(Value::Null),
            )?;
        }
        _ => return Err(invalid("ChannelClosedException receiver is invalid").into()),
    }
    Ok(None)
}

fn out_reference(vm: &mut Runtime, value: &Value, element: &TypeHandle) -> Result<ManagedByRef> {
    let Value::ByRef(address) = value else {
        return Err(invalid("channel output requires a managed byref"));
    };
    let mut base = address;
    while let ManagedByRef::StructField { parent, .. } = base {
        base = parent;
    }
    if matches!(base, ManagedByRef::StringElement { .. })
        || matches!(base, ManagedByRef::Static(field) if field.owner.is_builtin())
    {
        return Err(invalid("channel output reference is readonly"));
    }
    let previous = vm.read_byref(address)?;
    if !vm.value_fits(&previous, element)? {
        return Err(invalid("channel output type differs from T"));
    }
    Ok(address.clone())
}

fn endpoint_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> VmResult<Option<Value>> {
    if e.owner.generic_args.len() != 1 {
        return Err(unsupported(e));
    }
    let element = e.owner.generic_args[0].clone();
    let void = TypeHandle::builtin(1);
    let boolean = TypeHandle::builtin(2);
    let token_type = vm.builtin_type("System.Threading.CancellationToken");
    let exception = vm.builtin_type("System.Exception");
    let boolean_task = generic(vm, "System.Threading.Tasks.ValueTask`1", &[boolean.clone()]);
    let typed_task = generic(vm, "System.Threading.Tasks.ValueTask`1", &[element.clone()]);
    let void_task = vm.builtin_type("System.Threading.Tasks.ValueTask");
    let returned_task = vm.builtin_type("System.Threading.Tasks.Task");
    let enumerable = generic(
        vm,
        "System.Collections.Generic.IAsyncEnumerable`1",
        &[element.clone()],
    );
    let byref = vm.compound_type(element.clone(), CompoundTypeKind::ByRef)?;
    let (parameters, returned) = match (name, e.name.as_str()) {
        (_, ".ctor") => (vec![], void.clone()),
        (READER, "get_CanCount" | "get_CanPeek") => (vec![], boolean.clone()),
        (READER, "get_Count") => (vec![], TypeHandle::builtin(8)),
        (READER, "get_Completion") => (vec![], returned_task),
        (READER, "TryRead" | "TryPeek") => (vec![byref], boolean.clone()),
        (READER, "ReadAsync") => (vec![token_type.clone()], typed_task),
        (READER, "ReadAllAsync") => (vec![token_type.clone()], enumerable),
        (READER, "WaitToReadAsync") | (WRITER, "WaitToWriteAsync") => {
            (vec![token_type.clone()], boolean_task)
        }
        (WRITER, "TryWrite") => (vec![element.clone()], boolean.clone()),
        (WRITER, "WriteAsync") => (vec![element.clone(), token_type.clone()], void_task),
        (WRITER, "TryComplete") => (vec![exception.clone()], boolean.clone()),
        (WRITER, "Complete") => (vec![exception], void.clone()),
        _ => return Err(unsupported(e)),
    };
    if !shape(vm, e, args, true, 0, &parameters, &returned) {
        return Err(unsupported(e));
    }
    let endpoint = receiver(vm, e, args)?;
    if e.name == ".ctor" {
        return Ok(None);
    }
    if e.name == "ReadAllAsync" {
        return enumeration::create(vm, args[0].clone(), element, args[1].clone())
            .map(|o| Some(Value::Object(o)))
            .map_err(Into::into);
    }
    let owner = link(vm, endpoint, CH_OWNER)?;
    let Some(channel) = owner else {
        return enumeration::base_call(vm, e, args, name, element);
    };
    let _channel = vm.heap.root(channel)?;
    let actual = vm.value_type(&args[0])?;
    let actual_name = vm.base_type_name(&actual)?;
    if !actual.is_builtin()
        || !matches!(
            actual_name.as_str(),
            BOUNDED_READER
                | BOUNDED_WRITER
                | UNBOUNDED_READER
                | UNBOUNDED_WRITER
                | SINGLE_READER
                | SINGLE_WRITER
        )
    {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        "get_CanCount" => Ok(Some(Value::I32(i32::from(actual_name != SINGLE_READER)))),
        "get_CanPeek" => Ok(Some(Value::I32(1))),
        "get_Count" => {
            if actual_name == SINGLE_READER {
                return Err(managed(
                    "System.NotSupportedException",
                    "Channel Count is not supported",
                )
                .into());
            }
            Ok(Some(Value::I32(number(vm, channel, CH_COUNT)?)))
        }
        "get_Completion" => Ok(Some(get(vm, channel, CH_COMPLETION)?)),
        "TryPeek" | "TryRead" => {
            let output = out_reference(vm, &args[1], &element)?;
            let value = operations::read(vm, channel, e.name == "TryPeek")?;
            let result = value.is_some();
            let value = match value {
                Some(value) => value,
                None => vm.default_value(&element)?,
            };
            vm.write_byref(&output, value)?;
            Ok(Some(Value::I32(i32::from(result))))
        }
        "TryWrite" => {
            if !vm.value_fits(&args[1], &element)? {
                return Err(unsupported(e));
            }
            Ok(Some(Value::I32(i32::from(operations::write(
                vm,
                channel,
                args[1].clone(),
            )?))))
        }
        "ReadAsync" | "WriteAsync" | "WaitToReadAsync" | "WaitToWriteAsync" => {
            let kind = match e.name.as_str() {
                "ReadAsync" => READ,
                "WriteAsync" => WRITE,
                "WaitToReadAsync" => WAIT_READ,
                _ => WAIT_WRITE,
            };
            if kind == WRITE && !vm.value_fits(&args[1], &element)? {
                return Err(unsupported(e));
            }
            let token = vm.async_token_value(args.last().unwrap())?;
            let item = if kind == WRITE {
                args[1].clone()
            } else {
                Value::Null
            };
            operations::asynchronous(vm, channel, element, kind, item, token).map(Some)
        }
        "TryComplete" | "Complete" => {
            let done = operations::complete(vm, channel, args[1].clone())?;
            if e.name == "Complete" {
                if !done {
                    return Err(Trap::Exception(closed_error(vm, Value::Null)?));
                }
                Ok(None)
            } else {
                Ok(Some(Value::I32(i32::from(done))))
            }
        }
        _ => Err(unsupported(e)),
    }
}

pub(super) fn execute_work(vm: &mut Runtime, work: ObjectRef) -> VmResult<()> {
    match vm.async_i32(&Value::Object(work), KIND, -1)? {
        CANCEL_OPERATION => operations::cancel(vm, get(vm, work, PAYLOAD)?.as_object()?),
        RESUME_LOOP => enumeration::resume(vm, get(vm, work, PAYLOAD)?.as_object()?),
        _ => Err(invalid("invalid channel work kind").into()),
    }
}
