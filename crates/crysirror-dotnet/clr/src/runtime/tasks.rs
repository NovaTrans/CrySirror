//! Task-based async with a host pump and real OS thread-pool dispatch.
//!
//! Compiler-generated state machines genuinely suspend and resume. Task state
//! and captured values live in the traced heap; only runnable/timed work has a
//! host root. OS workers share the domain through the runtime's execution gate;
//! managed IL remains serialized. Captured execution contexts are immutable
//! heap snapshots; custom synchronization contexts dispatch through their Post.
use super::*;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

mod async_enumeration;
mod attachment;
mod blocking_enumeration;
mod buffers;
mod channels;
mod completion;
mod factory;
mod lifecycle;
mod pipelines;
mod scheduler;
mod timer_provider;
mod timers;
mod value_equality;
mod value_sources;

pub(super) fn buffer_parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    buffers::parents(name, ty)
}
pub(super) fn pipeline_parents(
    name: &str,
    ty: &TypeHandle,
) -> Vec<(&'static str, Vec<TypeHandle>)> {
    pipelines::parents(name, ty)
}

const STATUS: u32 = 0xfe01_0001;
const RESULT: u32 = 0xfe01_0002;
const ERROR: u32 = 0xfe01_0003;
const WAITERS: u32 = 0xfe01_0004;
const TASK: u32 = 0xfe01_0005;
const KIND: u32 = 0xfe01_0006;
const PAYLOAD: u32 = 0xfe01_0007;
const OTHER: u32 = 0xfe01_0008;
const ID: u32 = 0xfe01_0009;
const SOURCE: u32 = 0xfe01_000a;
const CANCELED: u32 = 0xfe01_000b;
const DISPOSED: u32 = 0xfe01_000c;
const CALLBACKS: u32 = 0xfe01_000d;
const STATE_MACHINE: u32 = 0xfe01_000e;
const HAS_STATE: u32 = 0xfe01_000f;
const ASYNC_CONTINUATIONS: u32 = 0xfe01_0010;
const CANCELLATION_WORK: u32 = 0xfe01_0011;
const ERRORS: u32 = 0xfe01_0012;
const SOURCES: u32 = 0xfe01_0013;
const LINKS: u32 = 0xfe01_0014;
const REGISTRATION_STATE: u32 = 0xfe01_0015;
const REGISTRATION_THREAD: u32 = 0xfe01_0016;
const REGISTRATION_COMPLETION: u32 = 0xfe01_0017;
const CANCELLATION_TOKEN: u32 = 0xfe01_0018;
const POOL_DISPATCH: u32 = 0xfe01_0019;
const EXECUTION_CONTEXT: u32 = 0xfe01_001a;
const SYNCHRONIZATION_CONTEXT: u32 = 0xfe01_001b;
const CONTINUE_ON_CONTEXT: u32 = 0xfe01_001c;
const VALUE_TASK_TOKEN: u32 = 0xfe01_001d;
const VALUE_SOURCE_WORK: u32 = 0xfe01_001e;
const CONFIGURE_OPTIONS: u32 = 0xfe01_001f;
const COMPLETION_TIMER: u32 = 0xfe01_0020;
const TOKEN_WAIT_HANDLE: u32 = 0xfe01_0021;
const PROVIDER_CALLBACK: u32 = 0xfe01_0022;
const PROVIDER_CALLBACK_KIND: u32 = 0xfe01_0023;
const CANCEL_TIMER_QUEUED: u32 = 0xfe01_0024;
const PROVIDER_NATIVE_TIMER: u32 = 0xfe01_0025;
const CONTINUATION_BRIDGE: u32 = 0xfe02_0001;
const CONTINUATION_NO_STATE_BRIDGE: u32 = 0xfe02_0002;
const VALUE_TASK_ACTION_BRIDGE: u32 = 0xfe02_0003;
const VALUE_SOURCE_TASK_BRIDGE: u32 = 0xfe02_0004;
const WAIT_TIMER_BRIDGE: u32 = 0xfe02_0005;
const DELAY_TIMER_BRIDGE: u32 = 0xfe02_0006;
const CTS_TIMER_BRIDGE: u32 = 0xfe02_0007;
const TASK_SCHEDULER_BRIDGE: u32 = 0xfe02_0008;
const EXCEPTION_MESSAGE: u32 = 0xff00_0021;
const EXCEPTION_INNER: u32 = 0xff00_0022;

const WAITING: i32 = 1;
const SUCCEEDED: i32 = 5;
const CANCELLED: i32 = 6;
const FAULTED: i32 = 7;
const MOVE_NEXT: i32 = 0;
const ACTION: i32 = 1;
const ALL: i32 = 2;
const ANY: i32 = 3;
const DELAY: i32 = 4;
const CANCEL_SOURCE: i32 = 5;
const CANCEL_TASK: i32 = 6;
const CONTINUE_WITH: i32 = 7;
const UNHANDLED_VOID: i32 = 8;
const UNWRAP: i32 = 9;
const SEMAPHORE_TIMEOUT: i32 = 10;
const SEMAPHORE_CANCEL: i32 = 11;
const SYNC_PRIMITIVE_CANCEL: i32 = 12;
const VALUE_SOURCE_COMPLETE: i32 = 13;
const WAIT_COMPLETE: i32 = 14;
const WAIT_TIMEOUT: i32 = 15;
const WAIT_CANCEL: i32 = 16;
const CANCEL_ASYNC: i32 = 17;
const TIMER_TICK: i32 = 18;
const BLOCKING_SIGNAL: i32 = 19;
const AWAIT_ACTION: i32 = 21;
const BLOCKING_COLLECTION_CANCEL: i32 = 24;

pub(super) fn channel_parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    channels::parents(name, ty)
}

struct TaskWaitArguments {
    timeout: Option<Duration>,
    cancellation: Option<Value>,
    time_span: bool,
}

#[derive(Default)]
pub(super) struct TaskScheduler {
    active_tasks: HashMap<u64, Vec<lifecycle::ActiveTask>>,
    ready: VecDeque<RootedObject>,
    timers: Vec<(Instant, RootedObject)>,
    pool_timer_callbacks: HashMap<ObjectRef, RootedObject>,
    timer_owners: HashMap<ObjectRef, ObjectRef>,
    next_id: i32,
    next_scheduler_id: i32,
    timer_driver_running: bool,
}

pub(super) fn is_task_value_type(name: &str) -> bool {
    matches!(
        name,
        "System.Runtime.CompilerServices.AsyncTaskMethodBuilder"
            | "System.Runtime.CompilerServices.AsyncTaskMethodBuilder`1"
            | "System.Runtime.CompilerServices.AsyncVoidMethodBuilder"
            | "System.Runtime.CompilerServices.AsyncValueTaskMethodBuilder"
            | "System.Runtime.CompilerServices.AsyncValueTaskMethodBuilder`1"
            | "System.Runtime.CompilerServices.AsyncIteratorMethodBuilder"
            | "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1"
            | "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1+Enumerator"
            | "System.Runtime.CompilerServices.ConfiguredAsyncDisposable"
            | "System.Threading.Tasks.Sources.ManualResetValueTaskSourceCore`1"
            | "System.Runtime.CompilerServices.TaskAwaiter"
            | "System.Runtime.CompilerServices.TaskAwaiter`1"
            | "System.Runtime.CompilerServices.ValueTaskAwaiter"
            | "System.Runtime.CompilerServices.ValueTaskAwaiter`1"
            | "System.Runtime.CompilerServices.ConfiguredTaskAwaitable"
            | "System.Runtime.CompilerServices.ConfiguredTaskAwaitable`1"
            | "System.Runtime.CompilerServices.ConfiguredTaskAwaitable+ConfiguredTaskAwaiter"
            | "System.Runtime.CompilerServices.ConfiguredTaskAwaitable`1+ConfiguredTaskAwaiter"
            | "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable"
            | "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable`1"
            | "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable+ConfiguredValueTaskAwaiter"
            | "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable`1+ConfiguredValueTaskAwaiter"
            | "System.Runtime.CompilerServices.YieldAwaitable"
            | "System.Runtime.CompilerServices.YieldAwaitable+YieldAwaiter"
            | "System.Threading.CancellationToken"
            | "System.Threading.CancellationTokenRegistration"
            | "System.Threading.Tasks.ValueTask"
            | "System.Threading.Tasks.ValueTask`1"
            | "System.Threading.Tasks.VoidTaskResult"
            | "System.Memory`1"
            | "System.ReadOnlyMemory`1"
            | "System.ArraySegment`1"
            | "System.ArraySegment`1+Enumerator"
            | "System.SequencePosition"
            | "System.Buffers.ReadOnlySequence`1"
            | "System.Buffers.ReadOnlySequence`1+Enumerator"
            | "System.Buffers.MemoryHandle"
            | "System.IO.Pipelines.ReadResult"
            | "System.IO.Pipelines.FlushResult"
    )
}

