//! Completion races, cancellation lifetime, and configured Task awaits.
//! All competing completions commit under the shared domain; callbacks run
//! only after the task state has been published and its inputs detached.
use super::*;

impl Runtime {
    pub(super) fn completion_contract(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        let synthetic = e.assembly == usize::MAX
            && e.method_token.is_none()
            && e.signature.has_this
            && !e.signature.explicit_this
            && e.signature.generic_arity == 0
            && e.signature.calling_convention == 0
            && e.signature.sentinel.is_none()
            && e.signature.params
                == (0..parameters.len())
                    .map(|i| TypeSig::MVar(i as u32))
                    .collect::<Vec<_>>()
            && e.signature.return_type == TypeSig::MVar(parameters.len() as u32)
            && e.method_args
                == parameters
                    .iter()
                    .chain(std::iter::once(result))
                    .cloned()
                    .collect::<Vec<_>>()
            && args.len() == parameters.len() + 1;
        if !synthetic
            && !self.async_signature_shape(e, args, e.signature.has_this, 0, parameters, result)
        {
            return false;
        }
        !e.signature.has_this
            || args
                .first()
                .and_then(|value| self.value_type(value).ok())
                .is_some_and(|actual| self.type_assignable(&actual, &e.owner).unwrap_or(false))
    }

    pub(super) fn completion_error(&mut self, name: &str, message: &str) -> Result<ObjectRef> {
        let ty = self.builtin_type(name);
        self.heap.allocate(ObjectData::Exception {
            ty,
            message: message.into(),
            inner: None,
            stack_trace: Vec::new(),
        })
    }

    pub(crate) fn completion_parameter_error(&mut self, name: &str, parameter: &str) -> Trap {
        let result = (|| -> Result<ObjectRef> {
            let ty = self.builtin_type(name);
            let text = self.string(parameter)?;
            self.heap.allocate(ObjectData::Instance {
                ty: ty.clone(),
                fields: crate::value::FieldMap::from_iter([
                    (field(&ty, EXCEPTION_MESSAGE), Value::Object(text)),
                    (field(&ty, 0xff00_0024), Value::Object(text)),
                ]),
            })
        })();
        match result {
            Ok(error) => Trap::Exception(error),
            Err(error) => Trap::Error(error),
        }
    }

    pub(super) fn completion_configure_options(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<i32> {
        let is_bool = e.signature.params == [TypeSig::Bool];
        let parameter = if is_bool {
            TypeHandle::builtin(2)
        } else {
            self.builtin_type("System.Threading.Tasks.ConfigureAwaitOptions")
        };
        let result = self.async_named_type(
            if e.owner.generic_args.is_empty() {
                "System.Runtime.CompilerServices.ConfiguredTaskAwaitable"
            } else {
                "System.Runtime.CompilerServices.ConfiguredTaskAwaitable`1"
            },
            &e.owner.generic_args,
        );
        if !e.signature.has_this || !self.completion_contract(e, args, &[parameter], &result) {
            return Err(unsupported(e));
        }
        let bits = args[1].as_i32()?;
        if is_bool {
            return Ok(i32::from(bits != 0));
        }
        if bits & !7 != 0 || (!e.owner.generic_args.is_empty() && bits & 2 != 0) {
            return Err(
                self.completion_parameter_error("System.ArgumentOutOfRangeException", "options")
            );
        }
        Ok(bits)
    }

    pub(super) fn completion_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        if matches!(
            owner,
            "System.Threading.Tasks.Task" | "System.Threading.Tasks.Task`1"
        ) && e.name == "WaitAsync"
        {
            return Some(self.completion_wait_async(e, args));
        }
        if owner == "System.Threading.CancellationTokenSource"
            && matches!(e.name.as_str(), "CancelAsync" | "TryReset")
        {
            return Some(self.completion_cancellation(e, args));
        }
        if owner == "System.Threading.CancellationToken" && e.name == "get_WaitHandle" {
            return Some(self.completion_token_wait_handle(e, args));
        }
        None
    }

