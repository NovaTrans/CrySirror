//! Compiler-generated async iterators and configured enumeration/disposal.
//! The iterator's own managed IL owns its state and cancellation links. These
//! intrinsics only connect the builder, interface dispatch and awaitable views.
use super::*;

impl Runtime {
    pub(super) fn async_exception_dispatch_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let exception = self.builtin_type("System.Exception");
        let void = TypeHandle::builtin(1);
        let valid = match (e.name.as_str(), e.signature.has_this) {
            ("Capture", false) => {
                self.async_signature(e, args, false, 0, &[exception.clone()], &e.owner)
            }
            ("Throw", false) => {
                self.async_signature(e, args, false, 0, &[exception.clone()], &void)
            }
            ("Throw", true) => self.async_signature(e, args, true, 0, &[], &void),
            ("get_SourceException", true) => {
                self.async_signature(e, args, true, 0, &[], &exception)
            }
            _ => false,
        };
        if !valid || !e.owner.generic_args.is_empty() {
            return Err(unsupported(e));
        }
        let source = if e.signature.has_this {
            self.async_get(&args[0], SOURCE)?
        } else {
            args[0].clone()
        };
        if matches!(source, Value::Null) {
            return Err(null_error("source").into());
        }
        let actual = self.value_type(&source)?;
        if !self.type_assignable(&actual, &exception)? {
            return Err(unsupported(e));
        }
        if e.name == "get_SourceException" {
            return Ok(Some(source));
        }
        if e.name == "Capture" {
            return self
                .async_capture_exception_dispatch(source)
                .map(Some)
                .map_err(Into::into);
        }
        let dispatch = if e.signature.has_this {
            args[0].clone()
        } else {
            self.async_capture_exception_dispatch(source)?
        };
        self.async_throw_exception_dispatch(&dispatch)
    }

    pub(super) fn async_capture_exception_dispatch(&mut self, source: Value) -> Result<Value> {
        let object = source.as_object()?;
        let trace = self.exception_details(object)?.3;
        let ty = self.builtin_type("System.Runtime.ExceptionServices.ExceptionDispatchInfo");
        let mut lines = Vec::new();
        for line in trace {
            lines.push(Value::Object(self.string(&line)?));
        }
        let array = self.async_array(TypeHandle::builtin(14), lines)?;
        let mut fields = HashMap::default();
        fields.insert(field(&ty, SOURCE), source);
        fields.insert(field(&ty, PAYLOAD), Value::Object(array));
        Ok(Value::Object(
            self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?,
        ))
    }

    pub(super) fn async_throw_exception_dispatch(
        &mut self,
        dispatch: &Value,
    ) -> VmResult<Option<Value>> {
        let object = self.async_get(dispatch, SOURCE)?.as_object()?;
        let array = self.async_get(dispatch, PAYLOAD)?.as_object()?;
        let trace = match self.heap.get(array)? {
            ObjectData::Array { elements, .. } => elements
                .iter()
                .map(|line| self.get_string(line.as_object()?))
                .collect::<Result<Vec<_>>>()?,
            _ => return Err(invalid("exception dispatch trace is not an array").into()),
        };
        self.replace_exception_trace(object, trace.clone())?;
        if !trace.is_empty() {
            self.append_exception_trace(
                object,
                "--- End of stack trace from previous location ---".into(),
            )?;
        }
        let mut current = Vec::new();
        for frame in self.frames.iter().rev() {
            let definition = self
                .assembly(frame.method.assembly)?
                .method(frame.method.token)?;
            let owner = TypeHandle {
                assembly: frame.method.assembly,
                token: definition.owner,
                generic_args: (frame.method.type_args.clone()).into(),
            };
            current.push(format!(
                "{}::{} +IL_{:04x}",
                self.type_name(&owner)?,
                definition.name,
                frame.last_pc
            ));
        }
        for line in current {
            self.append_exception_trace(object, line)?;
        }
        Err(Trap::Exception(object))
    }

    fn async_configured_value_task(
        &mut self,
        value: Value,
        generic: &[TypeHandle],
        continue_on_context: i32,
    ) -> Result<Value> {
        let ty = self.async_named_type(
            if generic.is_empty() {
                "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable"
            } else {
                "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable`1"
            },
            generic,
        );
        Ok(self.async_struct(
            ty,
            &[
                (TASK, self.async_get(&value, TASK)?),
                (RESULT, self.async_get(&value, RESULT)?),
                (SOURCE, self.async_get(&value, SOURCE)?),
                (
                    VALUE_TASK_TOKEN,
                    Value::I32(self.async_i32(&value, VALUE_TASK_TOKEN, 0)?),
                ),
                (CONTINUE_ON_CONTEXT, Value::I32(continue_on_context)),
            ],
        ))
    }

    pub(super) fn async_enumeration_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        name: &str,
    ) -> VmResult<Option<Value>> {
        let void = TypeHandle::builtin(1);
        let boolean = TypeHandle::builtin(2);
        let token_type = self.builtin_type("System.Threading.CancellationToken");
        if !e.owner.is_builtin() {
            return Err(unsupported(e));
        }

        if name == "System.Runtime.CompilerServices.AsyncIteratorMethodBuilder" {
            if !e.owner.generic_args.is_empty() {
                return Err(unsupported(e));
            }
            return match e.name.as_str() {
                "Create" if self.async_signature(e, args, false, 0, &[], &e.owner) => {
                    Ok(Some(self.async_struct(e.owner.clone(), &[])))
                }
                "MoveNext" if e.method_args.len() == 1 => {
                    let state_type = e.method_args[0].clone();
                    let byref = self.compound_type(state_type.clone(), CompoundTypeKind::ByRef)?;
                    let machine =
                        self.builtin_type("System.Runtime.CompilerServices.IAsyncStateMachine");
                    if !self.async_signature(e, args, true, 1, &[byref], &void)
                        || !self.type_assignable(&state_type, &machine)?
                    {
                        return Err(unsupported(e));
                    }
                    self.with_async_method_context(|runtime| {
                        runtime.async_invoke_state(args[1].clone())
                    })?;
                    Ok(None)
                }
                "AwaitOnCompleted" | "AwaitUnsafeOnCompleted" => self.async_suspend(e, args),
                "Complete" if self.async_signature(e, args, true, 0, &[], &void) => {
                    // Runnable continuations own their state-machine roots.
                    // No completed iterator remains in a process-global map.
                    self.async_set(&args[0], TASK, Value::Null)?;
                    self.async_set(&args[0], STATE_MACHINE, Value::Null)?;
                    Ok(None)
                }
                _ => Err(unsupported(e)),
            };
        }

        if name == "System.Threading.Tasks.TaskAsyncEnumerableExtensions" {
            if !e.owner.generic_args.is_empty() {
                return Err(unsupported(e));
            }
            if e.name == "ConfigureAwait" && e.method_args.is_empty() {
                let disposable = self.builtin_type("System.IAsyncDisposable");
                let returned =
                    self.builtin_type("System.Runtime.CompilerServices.ConfiguredAsyncDisposable");
                if !self.async_signature(e, args, false, 0, &[disposable, boolean], &returned) {
                    return Err(unsupported(e));
                }
                return Ok(Some(self.async_struct(
                    returned,
                    &[
                        (SOURCE, args[0].clone()),
                        (
                            CONTINUE_ON_CONTEXT,
                            Value::I32(i32::from(args[1].as_i32()? != 0)),
                        ),
                    ],
                )));
            }
            if e.method_args.len() != 1 {
                return Err(unsupported(e));
            }
            let generic = e.method_args.clone();
            let enumerable =
                self.async_named_type("System.Collections.Generic.IAsyncEnumerable`1", &generic);
            let returned = self.async_named_type(
                "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1",
                &generic,
            );
            let parameter = match e.name.as_str() {
                "ConfigureAwait" => boolean,
                "WithCancellation" => token_type.clone(),
                _ => return Err(unsupported(e)),
            };
            if !self.async_signature(e, args, false, 1, &[enumerable, parameter], &returned) {
                return Err(unsupported(e));
            }
            let token = if e.name == "WithCancellation" {
                args[1].clone()
            } else {
                self.default_value(&token_type)?
            };
            return Ok(Some(self.async_struct(
                returned,
                &[
                    (SOURCE, args[0].clone()),
                    (CANCELLATION_TOKEN, token),
                    (
                        CONTINUE_ON_CONTEXT,
                        Value::I32(if e.name == "ConfigureAwait" {
                            i32::from(args[1].as_i32()? != 0)
                        } else {
                            1
                        }),
                    ),
                ],
            )));
        }

        if name == "System.Runtime.CompilerServices.ConfiguredAsyncDisposable" {
            let returned =
                self.builtin_type("System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable");
            if !e.owner.generic_args.is_empty()
                || e.name != "DisposeAsync"
                || !self.async_signature(e, args, true, 0, &[], &returned)
            {
                return Err(unsupported(e));
            }
            let source = self.async_get(&args[0], SOURCE)?;
            let disposable = self.builtin_type("System.IAsyncDisposable");
            let value_task = self.builtin_type("System.Threading.Tasks.ValueTask");
            let value = self
                .async_interface_call(source, disposable, "DisposeAsync", &[], value_task, &[])?
                .ok_or_else(|| invalid("IAsyncDisposable.DisposeAsync returned void"))?;
            return Ok(Some(self.async_configured_value_task(
                value,
                &[],
                self.async_i32(&args[0], CONTINUE_ON_CONTEXT, 0)?,
            )?));
        }

        if e.owner.generic_args.len() != 1 {
            return Err(unsupported(e));
        }
        let generic = e.owner.generic_args.clone();
        if name == "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1" {
            let enumerator = self.async_named_type(
                "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1+Enumerator",
                &generic,
            );
            let (parameters, returned) = match e.name.as_str() {
                "ConfigureAwait" => (vec![boolean], e.owner.clone()),
                "WithCancellation" => (vec![token_type.clone()], e.owner.clone()),
                "GetAsyncEnumerator" => (vec![], enumerator.clone()),
                _ => return Err(unsupported(e)),
            };
            if !self.async_signature(e, args, true, 0, &parameters, &returned) {
                return Err(unsupported(e));
            }
            let source = self.async_get(&args[0], SOURCE)?;
            let mut token = self.async_get(&args[0], CANCELLATION_TOKEN)?;
            if matches!(token, Value::Null) {
                token = self.default_value(&token_type)?;
            }
            let mut context = self.async_i32(&args[0], CONTINUE_ON_CONTEXT, 0)?;
            if e.name == "GetAsyncEnumerator" {
                let enumerable = self
                    .async_named_type("System.Collections.Generic.IAsyncEnumerable`1", &generic);
                let returned = self
                    .async_named_type("System.Collections.Generic.IAsyncEnumerator`1", &generic);
                let value = self
                    .async_interface_call(
                        source,
                        enumerable,
                        "GetAsyncEnumerator",
                        &[token_type],
                        returned,
                        &[token],
                    )?
                    .ok_or_else(|| invalid("IAsyncEnumerable.GetAsyncEnumerator returned void"))?;
                return Ok(Some(self.async_struct(
                    enumerator,
                    &[(SOURCE, value), (CONTINUE_ON_CONTEXT, Value::I32(context))],
                )));
            }
            if e.name == "WithCancellation" {
                token = args[1].clone();
            } else {
                context = i32::from(args[1].as_i32()? != 0);
            }
            return Ok(Some(self.async_struct(
                e.owner.clone(),
                &[
                    (SOURCE, source),
                    (CANCELLATION_TOKEN, token),
                    (CONTINUE_ON_CONTEXT, Value::I32(context)),
                ],
            )));
        }

        if name
            == "System.Runtime.CompilerServices.ConfiguredCancelableAsyncEnumerable`1+Enumerator"
        {
            let (owner, method, raw_result, configured_result) = match e.name.as_str() {
                "get_Current" => (
                    self.async_named_type(
                        "System.Collections.Generic.IAsyncEnumerator`1",
                        &generic,
                    ),
                    "get_Current",
                    generic[0].clone(),
                    generic[0].clone(),
                ),
                "MoveNextAsync" => (
                    self.async_named_type(
                        "System.Collections.Generic.IAsyncEnumerator`1",
                        &generic,
                    ),
                    "MoveNextAsync",
                    self.async_named_type("System.Threading.Tasks.ValueTask`1", &[boolean.clone()]),
                    self.async_named_type(
                        "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable`1",
                        &[boolean.clone()],
                    ),
                ),
                "DisposeAsync" => (
                    self.builtin_type("System.IAsyncDisposable"),
                    "DisposeAsync",
                    self.builtin_type("System.Threading.Tasks.ValueTask"),
                    self.builtin_type(
                        "System.Runtime.CompilerServices.ConfiguredValueTaskAwaitable",
                    ),
                ),
                _ => return Err(unsupported(e)),
            };
            if !self.async_signature(e, args, true, 0, &[], &configured_result) {
                return Err(unsupported(e));
            }
            let source = self.async_get(&args[0], SOURCE)?;
            let value = self
                .async_interface_call(source, owner, method, &[], raw_result, &[])?
                .ok_or_else(|| invalid("async enumerator member returned void"))?;
            return if e.name == "get_Current" {
                Ok(Some(value))
            } else {
                let result_args = if e.name == "MoveNextAsync" {
                    vec![boolean]
                } else {
                    vec![]
                };
                Ok(Some(self.async_configured_value_task(
                    value,
                    &result_args,
                    self.async_i32(&args[0], CONTINUE_ON_CONTEXT, 0)?,
                )?))
            };
        }
        Err(unsupported(e))
    }
}