pub(super) fn is_task_intrinsic(name: &str) -> bool {
    is_task_value_type(name)
        || matches!(
            name,
            "System.Threading.Tasks.Task"
                | "System.Threading.Tasks.Task`1"
                | "System.Threading.Tasks.TaskCompletionSource`1"
                | "System.Threading.Tasks.TaskFactory"
                | "System.Threading.Tasks.TaskFactory`1"
                | "System.Threading.Tasks.TaskScheduler"
                | "System.Threading.Tasks.ThreadPoolTaskScheduler"
                | "System.Threading.Tasks.SynchronizationContextTaskScheduler"
                | "System.Threading.CancellationTokenSource"
                | "System.Threading.Tasks.TaskAsyncEnumerableExtensions"
                | "System.Runtime.ExceptionServices.ExceptionDispatchInfo"
                | "UnityClr.AsyncContinuation"
                | "UnityClr.ValueTaskActionContinuation"
                | "UnityClr.ValueTaskSourceContinuation"
                | "UnityClr.WaitTimerCallback"
                | "UnityClr.DelayTimerCallback"
                | "UnityClr.CancellationTimerCallback"
                | "UnityClr.TaskSchedulerCallback"
                | "UnityClr.ApmCallback"
                | "System.IAsyncResult"
        )
}

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "async intrinsic {} {:?}; this Task/ThreadPool, ValueTask source or async-enumeration signature is not implemented",
        e.name, e.signature
    ))
    .into()
}
fn arg_error(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn null_error(message: &str) -> Error {
    managed("System.ArgumentNullException", message)
}
fn state_error(message: &str) -> Error {
    managed("System.InvalidOperationException", message)
}

impl Runtime {
    pub(super) fn pipelines_call(
        &mut self,
        method: &ExternalMethod,
        arguments: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        pipelines::call(self, method, arguments)
    }
    pub(super) fn buffers_call(
        &mut self,
        method: &ExternalMethod,
        arguments: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        buffers::call(self, method, arguments)
    }

    pub(super) fn channels_call(
        &mut self,
        method: &ExternalMethod,
        arguments: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        channels::call(self, method, arguments)
    }

    // The semaphore module owns traced waiter queues; these narrow bridges
    // reuse task completion, cancellation registration and the one timer driver.
    pub(super) fn semaphore_new_task(&mut self) -> Result<ObjectRef> {
        let task = self.async_new_task(Some(TypeHandle::builtin(2)))?;
        let receiver = Value::Object(task);
        self.async_set(&receiver, ASYNC_CONTINUATIONS, Value::I32(1))?;
        self.async_set(&receiver, POOL_DISPATCH, Value::I32(1))?;
        Ok(task)
    }

    pub(super) fn semaphore_complete_task(
        &mut self,
        task: ObjectRef,
        outcome: i32,
        token: Value,
        from_pending_wait: bool,
    ) -> VmResult<()> {
        let canceled = outcome == 3;
        if canceled {
            self.async_set(&Value::Object(task), CANCELLATION_TOKEN, token.clone())?;
        }
        // A pre-canceled call returns Task.FromCanceled. Cancellation of the
        // pending async method preserves its original OperationCanceledException
        // for await; Task.Result/Wait still wrap a TaskCanceledException.
        let error = if canceled && from_pending_wait {
            Value::Object(self.async_cancellation_exception(
                "System.OperationCanceledException",
                token,
                None,
            )?)
        } else {
            Value::Null
        };
        self.async_complete(
            task,
            if canceled { CANCELLED } else { SUCCEEDED },
            Value::I32(i32::from(outcome == 1)),
            error,
        )?;
        Ok(())
    }

    pub(super) fn semaphore_token_value(&mut self, token: &Value) -> Result<Value> {
        self.async_token_value(token)
    }

    pub(super) fn semaphore_token_cancelled(&self, token: &Value) -> Result<bool> {
        self.async_token_cancelled(token)
    }

    pub(super) fn semaphore_cancellation_error(&mut self, token: Value) -> Result<ObjectRef> {
        self.async_cancellation_exception("System.OperationCanceledException", token, None)
    }

    pub(super) fn semaphore_arm_wait(
        &mut self,
        waiter: ObjectRef,
        token: &Value,
        deadline: Option<Instant>,
    ) -> VmResult<()> {
        let receiver = Value::Object(waiter);
        let source = self.async_get(token, SOURCE)?;
        if !matches!(source, Value::Null) {
            let work =
                self.async_work(SEMAPHORE_CANCEL, receiver.clone(), Value::Null, Value::Null)?;
            let _root = self.heap.root(work)?;
            self.async_set(&receiver, SOURCE, source.clone())?;
            self.async_set(&receiver, CANCELLATION_WORK, Value::Object(work))?;
            self.async_register_work(token, work)?;
            self.semaphore_promote_cancellation(&source)?;
        }
        if let Some(deadline) = deadline {
            let work = self.async_work(SEMAPHORE_TIMEOUT, receiver, Value::Null, Value::Null)?;
            let _root = self.heap.root(work)?;
            self.async_set(&Value::Object(work), POOL_DISPATCH, Value::I32(1))?;
            self.async_schedule_timer(deadline, work)?;
        }
        Ok(())
    }

    fn semaphore_promote_cancellation(&mut self, source: &Value) -> Result<()> {
        // A linked token is canceled by any active parent registration. Mark
        // the whole ancestor graph, including sources armed after this wait.
        let mut pending = vec![source.as_object()?];
        let mut sources = std::collections::HashSet::new();
        while let Some(object) = pending.pop() {
            if !sources.insert(object) {
                continue;
            }
            let receiver = Value::Object(object);
            self.async_set(&receiver, POOL_DISPATCH, Value::I32(1))?;
            for link in self.async_list(&receiver, LINKS)? {
                if self.async_i32(&link, REGISTRATION_STATE, 0)? == 1 {
                    if let Value::Object(parent) = self.async_get(&link, SOURCE)? {
                        pending.push(parent);
                    }
                }
            }
        }
        let timers: Vec<_> = self
            .task_scheduler
            .timers
            .iter()
            .map(|(_, root)| root.object())
            .collect();
        let mut promoted = false;
        for timer in timers {
            let receiver = Value::Object(timer);
            if self.async_i32(&receiver, KIND, -1)? == CANCEL_SOURCE {
                if let Value::Object(payload) = self.async_get(&receiver, PAYLOAD)? {
                    if sources.contains(&payload) {
                        self.async_set(&receiver, POOL_DISPATCH, Value::I32(1))?;
                        promoted = true;
                    }
                }
            }
        }
        // A bounded host poll may already have moved an elapsed timer into
        // ready without executing it. Re-arm only matching cancellation work
        // through the shared driver, preserving cancellation/disposal until
        // a worker claims it. There is no per-wait blocked worker.
        let mut ready = VecDeque::new();
        for work in std::mem::take(&mut self.task_scheduler.ready) {
            let receiver = Value::Object(work.object());
            let is_source_timer = self.async_i32(&receiver, KIND, -1)? == CANCEL_SOURCE
                && matches!(self.async_get(&receiver, PAYLOAD)?, Value::Object(payload) if sources.contains(&payload));
            if is_source_timer {
                self.async_set(&receiver, POOL_DISPATCH, Value::I32(1))?;
                self.task_scheduler
                    .timers
                    .push((crate::platform::instant_now()?, work));
                promoted = true;
            } else {
                ready.push_back(work);
            }
        }
        self.task_scheduler.ready = ready;
        if promoted {
            self.async_start_timer_driver()?;
        }
        Ok(())
    }

    pub(super) fn semaphore_disarm_wait(&mut self, waiter: ObjectRef) -> Result<()> {
        let receiver = Value::Object(waiter);
        self.async_remove_timers_for(&receiver)?;
        let source = self.async_get(&receiver, SOURCE)?;
        let work = self.async_get(&receiver, CANCELLATION_WORK)?;
        self.async_unregister_work(&source, &work)?;
        self.async_set(&receiver, SOURCE, Value::Null)?;
        self.async_set(&receiver, CANCELLATION_WORK, Value::Null)?;
        Ok(())
    }

    /// Synchronous slim waits park their calling OS thread. Only token
    /// cancellation needs a registered callback; finite deadlines use the
    /// execution gate's timed park, without a separate timer for every wait.
    pub(super) fn sync_register_cancellation(
        &mut self,
        waiter: ObjectRef,
        token: &Value,
    ) -> VmResult<()> {
        if matches!(token, Value::Null) {
            return Ok(());
        }
        let source = self.async_get(token, SOURCE)?;
        if matches!(source, Value::Null) {
            return Ok(());
        }
        let receiver = Value::Object(waiter);
        let work = self.async_work(
            SYNC_PRIMITIVE_CANCEL,
            receiver.clone(),
            Value::Null,
            Value::Null,
        )?;
        let _root = self.heap.root(work)?;
        self.async_set(&receiver, SOURCE, source.clone())?;
        self.async_set(&receiver, CANCELLATION_WORK, Value::Object(work))?;
        self.async_register_work(token, work)?;
        self.semaphore_promote_cancellation(&source)?;
        Ok(())
    }

    pub(super) fn blocking_register_cancellation(
        &mut self,
        waiter: ObjectRef,
        token: &Value,
    ) -> VmResult<()> {
        if matches!(token, Value::Null) {
            return Ok(());
        }
        let source = self.async_get(token, SOURCE)?;
        if matches!(source, Value::Null) {
            return Ok(());
        }
        let receiver = Value::Object(waiter);
        let work = self.async_work(
            BLOCKING_COLLECTION_CANCEL,
            receiver.clone(),
            Value::Null,
            Value::Null,
        )?;
        let _root = self.heap.root(work)?;
        self.async_set(&receiver, SOURCE, source.clone())?;
        self.async_set(&receiver, CANCELLATION_WORK, Value::Object(work))?;
        self.async_register_work(token, work)?;
        self.semaphore_promote_cancellation(&source)?;
        Ok(())
    }

    fn async_parameter_is(
        &mut self,
        method: &ExternalMethod,
        index: usize,
        name: &str,
    ) -> Result<bool> {
        let Some(signature) = method.signature.params.get(index) else {
            return Ok(false);
        };
        let ty = self.resolve_sig(
            method.assembly,
            signature,
            &method.owner.generic_args,
            &method.method_args,
        )?;
        Ok(ty.is_builtin() && self.base_type_name(&ty)? == name)
    }

    fn async_milliseconds(
        &mut self,
        method: &ExternalMethod,
        parameter: usize,
        value: &Value,
        timer: bool,
    ) -> VmResult<i64> {
        let (milliseconds, argument) =
            if method.signature.params.get(parameter) == Some(&TypeSig::I4) {
                (
                    i64::from(value.as_i32()?),
                    if timer {
                        "millisecondsDelay"
                    } else {
                        "millisecondsTimeout"
                    },
                )
            } else if self.async_parameter_is(method, parameter, "System.TimeSpan")? {
                // The BCL casts TotalMilliseconds to Int64 before range checking.
                // In particular -1.9ms is infinite and -0.9ms is a zero timeout.
                (
                    (self.timespan_ticks(value)? as f64 / 10_000.0) as i64,
                    if timer { "delay" } else { "timeout" },
                )
            } else {
                return Err(unsupported(method));
            };
        let maximum = if timer {
            4_294_967_294
        } else {
            i64::from(i32::MAX)
        };
        if milliseconds < -1 || milliseconds > maximum {
            return Err(managed("System.ArgumentOutOfRangeException", argument).into());
        }
        Ok(milliseconds)
    }

    fn async_wait_arguments(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        first_parameter: usize,
    ) -> VmResult<TaskWaitArguments> {
        let count = method
            .signature
            .params
            .len()
            .saturating_sub(first_parameter);
        let offset = usize::from(method.signature.has_this);
        let mut timeout = None;
        let mut cancellation = None;
        let mut time_span = false;
        if count > 0 {
            if self.async_parameter_is(
                method,
                first_parameter,
                "System.Threading.CancellationToken",
            )? {
                if count != 1 {
                    return Err(unsupported(method));
                }
                cancellation = Some(args[first_parameter + offset].clone());
            } else {
                let milliseconds = self.async_milliseconds(
                    method,
                    first_parameter,
                    &args[first_parameter + offset],
                    false,
                )?;
                time_span = self.async_parameter_is(method, first_parameter, "System.TimeSpan")?;
                timeout = (milliseconds >= 0).then(|| Duration::from_millis(milliseconds as u64));
                if count == 2
                    && self.async_parameter_is(
                        method,
                        first_parameter + 1,
                        "System.Threading.CancellationToken",
                    )?
                {
                    cancellation = Some(args[first_parameter + offset + 1].clone());
                } else if count != 1 {
                    return Err(unsupported(method));
                }
            }
        }
        Ok(TaskWaitArguments {
            timeout,
            cancellation,
            time_span,
        })
    }

    fn async_check_cancellation(&mut self, token: Option<&Value>) -> VmResult<()> {
        if let Some(token) = token {
            if self.async_token_cancelled(token)? {
                return Err(Trap::Exception(self.async_cancellation_exception(
                    "System.OperationCanceledException",
                    token.clone(),
                    None,
                )?));
            }
        }
        Ok(())
    }

    fn async_get(&self, value: &Value, token: u32) -> Result<Value> {
        match self.deref(value)? {
            Value::Struct(s) => Ok(s
                .fields
                .get(&field(&s.ty, token))
                .cloned()
                .unwrap_or(Value::Null)),
            Value::Object(o) => match self.heap.get(o)? {
                ObjectData::Instance { ty, fields } => Ok(fields
                    .get(&field(ty, token))
                    .cloned()
                    .unwrap_or(Value::Null)),
                ObjectData::Boxed { value, .. } => self.async_get(value, token),
                _ => Err(invalid("async storage is not a record")),
            },
            _ => Err(invalid("async storage is not a value or object record")),
        }
    }

    fn async_set(&mut self, receiver: &Value, token: u32, value: Value) -> Result<()> {
        let mut record = self.deref(receiver)?;
        match &mut record {
            Value::Struct(s) => {
                s.fields.insert(field(&s.ty, token), value);
                match receiver {
                    Value::ByRef(r) => self.write_byref(r, record),
                    _ => Err(invalid("async value mutation requires a managed byref")),
                }
            }
            Value::Object(o) => match self.heap.get_mut(*o)? {
                ObjectData::Instance { ty, fields } => {
                    fields.insert(field(ty, token), value);
                    Ok(())
                }
                ObjectData::Boxed {
                    value: Value::Struct(s),
                    ..
                } => {
                    s.fields.insert(field(&s.ty, token), value);
                    Ok(())
                }
                _ => Err(invalid("async object mutation requires a record")),
            },
            _ => Err(invalid("async mutation requires a record")),
        }
    }

    fn async_i32(&self, value: &Value, token: u32, default: i32) -> Result<i32> {
        match self.async_get(value, token)? {
            Value::Null => Ok(default),
            value => value.as_i32(),
        }
    }

    fn async_struct(&self, ty: TypeHandle, data: &[(u32, Value)]) -> Value {
        let mut s = StructValue::new(ty);
        for (token, value) in data {
            s.fields.insert(field(&s.ty, *token), value.clone());
        }
        Value::Struct(Box::new(s))
    }

    fn async_array(&mut self, element_type: TypeHandle, elements: Vec<Value>) -> Result<ObjectRef> {
        self.heap.allocate(ObjectData::Array {
            element_type,
            lengths: vec![elements.len()],
            lower_bounds: vec![0],
            elements: elements.into(),
        })
    }

    fn async_list(&self, receiver: &Value, token: u32) -> Result<Vec<Value>> {
        match self.async_get(receiver, token)? {
            Value::Null => Ok(vec![]),
            Value::Object(o) => match self.heap.get(o)? {
                ObjectData::Array { elements, .. } => Ok(elements.to_vec()),
                _ => Err(invalid("async list storage is not an array")),
            },
            _ => Err(invalid("async list storage is not an object")),
        }
    }

    fn async_set_list(&mut self, receiver: &Value, token: u32, values: Vec<Value>) -> Result<()> {
        let array = self.async_array(TypeHandle::builtin(28), values)?;
        self.async_set(receiver, token, Value::Object(array))
    }

    fn async_task_type(&mut self, result: Option<TypeHandle>) -> TypeHandle {
        let mut ty = self.builtin_type(if result.is_some() {
            "System.Threading.Tasks.Task`1"
        } else {
            "System.Threading.Tasks.Task"
        });
        if let Some(result) = result {
            ty.generic_args.push(result);
        }
        ty
    }

    fn async_new_task(&mut self, result: Option<TypeHandle>) -> Result<ObjectRef> {
        let ty = self.async_task_type(result);
        let o = self.new_object(&ty)?;
        self.async_set(&Value::Object(o), STATUS, Value::I32(WAITING))?;
        Ok(o)
    }

    fn async_task_object(&mut self, value: &Value) -> Result<ObjectRef> {
        if matches!(self.deref(value)?, Value::Null) {
            return Err(managed("System.NullReferenceException", "null Task"));
        }
        let o = self.deref(value)?.as_object()?;
        let ty = self.value_type(&Value::Object(o))?;
        let name = self.base_type_name(&ty)?;
        if !ty.is_builtin()
            || !matches!(
                name.as_str(),
                "System.Threading.Tasks.Task" | "System.Threading.Tasks.Task`1"
            )
        {
            return Err(arg_error("value must be a Task or Task<T>"));
        }
        Ok(o)
    }

    fn async_status(&self, o: ObjectRef) -> Result<i32> {
        self.async_i32(&Value::Object(o), STATUS, WAITING)
    }

    fn async_work(
        &mut self,
        kind: i32,
        payload: Value,
        other: Value,
        task: Value,
    ) -> Result<ObjectRef> {
        let ty = self.builtin_type("UnityClr.AsyncWork");
        let o = self.new_object(&ty)?;
        for (key, value) in [
            (KIND, Value::I32(kind)),
            (PAYLOAD, payload),
            (OTHER, other),
            (TASK, task),
        ] {
            self.async_set(&Value::Object(o), key, value)?;
        }
        if self.is_thread_pool_thread() {
            self.async_set(&Value::Object(o), POOL_DISPATCH, Value::I32(1))?;
        }
        if matches!(kind, MOVE_NEXT | CONTINUE_WITH) {
            let context = self.capture_execution_context()?;
            self.async_set(&Value::Object(o), EXECUTION_CONTEXT, context)?;
        }
        Ok(o)
    }

    fn async_enqueue(&mut self, o: ObjectRef) -> VmResult<()> {
        if self.async_i32(&Value::Object(o), KIND, -1)? == scheduler::ACTIVATE_CONTINUATION {
            return scheduler::activate_continuation(self, o, false);
        }
        let sync = self.async_get(&Value::Object(o), SYNCHRONIZATION_CONTEXT)?;
        if !matches!(sync, Value::Null) {
            return self.async_dispatch_context(o, sync, "Post");
        }
        if scheduler::dispatch_await(self, o, false)? {
            return Ok(());
        }
        if self.async_i32(&Value::Object(o), POOL_DISPATCH, 0)? != 0 {
            self.queue_thread_pool(&[Value::Object(o)], move |runtime| {
                let result =
                    runtime.with_exception_boundary(|runtime| runtime.async_execute_work(o));
                let result = result.map_err(|error| runtime.normalize_trap(error));
                result.map_err(|error| match error {
                    Trap::Exception(_) => Error::Host(format!(
                        "unhandled managed thread-pool continuation: {}",
                        runtime.public_error(error)
                    )),
                    Trap::Error(error) => error,
                })
            })?;
        } else {
            let root = self.heap.root(o)?;
            self.task_scheduler.ready.push_back(root);
        }
        self.thread_notify();
        Ok(())
    }

    fn async_schedule_timer(&mut self, deadline: Instant, work: ObjectRef) -> Result<()> {
        let pooled = self.async_i32(&Value::Object(work), POOL_DISPATCH, 0)? != 0;
        let root = self.heap.root(work)?;
        self.task_scheduler.timers.push((deadline, root));
        if pooled {
            if let Err(error) = self.async_start_timer_driver() {
                self.task_scheduler
                    .timers
                    .retain(|(_, entry)| entry.object() != work);
                return Err(error);
            }
        }
        self.thread_notify();
        Ok(())
    }

    fn async_start_timer_driver(&mut self) -> Result<()> {
        if !self.task_scheduler.timer_driver_running {
            self.task_scheduler.timer_driver_running = true;
            if let Err(error) =
                self.spawn_background_runtime_worker("unity-clr-timer-driver", &[], |runtime| {
                    runtime.async_timer_driver()
                })
            {
                self.task_scheduler.timer_driver_running = false;
                return Err(error);
            }
        }
        Ok(())
    }

    fn async_timer_driver(&mut self) -> Result<()> {
        let outcome = (|| -> VmResult<()> {
            loop {
                let timers: Vec<_> = self
                    .task_scheduler
                    .timers
                    .iter()
                    .map(|(deadline, work)| (*deadline, work.object()))
                    .collect();
                let mut next = None;
                for (deadline, work) in timers {
                    if self.async_i32(&Value::Object(work), POOL_DISPATCH, 0)? != 0
                        && next.is_none_or(|(earliest, _)| deadline < earliest)
                    {
                        next = Some((deadline, work));
                    }
                }
                let Some((deadline, work)) = next else {
                    return Ok(());
                };
                let remaining = deadline.saturating_duration_since(crate::platform::instant_now()?);
                if !remaining.is_zero() {
                    self.thread_park(Some(remaining))?;
                    continue;
                }
                // The driver only schedules callbacks: a callback can itself
                // wait for another timer. Queued callbacks remain cancelable
                // until a worker claims them.
                let index = self
                    .task_scheduler
                    .timers
                    .iter()
                    .position(|(_, entry)| entry.object() == work)
                    .ok_or_else(|| invalid("timer disappeared while domain was owned"))?;
                let (_, root) = self.task_scheduler.timers.remove(index);
                self.timer_mark_queued(work)?;
                self.task_scheduler.pool_timer_callbacks.insert(work, root);
                let queued = self.queue_thread_pool(&[Value::Object(work)], move |runtime| {
                    runtime.task_scheduler.pool_timer_callbacks.remove(&work);
                    if runtime.async_i32(&Value::Object(work), DISPOSED, 0)? != 0 {
                        return Ok(());
                    }
                    let outcome =
                        runtime.with_exception_boundary(|runtime| runtime.async_execute_work(work));
                    let outcome = outcome.map_err(|error| runtime.normalize_trap(error));
                    outcome.map_err(|error| match error {
                        Trap::Exception(_) => Error::Host(format!(
                            "unhandled managed timer callback: {}",
                            runtime.public_error(error)
                        )),
                        Trap::Error(error) => error,
                    })
                });
                if let Err(error) = queued {
                    self.task_scheduler.pool_timer_callbacks.remove(&work);
                    return Err(error.into());
                }
            }
        })();
        self.task_scheduler.timer_driver_running = false;
        let outcome = outcome.map_err(|error| self.normalize_trap(error));
        outcome.map_err(|error| match error {
            Trap::Exception(_) => Error::Host(format!(
                "unhandled managed timer callback: {}",
                self.public_error(error)
            )),
            Trap::Error(error) => error,
        })
    }

    fn async_remove_timers_for(&mut self, payload: &Value) -> Result<()> {
        let mut timers = Vec::new();
        for timer in std::mem::take(&mut self.task_scheduler.timers) {
            if self.async_get(&Value::Object(timer.1.object()), PAYLOAD)? != *payload {
                timers.push(timer);
            }
        }
        self.task_scheduler.timers = timers;
        let mut callbacks = HashMap::default();
        for (object, root) in std::mem::take(&mut self.task_scheduler.pool_timer_callbacks) {
            let receiver = Value::Object(object);
            if self.async_get(&receiver, PAYLOAD)? == *payload {
                self.async_set(&receiver, DISPOSED, Value::I32(1))?;
                self.async_set(&receiver, PAYLOAD, Value::Null)?;
            } else {
                callbacks.insert(object, root);
            }
        }
        self.task_scheduler.pool_timer_callbacks = callbacks;
        // poll_tasks first promotes all elapsed timers. A preceding callback
        // may dispose/reset a later promoted timer before it is dispatched.
        // Remove that root too, without removing ordinary continuation work.
        let mut ready = VecDeque::new();
        for work in std::mem::take(&mut self.task_scheduler.ready) {
            let receiver = Value::Object(work.object());
            if !matches!(
                self.async_i32(&receiver, KIND, -1)?,
                DELAY | CANCEL_SOURCE | SEMAPHORE_TIMEOUT | WAIT_TIMEOUT | TIMER_TICK
            ) || self.async_get(&receiver, PAYLOAD)? != *payload
            {
                ready.push_back(work);
            }
        }
        self.task_scheduler.ready = ready;
        self.thread_notify();
        Ok(())
    }

    fn async_add_waiter(&mut self, task: ObjectRef, work: ObjectRef) -> VmResult<()> {
        let task_value = Value::Object(task);
        let work_value = Value::Object(work);
        if matches!(
            self.async_i32(&work_value, KIND, -1)?,
            pipelines::RESUME_LOOP | pipelines::APM_CALLBACK
        ) && self.async_i32(&task_value, ASYNC_CONTINUATIONS, 0)? != 0
        {
            crate::platform::require_native_threads()?;
            self.check_pool_work_admission()?;
            self.thread_pool_ensure_capacity(1)?;
        }
        if self.async_i32(&task_value, POOL_DISPATCH, 0)? != 0
            || self.async_i32(&work_value, POOL_DISPATCH, 0)? != 0
        {
            self.async_set(&task_value, POOL_DISPATCH, Value::I32(1))?;
            self.async_set(&work_value, POOL_DISPATCH, Value::I32(1))?;
            if let Value::Object(output) = self.async_get(&work_value, TASK)? {
                self.async_set(&Value::Object(output), POOL_DISPATCH, Value::I32(1))?;
            }
            // A pool task may await a delay created earlier by its host. Its
            // timer/cancellation source must then progress without a host pump.
            let source = self.async_get(&task_value, SOURCE)?;
            let timers: Vec<_> = self
                .task_scheduler
                .timers
                .iter()
                .map(|(_, root)| root.object())
                .collect();
            let mut promoted = false;
            for timer in timers {
                let payload = self.async_get(&Value::Object(timer), PAYLOAD)?;
                if payload == task_value || (!matches!(source, Value::Null) && payload == source) {
                    self.async_set(&Value::Object(timer), POOL_DISPATCH, Value::I32(1))?;
                    promoted = true;
                }
            }
            if promoted {
                self.async_start_timer_driver()?;
                self.thread_notify();
            }
        }
        if self.async_status(task)? >= SUCCEEDED {
            return self.async_enqueue(work);
        }
        let mut waiters = self.async_list(&Value::Object(task), WAITERS)?;
        waiters.push(Value::Object(work));
        self.async_set_list(&Value::Object(task), WAITERS, waiters)?;
        Ok(())
    }

    fn async_detach_inputs(&mut self, task: ObjectRef) -> Result<()> {
        let sources = self.async_list(&Value::Object(task), SOURCES)?;
        self.async_set(&Value::Object(task), SOURCES, Value::Null)?;
        if sources.is_empty() {
            return Ok(());
        }
        for input in sources {
            let existing = self.async_list(&input, WAITERS)?;
            for work in existing {
                if self.async_get(&work, TASK)? == Value::Object(task) {
                    // Detachment also runs during admission rollback. Remove
                    // only this task's nodes without requiring another managed
                    // array allocation when the heap budget is already full.
                    scheduler::remove_registered_work(self, &input, WAITERS, work.as_object()?)?;
                }
            }
        }
        let mut ready = VecDeque::new();
        for work in std::mem::take(&mut self.task_scheduler.ready) {
            let receiver = Value::Object(work.object());
            if !matches!(
                self.async_i32(&receiver, KIND, -1)?,
                ALL | ANY | WAIT_COMPLETE | factory::MULTI_ALL | factory::MULTI_ANY
            ) || self.async_get(&receiver, TASK)? != Value::Object(task)
            {
                ready.push_back(work);
            }
        }
        self.task_scheduler.ready = ready;
        Ok(())
    }

    fn async_complete(
        &mut self,
        task: ObjectRef,
        status: i32,
        result: Value,
        error: Value,
    ) -> VmResult<bool> {
        attachment::complete(self, task, status, result, error)
    }

    fn async_token_value(&mut self, token: &Value) -> Result<Value> {
        if matches!(token, Value::Null) {
            let ty = self.builtin_type("System.Threading.CancellationToken");
            Ok(self.async_struct(ty, &[]))
        } else {
            self.deref(token)
        }
    }

    fn async_exception_token(&mut self, object: ObjectRef) -> Result<Value> {
        let token = if matches!(self.heap.get(object)?, ObjectData::Instance { .. }) {
            self.async_get(&Value::Object(object), CANCELLATION_TOKEN)?
        } else {
            Value::Null
        };
        self.async_token_value(&token)
    }

    fn async_cancellation_exception(
        &mut self,
        name: &str,
        token: Value,
        task: Option<ObjectRef>,
    ) -> Result<ObjectRef> {
        let ty = self.builtin_type(name);
        let token = self.async_token_value(&token)?;
        let message = self.string(if task.is_some() {
            "A task was canceled."
        } else {
            "The operation was canceled."
        })?;
        let fields = HashMap::from_iter([
            (field(&ty, EXCEPTION_MESSAGE), Value::Object(message)),
            (field(&ty, CANCELLATION_TOKEN), token),
            (
                field(&ty, TASK),
                task.map(Value::Object).unwrap_or(Value::Null),
            ),
        ]);
        self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })
    }

    fn async_task_canceled_error(&mut self, task: ObjectRef) -> Result<ObjectRef> {
        let token = self.async_get(&Value::Object(task), CANCELLATION_TOKEN)?;
        self.async_cancellation_exception(
            "System.Threading.Tasks.TaskCanceledException",
            token,
            Some(task),
        )
    }

    fn async_run(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if e.signature.has_this
            || !matches!(args.len(), 1 | 2)
            || e.method_args.len() > 1
            || (args.len() == 2
                && !self.async_parameter_is(e, 1, "System.Threading.CancellationToken")?)
        {
            return Err(unsupported(e));
        }
        let delegate_type = self.resolve_sig(
            e.assembly,
            &e.signature.params[0],
            &e.owner.generic_args,
            &e.method_args,
        )?;
        let delegate_name = self.base_type_name(&delegate_type)?;
        let result_type = e.method_args.first().cloned();
        let expected_task = self.async_task_type(result_type.clone());
        let declared_return = self.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &e.method_args,
        )?;
        let unwrap = if delegate_name == "System.Action"
            && result_type.is_none()
            && delegate_type.generic_args.is_empty()
        {
            false
        } else if delegate_name == "System.Func`1" && delegate_type.generic_args.len() == 1 {
            if result_type.as_ref() == delegate_type.generic_args.first() {
                false
            } else if delegate_type.generic_args[0] == expected_task {
                true
            } else {
                return Err(unsupported(e));
            }
        } else {
            return Err(unsupported(e));
        };
        if declared_return != expected_task {
            return Err(unsupported(e));
        }
        if matches!(args[0], Value::Null) {
            return Err(null_error(if delegate_name == "System.Action" {
                "action"
            } else {
                "function"
            })
            .into());
        }
        let delegate = args[0].clone();
        if !matches!(
            self.heap.get(delegate.as_object()?)?,
            ObjectData::Delegate { .. }
        ) {
            return Err(arg_error("Task.Run requires a delegate").into());
        }
        let cancellation = self.async_token_value(args.get(1).unwrap_or(&Value::Null))?;
        let task = self.async_new_task(result_type)?;
        self.lifecycle_set_run_options(task, unwrap)?;
        self.async_set(&Value::Object(task), POOL_DISPATCH, Value::I32(1))?;
        self.async_set(
            &Value::Object(task),
            CANCELLATION_TOKEN,
            cancellation.clone(),
        )?;
        if self.async_token_cancelled(&cancellation)? {
            self.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
        } else {
            self.async_set(&Value::Object(task), STATUS, Value::I32(2))?; // WaitingToRun
            let context = self.capture_execution_context()?;
            let roots = [
                Value::Object(task),
                delegate.clone(),
                cancellation.clone(),
                context.clone(),
            ];
            self.queue_thread_pool(&roots, move |runtime| {
                let outcome = runtime.with_execution_context(context, |runtime| {
                    runtime
                        .lifecycle_run_worker(task, delegate, cancellation, unwrap)
                        .map(|_| None)
                });
                outcome
                    .map(|_| ())
                    .map_err(|error| runtime.public_error(error))
            })?;
        }
        Ok(Some(Value::Object(task)))
    }

    fn async_run_worker(
        &mut self,
        task: ObjectRef,
        delegate: Value,
        cancellation: Value,
        unwrap: bool,
    ) -> VmResult<()> {
        if self.async_token_cancelled(&cancellation)? {
            self.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
            return Ok(());
        }
        self.async_set(&Value::Object(task), STATUS, Value::I32(3))?; // Running
        let outcome =
            self.with_exception_boundary(|runtime| runtime.async_invoke_delegate(delegate, vec![]));
        match outcome.map_err(|error| self.normalize_trap(error)) {
            Ok(value) if unwrap => {
                let value = value.unwrap_or(Value::Null);
                if matches!(value, Value::Null) {
                    self.async_set(&Value::Object(task), CANCELLATION_TOKEN, Value::Null)?;
                    self.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
                } else {
                    let inner = self.async_task_object(&value)?;
                    if self.async_status(inner)? >= SUCCEEDED {
                        self.async_propagate_task(inner, task)?;
                    } else {
                        self.async_set(&Value::Object(task), STATUS, Value::I32(WAITING))?;
                        self.async_set_list(&Value::Object(task), SOURCES, vec![value.clone()])?;
                        let work =
                            self.async_work(UNWRAP, value, Value::Null, Value::Object(task))?;
                        self.async_add_waiter(inner, work)?;
                    }
                }
            }
            Ok(value) => {
                self.async_complete(task, SUCCEEDED, value.unwrap_or(Value::Null), Value::Null)?;
            }
            Err(Trap::Exception(error)) => {
                let actual = self.value_type(&Value::Object(error))?;
                let oce = self.builtin_type("System.OperationCanceledException");
                let exception_token = self.async_exception_token(error)?;
                let matching_token = self.async_get(&exception_token, SOURCE)?
                    == self.async_get(&cancellation, SOURCE)?
                    && self.async_token_cancelled(&exception_token)?
                        == self.async_token_cancelled(&cancellation)?;
                let canceled = self.type_assignable(&actual, &oce)?
                    && (unwrap || (self.async_token_cancelled(&cancellation)? && matching_token));
                if canceled {
                    self.async_set(&Value::Object(task), CANCELLATION_TOKEN, exception_token)?;
                }
                self.async_complete(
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

    fn async_propagate_task(&mut self, inner: ObjectRef, output: ObjectRef) -> VmResult<()> {
        let status = self.async_status(inner)?;
        if status < SUCCEEDED {
            return Err(invalid("unwrap continuation ran before its task completed").into());
        }
        let receiver = Value::Object(inner);
        let token = self.async_get(&receiver, CANCELLATION_TOKEN)?;
        self.async_set(&Value::Object(output), CANCELLATION_TOKEN, token)?;
        if status == FAULTED {
            let errors = self
                .async_errors(inner)?
                .into_iter()
                .map(Value::Object)
                .collect();
            self.async_set_list(&Value::Object(output), ERRORS, errors)?;
        }
        let result = self.async_get(&receiver, RESULT)?;
        let error = self.async_get(&receiver, ERROR)?;
        self.async_complete(output, status, result, error)?;
        Ok(())
    }

    fn async_aggregate_many(&mut self, errors: Vec<ObjectRef>) -> Result<ObjectRef> {
        let ty = self.builtin_type("System.AggregateException");
        let mut message = "One or more errors occurred.".to_string();
        for error in &errors {
            message.push_str(&format!(" ({})", self.exception_details(*error)?.1));
        }
        let message = self.string(&message)?;
        let exception = self.builtin_type("System.Exception");
        let array = self.async_array(
            exception,
            errors.iter().copied().map(Value::Object).collect(),
        )?;
        let mut fields = HashMap::default();
        fields.insert(field(&ty, EXCEPTION_MESSAGE), Value::Object(message));
        fields.insert(
            field(&ty, EXCEPTION_INNER),
            errors
                .first()
                .copied()
                .map(Value::Object)
                .unwrap_or(Value::Null),
        );
        fields.insert(field(&ty, ERRORS), Value::Object(array));
        self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })
    }

    fn async_errors(&mut self, task: ObjectRef) -> Result<Vec<ObjectRef>> {
        let errors = self.async_list(&Value::Object(task), ERRORS)?;
        if errors.is_empty() {
            Ok(vec![self.async_error_object(task)?])
        } else {
            errors.iter().map(Value::as_object).collect()
        }
    }

    fn async_error_object(&mut self, task: ObjectRef) -> Result<ObjectRef> {
        match self.async_get(&Value::Object(task), ERROR)? {
            Value::Object(o) => Ok(o),
            _ if self.async_status(task)? == CANCELLED => self.async_task_canceled_error(task),
            _ => Err(invalid("faulted Task has no exception")),
        }
    }

    fn async_result(&mut self, task: ObjectRef, aggregate: bool) -> VmResult<Option<Value>> {
        self.async_wait(task, None)?;
        match self.async_status(task)? {
            FAULTED | CANCELLED => {
                if aggregate {
                    attachment::observe_exception(self, task)?;
                }
                let error = self.async_error_object(task)?;
                Err(Trap::Exception(if aggregate {
                    let errors = if self.async_status(task)? == CANCELLED {
                        vec![self.async_task_canceled_error(task)?]
                    } else {
                        self.async_errors(task)?
                    };
                    self.async_aggregate_many(errors)?
                } else {
                    error
                }))
            }
            SUCCEEDED => {
                let ty = self.value_type(&Value::Object(task))?;
                Ok(if ty.generic_args.is_empty() {
                    None
                } else {
                    Some(self.async_get(&Value::Object(task), RESULT)?)
                })
            }
            _ => Err(invalid("wait did not complete Task").into()),
        }
    }

    fn async_poll_inner(&mut self, max_callbacks: usize) -> VmResult<usize> {
        let mut executed = 0;
        while executed < max_callbacks {
            let now = if self.task_scheduler.timers.is_empty() {
                None
            } else {
                Some(crate::platform::instant_now()?)
            };
            let mut pending = Vec::new();
            for (deadline, work) in std::mem::take(&mut self.task_scheduler.timers) {
                if now.is_some_and(|now| deadline <= now)
                    && self.async_i32(&Value::Object(work.object()), POOL_DISPATCH, 0)? == 0
                {
                    self.timer_mark_queued(work.object())?;
                    self.task_scheduler.ready.push_back(work);
                } else {
                    pending.push((deadline, work));
                }
            }
            self.task_scheduler.timers = pending;
            let Some(work) = self.task_scheduler.ready.pop_front() else {
                break;
            };
            self.async_execute_work(work.object())?;
            executed += 1;
        }
        Ok(executed)
    }

    /// Run at most `max_callbacks` ready continuations on the calling managed
    /// thread. This does not sleep. Unity hosts can call it once per frame.
    pub fn poll_tasks(&mut self, max_callbacks: usize) -> Result<usize> {
        let top = self.frames.is_empty();
        if top {
            self.reset_step_budget();
        }
        let result = self.async_poll_inner(max_callbacks);
        let result = result.map_err(|trap| self.public_error(trap));
        if top {
            self.pending_exception = None;
        }
        result
    }

    /// Drive one Task to completion, returning its result or the original
    /// awaited exception. Only this runtime's event loop is progressed; external
    /// completion with no runnable/timed work returns an explicit error.
    pub fn run_task(&mut self, task: ObjectRef) -> Result<Option<Value>> {
        let top = self.frames.is_empty();
        if top {
            self.reset_step_budget();
        }
        let result = (|| {
            let task = self.async_task_object(&Value::Object(task))?;
            let _root = self.heap.root(task)?;
            self.async_result(task, false)
        })();
        let result = result.map_err(|trap| self.public_error(trap));
        if top {
            self.pending_exception = None;
        }
        result
    }

    fn async_wait(&mut self, task: ObjectRef, timeout: Option<Duration>) -> VmResult<bool> {
        self.async_wait_cancellable(task, timeout, None)
    }

    fn async_wait_cancellable(
        &mut self,
        task: ObjectRef,
        timeout: Option<Duration>,
        token: Option<&Value>,
    ) -> VmResult<bool> {
        let _root = self.heap.root(task)?;
        if self.async_status(task)? >= SUCCEEDED {
            return Ok(true);
        }
        if timeout.is_none() && !scheduler::can_cancel(self, token)? {
            scheduler::inline_for_wait(self, task)?;
            if self.async_status(task)? >= SUCCEEDED {
                return Ok(true);
            }
        }
        // Unbounded host-pumped work does not require an OS clock. A zero
        // timeout is also a purely observational operation.
        let start = timeout
            .filter(|limit| !limit.is_zero())
            .map(|_| crate::platform::instant_now())
            .transpose()?;
        while self.async_status(task)? < SUCCEEDED {
            self.async_check_cancellation(token)?;
            let remaining = timeout
                .map(|limit| start.map_or(limit, |start| limit.saturating_sub(start.elapsed())));
            if remaining == Some(Duration::ZERO) {
                return Ok(false);
            }
            self.async_progress_wait(remaining)?;
        }
        Ok(true)
    }

    fn async_progress_wait(&mut self, remaining: Option<Duration>) -> VmResult<()> {
        if self.async_poll_inner(1)? != 0 {
            return Ok(());
        }
        let next = self.task_scheduler.timers.iter().map(|(at, _)| *at).min();
        let sleep = match next {
            Some(deadline) => {
                let until_timer = crate::platform::remaining(deadline)?;
                remaining.map_or(until_timer, |limit| until_timer.min(limit))
            }
            None if remaining.is_some() => remaining.unwrap(),
            // A managed worker may be waiting for a host-held completion
            // source even if it is the only currently runnable guest thread.
            // Keep the embedding run_task fail-fast contract for an idle host.
            None if self.has_thread_work() || self.thread_worker => {
                self.thread_wait_park(None)?;
                return Ok(());
            }
            None => return Err(Error::Unsupported("pending Task has no runnable continuation or timer; complete its TaskCompletionSource and call poll_tasks/run_task again; no managed worker can currently complete it".into()).into()),
        };
        self.thread_wait_park(Some(sleep.min(Duration::from_millis(5))))?;
        Ok(())
    }

    fn async_wait_multiple(
        &mut self,
        tasks: &[ObjectRef],
        options: &TaskWaitArguments,
        any: bool,
    ) -> VmResult<Option<usize>> {
        if any {
            return self.async_wait_any(tasks, options);
        }
        // The caller may mutate its task array from a continuation. Keep every
        // original task alive independently of the caller's changing storage.
        let _roots: Vec<_> = tasks
            .iter()
            .map(|task| self.heap.root(*task))
            .collect::<Result<_>>()?;
        if options.timeout.is_none() && !scheduler::can_cancel(self, options.cancellation.as_ref())?
        {
            for task in tasks.iter().rev() {
                if self.async_status(*task)? < SUCCEEDED {
                    scheduler::inline_for_wait(self, *task)?;
                }
            }
        }
        let mut start: Option<Instant> = None;
        loop {
            self.async_check_cancellation(options.cancellation.as_ref())?;
            let mut all_completed = true;
            for task in tasks {
                if self.async_status(*task)? < SUCCEEDED {
                    all_completed = false;
                }
            }
            if all_completed {
                return Ok(Some(0));
            }
            if start.is_none() && options.timeout.is_some_and(|limit| !limit.is_zero()) {
                start = Some(crate::platform::instant_now()?);
            }
            let remaining = options
                .timeout
                .map(|limit| start.map_or(limit, |start| limit.saturating_sub(start.elapsed())));
            if remaining == Some(Duration::ZERO) {
                return Ok(None);
            }
            self.async_progress_wait(remaining)?;
        }
    }

    fn async_wait_any(
        &mut self,
        tasks: &[ObjectRef],
        options: &TaskWaitArguments,
    ) -> VmResult<Option<usize>> {
        self.async_check_cancellation(options.cancellation.as_ref())?;
        for (index, task) in tasks.iter().enumerate() {
            if self.async_status(*task)? >= SUCCEEDED {
                return Ok(Some(index));
            }
        }
        if tasks.is_empty() || options.timeout == Some(Duration::ZERO) {
            return Ok(None);
        }
        // Record the first completion as it occurs, rather than scanning
        // indices after an entire callback may have completed several inputs.
        let input_type = self.async_task_type(None);
        let selected = self.async_new_task(Some(input_type))?;
        let _root = self.heap.root(selected)?;
        self.async_set_list(
            &Value::Object(selected),
            SOURCES,
            tasks.iter().copied().map(Value::Object).collect(),
        )?;
        for task in tasks {
            let work = self.async_work(
                ANY,
                Value::Object(*task),
                Value::Null,
                Value::Object(selected),
            )?;
            self.async_add_waiter(*task, work)?;
        }
        let outcome = (|| {
            if !self.async_wait_cancellable(
                selected,
                options.timeout,
                options.cancellation.as_ref(),
            )? {
                return Ok(None);
            }
            let input = self
                .async_get(&Value::Object(selected), RESULT)?
                .as_object()?;
            Ok(tasks.iter().position(|task| *task == input))
        })();
        // Timeout, cancellation and an explicit no-progress failure all undo
        // their temporary registrations on still-pending inputs.
        self.async_detach_inputs(selected)?;
        outcome
    }

    fn async_invoke_state(&mut self, state: Value) -> VmResult<()> {
        let owner = self.builtin_type("System.Runtime.CompilerServices.IAsyncStateMachine");
        let result =
            self.async_interface_call(state, owner, "MoveNext", &[], TypeHandle::builtin(1), &[])?;
        if result.is_some() {
            return Err(invalid("IAsyncStateMachine.MoveNext must return void").into());
        }
        Ok(())
    }

    pub(super) fn async_invoke_delegate(
        &mut self,
        delegate: Value,
        args: Vec<Value>,
    ) -> VmResult<Option<Value>> {
        let object = delegate.as_object()?;
        let invocations = match self.heap.get(object)? {
            ObjectData::Delegate { invocations, .. } => invocations.clone(),
            _ => return Err(arg_error("continuation must be a delegate").into()),
        };
        let _root = self.heap.root(object)?;
        let mut result = None;
        for invocation in invocations {
            let (target, call_args) = self.reflection_delegate_target(&invocation, &args)?;
            result = self.invoke_target(target, call_args)?;
        }
        Ok(result)
    }

    pub(super) fn async_continuation_target(
        &mut self,
        assembly: usize,
        token: u32,
        type_args: &[TypeHandle],
    ) -> Option<CallTarget> {
        if let Some(target) = factory::callback_target(self, assembly, token) {
            return Some(target);
        }
        if assembly != usize::MAX
            || !matches!(
                token,
                CONTINUATION_BRIDGE
                    | CONTINUATION_NO_STATE_BRIDGE
                    | VALUE_TASK_ACTION_BRIDGE
                    | VALUE_SOURCE_TASK_BRIDGE
                    | WAIT_TIMER_BRIDGE
                    | DELAY_TIMER_BRIDGE
                    | CTS_TIMER_BRIDGE
                    | TASK_SCHEDULER_BRIDGE
            )
        {
            return None;
        }
        let mut owner = self.builtin_type(match token {
            VALUE_TASK_ACTION_BRIDGE => "UnityClr.ValueTaskActionContinuation",
            VALUE_SOURCE_TASK_BRIDGE => "UnityClr.ValueTaskSourceContinuation",
            WAIT_TIMER_BRIDGE => "UnityClr.WaitTimerCallback",
            DELAY_TIMER_BRIDGE => "UnityClr.DelayTimerCallback",
            CTS_TIMER_BRIDGE => "UnityClr.CancellationTimerCallback",
            TASK_SCHEDULER_BRIDGE => "UnityClr.TaskSchedulerCallback",
            _ => "UnityClr.AsyncContinuation",
        });
        if matches!(
            token,
            WAIT_TIMER_BRIDGE | DELAY_TIMER_BRIDGE | CTS_TIMER_BRIDGE
        ) {
            owner.generic_args = (type_args.to_vec()).into();
        }
        Some(CallTarget::External(std::sync::Arc::new(ExternalMethod {
            owner,
            name: "Invoke".into(),
            signature: MethodSig {
                has_this: matches!(token, CONTINUATION_BRIDGE | CONTINUATION_NO_STATE_BRIDGE),
                explicit_this: false,
                generic_arity: 0,
                return_type: TypeSig::Void,
                params: if token == CONTINUATION_NO_STATE_BRIDGE {
                    vec![]
                } else {
                    vec![TypeSig::Object]
                },
                calling_convention: 0,
                sentinel: None,
            },
            assembly: 0,
            method_args: vec![],
            method_token: None,
        })))
    }

    fn async_capture_synchronization_context(
        &mut self,
        work: ObjectRef,
        awaiter: &Value,
    ) -> Result<()> {
        if self.async_i32(awaiter, CONTINUE_ON_CONTEXT, 1)? == 0 {
            return Ok(());
        }
        let sync = self.synchronization_context.clone();
        if !matches!(sync, Value::Null) {
            let actual = self.value_type(&sync)?;
            if !actual.is_builtin()
                || self.base_type_name(&actual)? != "System.Threading.SynchronizationContext"
            {
                return self.async_set(&Value::Object(work), SYNCHRONIZATION_CONTEXT, sync);
            }
        }
        scheduler::capture_await(self, work)
    }

    /// Resolve a private non-generic descriptor whose method_args carry exact
    /// signature types. Those substitutions are needed during slot matching,
    /// but are not generic arguments of the resulting managed method.
    fn async_bridge_target(
        &mut self,
        method: ExternalMethod,
        receiver: &Value,
    ) -> Result<CallTarget> {
        if method.assembly != usize::MAX
            || method.method_token.is_some()
            || method.signature.generic_arity != 0
        {
            return Err(invalid(
                "async signature bridge requires an internal non-generic descriptor",
            ));
        }
        let mut target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), receiver)?;
        if let CallTarget::Managed(managed) = &mut target {
            if self
                .assembly(managed.assembly)?
                .method(managed.token)?
                .signature
                .generic_arity
                != 0
            {
                return Err(invalid("async signature bridge resolved a generic method"));
            }
            managed.method_args.clear();
        }
        Ok(target)
    }

    fn async_context_method(
        &mut self,
        sync: Value,
        name: &str,
        values: Vec<Value>,
    ) -> VmResult<()> {
        let callback_type = self.builtin_type("System.Threading.SendOrPostCallback");
        let method = ExternalMethod {
            owner: self.builtin_type("System.Threading.SynchronizationContext"),
            name: name.into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                return_type: TypeSig::Void,
                params: if values.is_empty() {
                    vec![]
                } else {
                    vec![TypeSig::MVar(0), TypeSig::Object]
                },
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![callback_type],
            method_token: None,
        };
        let target = self.async_bridge_target(method, &sync)?;
        let mut args = vec![sync];
        args.extend(values);
        self.invoke_target(target, args).map(|_| ())
    }

    fn async_dispatch_context(
        &mut self,
        work: ObjectRef,
        sync: Value,
        method: &str,
    ) -> VmResult<()> {
        let _work = self.heap.root(work)?;
        let callback_type = self.builtin_type("System.Threading.SendOrPostCallback");
        let callback = self.heap.allocate(ObjectData::Delegate {
            ty: callback_type,
            invocations: vec![DelegateTarget {
                method: MethodHandle::new(usize::MAX, CONTINUATION_BRIDGE),
                target: Value::Object(work),
            }],
        })?;
        let _callback = self.heap.root(callback)?;
        if matches!(
            self.async_i32(&Value::Object(work), KIND, -1)?,
            MOVE_NEXT | AWAIT_ACTION
        ) {
            return attachment::post_await(self, work, sync, method, callback);
        }
        self.async_context_method(sync, method, vec![Value::Object(callback), Value::Null])
    }

    fn async_execute_work(&mut self, work: ObjectRef) -> VmResult<()> {
        let _work = self.heap.root(work)?;
        let receiver = Value::Object(work);
        let kind = self.async_i32(&receiver, KIND, -1)?;
        let context = self.async_get(&receiver, EXECUTION_CONTEXT)?;
        if matches!(
            kind,
            MOVE_NEXT | AWAIT_ACTION | pipelines::RESUME_LOOP | pipelines::APM_CALLBACK
        ) {
            return attachment::execute_await(self, work, context, kind);
        }
        if !matches!(context, Value::Null) || matches!(kind, MOVE_NEXT | CONTINUE_WITH) {
            self.with_execution_context(context, |runtime| {
                runtime.async_execute_work_inner(work).map(|_| None)
            })
            .map(|_| ())
        } else {
            self.async_execute_work_inner(work)
        }
    }

    fn async_execute_work_inner(&mut self, work: ObjectRef) -> VmResult<()> {
        let receiver = Value::Object(work);
        let kind = self.async_i32(&receiver, KIND, -1)?;
        let payload = self.async_get(&receiver, PAYLOAD)?;
        let other = self.async_get(&receiver, OTHER)?;
        let task = self.async_get(&receiver, TASK)?;
        match kind {
            pipelines::CANCEL_OPERATION => pipelines::cancel(self, payload),
            pipelines::COMPLETION_CALLBACKS => pipelines::execute_callbacks(self, payload, other),
            pipelines::RESUME_LOOP => pipelines::resume_loop(self, payload),
            pipelines::APM_CALLBACK => pipelines::apm_callback(self, &receiver),
            MOVE_NEXT => {
                let state = match payload {
                    Value::Object(o) if matches!(self.heap.get(o)?, ObjectData::Boxed { .. }) => {
                        Value::ByRef(ManagedByRef::Boxed(o))
                    }
                    other => other,
                };
                self.async_invoke_state(state)
            }
            ACTION | AWAIT_ACTION => {
                let args = match self.async_i32(&receiver, HAS_STATE, 0)? {
                    0 => vec![],
                    1 => vec![other],
                    2 => vec![other, self.async_get(&receiver, SOURCE)?],
                    _ => return Err(invalid("invalid cancellation callback signature").into()),
                };
                self.async_invoke_delegate(payload, args)?;
                Ok(())
            }
            DELAY => {
                self.async_complete(payload.as_object()?, SUCCEEDED, Value::Null, Value::Null)?;
                self.completion_cleanup_timer(payload.as_object()?)?;
                Ok(())
            }
            CANCEL_TASK => {
                self.async_complete(payload.as_object()?, CANCELLED, Value::Null, Value::Null)?;
                Ok(())
            }
            lifecycle::CANCEL_CREATED_TASK => self.lifecycle_cancel_created(payload.as_object()?),
            CANCEL_SOURCE => self.async_notify_cancellation(payload.as_object()?, false),
            TIMER_TICK => self.timer_fire(work),
            BLOCKING_SIGNAL => self
                .async_complete(task.as_object()?, SUCCEEDED, Value::Null, Value::Null)
                .map(|_| ()),
            SEMAPHORE_TIMEOUT | SEMAPHORE_CANCEL => {
                self.semaphore_wake_wait(payload.as_object()?, kind == SEMAPHORE_CANCEL)
            }
            SYNC_PRIMITIVE_CANCEL => self.sync_primitive_cancel(payload.as_object()?),
            BLOCKING_COLLECTION_CANCEL => {
                self.thread_notify();
                Ok(())
            }
            channels::CANCEL_OPERATION | channels::RESUME_LOOP => {
                channels::execute_work(self, work)
            }
            factory::MULTI_ALL | factory::MULTI_ANY | factory::APM_END => {
                factory::execute_work(self, work)
            }
            VALUE_SOURCE_COMPLETE => self.value_source_finish_task(work),
            WAIT_COMPLETE | WAIT_TIMEOUT | WAIT_CANCEL | CANCEL_ASYNC => {
                self.completion_execute(work)
            }
            ALL => self.async_finish_all(task.as_object()?, payload),
            ANY => {
                self.async_complete(task.as_object()?, SUCCEEDED, payload, Value::Null)?;
                Ok(())
            }
            UNWRAP => self.async_propagate_task(payload.as_object()?, task.as_object()?),
            CONTINUE_WITH => {
                let output = task.as_object()?;
                self.lifecycle_with_current_task(output, false, |runtime| {
                    let outcome = runtime.with_exception_boundary(|runtime| {
                        runtime.async_invoke_delegate(payload, vec![other])
                    });
                    match outcome.map_err(|error| runtime.normalize_trap(error)) {
                        Ok(value) => {
                            runtime.async_complete(
                                output,
                                SUCCEEDED,
                                value.unwrap_or(Value::Null),
                                Value::Null,
                            )?;
                        }
                        Err(Trap::Exception(error)) => {
                            runtime.async_complete(
                                output,
                                FAULTED,
                                Value::Null,
                                Value::Object(error),
                            )?;
                        }
                        Err(error) => return Err(error),
                    }
                    Ok(())
                })
            }
            UNHANDLED_VOID => Err(Trap::Exception(payload.as_object()?)),
            _ => Err(invalid("unknown async work kind").into()),
        }
    }

    fn async_builder_task(&mut self, receiver: &Value, owner: &TypeHandle) -> Result<ObjectRef> {
        if let Value::Object(task) = self.async_get(receiver, TASK)? {
            return Ok(task);
        }
        let task = self.async_new_task(owner.generic_args.first().cloned())?;
        self.async_set(receiver, TASK, Value::Object(task))?;
        Ok(task)
    }

    fn async_builder_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        match (e.name.as_str(), args.len()) {
            ("Create", 0) => {
                let task = self.async_new_task(e.owner.generic_args.first().cloned())?;
                let _task = self.heap.root(task)?;
                if self.base_type_name(&e.owner)?
                    == "System.Runtime.CompilerServices.AsyncVoidMethodBuilder"
                {
                    let sync = self.synchronization_context.clone();
                    if !matches!(sync, Value::Null) {
                        self.async_set(
                            &Value::Object(task),
                            SYNCHRONIZATION_CONTEXT,
                            sync.clone(),
                        )?;
                        self.async_context_method(sync, "OperationStarted", vec![])?;
                    }
                }
                Ok(Some(self.async_struct(
                    e.owner.clone(),
                    &[(TASK, Value::Object(task))],
                )))
            }
            ("Start", 2) => {
                self.with_async_method_context(|runtime| {
                    runtime.async_invoke_state(args[1].clone())
                })?;
                Ok(None)
            }
            ("get_Task", 1) => {
                let task = self.async_builder_task(&args[0], &e.owner)?;
                if self
                    .base_type_name(&e.owner)?
                    .contains("AsyncValueTaskMethodBuilder")
                {
                    let mut ty = self.builtin_type(if e.owner.generic_args.is_empty() {
                        "System.Threading.Tasks.ValueTask"
                    } else {
                        "System.Threading.Tasks.ValueTask`1"
                    });
                    ty.generic_args = e.owner.generic_args.clone();
                    Ok(Some(self.async_struct(ty, &[(TASK, Value::Object(task))])))
                } else {
                    Ok(Some(Value::Object(task)))
                }
            }
            ("SetResult", 1 | 2) => {
                let task = self.async_builder_task(&args[0], &e.owner)?;
                if !self.async_complete(
                    task,
                    SUCCEEDED,
                    args.get(1).cloned().unwrap_or(Value::Null),
                    Value::Null,
                )? {
                    return Err(state_error("Task is already completed").into());
                }
                if self.base_type_name(&e.owner)?
                    == "System.Runtime.CompilerServices.AsyncVoidMethodBuilder"
                {
                    let sync = self.async_get(&Value::Object(task), SYNCHRONIZATION_CONTEXT)?;
                    if !matches!(sync, Value::Null) {
                        self.async_set(&Value::Object(task), SYNCHRONIZATION_CONTEXT, Value::Null)?;
                        self.async_context_method(sync, "OperationCompleted", vec![])?;
                    }
                }
                Ok(None)
            }
            ("SetException", 2) => {
                if matches!(args[1], Value::Null) {
                    return Err(null_error("exception").into());
                }
                let error = args[1].as_object()?;
                let actual = self.value_type(&args[1])?;
                let cancellation = self.builtin_type("System.OperationCanceledException");
                let status = if self.type_assignable(&actual, &cancellation)? {
                    CANCELLED
                } else {
                    FAULTED
                };
                let task = self.async_builder_task(&args[0], &e.owner)?;
                if !self.async_complete(task, status, Value::Null, Value::Object(error))? {
                    return Err(state_error("Task is already completed").into());
                }
                if self.base_type_name(&e.owner)?
                    == "System.Runtime.CompilerServices.AsyncVoidMethodBuilder"
                {
                    let work = self.async_work(
                        UNHANDLED_VOID,
                        Value::Object(error),
                        Value::Null,
                        Value::Null,
                    )?;
                    let _work = self.heap.root(work)?;
                    let sync = self.async_get(&Value::Object(task), SYNCHRONIZATION_CONTEXT)?;
                    if !matches!(sync, Value::Null) {
                        self.async_set(&Value::Object(task), SYNCHRONIZATION_CONTEXT, Value::Null)?;
                        self.async_set(
                            &Value::Object(work),
                            SYNCHRONIZATION_CONTEXT,
                            sync.clone(),
                        )?;
                        let outcome = self.async_enqueue(work);
                        self.complete_with_cleanup(outcome, &[sync.clone()], |runtime| {
                            runtime.async_context_method(sync, "OperationCompleted", vec![])
                        })?;
                    } else {
                        self.async_enqueue(work)?;
                    }
                }
                Ok(None)
            }
            ("SetStateMachine", 2) => {
                if matches!(args[1], Value::Null) {
                    return Err(null_error("stateMachine").into());
                }
                let task = self.async_builder_task(&args[0], &e.owner)?;
                if !matches!(
                    self.async_get(&Value::Object(task), STATE_MACHINE)?,
                    Value::Null
                ) {
                    return Err(state_error("state machine already registered").into());
                }
                self.async_set(&Value::Object(task), STATE_MACHINE, args[1].clone())?;
                Ok(None)
            }
            ("AwaitOnCompleted" | "AwaitUnsafeOnCompleted", 3) => self.async_suspend(e, args),
            _ => Err(unsupported(e)),
        }
    }

    fn async_awaiter_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        name: &str,
    ) -> VmResult<Option<Value>> {
        let yield_awaiter = name.starts_with("System.Runtime.CompilerServices.YieldAwaitable");
        let value_awaiter = name.contains("ValueTask");
        let source_backed = value_awaiter
            && !args.is_empty()
            && !matches!(self.async_get(&args[0], SOURCE)?, Value::Null);
        if source_backed {
            self.value_source_awaiter_validate(e, args, name)?;
        }
        match (e.name.as_str(), args.len()) {
            ("GetAwaiter", 1) => {
                let mut ty = self.builtin_type(if yield_awaiter { "System.Runtime.CompilerServices.YieldAwaitable+YieldAwaiter" } else if value_awaiter && e.owner.generic_args.is_empty() {"System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable+ConfiguredValueTaskAwaiter"} else if value_awaiter {"System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable`1+ConfiguredValueTaskAwaiter"} else if e.owner.generic_args.is_empty() { "System.Runtime.CompilerServices.ConfiguredTaskAwaitable+ConfiguredTaskAwaiter" } else { "System.Runtime.CompilerServices.ConfiguredTaskAwaitable`1+ConfiguredTaskAwaiter" });
                ty.generic_args = e.owner.generic_args.clone();
                let task = if yield_awaiter {
                    Value::Null
                } else {
                    self.async_get(&args[0], TASK)?
                };
                let result = if value_awaiter {
                    self.async_get(&args[0], RESULT)?
                } else {
                    Value::Null
                };
                Ok(Some(self.async_struct(
                    ty,
                    &[
                        (TASK, task),
                        (RESULT, result),
                        (SOURCE, self.async_get(&args[0], SOURCE)?),
                        (
                            VALUE_TASK_TOKEN,
                            Value::I32(self.async_i32(&args[0], VALUE_TASK_TOKEN, 0)?),
                        ),
                        (
                            CONTINUE_ON_CONTEXT,
                            Value::I32(self.async_i32(&args[0], CONTINUE_ON_CONTEXT, 1)?),
                        ),
                        (
                            CONFIGURE_OPTIONS,
                            Value::I32(self.async_i32(&args[0], CONFIGURE_OPTIONS, 0)?),
                        ),
                    ],
                )))
            }
            ("get_IsCompleted", 1) => {
                if source_backed {
                    return Ok(Some(Value::I32(i32::from(
                        self.value_source_status(&args[0], &e.owner)? != 0,
                    ))));
                }
                if yield_awaiter {
                    return Ok(Some(Value::I32(0)));
                }
                if !value_awaiter && self.async_i32(&args[0], CONFIGURE_OPTIONS, 0)? & 4 != 0 {
                    return Ok(Some(Value::I32(0)));
                }
                let task = self.async_get(&args[0], TASK)?;
                if value_awaiter && matches!(task, Value::Null) {
                    return Ok(Some(Value::I32(1)));
                }
                let task = self.async_task_object(&task)?;
                Ok(Some(Value::I32(i32::from(
                    self.async_status(task)? >= SUCCEEDED,
                ))))
            }
            ("GetResult", 1) => {
                if source_backed {
                    return self.value_source_result(&args[0], &e.owner);
                }
                if yield_awaiter {
                    return Ok(None);
                }
                let task = self.async_get(&args[0], TASK)?;
                if value_awaiter && matches!(task, Value::Null) {
                    return self.async_value_task_result(&args[0], &e.owner);
                }
                let task = self.async_task_object(&task)?;
                if !value_awaiter && self.async_i32(&args[0], CONFIGURE_OPTIONS, 0)? & 2 != 0 {
                    self.async_wait(task, None)?;
                    return Ok(None);
                }
                let result = self.async_result(task, false)?;
                Ok(if e.signature.return_type.is_void() {
                    None
                } else {
                    result
                })
            }
            ("OnCompleted" | "UnsafeOnCompleted", 2) => {
                if source_backed {
                    self.value_source_awaiter_register(
                        &args[0],
                        &e.owner,
                        args[1].clone(),
                        e.name == "OnCompleted",
                    )?;
                    return Ok(None);
                }
                if matches!(args[1], Value::Null) {
                    return Err(null_error("continuation").into());
                }
                let work =
                    self.async_work(AWAIT_ACTION, args[1].clone(), Value::Null, Value::Null)?;
                self.async_set(&Value::Object(work), POOL_DISPATCH, Value::I32(1))?;
                if e.name == "OnCompleted" {
                    let context = self.capture_execution_context()?;
                    self.async_set(&Value::Object(work), EXECUTION_CONTEXT, context)?;
                }
                self.async_capture_synchronization_context(work, &args[0])?;
                if yield_awaiter {
                    scheduler::mark_yield(self, work)?;
                }
                let task = if yield_awaiter {
                    Value::Null
                } else {
                    self.async_get(&args[0], TASK)?
                };
                if yield_awaiter || (value_awaiter && matches!(task, Value::Null)) {
                    self.async_enqueue(work)?;
                } else {
                    let task = self.async_task_object(&task)?;
                    self.async_add_waiter(task, work)?;
                }
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }

    fn async_value_task_result(
        &mut self,
        receiver: &Value,
        owner: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let Some(result_ty) = owner.generic_args.first() else {
            return Ok(None);
        };
        let result = self.async_get(receiver, RESULT)?;
        if matches!(result, Value::Null) {
            Ok(Some(self.default_value(result_ty)?))
        } else {
            Ok(Some(result))
        }
    }

    fn async_value_task_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if matches!(
            e.name.as_str(),
            "Equals" | "GetHashCode" | "op_Equality" | "op_Inequality"
        ) {
            return value_equality::call(self, e, args);
        }
        if matches!(
            e.name.as_str(),
            "get_Result"
                | "get_IsCompleted"
                | "get_IsCompletedSuccessfully"
                | "get_IsCanceled"
                | "get_IsFaulted"
                | "GetAwaiter"
                | "ConfigureAwait"
                | "AsTask"
                | "Preserve"
        ) && !e.signature.has_this
        {
            return Err(unsupported(e));
        }
        if e.name == ".ctor" && args.len() == 3 {
            return self.value_source_constructor(e, args);
        }
        let source_backed = e.signature.has_this
            && !args.is_empty()
            && e.name != ".ctor"
            && !matches!(self.async_get(&args[0], SOURCE)?, Value::Null);
        if source_backed {
            self.value_source_value_task_validate(e, args)?;
        }
        match (e.name.as_str(), args.len()) {
            ("FromResult", 1) if !e.signature.has_this => {
                let mut ty = self.builtin_type("System.Threading.Tasks.ValueTask`1");
                ty.generic_args = (e.method_args.clone()).into();
                if ty.generic_args.len() != 1 {
                    return Err(unsupported(e));
                }
                Ok(Some(self.async_struct(ty, &[(RESULT, args[0].clone())])))
            }
            ("FromException" | "FromCanceled", 1) if !e.signature.has_this => {
                let mut method = e.clone();
                method.owner = self.builtin_type("System.Threading.Tasks.Task");
                let task = self
                    .task_call(&method, args)?
                    .ok_or_else(|| invalid("Task factory returned void"))?;
                let mut ty = self.builtin_type(if e.method_args.is_empty() {
                    "System.Threading.Tasks.ValueTask"
                } else {
                    "System.Threading.Tasks.ValueTask`1"
                });
                ty.generic_args = (e.method_args.clone()).into();
                Ok(Some(self.async_struct(ty, &[(TASK, task)])))
            }
            (".ctor", 2) => {
                if matches!(e.signature.params.first(), Some(TypeSig::Var(_))) {
                    self.async_set(&args[0], TASK, Value::Null)?;
                    self.async_set(&args[0], RESULT, args[1].clone())?;
                } else {
                    if matches!(args[1], Value::Null) {
                        return Err(null_error("task").into());
                    }
                    let task = self.async_task_object(&args[1])?;
                    self.async_set(&args[0], TASK, Value::Object(task))?;
                    self.async_set(&args[0], RESULT, Value::Null)?;
                }
                self.async_set(&args[0], SOURCE, Value::Null)?;
                self.async_set(&args[0], VALUE_TASK_TOKEN, Value::I32(0))?;
                Ok(None)
            }
            ("get_CompletedTask", 0) => Ok(Some(self.async_struct(e.owner.clone(), &[]))),
            ("get_Result", 1) => {
                if source_backed {
                    return self.value_source_result(&args[0], &e.owner);
                }
                let task = self.async_get(&args[0], TASK)?;
                if matches!(task, Value::Null) {
                    self.async_value_task_result(&args[0], &e.owner)
                } else {
                    let task = self.async_task_object(&task)?;
                    self.async_result(task, false)
                }
            }
            (
                "get_IsCompleted"
                | "get_IsCompletedSuccessfully"
                | "get_IsCanceled"
                | "get_IsFaulted",
                1,
            ) => {
                let task = self.async_get(&args[0], TASK)?;
                let status = if source_backed {
                    match self.value_source_status(&args[0], &e.owner)? {
                        0 => WAITING,
                        1 => SUCCEEDED,
                        2 => FAULTED,
                        _ => CANCELLED,
                    }
                } else if matches!(task, Value::Null) {
                    SUCCEEDED
                } else {
                    self.async_status(task.as_object()?)?
                };
                let value = match e.name.as_str() {
                    "get_IsCompleted" => status >= SUCCEEDED,
                    "get_IsCompletedSuccessfully" => status == SUCCEEDED,
                    "get_IsCanceled" => status == CANCELLED,
                    _ => status == FAULTED,
                };
                Ok(Some(Value::I32(i32::from(value))))
            }
            ("GetAwaiter", 1) | ("ConfigureAwait", 2) => {
                if e.name == "ConfigureAwait" && e.signature.params.first() != Some(&TypeSig::Bool)
                {
                    return Err(unsupported(e));
                }
                let mut ty =
                    self.builtin_type(match (e.name.as_str(), e.owner.generic_args.is_empty()) {
                        ("GetAwaiter", true) => "System.Runtime.CompilerServices.ValueTaskAwaiter",
                        ("GetAwaiter", false) => {
                            "System.Runtime.CompilerServices.ValueTaskAwaiter`1"
                        }
                        (_, true) => "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable",
                        (_, false) => {
                            "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable`1"
                        }
                    });
                ty.generic_args = e.owner.generic_args.clone();
                Ok(Some(self.async_struct(
                    ty,
                    &[
                        (TASK, self.async_get(&args[0], TASK)?),
                        (RESULT, self.async_get(&args[0], RESULT)?),
                        (SOURCE, self.async_get(&args[0], SOURCE)?),
                        (
                            VALUE_TASK_TOKEN,
                            Value::I32(self.async_i32(&args[0], VALUE_TASK_TOKEN, 0)?),
                        ),
                        (
                            CONTINUE_ON_CONTEXT,
                            Value::I32(if e.name == "ConfigureAwait" {
                                i32::from(args[1].as_i32()? != 0)
                            } else {
                                1
                            }),
                        ),
                    ],
                )))
            }
            ("AsTask", 1) => {
                if source_backed {
                    return self.value_source_as_task(&args[0], &e.owner).map(Some);
                }
                let task = self.async_get(&args[0], TASK)?;
                if !matches!(task, Value::Null) {
                    return Ok(Some(task));
                }
                let result = self
                    .async_value_task_result(&args[0], &e.owner)?
                    .unwrap_or(Value::Null);
                let task = self.async_new_task(e.owner.generic_args.first().cloned())?;
                self.async_complete(task, SUCCEEDED, result, Value::Null)?;
                Ok(Some(Value::Object(task)))
            }
            ("Preserve", 1) => {
                if source_backed {
                    let task = self.value_source_as_task(&args[0], &e.owner)?;
                    Ok(Some(self.async_struct(e.owner.clone(), &[(TASK, task)])))
                } else {
                    Ok(Some(self.deref(&args[0])?))
                }
            }
            _ => Err(unsupported(e)),
        }
    }

    fn async_finish_all(&mut self, output: ObjectRef, array: Value) -> VmResult<()> {
        if self.async_status(output)? >= SUCCEEDED {
            return Ok(());
        }
        let inputs = match self.heap.get(array.as_object()?)? {
            ObjectData::Array { elements, .. } => elements.to_vec(),
            _ => return Err(invalid("WhenAll inputs must be array").into()),
        };
        let mut results = vec![];
        let mut faults = Vec::new();
        let mut cancel = None;
        for input in inputs.iter() {
            let input = self.async_task_object(&input)?;
            let status = self.async_status(input)?;
            if status < SUCCEEDED {
                return Ok(());
            }
            if status == FAULTED {
                faults.extend(self.async_errors(input)?);
            }
            if status == CANCELLED && cancel.is_none() {
                cancel = Some(self.async_error_object(input)?);
            }
            results.push(self.async_get(&Value::Object(input), RESULT)?);
        }
        if let Some(error) = faults.first().copied() {
            self.async_set_list(
                &Value::Object(output),
                ERRORS,
                faults.into_iter().map(Value::Object).collect(),
            )?;
            self.async_complete(output, FAULTED, Value::Null, Value::Object(error))?;
        } else if let Some(error) = cancel {
            self.async_complete(output, CANCELLED, Value::Null, Value::Object(error))?;
        } else {
            let ty = self.value_type(&Value::Object(output))?;
            let result = if let Some(array_ty) = ty.generic_args.first() {
                let (element, _) = self
                    .array_types
                    .get(array_ty)
                    .cloned()
                    .ok_or_else(|| invalid("WhenAll output is not array"))?;
                Value::Object(self.async_array(element, results)?)
            } else {
                Value::Null
            };
            self.async_complete(output, SUCCEEDED, result, Value::Null)?;
        }
        Ok(())
    }

    fn async_interface_noargs(
        &mut self,
        _assembly: usize,
        owner: TypeHandle,
        name: &str,
        return_type: Option<TypeHandle>,
        receiver: &Value,
    ) -> VmResult<Option<Value>> {
        // A bound method type parameter describes the exact resolved return
        // identity without inventing a metadata TypeRef in the caller image.
        let external = ExternalMethod {
            owner,
            name: name.into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: vec![],
                return_type: if return_type.is_some() {
                    TypeSig::MVar(0)
                } else {
                    TypeSig::Void
                },
                calling_convention: 0,
                sentinel: None,
            },
            // All signature types are already resolved into method_args.
            // This is an internal descriptor, never a guest MemberRef.
            assembly: usize::MAX,
            method_args: return_type.into_iter().collect(),
            method_token: None,
        };
        let target = self.async_bridge_target(external, receiver)?;
        let mut receiver = receiver.clone();
        let owner = self.target_owner(&target)?;
        if self.is_value_type(&owner)? {
            if let Value::Object(object) = receiver {
                if matches!(self.heap.get(object)?, ObjectData::Boxed { ty, .. } if ty == &owner) {
                    receiver = Value::ByRef(ManagedByRef::Boxed(object));
                }
            }
        }
        self.invoke_target(target, vec![receiver])
    }

    fn async_validate_task_input(&mut self, input: &Value) -> Result<()> {
        if matches!(input, Value::Null) {
            return Err(arg_error("tasks contains null"));
        }
        self.async_task_object(input)?;
        Ok(())
    }

    fn async_validate_exception_input(&mut self, input: &Value) -> Result<()> {
        let exception = self.builtin_type("System.Exception");
        if matches!(input, Value::Null) || !self.assignable(input, &exception)? {
            return Err(arg_error("exceptions must contain non-null Exceptions"));
        }
        Ok(())
    }

    fn async_snapshot_sequence(
        &mut self,
        method: &ExternalMethod,
        source: &Value,
        element: TypeHandle,
        validate: Option<fn(&mut Runtime, &Value) -> Result<()>>,
    ) -> VmResult<Vec<Value>> {
        if matches!(source, Value::Null) {
            return Err(null_error("sequence").into());
        }
        if let ObjectData::Array { elements, .. } = self.heap.get(source.as_object()?)? {
            let values = elements.to_vec();
            if let Some(validate) = validate {
                for value in values.iter() {
                    validate(self, &value)?;

                }
            }
            return Ok(values.to_vec());
        }
        let mut enumerable = self.builtin_type("System.Collections.Generic.IEnumerable`1");
        enumerable.generic_args.push(element.clone());
        if !self.assignable(source, &enumerable)? {
            return Err(unsupported(method));
        }
        let mut iterator_type = self.builtin_type("System.Collections.Generic.IEnumerator`1");
        iterator_type.generic_args.push(element.clone());
        let mark = self.transient_roots.len();
        self.transient_roots.push(source.clone());
        let outcome = (|| {
            let iterator = self
                .async_interface_noargs(
                    method.assembly,
                    enumerable,
                    "GetEnumerator",
                    Some(iterator_type.clone()),
                    source,
                )?
                .ok_or_else(|| invalid("IEnumerable.GetEnumerator returned void"))?;
            self.transient_roots.push(iterator.clone());
            let mut values = Vec::new();
            let outcome = (|| {
                let nongeneric_iterator = self.builtin_type("System.Collections.IEnumerator");
                let boolean = self.builtin_type("System.Boolean");
                loop {
                    let moved = self
                        .async_interface_noargs(
                            method.assembly,
                            nongeneric_iterator.clone(),
                            "MoveNext",
                            Some(boolean.clone()),
                            &iterator,
                        )?
                        .ok_or_else(|| invalid("IEnumerator.MoveNext returned void"))?
                        .as_i32()?;
                    if moved == 0 {
                        break;
                    }
                    let value = self
                        .async_interface_noargs(
                            method.assembly,
                            iterator_type.clone(),
                            "get_Current",
                            Some(element.clone()),
                            &iterator,
                        )?
                        .ok_or_else(|| invalid("IEnumerator.Current returned void"))?;
                    self.transient_roots.push(value.clone());
                    if let Some(validate) = validate {
                        validate(self, &value)?;
                    }
                    values.push(value);
                }
                Ok(values)
            })();
            // Both the partially collected values and the enumerator remain
            // in transient_roots while exception filters and Dispose execute.
            self.complete_with_cleanup(outcome, std::slice::from_ref(&iterator), |runtime| {
                if !matches!(iterator, Value::Null) {
                    let disposable = runtime.builtin_type("System.IDisposable");
                    runtime.async_interface_noargs(
                        method.assembly,
                        disposable,
                        "Dispose",
                        None,
                        &iterator,
                    )?;
                }
                Ok(())
            })
        })();
        self.transient_roots.truncate(mark);
        outcome
    }

    fn async_combine(&mut self, e: &ExternalMethod, value: &Value) -> VmResult<Option<Value>> {
        if matches!(value, Value::Null) {
            return Err(null_error("tasks").into());
        }
        let element = self.async_task_type(e.method_args.first().cloned());
        let declared = self.resolve_sig(
            e.assembly,
            &e.signature.params[0],
            &e.owner.generic_args,
            &e.method_args,
        )?;
        let supported = self
            .array_types
            .get(&declared)
            .is_some_and(|(ty, rank)| ty == &element && *rank == 1)
            || (declared.is_builtin()
                && self.base_type_name(&declared)? == "System.Collections.Generic.IEnumerable`1"
                && declared.generic_args == [element.clone()]);
        if !supported {
            return Err(unsupported(e));
        }
        // The non-generic WhenAll buffers before validating null entries;
        // generic WhenAll and WhenAny validate during enumeration.
        let validate = (e.name == "WhenAny" || !e.method_args.is_empty())
            .then_some(Self::async_validate_task_input as fn(&mut Runtime, &Value) -> Result<()>);
        let inputs = self.async_snapshot_sequence(e, value, element, validate)?;
        if e.name == "WhenAny" && inputs.is_empty() {
            return Err(arg_error("tasks must not be empty").into());
        }
        let mut tasks = Vec::new();
        for input in &inputs {
            if matches!(input, Value::Null) {
                return Err(arg_error("tasks contains null").into());
            }
            tasks.push(self.async_task_object(input)?);
        }
        let result_ty = if e.name == "WhenAny" {
            Some(self.async_task_type(e.method_args.first().cloned()))
        } else if let Some(element) = e.method_args.first() {
            Some(self.compound_type(element.clone(), CompoundTypeKind::Vector)?)
        } else {
            None
        };
        let output = self.async_new_task(result_ty)?;
        self.async_set_list(&Value::Object(output), SOURCES, inputs.clone())?;
        if e.name == "WhenAny" {
            if let Some(task) = tasks
                .iter()
                .copied()
                .find(|task| self.async_status(*task).is_ok_and(|s| s >= SUCCEEDED))
            {
                self.async_complete(output, SUCCEEDED, Value::Object(task), Value::Null)?;
            } else {
                for task in tasks {
                    let work = self.async_work(
                        ANY,
                        Value::Object(task),
                        Value::Null,
                        Value::Object(output),
                    )?;
                    self.async_add_waiter(task, work)?;
                }
            }
        } else {
            // Clone inputs so mutating the caller's array after registration
            // cannot change the operation being awaited.
            let copy = self.async_array(TypeHandle::builtin(28), inputs)?;
            let work =
                self.async_work(ALL, Value::Object(copy), Value::Null, Value::Object(output))?;
            for task in tasks {
                if self.async_status(task)? < SUCCEEDED {
                    self.async_add_waiter(task, work)?;
                }
            }
            self.async_finish_all(output, Value::Object(copy))?;
        }
        Ok(Some(Value::Object(output)))
    }

    fn async_token_cancelled(&self, token: &Value) -> Result<bool> {
        let source = self.async_get(token, SOURCE)?;
        Ok(if matches!(source, Value::Object(_)) {
            self.async_i32(&source, CANCELED, 0)? != 0
        } else {
            self.async_i32(token, CANCELED, 0)? != 0
        })
    }

    fn async_register_work(&mut self, token: &Value, work: ObjectRef) -> VmResult<bool> {
        if self.async_token_cancelled(token)? {
            self.async_execute_work(work)?;
            return Ok(false);
        }
        let source = self.async_get(token, SOURCE)?;
        if matches!(source, Value::Null) || self.async_i32(&source, DISPOSED, 0)? != 0 {
            // CoreCLR permits Register through a previously obtained token
            // after its source was disposed; no live registration is made.
            return Ok(false);
        }
        self.async_set(&Value::Object(work), REGISTRATION_STATE, Value::I32(1))?;
        let mut callbacks = self.async_list(&source, CALLBACKS)?;
        callbacks.push(Value::Object(work));
        self.async_set_list(&source, CALLBACKS, callbacks)?;
        Ok(true)
    }

    fn async_unregister_work(&mut self, source: &Value, work: &Value) -> Result<bool> {
        if matches!(work, Value::Null) || self.async_i32(work, REGISTRATION_STATE, 0)? != 1 {
            return Ok(false);
        }
        self.async_set(work, REGISTRATION_STATE, Value::I32(0))?;
        self.async_set(work, DISPOSED, Value::I32(1))?;
        // A registration value can outlive Dispose. Its node retains identity
        // and token, but it must not keep the captured delegate/state alive.
        for token in [
            PAYLOAD,
            OTHER,
            TASK,
            EXECUTION_CONTEXT,
            SYNCHRONIZATION_CONTEXT,
        ] {
            self.async_set(work, token, Value::Null)?;
        }
        if !matches!(source, Value::Null) {
            let mut callbacks = self.async_list(source, CALLBACKS)?;
            callbacks.retain(|callback| callback != work);
            self.async_set_list(source, CALLBACKS, callbacks)?;
        }
        Ok(true)
    }

    fn async_linked_source(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let tokens = if args.len() == 2
            && self.async_parameter_is(method, 0, "System.Threading.CancellationToken")?
            && self.async_parameter_is(method, 1, "System.Threading.CancellationToken")?
        {
            args.to_vec()
        } else if args.len() == 1
            && self.async_parameter_is(method, 0, "System.Threading.CancellationToken")?
        {
            args.to_vec()
        } else if args.len() == 1
            && matches!(method.signature.params.first(), Some(TypeSig::SzArray(_)))
        {
            if matches!(args[0], Value::Null) {
                return Err(null_error("tokens").into());
            }
            match self.heap.get(args[0].as_object()?)? {
                ObjectData::Array {
                    elements,
                    element_type,
                    ..
                } if element_type.is_builtin()
                    && self.base_type_name(element_type)?
                        == "System.Threading.CancellationToken" =>
                {
                    elements.to_vec()
                }
                _ => return Err(unsupported(method)),
            }
        } else {
            return Err(unsupported(method));
        };
        if tokens.is_empty() {
            return Err(arg_error("tokens must not be empty").into());
        }
        let ty = self.builtin_type("System.Threading.CancellationTokenSource");
        let source = self.new_object(&ty)?;
        let _root = self.heap.root(source)?;
        let mut links = Vec::new();
        for token in tokens {
            let work = self.async_work(
                CANCEL_SOURCE,
                Value::Object(source),
                Value::Null,
                Value::Null,
            )?;
            self.async_set(
                &Value::Object(work),
                SOURCE,
                self.async_get(&token, SOURCE)?,
            )?;
            if self.async_register_work(&token, work)? {
                links.push(Value::Object(work));
            }
        }
        self.async_set_list(&Value::Object(source), LINKS, links)?;
        Ok(Some(Value::Object(source)))
    }

    fn async_dispose_links(&mut self, source: &Value) -> Result<()> {
        let links = self.async_list(source, LINKS)?;
        for link in links {
            let parent = self.async_get(&link, SOURCE)?;
            self.async_unregister_work(&parent, &link)?;
        }
        self.async_set(source, LINKS, Value::Null)
    }

    fn async_cancel_source(&mut self, source: ObjectRef, first_error: bool) -> VmResult<()> {
        let _source_root = self.heap.root(source)?;
        let source = Value::Object(source);
        if self.async_i32(&source, DISPOSED, 0)? != 0 {
            return Err(managed(
                "System.ObjectDisposedException",
                "CancellationTokenSource is disposed",
            )
            .into());
        }
        self.async_notify_cancellation(source.as_object()?, first_error)
    }

    fn async_notify_cancellation(&mut self, source: ObjectRef, first_error: bool) -> VmResult<()> {
        let _source_root = self.heap.root(source)?;
        let source = Value::Object(source);
        if self.async_i32(&source, CANCELED, 0)? != 0 {
            return Ok(());
        }
        self.async_set(&source, CANCELED, Value::I32(1))?;
        self.async_remove_timers_for(&source)?;
        self.completion_cleanup_timer(source.as_object()?)?;
        self.completion_signal_cancellation_wait_handle(&source)?;
        self.async_execute_cancellation_callbacks(source, first_error)
    }

    fn async_execute_cancellation_callbacks(
        &mut self,
        source: Value,
        first_error: bool,
    ) -> VmResult<()> {
        let _source_root = self.heap.root(source.as_object()?)?;
        let callbacks_storage = self.async_get(&source, CALLBACKS)?;
        let _callbacks_root = match callbacks_storage {
            Value::Object(o) => Some(self.heap.root(o)?),
            _ => None,
        };
        let callbacks = self.async_list(&source, CALLBACKS)?;
        self.async_set(&source, CALLBACKS, Value::Null)?;
        let mut failures = Vec::new();
        for work in callbacks.into_iter().rev() {
            let work = work.as_object()?;
            let _root = self.heap.root(work)?;
            if self.async_i32(&Value::Object(work), REGISTRATION_STATE, 0)? != 1 {
                continue;
            }
            self.async_set(&Value::Object(work), REGISTRATION_STATE, Value::I32(2))?;
            self.async_set(
                &Value::Object(work),
                REGISTRATION_THREAD,
                Value::I64(self.thread_id as i64),
            )?;
            let sync = self.async_get(&Value::Object(work), SYNCHRONIZATION_CONTEXT)?;
            let outcome = self.with_exception_boundary(|runtime| {
                if matches!(sync, Value::Null) {
                    runtime.async_execute_work(work)
                } else {
                    runtime.async_dispatch_context(work, sync, "Send")
                }
            });
            // An intrinsic method-group delegate can return Error::Managed
            // without passing through an IL frame. Capture that exception in
            // the same aggregate as exceptions thrown by managed callbacks.
            let outcome = outcome.map_err(|error| self.normalize_trap(error));
            let _error_root = match &outcome {
                Err(Trap::Exception(error)) => Some(self.heap.root(*error)?),
                _ => None,
            };
            self.async_set(&Value::Object(work), REGISTRATION_STATE, Value::I32(3))?;
            self.async_set(&Value::Object(work), REGISTRATION_THREAD, Value::I64(0))?;
            let completion = self.async_get(&Value::Object(work), REGISTRATION_COMPLETION)?;
            let _completion_root = match completion {
                Value::Object(object) => Some(self.heap.root(object)?),
                _ => None,
            };
            for token in [
                PAYLOAD,
                OTHER,
                TASK,
                REGISTRATION_COMPLETION,
                EXECUTION_CONTEXT,
                SYNCHRONIZATION_CONTEXT,
            ] {
                self.async_set(&Value::Object(work), token, Value::Null)?;
            }
            self.thread_notify();
            if let Value::Object(completion) = completion {
                self.async_complete(completion, SUCCEEDED, Value::Null, Value::Null)?;
            }
            if let Err(error) = outcome {
                if first_error {
                    return Err(error);
                }
                match error {
                    Trap::Exception(o) => {
                        failures.push(self.heap.root(o)?);
                    }
                    other => return Err(other),
                }
            }
        }
        if !failures.is_empty() {
            return Err(Trap::Exception(self.async_aggregate_many(
                failures.iter().map(RootedObject::object).collect(),
            )?));
        }
        Ok(())
    }

    fn async_cancellation_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        name: &str,
    ) -> VmResult<Option<Value>> {
        if name == "System.Threading.CancellationTokenSource" {
            if !e.signature.has_this && e.name == "CreateLinkedTokenSource" {
                return self.async_linked_source(e, args);
            }
            match (e.name.as_str(), args.len()) {
                (".ctor", 1) => Ok(None),
                (".ctor", 2) | ("CancelAfter", 2) => {
                    let milliseconds = self.async_milliseconds(e, 0, &args[1], true)?;
                    if self.async_i32(&args[0], DISPOSED, 0)? != 0 {
                        return Err(managed(
                            "System.ObjectDisposedException",
                            "CancellationTokenSource is disposed",
                        )
                        .into());
                    }
                    self.async_remove_timers_for(&args[0])?;
                    let exact_zero = if self.async_parameter_is(e, 0, "System.TimeSpan")? {
                        self.timespan_ticks(&args[1])? == 0
                    } else {
                        milliseconds == 0
                    };
                    if e.name == ".ctor" && exact_zero {
                        self.async_set(&args[0], CANCELED, Value::I32(1))?;
                    } else if milliseconds >= 0 && self.async_i32(&args[0], CANCELED, 0)? == 0 {
                        let work = self.async_work(
                            CANCEL_SOURCE,
                            args[0].clone(),
                            Value::Null,
                            Value::Null,
                        )?;
                        // A semaphore registration must make progress even if
                        // the host does not pump its cooperative continuations.
                        if self.async_i32(&args[0], POOL_DISPATCH, 0)? != 0 {
                            self.async_set(&Value::Object(work), POOL_DISPATCH, Value::I32(1))?;
                        }
                        self.async_schedule_timer(
                            crate::platform::instant_now()?
                                + Duration::from_millis(milliseconds as u64),
                            work,
                        )?;
                    }
                    Ok(None)
                }
                ("get_IsCancellationRequested", 1) => {
                    Ok(Some(Value::I32(self.async_i32(&args[0], CANCELED, 0)?)))
                }
                ("get_Token", 1) => {
                    if self.async_i32(&args[0], DISPOSED, 0)? != 0 {
                        return Err(managed(
                            "System.ObjectDisposedException",
                            "CancellationTokenSource is disposed",
                        )
                        .into());
                    }
                    let ty = self.builtin_type("System.Threading.CancellationToken");
                    Ok(Some(self.async_struct(ty, &[(SOURCE, args[0].clone())])))
                }
                ("Cancel", 1 | 2) => {
                    self.async_cancel_source(
                        args[0].as_object()?,
                        args.get(1).map(Value::as_i32).transpose()?.unwrap_or(0) != 0,
                    )?;
                    Ok(None)
                }
                ("Dispose", 1) => {
                    self.async_dispose_links(&args[0])?;
                    self.completion_cleanup_timer(args[0].as_object()?)?;
                    self.completion_dispose_cancellation_wait_handle(&args[0])?;
                    self.async_set(&args[0], DISPOSED, Value::I32(1))?;
                    self.async_set(&args[0], CALLBACKS, Value::Null)?;
                    self.async_remove_timers_for(&args[0])?;
                    Ok(None)
                }
                _ => Err(unsupported(e)),
            }
        } else if name == "System.Threading.CancellationToken" {
            match (e.name.as_str(), args.len()) {
                (".ctor", 2) => {
                    self.async_set(
                        &args[0],
                        CANCELED,
                        Value::I32(i32::from(args[1].as_i32()? != 0)),
                    )?;
                    Ok(None)
                }
                ("get_None", 0) => Ok(Some(self.async_struct(e.owner.clone(), &[]))),
                ("get_IsCancellationRequested", 1) => Ok(Some(Value::I32(i32::from(
                    self.async_token_cancelled(&args[0])?,
                )))),
                ("get_CanBeCanceled", 1) => Ok(Some(Value::I32(i32::from(
                    !matches!(self.async_get(&args[0], SOURCE)?, Value::Null)
                        || self.async_token_cancelled(&args[0])?,
                )))),
                ("ThrowIfCancellationRequested", 1) => {
                    if self.async_token_cancelled(&args[0])? {
                        return Err(Trap::Exception(self.async_cancellation_exception(
                            "System.OperationCanceledException",
                            self.deref(&args[0])?,
                            None,
                        )?));
                    }
                    Ok(None)
                }
                ("op_Equality" | "op_Inequality", 2) => {
                    let equal = self.async_get(&args[0], SOURCE)?
                        == self.async_get(&args[1], SOURCE)?
                        && self.async_token_cancelled(&args[0])?
                            == self.async_token_cancelled(&args[1])?;
                    Ok(Some(Value::I32(i32::from(
                        equal == (e.name == "op_Equality"),
                    ))))
                }
                ("Equals", 2) => {
                    if !self.async_signature(
                        e,
                        args,
                        true,
                        0,
                        &[e.owner.clone()],
                        &TypeHandle::builtin(2),
                    ) && !self.async_signature(
                        e,
                        args,
                        true,
                        0,
                        &[TypeHandle::builtin(28)],
                        &TypeHandle::builtin(2),
                    ) {
                        return Err(unsupported(e));
                    }
                    let other = self.deref(&args[1])?;
                    if matches!(other, Value::Null) || self.value_type(&other)? != e.owner {
                        return Ok(Some(Value::I32(0)));
                    }
                    let equal = self.async_get(&args[0], SOURCE)?
                        == self.async_get(&other, SOURCE)?
                        && self.async_token_cancelled(&args[0])?
                            == self.async_token_cancelled(&other)?;
                    Ok(Some(Value::I32(i32::from(equal))))
                }
                ("Register" | "UnsafeRegister", 2..=4) => {
                    if matches!(args[1], Value::Null) {
                        return Err(null_error("callback").into());
                    }
                    let callback_type = self.resolve_sig(
                        e.assembly,
                        &e.signature.params[0],
                        &e.owner.generic_args,
                        &e.method_args,
                    )?;
                    let callback_name = self.base_type_name(&callback_type)?;
                    let callback_arguments = match callback_name.as_str() {
                        "System.Action" if callback_type.is_builtin() => 0,
                        "System.Action`1"
                            if callback_type.is_builtin()
                                && callback_type.generic_args == [TypeHandle::builtin(28)] =>
                        {
                            1
                        }
                        "System.Action`2"
                            if callback_type.is_builtin()
                                && callback_type.generic_args.len() == 2
                                && callback_type.generic_args[0] == TypeHandle::builtin(28)
                                && callback_type.generic_args[1].is_builtin()
                                && self.base_type_name(&callback_type.generic_args[1])?
                                    == "System.Threading.CancellationToken" =>
                        {
                            2
                        }
                        _ => return Err(unsupported(e)),
                    };
                    let has_state = callback_arguments != 0;
                    let valid = if has_state {
                        e.signature.params.get(1) == Some(&TypeSig::Object)
                            && (args.len() == 3
                                || (args.len() == 4
                                    && e.signature.params.get(2) == Some(&TypeSig::Bool)))
                    } else {
                        args.len() == 2
                            || (args.len() == 3
                                && e.signature.params.get(1) == Some(&TypeSig::Bool))
                    };
                    if !valid || (e.name == "UnsafeRegister" && (!has_state || args.len() != 3)) {
                        return Err(unsupported(e));
                    }
                    let work = self.async_work(
                        ACTION,
                        args[1].clone(),
                        if has_state {
                            args[2].clone()
                        } else {
                            Value::Null
                        },
                        Value::Null,
                    )?;
                    if e.name == "Register" {
                        let context = self.capture_execution_context()?;
                        self.async_set(&Value::Object(work), EXECUTION_CONTEXT, context)?;
                        let sync_index = if has_state { 3 } else { 2 };
                        if args
                            .get(sync_index)
                            .map(Value::as_i32)
                            .transpose()?
                            .is_some_and(|value| value != 0)
                        {
                            self.async_set(
                                &Value::Object(work),
                                SYNCHRONIZATION_CONTEXT,
                                self.synchronization_context.clone(),
                            )?;
                        }
                    }
                    if has_state {
                        self.async_set(
                            &Value::Object(work),
                            HAS_STATE,
                            Value::I32(callback_arguments),
                        )?;
                    }
                    if callback_arguments == 2 {
                        self.async_set(&Value::Object(work), SOURCE, self.deref(&args[0])?)?;
                    }
                    let _root = self.heap.root(work)?;
                    let registered = self.async_register_work(&args[0], work)?;
                    let ty = self.builtin_type("System.Threading.CancellationTokenRegistration");
                    Ok(Some(if registered {
                        self.async_struct(
                            ty,
                            &[
                                (SOURCE, self.async_get(&args[0], SOURCE)?),
                                (PAYLOAD, Value::Object(work)),
                            ],
                        )
                    } else {
                        self.async_struct(ty, &[])
                    }))
                }
                _ => Err(unsupported(e)),
            }
        } else {
            match (e.name.as_str(), args.len()) {
                ("Dispose" | "Unregister" | "DisposeAsync", 1) => {
                    let source = self.async_get(&args[0], SOURCE)?;
                    let work = self.async_get(&args[0], PAYLOAD)?;
                    let removed = self.async_unregister_work(&source, &work)?;
                    if e.name == "Unregister" {
                        Ok(Some(Value::I32(i32::from(removed))))
                    } else if e.name == "DisposeAsync" {
                        let ty = self.builtin_type("System.Threading.Tasks.ValueTask");
                        let running = !matches!(work, Value::Null)
                            && self.async_i32(&work, REGISTRATION_STATE, 0)? == 2
                            && self.async_get(&work, REGISTRATION_THREAD)?.as_i64()? as u64
                                != self.thread_id;
                        if running {
                            let completion = match self.async_get(&work, REGISTRATION_COMPLETION)? {
                                Value::Object(object) => object,
                                _ => {
                                    let task = self.async_new_task(None)?;
                                    self.async_set(
                                        &work,
                                        REGISTRATION_COMPLETION,
                                        Value::Object(task),
                                    )?;
                                    task
                                }
                            };
                            Ok(Some(
                                self.async_struct(ty, &[(TASK, Value::Object(completion))]),
                            ))
                        } else {
                            Ok(Some(self.async_struct(ty, &[])))
                        }
                    } else {
                        while !matches!(work, Value::Null)
                            && self.async_i32(&work, REGISTRATION_STATE, 0)? == 2
                            && self.async_get(&work, REGISTRATION_THREAD)?.as_i64()? as u64
                                != self.thread_id
                        {
                            self.thread_park(None)?;
                        }
                        Ok(None)
                    }
                }
                ("get_Token", 1) => {
                    let ty = self.builtin_type("System.Threading.CancellationToken");
                    Ok(Some(self.async_struct(
                        ty,
                        &[(SOURCE, self.async_get(&args[0], SOURCE)?)],
                    )))
                }
                ("op_Equality" | "op_Inequality" | "Equals", 2) => {
                    let other = self.deref(&args[1])?;
                    let ty = self.value_type(&other)?;
                    let equal = if ty == e.owner {
                        self.async_get(&args[0], PAYLOAD)? == self.async_get(&other, PAYLOAD)?
                            && self.async_get(&args[0], SOURCE)?
                                == self.async_get(&other, SOURCE)?
                    } else {
                        false
                    };
                    Ok(Some(Value::I32(i32::from(
                        equal != (e.name == "op_Inequality"),
                    ))))
                }
                _ => Err(unsupported(e)),
            }
        }
    }

    pub(crate) fn task_auxiliary_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let name = self.base_type_name(&e.owner).ok()?;
        if e.signature.has_this
            && matches!(
                name.as_str(),
                "System.OperationCanceledException"
                    | "System.Threading.Tasks.TaskCanceledException"
            )
        {
            if e.name == "get_CancellationToken" && args.len() == 1 {
                return Some((|| {
                    Ok(Some(self.async_exception_token(args[0].as_object()?)?))
                })());
            }
            if name == "System.Threading.Tasks.TaskCanceledException"
                && e.name == "get_Task"
                && args.len() == 1
            {
                return Some((|| {
                    let object = args[0].as_object()?;
                    Ok(Some(
                        if matches!(self.heap.get(object)?, ObjectData::Instance { .. }) {
                            self.async_get(&args[0], TASK)?
                        } else {
                            Value::Null
                        },
                    ))
                })());
            }
            if name == "System.OperationCanceledException"
                && e.name == ".ctor"
                && !e.signature.params.is_empty()
            {
                let last = e.signature.params.len() - 1;
                match self.async_parameter_is(e, last, "System.Threading.CancellationToken") {
                    Err(error) => return Some(Err(error.into())),
                    Ok(true) => {
                        return Some((|| {
                            if args.len() != e.signature.params.len() + 1
                                || last > 2
                                || (last > 0 && e.signature.params[0] != TypeSig::String)
                                || (last == 2
                                    && !self.async_parameter_is(e, 1, "System.Exception")?)
                            {
                                return Err(unsupported(e));
                            }
                            let token = self.async_token_value(&args[last + 1])?;
                            let message = if last == 0 || matches!(args[1], Value::Null) {
                                self.string("The operation was canceled.")?
                            } else {
                                args[1].as_object()?
                            };
                            let inner = if last == 2 {
                                args[2].clone()
                            } else {
                                Value::Null
                            };
                            let object = args[0].as_object()?;
                            let (ty, mut fields) = match self.heap.get(object)?.clone() {
                                ObjectData::Instance { ty, fields } => (ty, fields),
                                ObjectData::Exception { ty, .. } => (ty, crate::value::FieldMap::new()),
                                _ => {
                                    return Err(invalid(
                                        "cancellation exception constructor receiver",
                                    )
                                    .into())
                                }
                            };
                            for (key, value) in [
                                (EXCEPTION_MESSAGE, Value::Object(message)),
                                (EXCEPTION_INNER, inner),
                                (CANCELLATION_TOKEN, token),
                            ] {
                                fields.insert(field(&ty, key), value);
                            }
                            *self.heap.get_mut(object)? = ObjectData::Instance { ty, fields };
                            Ok(None)
                        })())
                    }
                    Ok(false) => {}
                }
            }
        }
        if e.signature.has_this
            && args.len() == 1
            && matches!(
                (name.as_str(), e.name.as_str()),
                ("System.IDisposable", "Dispose") | ("System.IAsyncDisposable", "DisposeAsync")
            )
        {
            if let Ok(actual) = self.value_type(&args[0]) {
                if actual.is_builtin()
                    && self.base_type_name(&actual).ok().as_deref()
                        == Some("System.Threading.CancellationTokenRegistration")
                {
                    let mut method = e.clone();
                    method.owner = actual;
                    return Some(self.task_call(&method, args));
                }
            }
        }
        let aggregate_receiver = name == "System.AggregateException"
            || (e.signature.has_this
                && e.name == "GetBaseException"
                && args
                    .first()
                    .and_then(|value| self.value_type(value).ok())
                    .is_some_and(|ty| {
                        ty.is_builtin()
                            && self
                                .base_type_name(&ty)
                                .is_ok_and(|name| name == "System.AggregateException")
                    }));
        if aggregate_receiver
            && matches!(
                e.name.as_str(),
                "get_InnerExceptions" | "Flatten" | "GetBaseException"
            )
        {
            return Some((|| {
                if args.len() != 1 {
                    return Err(unsupported(e));
                }
                let errors = self.async_aggregate_items(args[0].as_object()?)?;
                if e.name == "GetBaseException" {
                    let mut current = args[0].as_object()?;
                    let mut seen = HashSet::default();
                    loop {
                        if !seen.insert(current) {
                            return Err(invalid("cyclic AggregateException chain").into());
                        }
                        let ty = self.value_type(&Value::Object(current))?;
                        if !ty.is_builtin()
                            || self.base_type_name(&ty)? != "System.AggregateException"
                        {
                            break;
                        }
                        let errors = self.async_aggregate_items(current)?;
                        if errors.len() != 1 {
                            break;
                        }
                        current = errors[0];
                    }
                    return Ok(Some(Value::Object(current)));
                }
                if e.name == "Flatten" {
                    let mut flattened = vec![];
                    let mut pending: Vec<_> =
                        errors.into_iter().rev().map(|o| (o, 0usize)).collect();
                    while let Some((error, depth)) = pending.pop() {
                        if depth > 128 {
                            return Err(
                                invalid("cyclic or excessively nested AggregateException").into()
                            );
                        }
                        let ty = self.value_type(&Value::Object(error))?;
                        if ty.is_builtin()
                            && self.base_type_name(&ty)? == "System.AggregateException"
                        {
                            pending.extend(
                                self.async_aggregate_items(error)?
                                    .into_iter()
                                    .rev()
                                    .map(|o| (o, depth + 1)),
                            );
                        } else {
                            flattened.push(error);
                        }
                    }
                    return Ok(Some(Value::Object(self.async_aggregate_many(flattened)?)));
                }
                let exception = self.builtin_type("System.Exception");
                let array = self.async_array(
                    exception.clone(),
                    errors.into_iter().map(Value::Object).collect(),
                )?;
                let mut ty =
                    self.builtin_type("System.Collections.ObjectModel.ReadOnlyCollection`1");
                ty.generic_args.push(exception);
                let collection = self.new_object(&ty)?;
                self.async_set(&Value::Object(collection), ERRORS, Value::Object(array))?;
                Ok(Some(Value::Object(collection)))
            })());
        }
        if e.signature.has_this && !args.is_empty() {
            let actual = self.value_type(&args[0]).ok()?;
            if actual.is_builtin()
                && self.base_type_name(&actual).ok()?.as_str()
                    == "System.Collections.ObjectModel.ReadOnlyCollection`1"
                && matches!(e.name.as_str(), "get_Count" | "get_Item" | "GetEnumerator")
            {
                return Some((|| {
                    let array = self.async_get(&args[0], ERRORS)?;
                    let elements = match self.heap.get(array.as_object()?)? {
                        ObjectData::Array { elements, .. } => elements.to_vec(),
                        _ => {
                            return Err(invalid("exception collection storage is not array").into())
                        }
                    };
                    match (e.name.as_str(), args.len()) {
                        ("get_Count", 1) => {
                            Ok(Some(Value::I32(i32::try_from(elements.len()).map_err(
                                |_| Error::ResourceLimit("exception count exceeds Int32".into()),
                            )?)))
                        }
                        ("get_Item", 2) => {
                            let index = args[1].as_i32()?;
                            Ok(Some(elements.get(index as usize).cloned().ok_or_else(
                                || managed("System.ArgumentOutOfRangeException", "index"),
                            )?))
                        }
                        ("GetEnumerator", 1) => {
                            let mut array_method = e.clone();
                            array_method.owner = self.builtin_type("System.Array");
                            array_method.owner.generic_args = actual.generic_args;
                            self.call_external(&array_method, &[array])
                        }
                        _ => Err(unsupported(e)),
                    }
                })());
            }
        }
        None
    }

    fn async_aggregate_items(&self, aggregate: ObjectRef) -> Result<Vec<ObjectRef>> {
        match self.heap.get(aggregate)? {
            ObjectData::Instance { .. } => {
                let errors = self.async_list(&Value::Object(aggregate), ERRORS)?;
                if errors.is_empty() {
                    Ok(self.exception_details(aggregate)?.2.into_iter().collect())
                } else {
                    errors.iter().map(Value::as_object).collect()
                }
            }
            ObjectData::Exception { inner, .. } => Ok(inner.iter().copied().collect()),
            _ => Err(invalid("AggregateException has no exception payload")),
        }
    }

    pub(crate) fn task_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let name = self.base_type_name(&e.owner)?;
        if let Some(result) = factory::call(self, e, args, &name) {
            return result;
        }
        if let Some(result) = scheduler::call(self, e, args, &name) {
            return result;
        }
        if name == "UnityClr.TaskSchedulerCallback" && e.name == "Invoke" && args.len() == 1 {
            return scheduler::context_callback(self, &args[0]);
        }
        if matches!(
            name.as_str(),
            "System.Threading.Tasks.Task" | "System.Threading.Tasks.Task`1"
        ) && e.name == "ContinueWith"
        {
            return scheduler::continue_with(self, e, args);
        }
        if let Some(result) = self.task_lifecycle_call(e, args, &name) {
            return result;
        }
        if let Some(result) = self.completion_call(e, args, &name) {
            return result;
        }
        if let Some(result) = self.provider_task_operation(e, args, &name) {
            return result;
        }
        if matches!(
            name.as_str(),
            "UnityClr.WaitTimerCallback"
                | "UnityClr.DelayTimerCallback"
                | "UnityClr.CancellationTimerCallback"
        ) {
            return self.provider_timer_callback(e, args);
        }
        if name == "UnityClr.ValueTaskSourceContinuation" && e.name == "Invoke" && args.len() == 1 {
            if matches!(args[0], Value::Null) {
                return Err(Trap::Exception(self.value_source_callback_error()?));
            }
            let actual = self.value_type(&args[0])?;
            let task_type = self.builtin_type("System.Threading.Tasks.Task");
            if !self.type_assignable(&actual, &task_type)? {
                return Err(Trap::Exception(self.value_source_callback_error()?));
            }
            let work = self.async_get(&args[0], VALUE_SOURCE_WORK)?;
            let Value::Object(work) = work else {
                return Err(Trap::Exception(self.value_source_callback_error()?));
            };
            self.async_set(&args[0], VALUE_SOURCE_WORK, Value::Null)?;
            self.value_source_finish_task(work)?;
            return Ok(None);
        }
        if name == "System.Runtime.ExceptionServices.ExceptionDispatchInfo" {
            return self.async_exception_dispatch_call(e, args);
        }
        if name == "UnityClr.ValueTaskActionContinuation" && e.name == "Invoke" && args.len() == 1 {
            if matches!(args[0], Value::Null) {
                return Err(Trap::Exception(self.value_source_callback_error()?));
            }
            let actual = self.value_type(&args[0])?;
            let action = self.builtin_type("System.Action");
            if !self.type_assignable(&actual, &action)? {
                return Err(Trap::Exception(self.value_source_callback_error()?));
            }
            self.async_invoke_delegate(args[0].clone(), vec![])?;
            return Ok(None);
        }
        if name == "UnityClr.AsyncContinuation" && e.name == "Invoke" && matches!(args.len(), 1 | 2)
        {
            let work = args[0].as_object()?;
            if args.len() == 1 && self.async_i32(&args[0], KIND, -1)? == MOVE_NEXT {
                // The no-state delegate is the state-machine box handed to a
                // source/custom awaiter. Invoking it restores its EC but does
                // not apply TaskAwaiter's separate t_currentTask clearing rule.
                scheduler::execute_work_body(self, work)?;
            } else {
                self.async_execute_work(work)?;
            }
            return Ok(None);
        }
        if name == "System.Threading.Tasks.Task" && !e.signature.has_this && e.name == "Run" {
            return self.async_run(e, args);
        }
        if name == "System.Threading.Tasks.Sources.ManualResetValueTaskSourceCore`1" {
            return self.value_source_core_call(e, args);
        }
        if matches!(
            name.as_str(),
            "System.Runtime.CompilerServices.AsyncIteratorMethodBuilder"
                | "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1"
                | "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1+Enumerator"
                | "System.Runtime.CompilerServices.ConfiguredAsyncDisposable"
                | "System.Threading.Tasks.TaskAsyncEnumerableExtensions"
        ) {
            return self.async_enumeration_call(e, args, &name);
        }
        if name.contains("AsyncTaskMethodBuilder")
            || name.contains("AsyncValueTaskMethodBuilder")
            || name == "System.Runtime.CompilerServices.AsyncVoidMethodBuilder"
        {
            return self.async_builder_call(e, args);
        }
        if name == "System.Threading.Tasks.ValueTask"
            || name == "System.Threading.Tasks.ValueTask`1"
        {
            return self.async_value_task_call(e, args);
        }
        if name.starts_with("System.Runtime.CompilerServices.") {
            return self.async_awaiter_call(e, args, &name);
        }
        if name.starts_with("System.Threading.Cancellation") {
            return self.async_cancellation_call(e, args, &name);
        }
        if name == "System.Threading.Tasks.TaskCompletionSource`1" {
            if e.name == ".ctor" {
                return attachment::tcs_construct(self, e, args);
            }
            match (e.name.as_str(), args.len()) {
                ("get_Task", 1) => Ok(Some(self.async_get(&args[0], TASK)?)),
                ("SetResult" | "TrySetResult", 2)
                | ("SetException" | "TrySetException", 2)
                | ("SetCanceled" | "TrySetCanceled", 1 | 2) => {
                    let task = self.async_get(&args[0], TASK)?.as_object()?;
                    let status = if e.name.ends_with("Result") {
                        SUCCEEDED
                    } else if e.name.ends_with("Exception") {
                        FAULTED
                    } else {
                        CANCELLED
                    };
                    let error = if status == FAULTED {
                        if matches!(args[1], Value::Null) {
                            return Err(null_error("exception").into());
                        }
                        let ty = self.value_type(&args[1])?;
                        let exception = self.builtin_type("System.Exception");
                        if self.type_assignable(&ty, &exception)? {
                            args[1].clone()
                        } else {
                            let errors = self.async_snapshot_sequence(
                                e,
                                &args[1],
                                exception.clone(),
                                Some(Self::async_validate_exception_input),
                            )?;
                            if errors.is_empty() {
                                return Err(arg_error("exceptions must not be empty").into());
                            }
                            for error in &errors {
                                if matches!(error, Value::Null)
                                    || !self.assignable(error, &exception)?
                                {
                                    return Err(arg_error(
                                        "exceptions must contain non-null Exceptions",
                                    )
                                    .into());
                                }
                            }
                            if self.async_status(task)? < SUCCEEDED {
                                self.async_set_list(&Value::Object(task), ERRORS, errors.clone())?;
                            }
                            errors[0].clone()
                        }
                    } else {
                        Value::Null
                    };
                    let result = if status == SUCCEEDED {
                        args[1].clone()
                    } else {
                        Value::Null
                    };
                    if status == CANCELLED
                        && args.len() == 2
                        && self.async_status(task)? < SUCCEEDED
                    {
                        let token = self.async_token_value(&args[1])?;
                        self.async_set(&Value::Object(task), CANCELLATION_TOKEN, token)?;
                    }
                    let changed = self.async_complete(task, status, result, error)?;
                    if e.name.starts_with("Try") {
                        Ok(Some(Value::I32(i32::from(changed))))
                    } else if changed {
                        Ok(None)
                    } else {
                        Err(state_error("Task is already completed").into())
                    }
                }
                _ => Err(unsupported(e)),
            }
        } else if !e.signature.has_this {
            match (e.name.as_str(), args.len()) {
                ("get_CompletedTask", 0) => {
                    let task = self.async_new_task(None)?;
                    self.async_complete(task, SUCCEEDED, Value::Null, Value::Null)?;
                    Ok(Some(Value::Object(task)))
                }
                ("FromResult", 1) => {
                    let ty = e
                        .method_args
                        .first()
                        .cloned()
                        .ok_or_else(|| invalid("FromResult requires a generic type"))?;
                    let task = self.async_new_task(Some(ty))?;
                    self.async_complete(task, SUCCEEDED, args[0].clone(), Value::Null)?;
                    Ok(Some(Value::Object(task)))
                }
                ("FromException", 1) | ("FromCanceled", 1) => {
                    if e.name == "FromException" && matches!(args[0], Value::Null) {
                        return Err(null_error("exception").into());
                    }
                    if e.name == "FromCanceled" && !self.async_token_cancelled(&args[0])? {
                        return Err(managed(
                            "System.ArgumentOutOfRangeException",
                            "cancellationToken must be canceled",
                        )
                        .into());
                    }
                    let task = self.async_new_task(e.method_args.first().cloned())?;
                    if e.name == "FromCanceled" {
                        let token = self.async_token_value(&args[0])?;
                        self.async_set(&Value::Object(task), CANCELLATION_TOKEN, token)?;
                    }
                    self.async_complete(
                        task,
                        if e.name == "FromException" {
                            FAULTED
                        } else {
                            CANCELLED
                        },
                        Value::Null,
                        if e.name == "FromException" {
                            args[0].clone()
                        } else {
                            Value::Null
                        },
                    )?;
                    Ok(Some(Value::Object(task)))
                }
                ("Yield", 0) => {
                    let ty = self.builtin_type("System.Runtime.CompilerServices.YieldAwaitable");
                    Ok(Some(self.async_struct(ty, &[])))
                }
                ("Delay", 1 | 2) => {
                    if args.len() == 2
                        && !self.async_parameter_is(e, 1, "System.Threading.CancellationToken")?
                    {
                        return Err(unsupported(e));
                    }
                    let milliseconds = self.async_milliseconds(e, 0, &args[0], true)?;
                    let task = self.async_new_task(None)?;
                    if args.len() == 2 {
                        let token = self.async_token_value(&args[1])?;
                        self.async_set(&Value::Object(task), CANCELLATION_TOKEN, token)?;
                    }
                    if args.len() == 2 && self.async_token_cancelled(&args[1])? {
                        self.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
                    } else if milliseconds == 0 {
                        self.async_complete(task, SUCCEEDED, Value::Null, Value::Null)?;
                    } else {
                        if milliseconds > 0 {
                            let work = self.async_work(
                                DELAY,
                                Value::Object(task),
                                Value::Null,
                                Value::Null,
                            )?;
                            self.async_schedule_timer(
                                crate::platform::instant_now()?
                                    + Duration::from_millis(milliseconds as u64),
                                work,
                            )?;
                        }
                        if args.len() == 2 {
                            let work = self.async_work(
                                CANCEL_TASK,
                                Value::Object(task),
                                Value::Null,
                                Value::Null,
                            )?;
                            self.async_set(
                                &Value::Object(task),
                                SOURCE,
                                self.async_get(&args[1], SOURCE)?,
                            )?;
                            self.async_set(
                                &Value::Object(task),
                                CANCELLATION_WORK,
                                Value::Object(work),
                            )?;
                            self.async_register_work(&args[1], work)?;
                        }
                    }
                    Ok(Some(Value::Object(task)))
                }
                ("WhenAll" | "WhenAny", 1) => self.async_combine(e, &args[0]),
                ("WaitAll" | "WaitAny", 1..=3) => {
                    if !matches!(e.signature.params.first(), Some(TypeSig::SzArray(_))) {
                        return Err(unsupported(e));
                    }
                    // TimeSpan wrappers validate the timeout before entering
                    // the array overload; integer overloads check null first.
                    let time_span = self.async_parameter_is(e, 1, "System.TimeSpan")?;
                    if !time_span && matches!(args[0], Value::Null) {
                        return Err(null_error("tasks").into());
                    }
                    let options = self.async_wait_arguments(e, args, 1)?;
                    if matches!(args[0], Value::Null) {
                        return Err(null_error("tasks").into());
                    }
                    self.async_check_cancellation(options.cancellation.as_ref())?;
                    let inputs = match self.heap.get(args[0].as_object()?)? {
                        ObjectData::Array { elements, .. } => elements.to_vec(),
                        _ => return Err(unsupported(e)),
                    };
                    let mut tasks = Vec::new();
                    for input in inputs.iter() {
                        if matches!(input, Value::Null) {
                            return Err(arg_error("tasks contains null").into());
                        }
                        tasks.push(self.async_task_object(&input)?);
                    }
                    let complete =
                        self.async_wait_multiple(&tasks, &options, e.name == "WaitAny")?;
                    if e.name == "WaitAny" {
                        return Ok(Some(Value::I32(complete.map_or(-1, |index| index as i32))));
                    }
                    if complete.is_none() {
                        return Ok(Some(Value::I32(0)));
                    }
                    let mut errors = Vec::new();
                    for task in tasks {
                        match self.async_status(task)? {
                            FAULTED => {
                                attachment::observe_exception(self, task)?;
                                errors.extend(self.async_errors(task)?);
                            }
                            CANCELLED => {
                                attachment::observe_exception(self, task)?;
                                errors.push(self.async_task_canceled_error(task)?);
                            }
                            _ => {}
                        }
                    }
                    if !errors.is_empty() {
                        return Err(Trap::Exception(self.async_aggregate_many(errors)?));
                    }
                    Ok((!e.signature.return_type.is_void()).then_some(Value::I32(1)))
                }
                _ => Err(unsupported(e)),
            }
        } else {
            let task = self.async_task_object(&args[0])?;
            match (e.name.as_str(), args.len()) {
                ("get_IsCompleted", 1) => Ok(Some(Value::I32(i32::from(
                    self.async_status(task)? >= SUCCEEDED,
                )))),
                ("get_IsCompletedSuccessfully", 1) => Ok(Some(Value::I32(i32::from(
                    self.async_status(task)? == SUCCEEDED,
                )))),
                ("get_IsCanceled", 1) => Ok(Some(Value::I32(i32::from(
                    self.async_status(task)? == CANCELLED,
                )))),
                ("get_IsFaulted", 1) => Ok(Some(Value::I32(i32::from(
                    self.async_status(task)? == FAULTED,
                )))),
                ("get_Status", 1) => Ok(Some(Value::I32(self.async_status(task)?))),
                ("get_AsyncState", 1) => Ok(Some(self.async_get(&args[0], OTHER)?)),
                ("get_Id", 1) => {
                    let mut id = self.async_i32(&args[0], ID, 0)?;
                    if id == 0 {
                        self.task_scheduler.next_id =
                            self.task_scheduler.next_id.checked_add(1).ok_or_else(|| {
                                Error::ResourceLimit("Task ID space exhausted".into())
                            })?;
                        id = self.task_scheduler.next_id;
                        self.async_set(&args[0], ID, Value::I32(id))?;
                    }
                    Ok(Some(Value::I32(id)))
                }
                ("GetAwaiter", 1) | ("ConfigureAwait", 2) => {
                    let options = if e.name == "ConfigureAwait" {
                        self.completion_configure_options(e, args)?
                    } else {
                        1
                    };
                    let mut ty = self.builtin_type(
                        match (e.name.as_str(), e.owner.generic_args.is_empty()) {
                            ("GetAwaiter", true) => "System.Runtime.CompilerServices.TaskAwaiter",
                            ("GetAwaiter", false) => {
                                "System.Runtime.CompilerServices.TaskAwaiter`1"
                            }
                            (_, true) => "System.Runtime.CompilerServices.ConfiguredTaskAwaitable",
                            (_, false) => {
                                "System.Runtime.CompilerServices.ConfiguredTaskAwaitable`1"
                            }
                        },
                    );
                    ty.generic_args = e.owner.generic_args.clone();
                    Ok(Some(self.async_struct(
                        ty,
                        &[
                            (TASK, Value::Object(task)),
                            (CONTINUE_ON_CONTEXT, Value::I32(options & 1)),
                            (CONFIGURE_OPTIONS, Value::I32(options)),
                        ],
                    )))
                }
                ("get_Result", 1) => self.async_result(task, true),
                ("Wait", 1..=3) => {
                    let options = self.async_wait_arguments(e, args, 0)?;
                    if options.time_span {
                        self.async_check_cancellation(options.cancellation.as_ref())?;
                    }
                    let complete = self.async_wait_cancellable(
                        task,
                        options.timeout,
                        options.cancellation.as_ref(),
                    )?;
                    if complete {
                        if self.async_status(task)? == CANCELLED {
                            self.async_check_cancellation(options.cancellation.as_ref())?;
                        }
                        self.async_result(task, true)?;
                    }
                    Ok((!e.signature.return_type.is_void())
                        .then_some(Value::I32(i32::from(complete))))
                }
                ("get_Exception", 1) => {
                    if self.async_status(task)? == FAULTED {
                        let errors = self.async_errors(task)?;
                        Ok(Some(Value::Object(self.async_aggregate_many(errors)?)))
                    } else {
                        Ok(Some(Value::Null))
                    }
                }
                ("ContinueWith", 2) => {
                    if matches!(args[1], Value::Null) {
                        return Err(null_error("continuationAction").into());
                    }
                    let output = self.async_new_task(e.method_args.first().cloned())?;
                    let work = self.async_work(
                        CONTINUE_WITH,
                        args[1].clone(),
                        args[0].clone(),
                        Value::Object(output),
                    )?;
                    self.async_set(&Value::Object(work), POOL_DISPATCH, Value::I32(1))?;
                    self.async_add_waiter(task, work)?;
                    Ok(Some(Value::Object(output)))
                }
                ("Dispose", 1) => {
                    if self.async_status(task)? < SUCCEEDED {
                        return Err(
                            state_error("Task may only be disposed after completion").into()
                        );
                    }
                    factory::dispose_task_wait_handle(self, task)?;
                    self.async_set(&args[0], DISPOSED, Value::I32(1))?;
                    Ok(None)
                }
                _ => Err(unsupported(e)),
            }
        }
    }
}