    pub(super) fn completion_timeout(&mut self, value: &Value, parameter: &str) -> VmResult<i64> {
        let milliseconds = (self.timespan_ticks(value)? as f64 / 10_000.0) as i64;
        if !(-1..=4_294_967_294).contains(&milliseconds) {
            return Err(
                self.completion_parameter_error("System.ArgumentOutOfRangeException", parameter)
            );
        }
        Ok(milliseconds)
    }

    fn completion_wait_async(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let token_type = self.builtin_type("System.Threading.CancellationToken");
        let span_type = self.builtin_type("System.TimeSpan");
        let provider_type = self.builtin_type("System.TimeProvider");
        let parameters = e
            .signature
            .params
            .iter()
            .map(|p| self.resolve_sig(e.assembly, p, &e.owner.generic_args, &e.method_args))
            .collect::<Result<Vec<_>>>()?;
        let (has_timeout, provider_index, token_index) = match parameters.as_slice() {
            [one] if *one == token_type => (false, None, Some(1)),
            [one] if *one == span_type => (true, None, None),
            [one, two] if *one == span_type && *two == token_type => (true, None, Some(2)),
            [one, two] if *one == span_type && *two == provider_type => (true, Some(2), None),
            [one, two, three]
                if *one == span_type && *two == provider_type && *three == token_type =>
            {
                (true, Some(2), Some(3))
            }
            _ => return Err(unsupported(e)),
        };
        if !e.signature.has_this || !self.completion_contract(e, args, &parameters, &e.owner) {
            return Err(unsupported(e));
        }
        if provider_index.is_some_and(|i| matches!(args[i], Value::Null)) {
            return Err(
                self.completion_parameter_error("System.ArgumentNullException", "timeProvider")
            );
        }
        let milliseconds = if has_timeout {
            self.completion_timeout(&args[1], "timeout")?
        } else {
            -1
        };
        let token = if let Some(index) = token_index {
            self.async_token_value(&args[index])?
        } else {
            self.async_struct(token_type, &[])
        };
        let task = self.async_task_object(&args[0])?;
        let can_cancel = !matches!(self.async_get(&token, SOURCE)?, Value::Null)
            || self.async_token_cancelled(&token)?;
        if self.async_status(task)? >= SUCCEEDED || (milliseconds == -1 && !can_cancel) {
            return Ok(Some(args[0].clone()));
        }
        let output = self.async_new_task(e.owner.generic_args.first().cloned())?;
        let _output_root = self.heap.root(output)?;
        let output_value = Value::Object(output);
        self.async_set(&output_value, POOL_DISPATCH, Value::I32(1))?;
        if self.async_token_cancelled(&token)? {
            self.async_set(&output_value, CANCELLATION_TOKEN, token)?;
            self.async_complete(output, CANCELLED, Value::Null, Value::Null)?;
            return Ok(Some(output_value));
        }
        if milliseconds == 0 {
            let error =
                self.completion_error("System.TimeoutException", "The operation has timed out.")?;
            self.async_complete(output, FAULTED, Value::Null, Value::Object(error))?;
            return Ok(Some(output_value));
        }
        self.async_set_list(&output_value, SOURCES, vec![args[0].clone()])?;
        let forward = self.async_work(
            WAIT_COMPLETE,
            args[0].clone(),
            Value::Null,
            output_value.clone(),
        )?;
        self.async_add_waiter(task, forward)?;
        if milliseconds > 0 {
            let work =
                self.async_work(WAIT_TIMEOUT, output_value.clone(), Value::Null, Value::Null)?;
            self.async_set(&Value::Object(work), POOL_DISPATCH, Value::I32(1))?;
            if let Some(index) = provider_index {
                self.completion_arm_provider_timer(
                    output,
                    work,
                    args[index].clone(),
                    milliseconds,
                    None,
                )?;
            } else {
                self.async_schedule_timer(
                    crate::platform::instant_now()? + Duration::from_millis(milliseconds as u64),
                    work,
                )?;
            }
        }
        if can_cancel && self.async_status(output)? < SUCCEEDED {
            let work = self.async_work(
                WAIT_CANCEL,
                output_value.clone(),
                token.clone(),
                Value::Null,
            )?;
            self.async_set(&output_value, SOURCE, self.async_get(&token, SOURCE)?)?;
            self.async_set(&output_value, CANCELLATION_WORK, Value::Object(work))?;
            self.async_register_work(&token, work)?;
        }
        if self.async_status(output)? >= SUCCEEDED {
            self.completion_cleanup_timer(output)?;
        }
        Ok(Some(output_value))
    }

