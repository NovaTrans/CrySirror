//! Selected slim synchronization primitives for the owned-domain runtime.
//!
//! All owners, waiters, callbacks and per-thread lock counts are traced managed
//! fields. Blocking calls park real native threads and release the domain gate.
use super::*;
use std::time::Duration;

mod barrier;
mod events;
mod reader_writer;
#[cfg(test)]
mod review_tests;
mod spin;
#[cfg(test)]
mod spin_tests;
#[cfg(test)]
mod tests;

const DISPOSED: u32 = 0xf970_0001;
const HEAD: u32 = 0xf970_0002;
const HANDLE: u32 = 0xf970_0003;
const COUNT: u32 = 0xf970_0004;
const INITIAL: u32 = 0xf970_0005;
const SPIN: u32 = 0xf970_0006;
const NEXT: u32 = 0xf970_0010;
const OWNER: u32 = 0xf970_0011;
const STATUS: u32 = 0xf970_0012;
const MODE: u32 = 0xf970_0013;
const ERROR: u32 = 0xf970_0014;
const THREAD: u32 = 0xf970_0015;
const TOKEN: u32 = 0xf970_0016;
const PENDING: i32 = 0;
const SUCCEEDED: i32 = 1;
const TIMED_OUT: i32 = 2;
const CANCELED: i32 = 3;
const RESERVED: i32 = 4;
const PHASE_FAILED: i32 = 5;
const HOST_FAILED: i32 = 6;
const EVENT_WAIT: i32 = 0;
const BARRIER_WAIT: i32 = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Primitive {
    Event,
    Countdown,
    ReaderWriter,
    Barrier,
}

fn kind(name: &str) -> Option<Primitive> {
    Some(match name {
        "System.Threading.ManualResetEventSlim" => Primitive::Event,
        "System.Threading.CountdownEvent" => Primitive::Countdown,
        "System.Threading.ReaderWriterLockSlim" => Primitive::ReaderWriter,
        "System.Threading.Barrier" => Primitive::Barrier,
        _ => return None,
    })
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(method: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "slim synchronization overload {} {:?}",
        method.name, method.signature
    ))
    .into()
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn state(message: &str) -> Error {
    managed("System.InvalidOperationException", message)
}

struct WaitArguments {
    timeout: i64,
    has_timeout: bool,
    token: Value,
}

