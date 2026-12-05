//! Process-local SemaphoreSlim with traced wait queues and event-driven tasks.
//!
//! Pending asynchronous waits contain no parked OS worker. A release, the shared
//! timer driver, or a cancellation registration wins the operation while owning
//! the domain. It unlinks the waiter before completing its task, so cancellation
//! cannot consume a permit that has already been granted.
use super::*;
use std::time::Duration;

const COUNT: u32 = 0xf950_0001;
const MAXIMUM: u32 = 0xf950_0002;
const DISPOSED: u32 = 0xf950_0003;
const HEAD: u32 = 0xf950_0004;
const TAIL: u32 = 0xf950_0005;
const AVAILABLE: u32 = 0xf950_0006;
const NEXT: u32 = 0xf950_0010;
const PREVIOUS: u32 = 0xf950_0011;
const SEMAPHORE: u32 = 0xf950_0012;
const TASK: u32 = 0xf950_0013;
const STATUS: u32 = 0xf950_0014;
const TOKEN: u32 = 0xf950_0015;
const TASK_WAITER: u32 = 0xf950_0016;
const PENDING: i32 = 0;
const ACQUIRED: i32 = 1;
const TIMED_OUT: i32 = 2;
const CANCELED: i32 = 3;
const ABORTED: i32 = 4;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(
        runtime: &mut Runtime,
        name: &str,
        params: Vec<TypeSig>,
        returned: TypeSig,
    ) -> ExternalMethod {
        ExternalMethod {
            owner: runtime.builtin_type("System.Threading.SemaphoreSlim"),
            name: name.into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params,
                return_type: returned,
                calling_convention: 0,
                sentinel: None,
            },
            assembly: 0,
            method_args: vec![],
            method_token: None,
        }
    }

    fn semaphore(runtime: &mut Runtime, maximum: i32) -> ObjectRef {
        let ctor = method(
            runtime,
            ".ctor",
            vec![TypeSig::I4, TypeSig::I4],
            TypeSig::Void,
        );
        let object = runtime.new_object(&ctor.owner).unwrap();
        runtime
            .semaphore_slim_call(
                &ctor,
                &[Value::Object(object), Value::I32(0), Value::I32(maximum)],
            )
            .unwrap()
            .unwrap();
        object
    }

    fn wait(runtime: &mut Runtime, object: ObjectRef) -> ObjectRef {
        let mut call = method(runtime, "WaitAsync", vec![TypeSig::I4], TypeSig::MVar(0));
        let mut returned = runtime.builtin_type("System.Threading.Tasks.Task`1");
        returned.generic_args.push(TypeHandle::builtin(2));
        call.method_args.push(returned);
        runtime
            .semaphore_slim_call(&call, &[Value::Object(object), Value::I32(-1)])
            .unwrap()
            .unwrap()
            .unwrap()
            .as_object()
            .unwrap()
    }

    #[test]
    fn pending_async_waits_use_traced_nodes_without_worker_jobs() {
        let mut runtime = Runtime::new();
        let semaphore = semaphore(&mut runtime, 512);
        let root = runtime.heap.root(semaphore).unwrap();
        let mut tasks = Vec::new();
        for _ in 0..512 {
            tasks.push(wait(&mut runtime, semaphore));
        }
        assert!(!runtime.has_thread_work(), "pending waits queued OS work");
        runtime.collect_garbage().unwrap();
        assert!(tasks.iter().all(|task| runtime.heap.is_live(*task)));
        let release = method(&mut runtime, "Release", vec![TypeSig::I4], TypeSig::I4);
        assert_eq!(
            runtime
                .semaphore_slim_call(&release, &[Value::Object(semaphore), Value::I32(512)])
                .unwrap()
                .unwrap(),
            Some(Value::I32(0))
        );
        assert!(matches!(
            runtime.slim_get(semaphore, HEAD).unwrap(),
            Value::Null
        ));
        assert!(matches!(
            runtime.slim_get(semaphore, TAIL).unwrap(),
            Value::Null
        ));
        assert!(tasks
            .iter()
            .all(|task| matches!(runtime.slim_get(*task, TASK_WAITER).unwrap(), Value::Null)));
        assert!(
            !runtime.has_thread_work(),
            "completion without continuations queued OS work"
        );
        let task_root = runtime.heap.root(tasks[0]).unwrap();
        drop(root);
        runtime.collect_garbage().unwrap();
        assert!(
            !runtime.heap.is_live(semaphore),
            "completed task retained its semaphore"
        );
        assert!(runtime.heap.is_live(task_root.object()));
        assert!(tasks[1..].iter().all(|task| !runtime.heap.is_live(*task)));
        assert_eq!(
            runtime.run_task(task_root.object()).unwrap(),
            Some(Value::I32(1))
        );
    }

    #[test]
    fn unrooted_pending_cycles_are_collectible() {
        let mut runtime = Runtime::new();
        let object = semaphore(&mut runtime, 1);
        let task = wait(&mut runtime, object);
        let waiter = runtime
            .slim_get(task, TASK_WAITER)
            .unwrap()
            .as_object()
            .unwrap();
        runtime.collect_garbage().unwrap();
        assert!(!runtime.heap.is_live(object));
        assert!(!runtime.heap.is_live(task));
        assert!(!runtime.heap.is_live(waiter));
        assert!(!runtime.has_thread_work());
    }

    #[test]
    fn pending_dispose_rejection_leaves_wait_operation_usable() {
        let mut runtime = Runtime::new();
        let object = semaphore(&mut runtime, 1);
        let task = wait(&mut runtime, object);
        let waiter = runtime.slim_get(task, TASK_WAITER).unwrap();
        let dispose = method(&mut runtime, "Dispose", vec![], TypeSig::Void);
        assert!(matches!(
            runtime.semaphore_slim_call(&dispose, &[Value::Object(object)]),
            Some(Err(Trap::Error(Error::Unsupported(_))))
        ));
        assert_eq!(runtime.slim_integer(object, DISPOSED).unwrap(), 0);
        assert_eq!(runtime.slim_get(object, HEAD).unwrap(), waiter);
        let release = method(&mut runtime, "Release", vec![], TypeSig::I4);
        runtime
            .semaphore_slim_call(&release, &[Value::Object(object)])
            .unwrap()
            .unwrap();
        assert_eq!(runtime.run_task(task).unwrap(), Some(Value::I32(1)));
        runtime
            .semaphore_slim_call(&dispose, &[Value::Object(object)])
            .unwrap()
            .unwrap();
        assert_eq!(runtime.slim_integer(object, DISPOSED).unwrap(), 1);
    }

    #[test]
    fn malformed_signatures_are_rejected_before_state_changes() {
        let mut runtime = Runtime::new();
        let object = semaphore(&mut runtime, 2);
        let good = method(&mut runtime, "Release", vec![TypeSig::I4], TypeSig::I4);
        let stats = runtime.heap.stats();
        for index in 0..11 {
            let mut malformed = good.clone();
            let mut args = vec![Value::Object(object), Value::I32(1)];
            match index {
                0 => malformed.signature.return_type = TypeSig::Void,
                1 => malformed.signature.params[0] = TypeSig::String,
                2 => malformed.signature.has_this = false,
                3 => malformed.signature.generic_arity = 1,
                4 => malformed.signature.explicit_this = true,
                5 => malformed.signature.calling_convention = 5,
                6 => malformed.signature.sentinel = Some(0),
                7 => malformed.owner.generic_args.push(TypeHandle::builtin(8)),
                8 => args.push(Value::I32(99)),
                9 => malformed.owner = runtime.builtin_type("System.IDisposable"),
                10 => {
                    malformed.owner = runtime.builtin_type("System.IDisposable");
                    malformed.name = "Dispose".into();
                    malformed.signature.params = vec![TypeSig::Bool];
                    malformed.signature.return_type = TypeSig::Void;
                }
                _ => unreachable!(),
            }
            assert!(
                matches!(
                    runtime.semaphore_slim_call(&malformed, &args),
                    Some(Err(Trap::Error(Error::Unsupported(_))))
                ),
                "{malformed:?}"
            );
            assert_eq!(runtime.slim_integer(object, COUNT).unwrap(), 0);
            assert_eq!(runtime.slim_integer(object, DISPOSED).unwrap(), 0);
            assert_eq!(runtime.heap.stats(), stats);
        }
    }
}