    pub(super) fn completion_execute(&mut self, work: ObjectRef) -> VmResult<()> {
        let receiver = Value::Object(work);
        let kind = self.async_i32(&receiver, KIND, -1)?;
        let payload = self.async_get(&receiver, PAYLOAD)?;
        let target = if matches!(kind, WAIT_COMPLETE | CANCEL_ASYNC) {
            self.async_get(&receiver, TASK)?.as_object()?
        } else {
            payload.as_object()?
        };
        if self.async_status(target)? >= SUCCEEDED {
            return Ok(());
        }
        match kind {
            WAIT_COMPLETE => self.async_propagate_task(payload.as_object()?, target)?,
            WAIT_TIMEOUT => {
                let error = self
                    .completion_error("System.TimeoutException", "The operation has timed out.")?;
                self.async_complete(target, FAULTED, Value::Null, Value::Object(error))?;
            }
            WAIT_CANCEL => {
                self.async_set(
                    &Value::Object(target),
                    CANCELLATION_TOKEN,
                    self.async_get(&receiver, OTHER)?,
                )?;
                self.async_complete(target, CANCELLED, Value::Null, Value::Null)?;
            }
            CANCEL_ASYNC => {
                let outcome = self.with_exception_boundary(|runtime| {
                    runtime.async_execute_cancellation_callbacks(payload, false)
                });
                match outcome.map_err(|error| self.normalize_trap(error)) {
                    Ok(()) => {
                        self.async_complete(target, SUCCEEDED, Value::Null, Value::Null)?;
                    }
                    Err(Trap::Exception(error)) => {
                        self.async_complete(target, FAULTED, Value::Null, Value::Object(error))?;
                    }
                    Err(error) => return Err(error),
                }
            }
            _ => return Err(invalid("unknown completion work").into()),
        }
        self.completion_cleanup_timer(target)
    }

    pub(super) fn completion_cleanup_timer(&mut self, task: ObjectRef) -> VmResult<()> {
        let timer = self.async_get(&Value::Object(task), COMPLETION_TIMER)?;
        self.async_set(&Value::Object(task), PROVIDER_CALLBACK, Value::Null)?;
        if !matches!(timer, Value::Null) {
            self.async_set(&Value::Object(task), COMPLETION_TIMER, Value::Null)?;
            let disposable = self.builtin_type("System.IDisposable");
            self.async_interface_call(
                timer,
                disposable,
                "Dispose",
                &[],
                TypeHandle::builtin(1),
                &[],
            )?;
        }
        Ok(())
    }