impl Runtime {
    fn sync_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => Ok(fields
                .get(&field(ty, token))
                .cloned()
                .unwrap_or(Value::Null)),
            _ => Err(invalid("slim synchronization receiver is not an instance")),
        }
    }
    fn sync_set(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("slim synchronization receiver is not an instance")),
        }
    }
    fn sync_i32(&self, object: ObjectRef, token: u32) -> Result<i32> {
        match self.sync_get(object, token)? {
            Value::Null => Ok(0),
            value => value.as_i32(),
        }
    }
    fn sync_i64(&self, object: ObjectRef, token: u32) -> Result<i64> {
        match self.sync_get(object, token)? {
            Value::Null => Ok(0),
            value => value.as_i64(),
        }
    }
    fn sync_open(&self, object: ObjectRef) -> Result<()> {
        if self.sync_i32(object, DISPOSED)? != 0 {
            Err(managed(
                "System.ObjectDisposedException",
                "Synchronization object has been disposed",
            ))
        } else {
            Ok(())
        }
    }
    fn sync_no_pending(&self, object: ObjectRef, operation: &str) -> Result<()> {
        if !matches!(self.sync_get(object, HEAD)?, Value::Null) {
            Err(Error::Unsupported(format!("{operation} while slim synchronization operations are pending is outside the supported lifecycle contract")))
        } else {
            Ok(())
        }
    }
    fn sync_signature(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        primitive: Primitive,
    ) -> Option<Vec<TypeHandle>> {
        let sig = &method.signature;
        if !sig.has_this
            || sig.explicit_this
            || sig.generic_arity != 0
            || sig.calling_convention != 0
            || sig.sentinel.is_some()
            || !method.method_args.is_empty()
            || !method.owner.generic_args.is_empty()
            || args.len() != sig.params.len() + 1
            || !self.linq_signature_type_kind(method, &sig.return_type, 0)
            || !sig
                .params
                .iter()
                .all(|parameter| self.linq_signature_type_kind(method, parameter, 0))
        {
            return None;
        }
        let params = sig
            .params
            .iter()
            .map(|ty| self.resolve_sig(method.assembly, ty, &[], &method.method_args))
            .collect::<Result<Vec<_>>>()
            .ok()?;
        let returned = self
            .resolve_sig(method.assembly, &sig.return_type, &[], &method.method_args)
            .ok()?;
        let i = TypeHandle::builtin(8);
        let b = TypeHandle::builtin(2);
        let v = TypeHandle::builtin(1);
        let long = TypeHandle::builtin(10);
        let ct = self.builtin_type("System.Threading.CancellationToken");
        let span = self.builtin_type("System.TimeSpan");
        let timeout = params.first() == Some(&i) || params.first() == Some(&span);
        let waits = params.is_empty()
            || params == [ct.clone()]
            || (timeout && (params.len() == 1 || params.len() == 2 && params[1] == ct));
        let rw = primitive == Primitive::ReaderWriter;
        let valid = match method.name.as_str() {
            ".ctor" => {
                returned == v
                    && match primitive {
                        Primitive::Event => {
                            params.is_empty()
                                || params == [b.clone()]
                                || params == [b.clone(), i.clone()]
                        }
                        Primitive::Countdown => params == [i.clone()],
                        Primitive::ReaderWriter => {
                            params.is_empty()
                                || params
                                    == [self.builtin_type("System.Threading.LockRecursionPolicy")]
                        }
                        Primitive::Barrier => {
                            let mut action = self.builtin_type("System.Action`1");
                            action
                                .generic_args
                                .push(self.builtin_type("System.Threading.Barrier"));
                            params == [i.clone()] || params == [i.clone(), action]
                        }
                    }
            }
            "Dispose" => returned == v && (params.is_empty() || !rw && params == [b.clone()]),
            "Wait" => {
                matches!(primitive, Primitive::Event | Primitive::Countdown)
                    && waits
                    && returned == if timeout { b.clone() } else { v.clone() }
            }
            "SignalAndWait" => {
                primitive == Primitive::Barrier
                    && waits
                    && returned == if timeout { b.clone() } else { v.clone() }
            }
            "Set" => primitive == Primitive::Event && params.is_empty() && returned == v,
            "Reset" => {
                returned == v
                    && match primitive {
                        Primitive::Event => params.is_empty(),
                        Primitive::Countdown => params.is_empty() || params == [i.clone()],
                        _ => false,
                    }
            }
            "Signal" | "TryAddCount" | "AddCount" => {
                primitive == Primitive::Countdown
                    && (params.is_empty() || params == [i.clone()])
                    && returned
                        == if method.name == "AddCount" {
                            v.clone()
                        } else {
                            b.clone()
                        }
            }
            "get_IsSet" => {
                matches!(primitive, Primitive::Event | Primitive::Countdown)
                    && params.is_empty()
                    && returned == b
            }
            "get_WaitHandle" => {
                matches!(primitive, Primitive::Event | Primitive::Countdown)
                    && params.is_empty()
                    && returned == self.builtin_type("System.Threading.WaitHandle")
            }
            "get_SpinCount" => primitive == Primitive::Event && params.is_empty() && returned == i,
            "get_CurrentCount" | "get_InitialCount" => {
                primitive == Primitive::Countdown && params.is_empty() && returned == i
            }
            "get_ParticipantCount" | "get_ParticipantsRemaining" => {
                primitive == Primitive::Barrier && params.is_empty() && returned == i
            }
            "get_CurrentPhaseNumber" => {
                primitive == Primitive::Barrier && params.is_empty() && returned == long
            }
            "AddParticipant" | "AddParticipants" => {
                primitive == Primitive::Barrier
                    && returned == long
                    && if method.name == "AddParticipant" {
                        params.is_empty()
                    } else {
                        params == [i.clone()]
                    }
            }
            "RemoveParticipant" | "RemoveParticipants" => {
                primitive == Primitive::Barrier
                    && returned == v
                    && if method.name == "RemoveParticipant" {
                        params.is_empty()
                    } else {
                        params == [i.clone()]
                    }
            }
            "EnterReadLock"
            | "EnterWriteLock"
            | "EnterUpgradeableReadLock"
            | "ExitReadLock"
            | "ExitWriteLock"
            | "ExitUpgradeableReadLock" => rw && params.is_empty() && returned == v,
            "TryEnterReadLock" | "TryEnterWriteLock" | "TryEnterUpgradeableReadLock" => {
                rw && timeout && params.len() == 1 && returned == b
            }
            "get_RecursionPolicy" => {
                rw && params.is_empty()
                    && returned == self.builtin_type("System.Threading.LockRecursionPolicy")
            }
            "get_IsReadLockHeld" | "get_IsWriteLockHeld" | "get_IsUpgradeableReadLockHeld" => {
                rw && params.is_empty() && returned == b
            }
            "get_RecursiveReadCount"
            | "get_RecursiveWriteCount"
            | "get_RecursiveUpgradeCount"
            | "get_CurrentReadCount"
            | "get_WaitingReadCount"
            | "get_WaitingWriteCount"
            | "get_WaitingUpgradeCount" => rw && params.is_empty() && returned == i,
            "GetType" => params.is_empty() && returned == self.builtin_type("System.Type"),
            "GetHashCode" => params.is_empty() && returned == i,
            "ToString" => params.is_empty() && returned == TypeHandle::builtin(14),
            "Equals" => params == [TypeHandle::builtin(28)] && returned == b,
            _ => false,
        };
        valid.then_some(params)
    }
    pub(crate) fn synchronization_slim_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if let Some(result) = self.spin_call(method, args) {
            return Some(result);
        }
        let owner = self.base_type_name(&method.owner).ok()?;
        let primitive = if let Some(primitive) = kind(&owner) {
            primitive
        } else {
            if owner != "System.IDisposable" || args.is_empty() {
                return None;
            }
            let actual = self.value_type(&self.deref(&args[0]).ok()?).ok()?;
            let found = [
                Primitive::Event,
                Primitive::Countdown,
                Primitive::ReaderWriter,
                Primitive::Barrier,
            ]
            .into_iter()
            .find(|candidate| {
                let name = match candidate {
                    Primitive::Event => "System.Threading.ManualResetEventSlim",
                    Primitive::Countdown => "System.Threading.CountdownEvent",
                    Primitive::ReaderWriter => "System.Threading.ReaderWriterLockSlim",
                    Primitive::Barrier => "System.Threading.Barrier",
                };
                let ty = self.builtin_type(name);
                self.type_assignable(&actual, &ty).unwrap_or(false)
            })?;
            if method.name != "Dispose" || !method.signature.params.is_empty() {
                return Some(Err(unsupported(method)));
            }
            found
        };
        let Some(parameters) = self.sync_signature(method, args, primitive) else {
            return Some(Err(unsupported(method)));
        };
        if matches!(
            method.name.as_str(),
            "GetType" | "GetHashCode" | "ToString" | "Equals"
        ) {
            return Some(self.object_call(method, args));
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = (|| {
            let object = self.deref(&args[0])?.as_object()?;
            if method.name == "Dispose" && args.len() == 1 && primitive != Primitive::ReaderWriter {
                if primitive == Primitive::Barrier {
                    self.barrier_check_callback(object)?;
                }
                let mut dispose = method.clone();
                dispose.owner = self.builtin_type(match primitive {
                    Primitive::Event => "System.Threading.ManualResetEventSlim",
                    Primitive::Countdown => "System.Threading.CountdownEvent",
                    _ => "System.Threading.Barrier",
                });
                dispose.signature.params = vec![TypeSig::Bool];
                dispose.method_token = None;
                let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(dispose)), &args[0])?;
                return self.invoke_target(target, vec![args[0].clone(), Value::I32(1)]);
            }
            match primitive {
                Primitive::Event | Primitive::Countdown => {
                    self.sync_event_call(method, args, &parameters, object, primitive)
                }
                Primitive::ReaderWriter => self.sync_rw_call(method, args, &parameters, object),
                Primitive::Barrier => self.sync_barrier_call(method, args, &parameters, object),
            }
        })();
        self.transient_roots.truncate(mark);
        Some(result)
    }
    fn sync_timeout(&mut self, value: &Value, timespan: bool) -> Result<i64> {
        let milliseconds = if timespan {
            let fraction = self.timespan_ticks(value)? as f64 / 10000.0;
            fraction as i64
        } else {
            i64::from(value.as_i32()?)
        };
        if !(-1..=i64::from(i32::MAX)).contains(&milliseconds) {
            return Err(range("timeout is outside the millisecond range"));
        }
        Ok(milliseconds)
    }
    fn sync_wait_arguments(
        &mut self,
        args: &[Value],
        params: &[TypeHandle],
        object: ObjectRef,
        _barrier: bool,
    ) -> VmResult<WaitArguments> {
        let timespan = params
            .first()
            .is_some_and(|p| self.base_type_name(p).ok().as_deref() == Some("System.TimeSpan"));
        let has_timeout = timespan || params.first() == Some(&TypeHandle::builtin(8));
        let milliseconds = if timespan {
            self.sync_timeout(&args[1], true)?
        } else if has_timeout {
            i64::from(args[1].as_i32()?)
        } else {
            -1
        };
        self.sync_open(object)?;
        let token = self.semaphore_token_value(
            args.get(if has_timeout { 2 } else { 1 })
                .unwrap_or(&Value::Null),
        )?;
        if self.semaphore_token_cancelled(&token)? {
            return Err(Trap::Exception(self.semaphore_cancellation_error(token)?));
        }
        if milliseconds < -1 {
            return Err(range("millisecondsTimeout must be at least -1").into());
        }
        Ok(WaitArguments {
            timeout: milliseconds,
            has_timeout,
            token,
        })
    }
    fn sync_new_waiter(
        &mut self,
        owner: ObjectRef,
        mode: i32,
        token: &Value,
    ) -> VmResult<ObjectRef> {
        let ty = self.builtin_type("UnityClr.SynchronizationWaiter");
        let waiter = self.new_object(&ty)?;
        let _root = self.heap.root(waiter)?;
        let next = self.sync_get(owner, HEAD)?;
        for (key, value) in [
            (OWNER, Value::Object(owner)),
            (MODE, Value::I32(mode)),
            (THREAD, Value::I64(self.thread_id as i64)),
            (TOKEN, token.clone()),
            (NEXT, next),
        ] {
            self.sync_set(waiter, key, value)?;
        }
        self.sync_set(owner, HEAD, Value::Object(waiter))?;
        if let Err(error) = self.sync_register_cancellation(waiter, token) {
            self.sync_finish_wait(waiter, HOST_FAILED, Value::Null)?;
            return Err(error);
        }
        Ok(waiter)
    }
    fn sync_waiters(&self, owner: ObjectRef) -> Result<Vec<ObjectRef>> {
        let mut result = Vec::new();
        let mut next = self.sync_get(owner, HEAD)?;
        while let Value::Object(object) = next {
            result.push(object);
            next = self.sync_get(object, NEXT)?;
        }
        Ok(result)
    }
    fn sync_finish_wait(&mut self, waiter: ObjectRef, status: i32, error: Value) -> VmResult<()> {
        let old = self.sync_i32(waiter, STATUS)?;
        if old != PENDING && old != RESERVED {
            return Ok(());
        }
        let _root = self.heap.root(waiter)?;
        let owner = self.sync_get(waiter, OWNER)?.as_object()?;
        if old == PENDING
            && matches!(status, TIMED_OUT | CANCELED | HOST_FAILED)
            && self.sync_i32(waiter, MODE)? == BARRIER_WAIT
        {
            self.barrier_withdraw(owner)?;
        }
        let mut previous = None;
        for item in self.sync_waiters(owner)? {
            if item == waiter {
                let next = self.sync_get(item, NEXT)?;
                if let Some(previous) = previous {
                    self.sync_set(previous, NEXT, next)?;
                } else {
                    self.sync_set(owner, HEAD, next)?;
                }
                break;
            }
            previous = Some(item);
        }
        self.sync_set(waiter, STATUS, Value::I32(status))?;
        self.sync_set(waiter, ERROR, error)?;
        self.semaphore_disarm_wait(waiter)?;
        for key in [NEXT, OWNER, TOKEN] {
            self.sync_set(waiter, key, Value::Null)?;
        }
        self.thread_notify();
        Ok(())
    }
    pub(super) fn sync_primitive_cancel(&mut self, waiter: ObjectRef) -> VmResult<()> {
        if self.sync_i32(waiter, STATUS)? == PENDING {
            self.sync_finish_wait(waiter, CANCELED, Value::Null)?;
        }
        Ok(())
    }
    fn sync_wait_for_result(
        &mut self,
        waiter: ObjectRef,
        timeout: i64,
        token: Value,
    ) -> VmResult<bool> {
        let _root = self.heap.root(waiter)?;
        let outcome = (|| {
            let mut deadline = None;
            loop {
                match self.sync_i32(waiter, STATUS)? {
                    SUCCEEDED => return Ok(true),
                    TIMED_OUT => return Ok(false),
                    CANCELED => {
                        return Err(Trap::Exception(self.semaphore_cancellation_error(token)?))
                    }
                    PHASE_FAILED => {
                        let inner = self.sync_get(waiter, ERROR)?.as_object()?;
                        return Err(Trap::Exception(self.barrier_exception(inner)?));
                    }
                    HOST_FAILED => {
                        return Err(Error::Host(
                            "Synchronization operation aborted by a host failure".into(),
                        )
                        .into())
                    }
                    _ => {}
                }
                let pending = self.sync_i32(waiter, STATUS)? == PENDING;
                if pending && timeout == 0 {
                    self.sync_finish_wait(waiter, TIMED_OUT, Value::Null)?;
                    continue;
                }
                crate::platform::require_blocking_waits()?;
                if pending && timeout > 0 && deadline.is_none() {
                    deadline = Some(crate::platform::deadline_after(Duration::from_millis(
                        timeout as u64,
                    ))?);
                }
                let remaining = if pending {
                    deadline.map(crate::platform::remaining).transpose()?
                } else {
                    None
                };
                if remaining.is_some_and(|r| r.is_zero()) {
                    self.sync_finish_wait(waiter, TIMED_OUT, Value::Null)?;
                    continue;
                }
                // Phase reservation suppresses cancellation/timeout, but the CLR
                // still permits Thread.Interrupt while the post-phase action runs.
                self.thread_wait_park(remaining)?;
            }
        })();
        // Events and barriers register before reaching this helper. Clock or
        // host-backend refusal must unlink the waiter (and withdraw a pending
        // barrier arrival), just like interruption or a failed OS wait.
        if outcome.is_err() {
            self.sync_finish_wait(waiter, HOST_FAILED, Value::Null)?;
        }
        outcome
    }
    fn sync_handle_call(
        &mut self,
        handle: ObjectRef,
        name: &str,
        initial: Option<bool>,
    ) -> VmResult<()> {
        let method = ExternalMethod {
            owner: self.builtin_type("System.Threading.ManualResetEvent"),
            name: name.into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: if initial.is_some() {
                    vec![TypeSig::Bool]
                } else {
                    vec![]
                },
                return_type: if matches!(name, "Set" | "Reset") {
                    TypeSig::Bool
                } else {
                    TypeSig::Void
                },
                calling_convention: 0,
                sentinel: None,
            },
            assembly: 0,
            method_args: vec![],
            method_token: None,
        };
        let mut args = vec![Value::Object(handle)];
        if let Some(initial) = initial {
            args.push(Value::I32(i32::from(initial)));
        }
        self.wait_handle_call(&method, &args)
            .ok_or_else(|| invalid("missing slim event WaitHandle route"))??;
        Ok(())
    }
    fn sync_wait_handle(&mut self, owner: ObjectRef, signaled: bool) -> VmResult<Value> {
        self.sync_open(owner)?;
        if let Value::Object(handle) = self.sync_get(owner, HANDLE)? {
            return Ok(Value::Object(handle));
        }
        let ty = self.builtin_type("System.Threading.ManualResetEvent");
        let handle = self.new_object(&ty)?;
        let _root = self.heap.root(handle)?;
        self.sync_handle_call(handle, ".ctor", Some(signaled))?;
        self.sync_set(owner, HANDLE, Value::Object(handle))?;
        Ok(Value::Object(handle))
    }
    fn sync_update_handle(&mut self, owner: ObjectRef, signaled: bool) -> VmResult<()> {
        if let Value::Object(handle) = self.sync_get(owner, HANDLE)? {
            self.sync_handle_call(handle, if signaled { "Set" } else { "Reset" }, None)?;
        }
        Ok(())
    }
    fn sync_close_handle(&mut self, owner: ObjectRef) -> VmResult<()> {
        if let Value::Object(handle) = self.sync_get(owner, HANDLE)? {
            self.sync_handle_call(handle, "Dispose", None)?;
            self.sync_set(owner, HANDLE, Value::Null)?;
        }
        Ok(())
    }
}