fn unsupported(method: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "SemaphoreSlim overload {} {:?}; only the documented signature subset is implemented",
        method.name, method.signature
    ))
    .into()
}

fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}

impl Runtime {
    fn slim_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => Ok(fields
                .get(&field(ty, token))
                .cloned()
                .unwrap_or(Value::Null)),
            _ => Err(invalid("SemaphoreSlim storage is not an instance")),
        }
    }

    fn slim_set(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("SemaphoreSlim storage is not an instance")),
        }
    }

    fn slim_integer(&self, object: ObjectRef, token: u32) -> Result<i32> {
        match self.slim_get(object, token)? {
            Value::Null => Ok(0),
            value => value.as_i32(),
        }
    }

    fn slim_check_open(&self, object: ObjectRef) -> Result<()> {
        if self.slim_integer(object, DISPOSED)? != 0 {
            return Err(managed(
                "System.ObjectDisposedException",
                "SemaphoreSlim has been disposed",
            ));
        }
        Ok(())
    }

    /// Validate the resolved declaring signature before touching receiver state.
    fn slim_signature(
        &mut self,
        method: &ExternalMethod,
        argument_count: usize,
    ) -> Option<Vec<TypeHandle>> {
        let signature = &method.signature;
        if !signature.has_this
            || signature.explicit_this
            || signature.generic_arity != 0
            || signature.calling_convention != 0
            || signature.sentinel.is_some()
            || !method.owner.generic_args.is_empty()
            || argument_count != signature.params.len() + 1
        {
            return None;
        }
        let parameters = signature
            .params
            .iter()
            .map(|parameter| self.resolve_sig(method.assembly, parameter, &[], &method.method_args))
            .collect::<Result<Vec<_>>>()
            .ok()?;
        let result = self
            .resolve_sig(
                method.assembly,
                &signature.return_type,
                &[],
                &method.method_args,
            )
            .ok()?;
        let integer = TypeHandle::builtin(8);
        let boolean = TypeHandle::builtin(2);
        let void = TypeHandle::builtin(1);
        let cancellation = self.builtin_type("System.Threading.CancellationToken");
        let time_span = self.builtin_type("System.TimeSpan");
        let timeout =
            parameters.first() == Some(&integer) || parameters.first() == Some(&time_span);
        let wait_parameters = parameters.is_empty()
            || parameters == [cancellation.clone()]
            || (timeout
                && (parameters.len() == 1
                    || (parameters.len() == 2 && parameters[1] == cancellation)));
        let valid = match method.name.as_str() {
            ".ctor" => {
                (parameters == [integer.clone()]
                    || parameters == [integer.clone(), integer.clone()])
                    && result == void
            }
            "get_CurrentCount" | "Release" => {
                (parameters.is_empty()
                    || (method.name == "Release" && parameters == [integer.clone()]))
                    && result == integer
            }
            "get_AvailableWaitHandle" => {
                parameters.is_empty() && result == self.builtin_type("System.Threading.WaitHandle")
            }
            "Dispose" => {
                (parameters.is_empty() || parameters == [boolean.clone()]) && result == void
            }
            "Wait" => wait_parameters && result == if timeout { boolean } else { void },
            "WaitAsync" => {
                let mut task = self.builtin_type(if timeout {
                    "System.Threading.Tasks.Task`1"
                } else {
                    "System.Threading.Tasks.Task"
                });
                if timeout {
                    task.generic_args.push(boolean);
                }
                wait_parameters && result == task
            }
            "GetType" => parameters.is_empty() && result == self.builtin_type("System.Type"),
            "GetHashCode" => parameters.is_empty() && result == integer,
            "ToString" => parameters.is_empty() && result == TypeHandle::builtin(14),
            "Equals" => parameters == [TypeHandle::builtin(28)] && result == boolean,
            _ => false,
        };
        valid.then_some(parameters)
    }

    pub(crate) fn semaphore_slim_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let owner = self.base_type_name(&method.owner).ok()?;
        if owner != "System.Threading.SemaphoreSlim" {
            if owner != "System.IDisposable" || args.is_empty() {
                return None;
            }
            let value = self.deref(&args[0]).ok()?;
            let actual = self.value_type(&value).ok()?;
            let slim = self.builtin_type("System.Threading.SemaphoreSlim");
            if !self.type_assignable(&actual, &slim).ok()? {
                return None;
            }
            if method.name != "Dispose" || !method.signature.params.is_empty() {
                return Some(Err(unsupported(method)));
            }
        }
        let Some(parameters) = self.slim_signature(method, args.len()) else {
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
        let outcome = self.slim_call_inner(method, args, &parameters);
        self.transient_roots.truncate(mark);
        Some(outcome)
    }

    fn slim_call_inner(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        parameters: &[TypeHandle],
    ) -> VmResult<Option<Value>> {
        let object = self.deref(&args[0])?.as_object()?;
        match method.name.as_str() {
            ".ctor" => {
                let initial = args[1].as_i32()?;
                let maximum = args
                    .get(2)
                    .map(Value::as_i32)
                    .transpose()?
                    .unwrap_or(i32::MAX);
                if initial < 0 || initial > maximum {
                    return Err(range("initialCount must be between zero and maxCount").into());
                }
                if maximum < 1 {
                    return Err(range("maxCount must be positive").into());
                }
                self.slim_set(object, COUNT, Value::I32(initial))?;
                self.slim_set(object, MAXIMUM, Value::I32(maximum))?;
                self.slim_set(object, DISPOSED, Value::I32(0))?;
                Ok(None)
            }
            "get_CurrentCount" => Ok(Some(Value::I32(self.slim_integer(object, COUNT)?))),
            "get_AvailableWaitHandle" => {
                self.slim_check_open(object)?;
                if let Value::Object(handle) = self.slim_get(object, AVAILABLE)? {
                    return Ok(Some(Value::Object(handle)));
                }
                let ty = self.builtin_type("System.Threading.ManualResetEvent");
                let handle = self.new_object(&ty)?;
                let _root = self.heap.root(handle)?;
                self.slim_handle_call(
                    handle,
                    ".ctor",
                    Some(Value::I32(i32::from(self.slim_integer(object, COUNT)? > 0))),
                )?;
                self.slim_set(object, AVAILABLE, Value::Object(handle))?;
                Ok(Some(Value::Object(handle)))
            }
            "Dispose" => {
                if args.len() == 1 {
                    // The public nonvirtual entry point calls the protected
                    // virtual Dispose(bool), including a managed override.
                    let mut dispose = method.clone();
                    dispose.owner = self.builtin_type("System.Threading.SemaphoreSlim");
                    dispose.signature.params = vec![TypeSig::Bool];
                    dispose.method_token = None;
                    let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(dispose)), &args[0])?;
                    self.invoke_target(target, vec![args[0].clone(), Value::I32(1)])?;
                    return Ok(None);
                }
                if args
                    .get(1)
                    .map(Value::as_i32)
                    .transpose()?
                    .is_some_and(|v| v == 0)
                {
                    return Ok(None);
                }
                if !matches!(self.slim_get(object, HEAD)?, Value::Null) {
                    return Err(Error::Unsupported(
                        "SemaphoreSlim.Dispose while operations are pending is outside the documented thread-safe contract; complete or cancel waits before disposing".into(),
                    ).into());
                }
                self.slim_set(object, DISPOSED, Value::I32(1))?;
                if let Value::Object(handle) = self.slim_get(object, AVAILABLE)? {
                    self.slim_handle_call(handle, "Dispose", None)?;
                    self.slim_set(object, AVAILABLE, Value::Null)?;
                }
                Ok(None)
            }
            "Release" => {
                self.slim_check_open(object)?;
                let released = args.get(1).map(Value::as_i32).transpose()?.unwrap_or(1);
                if released < 1 {
                    return Err(range("releaseCount must be positive").into());
                }
                let previous = self.slim_integer(object, COUNT)?;
                let maximum = self.slim_integer(object, MAXIMUM)?;
                if released > maximum - previous {
                    return Err(managed(
                        "System.Threading.SemaphoreFullException",
                        "releaseCount would exceed maxCount",
                    )
                    .into());
                }
                self.slim_set(object, COUNT, Value::I32(previous + released))?;
                while self.slim_integer(object, COUNT)? > 0 {
                    let head = self.slim_get(object, HEAD)?;
                    let Value::Object(waiter) = head else { break };
                    let count = self.slim_integer(object, COUNT)?;
                    self.slim_set(object, COUNT, Value::I32(count - 1))?;
                    self.slim_finish_wait(waiter, ACQUIRED)?;
                }
                self.slim_update_available(object)?;
                Ok(Some(Value::I32(previous)))
            }
            "Wait" | "WaitAsync" => {
                // TimeSpan overloads convert/validate before delegating to the
                // Int32 overload, whose disposed check precedes Int32 validation.
                let is_time_span = parameters.first().is_some_and(|ty| {
                    self.base_type_name(ty).ok().as_deref() == Some("System.TimeSpan")
                });
                let has_timeout =
                    is_time_span || parameters.first() == Some(&TypeHandle::builtin(8));
                let milliseconds = if is_time_span {
                    // Match the selected CoreCLR 8 cast of TotalMilliseconds:
                    // fractional negative values truncate toward zero.
                    let value = (self.timespan_ticks(&args[1])? as f64 / 10000.0) as i64;
                    if !(-1..=i64::from(i32::MAX)).contains(&value) {
                        return Err(
                            range("timeout is outside the supported millisecond range").into()
                        );
                    }
                    value
                } else if has_timeout {
                    i64::from(args[1].as_i32()?)
                } else {
                    -1
                };
                self.slim_check_open(object)?;
                if milliseconds < -1 {
                    return Err(range("millisecondsTimeout must be at least -1").into());
                }
                let token_index = if has_timeout { 2 } else { 1 };
                let token =
                    self.semaphore_token_value(args.get(token_index).unwrap_or(&Value::Null))?;
                let asynchronous = method.name == "WaitAsync";
                if self.semaphore_token_cancelled(&token)? {
                    if asynchronous {
                        let task = self.semaphore_new_task()?;
                        self.semaphore_complete_task(task, CANCELED, token, false)?;
                        return Ok(Some(Value::Object(task)));
                    }
                    return Err(Trap::Exception(self.semaphore_cancellation_error(token)?));
                }
                let current = self.slim_integer(object, COUNT)?;
                if current > 0 || milliseconds == 0 {
                    let acquired = current > 0;
                    if acquired {
                        self.slim_set(object, COUNT, Value::I32(current - 1))?;
                        self.slim_update_available(object)?;
                    }
                    return if asynchronous {
                        let task = self.semaphore_new_task()?;
                        self.semaphore_complete_task(
                            task,
                            if acquired { ACQUIRED } else { TIMED_OUT },
                            token,
                            false,
                        )?;
                        Ok(Some(Value::Object(task)))
                    } else {
                        Ok(has_timeout.then_some(Value::I32(i32::from(acquired))))
                    };
                }
                if !asynchronous {
                    crate::platform::require_blocking_waits()?;
                }
                let deadline = if milliseconds < 0 {
                    None
                } else {
                    Some(
                        crate::platform::instant_now()?
                            .checked_add(Duration::from_millis(milliseconds as u64))
                            .ok_or_else(|| {
                                Error::ResourceLimit("semaphore deadline overflow".into())
                            })?,
                    )
                };
                let task = if asynchronous {
                    Some(self.semaphore_new_task()?)
                } else {
                    None
                };
                let _task_root = task.map(|task| self.heap.root(task)).transpose()?;
                let waiter_type = self.builtin_type("UnityClr.SemaphoreSlimWaiter");
                let waiter = self.new_object(&waiter_type)?;
                let _waiter_root = self.heap.root(waiter)?;
                self.slim_set(waiter, SEMAPHORE, Value::Object(object))?;
                self.slim_set(waiter, TOKEN, token.clone())?;
                self.slim_set(waiter, TASK, task.map(Value::Object).unwrap_or(Value::Null))?;
                if let Some(task) = task {
                    self.slim_set(task, TASK_WAITER, Value::Object(waiter))?;
                }
                let tail = self.slim_get(object, TAIL)?;
                self.slim_set(waiter, PREVIOUS, tail.clone())?;
                if let Value::Object(tail) = tail {
                    self.slim_set(tail, NEXT, Value::Object(waiter))?;
                } else {
                    self.slim_set(object, HEAD, Value::Object(waiter))?;
                }
                self.slim_set(object, TAIL, Value::Object(waiter))?;
                if let Err(error) = self.semaphore_arm_wait(waiter, &token, deadline) {
                    self.slim_finish_wait(waiter, ABORTED)?;
                    return Err(error);
                }
                if let Some(task) = task {
                    return Ok(Some(Value::Object(task)));
                }
                while self.slim_integer(waiter, STATUS)? == PENDING {
                    if let Err(error) = self.thread_wait_park(None) {
                        self.slim_finish_wait(waiter, ABORTED)?;
                        return Err(error.into());
                    }
                }
                match self.slim_integer(waiter, STATUS)? {
                    CANCELED => Err(Trap::Exception(self.semaphore_cancellation_error(token)?)),
                    status => Ok(has_timeout.then_some(Value::I32(i32::from(status == ACQUIRED)))),
                }
            }
            _ => Err(unsupported(method)),
        }
    }

    fn slim_handle_call(
        &mut self,
        handle: ObjectRef,
        name: &str,
        initial: Option<Value>,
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
        args.extend(initial);
        self.wait_handle_call(&method, &args)
            .ok_or_else(|| invalid("SemaphoreSlim could not dispatch its availability event"))??;
        Ok(())
    }

    fn slim_update_available(&mut self, object: ObjectRef) -> VmResult<()> {
        if let Value::Object(handle) = self.slim_get(object, AVAILABLE)? {
            let name = if self.slim_integer(object, COUNT)? > 0 {
                "Set"
            } else {
                "Reset"
            };
            self.slim_handle_call(handle, name, None)?;
        }
        Ok(())
    }

    /// Timeout/cancellation callbacks may have been promoted before a release.
    /// The winner's status and unlink happen first; late callbacks are inert.
    pub(super) fn semaphore_wake_wait(
        &mut self,
        waiter: ObjectRef,
        canceled: bool,
    ) -> VmResult<()> {
        self.slim_finish_wait(waiter, if canceled { CANCELED } else { TIMED_OUT })
    }

    fn slim_finish_wait(&mut self, waiter: ObjectRef, status: i32) -> VmResult<()> {
        if self.slim_integer(waiter, STATUS)? != PENDING {
            return Ok(());
        }
        let _root = self.heap.root(waiter)?;
        let semaphore = self.slim_get(waiter, SEMAPHORE)?.as_object()?;
        let previous = self.slim_get(waiter, PREVIOUS)?;
        let next = self.slim_get(waiter, NEXT)?;
        if let Value::Object(previous) = previous {
            self.slim_set(previous, NEXT, next.clone())?;
        } else {
            self.slim_set(semaphore, HEAD, next.clone())?;
        }
        if let Value::Object(next) = next {
            self.slim_set(next, PREVIOUS, previous)?;
        } else {
            self.slim_set(semaphore, TAIL, previous)?;
        }
        self.slim_set(waiter, STATUS, Value::I32(status))?;
        for token in [NEXT, PREVIOUS, SEMAPHORE] {
            self.slim_set(waiter, token, Value::Null)?;
        }
        self.semaphore_disarm_wait(waiter)?;
        let task = self.slim_get(waiter, TASK)?;
        let token = self.slim_get(waiter, TOKEN)?;
        self.slim_set(waiter, TASK, Value::Null)?;
        self.slim_set(waiter, TOKEN, Value::Null)?;
        if let Value::Object(task) = task {
            let _task_root = self.heap.root(task)?;
            self.slim_set(task, TASK_WAITER, Value::Null)?;
            if status != ABORTED {
                self.semaphore_complete_task(task, status, token, true)?;
            }
        }
        self.thread_notify();
        Ok(())
    }
}