    fn completion_cancellation(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let returned = if e.name == "TryReset" {
            TypeHandle::builtin(2)
        } else {
            self.builtin_type("System.Threading.Tasks.Task")
        };
        if !e.signature.has_this
            || !e.owner.generic_args.is_empty()
            || !self.completion_contract(e, args, &[], &returned)
        {
            return Err(unsupported(e));
        }
        if e.name == "TryReset" {
            if self.async_i32(&args[0], DISPOSED, 0)? != 0 {
                return Err(managed(
                    "System.ObjectDisposedException",
                    "CancellationTokenSource is disposed",
                )
                .into());
            }
            if self.async_i32(&args[0], CANCELED, 0)? != 0 {
                return Ok(Some(Value::I32(0)));
            }
            let timer = self.async_get(&args[0], COMPLETION_TIMER)?;
            if !matches!(timer, Value::Null) {
                if self.async_i32(&args[0], PROVIDER_NATIVE_TIMER, 0)? == 0 {
                    return Ok(Some(Value::I32(0)));
                }
                let control = self.timer_control(&timer)?;
                if !self.timer_change_control(control, -1, -1)? || self.timer_was_fired(&timer)? {
                    return Ok(Some(Value::I32(0)));
                }
            } else if self.async_i32(&args[0], CANCEL_TIMER_QUEUED, 0)? != 0 {
                return Ok(Some(Value::I32(0)));
            }
            self.async_remove_timers_for(&args[0])?;
            for callback in self.async_list(&args[0], CALLBACKS)? {
                self.async_unregister_work(&args[0], &callback)?;
            }
            return Ok(Some(Value::I32(1)));
        }
        let output = self.async_new_task(None)?;
        let _output_root = self.heap.root(output)?;
        self.async_set(&Value::Object(output), POOL_DISPATCH, Value::I32(1))?;
        if self.async_i32(&args[0], DISPOSED, 0)? != 0 {
            let error = self.completion_error(
                "System.ObjectDisposedException",
                "CancellationTokenSource is disposed",
            )?;
            self.async_complete(output, FAULTED, Value::Null, Value::Object(error))?;
        } else if self.async_i32(&args[0], CANCELED, 0)? != 0 {
            self.async_complete(output, SUCCEEDED, Value::Null, Value::Null)?;
        } else {
            self.async_set(&args[0], CANCELED, Value::I32(1))?;
            self.async_remove_timers_for(&args[0])?;
            self.completion_cleanup_timer(args[0].as_object()?)?;
            self.completion_signal_cancellation_wait_handle(&args[0])?;
            if self.async_list(&args[0], CALLBACKS)?.is_empty() {
                self.async_complete(output, SUCCEEDED, Value::Null, Value::Null)?;
            } else {
                let work = self.async_work(
                    CANCEL_ASYNC,
                    args[0].clone(),
                    Value::Null,
                    Value::Object(output),
                )?;
                self.async_set(&Value::Object(work), POOL_DISPATCH, Value::I32(1))?;
                self.async_enqueue(work)?;
            }
        }
        Ok(Some(Value::Object(output)))
    }

    fn completion_event_call(
        &mut self,
        object: ObjectRef,
        method: &str,
        flag: Option<bool>,
    ) -> VmResult<()> {
        let owner = self.builtin_type("System.Threading.ManualResetEvent");
        let signature = MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            return_type: if method == "Set" {
                TypeSig::Bool
            } else {
                TypeSig::Void
            },
            params: if flag.is_some() {
                vec![TypeSig::Bool]
            } else {
                Vec::new()
            },
            calling_convention: 0,
            sentinel: None,
        };
        let method = ExternalMethod {
            owner,
            name: method.into(),
            signature,
            assembly: 0,
            method_args: Vec::new(),
            method_token: None,
        };
        let mut args = vec![Value::Object(object)];
        if let Some(flag) = flag {
            args.push(Value::I32(i32::from(flag)));
        }
        self.wait_handle_call(&method, &args)
            .ok_or_else(|| invalid("cancellation wait handle routing"))??;
        Ok(())
    }

    fn completion_token_wait_handle(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let wait_handle = self.builtin_type("System.Threading.WaitHandle");
        if !e.signature.has_this || !self.async_signature(e, args, true, 0, &[], &wait_handle) {
            return Err(unsupported(e));
        }
        let source = self.async_get(&args[0], SOURCE)?;
        if !matches!(source, Value::Null) && self.async_i32(&source, DISPOSED, 0)? != 0 {
            return Err(managed(
                "System.ObjectDisposedException",
                "CancellationTokenSource is disposed",
            )
            .into());
        }
        if !matches!(source, Value::Null) {
            self.semaphore_promote_cancellation(&source)?;
        }
        let canceled = self.async_token_cancelled(&args[0])?;
        let key = FieldHandle::new(
            usize::MAX,
            0xfe04_0100 + u32::from(canceled),
            e.owner.clone(),
        );
        let existing = if matches!(source, Value::Null) {
            self.statics.get(&key).cloned().unwrap_or(Value::Null)
        } else {
            self.async_get(&source, TOKEN_WAIT_HANDLE)?
        };
        if matches!(existing, Value::Object(_)) {
            return Ok(Some(existing));
        }
        let ty = self.builtin_type("System.Threading.ManualResetEvent");
        let object = self.heap.allocate(ObjectData::Instance {
            ty,
            fields: crate::value::FieldMap::new(),
        })?;
        self.completion_event_call(object, ".ctor", Some(canceled))?;
        let value = Value::Object(object);
        if matches!(source, Value::Null) {
            self.statics.insert(key, value.clone());
        } else {
            self.async_set(&source, TOKEN_WAIT_HANDLE, value.clone())?;
        }
        Ok(Some(value))
    }

    pub(super) fn completion_signal_cancellation_wait_handle(
        &mut self,
        source: &Value,
    ) -> VmResult<()> {
        if let Value::Object(handle) = self.async_get(source, TOKEN_WAIT_HANDLE)? {
            self.completion_event_call(handle, "Set", None)?;
        }
        Ok(())
    }

    pub(super) fn completion_dispose_cancellation_wait_handle(
        &mut self,
        source: &Value,
    ) -> VmResult<()> {
        if let Value::Object(handle) = self.async_get(source, TOKEN_WAIT_HANDLE)? {
            self.completion_event_call(handle, "Dispose", None)?;
        }
        self.async_set(source, TOKEN_WAIT_HANDLE, Value::Null)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_async_overloads_reject_forged_signatures_before_side_effects() {
        let mut vm = Runtime::new();
        let a = vm
            .load_assembly(include_bytes!(
                "../../../tests/fixtures/AsyncCompletion.dll"
            ))
            .unwrap();
        let tokens: Vec<_> = vm.assemblies[a]
            .member_refs
            .iter()
            .map(|m| m.token)
            .collect();
        let mut checked = 0;
        for token in tokens {
            let Ok(CallTarget::External(good)) = vm.resolve_method(a, token, &[], &[]) else {
                continue;
            };
            let name = vm.base_type_name(&good.owner).unwrap();
            let selected = matches!(
                (name.as_str(), good.name.as_str()),
                (
                    "System.Threading.Tasks.Task" | "System.Threading.Tasks.Task`1",
                    "WaitAsync" | "ConfigureAwait"
                ) | (
                    "System.Threading.CancellationTokenSource",
                    "CancelAsync" | "TryReset"
                ) | ("System.Threading.CancellationToken", "get_WaitHandle")
            );
            if !selected {
                continue;
            }
            let mut arguments = vec![];
            if good.signature.has_this {
                arguments.push(if vm.is_value_type(&good.owner).unwrap() {
                    vm.default_value(&good.owner).unwrap()
                } else {
                    Value::Object(vm.new_object(&good.owner).unwrap())
                });
            }
            for p in &good.signature.params {
                let ty = vm
                    .resolve_sig(a, p, &good.owner.generic_args, &good.method_args)
                    .unwrap();
                arguments.push(vm.default_value(&ty).unwrap());
            }
            for variation in 0..7 {
                let mut bad = good.clone();
                match variation {
                    0 => bad.signature.return_type = TypeSig::Void,
                    1 => bad.signature.explicit_this = true,
                    2 => bad.signature.calling_convention = 5,
                    3 => bad.signature.sentinel = Some(0),
                    4 => bad.signature.generic_arity = 1,
                    5 => bad.method_args.push(TypeHandle::builtin(8)),
                    6 => bad.signature.params.push(TypeSig::I4),
                    _ => unreachable!(),
                }
                let before = vm.heap.stats();
                let timers = vm.task_scheduler.timers.len();
                let result = vm.task_call(&bad, &arguments);
                assert!(
                    matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
                    "{bad:?}: {result:?}"
                );
                assert_eq!(vm.heap.stats(), before);
                assert_eq!(vm.task_scheduler.timers.len(), timers);
                assert!(vm.transient_roots.is_empty());
                checked += 1;
            }
        }
        assert!(checked >= 70, "only {checked} forged calls were checked");
    }
}
