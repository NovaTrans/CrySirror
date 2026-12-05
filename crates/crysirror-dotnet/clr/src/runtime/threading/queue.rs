//! The modern public queue overloads use the same bounded global FIFO as
//! WaitCallback. `preferLocal` is an optimization hint; this backend has no
//! per-worker local queue and makes no CLR work-stealing or ordering promise.
use super::*;

fn unsupported(method: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "ThreadPool modern queue {} {:?}",
        method.name, method.signature
    ))
    .into()
}

impl Runtime {
    pub(super) fn thread_pool_modern_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !matches!(
            method.name.as_str(),
            "QueueUserWorkItem" | "UnsafeQueueUserWorkItem"
        ) {
            return None;
        }
        if method.signature.generic_arity == 0 {
            let key = match self.external_key(method) {
                Ok(key) => key,
                Err(error) => return Some(Err(error.into())),
            };
            if key.parameter_types != ["System.Threading.IThreadPoolWorkItem", "System.Boolean"] {
                return None;
            }
            return Some(self.thread_pool_queue_interface(method, args));
        }
        Some(self.thread_pool_queue_generic(method, args))
    }

    fn thread_pool_queue_generic(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let Some(state_type) = method.method_args.first().cloned() else {
            return Err(unsupported(method));
        };
        let mut action = self.builtin_type("System.Action`1");
        action.generic_args = (vec![state_type.clone()]).into();
        let boolean = self.builtin_type("System.Boolean");
        if !method.owner.is_builtin()
            || !method.owner.generic_args.is_empty()
            || !self.async_signature_shape(
                method,
                args,
                false,
                1,
                &[action.clone(), state_type.clone(), boolean.clone()],
                &boolean,
            )
            || self.generic_type_is_byref_like(&state_type)?
        {
            return Err(unsupported(method));
        }
        if matches!(args[0], Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "callBack"));
        }
        let actual = self.value_type(&args[0])?;
        if !self.type_assignable(&actual, &action)?
            || !matches!(
                self.heap.get(args[0].as_object()?)?,
                ObjectData::Delegate { .. }
            )
        {
            return Err(invalid("ThreadPool callback is not an Action<TState> delegate").into());
        }
        let _prefer_local = args[2].as_i32()? != 0;
        let callback = args[0].clone();
        let state = args[1].clone();
        let context = if method.name == "QueueUserWorkItem" {
            self.capture_execution_context()?
        } else {
            Value::Null
        };
        self.queue_thread_pool(
            &[callback.clone(), state.clone(), context.clone()],
            move |runtime| {
                runtime.run_in_execution_context(context, |runtime| {
                    let value = runtime
                        .async_invoke_delegate(callback, vec![state])
                        .map_err(|trap| runtime.public_error(trap))?;
                    if value.is_some() {
                        return Err(invalid("Action<TState> callback returned a value"));
                    }
                    Ok(())
                })
            },
        )?;
        Ok(Some(Value::I32(1)))
    }

    fn thread_pool_queue_interface(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let owner = self.builtin_type("System.Threading.IThreadPoolWorkItem");
        let boolean = self.builtin_type("System.Boolean");
        if method.name != "UnsafeQueueUserWorkItem"
            || !method.owner.is_builtin()
            || !method.owner.generic_args.is_empty()
            || !self.async_signature_shape(
                method,
                args,
                false,
                0,
                &[owner.clone(), boolean.clone()],
                &boolean,
            )
        {
            return Err(unsupported(method));
        }
        if matches!(args[0], Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "callBack"));
        }
        let callback = args[0].clone();
        let actual = self.value_type(&callback)?;
        if !self.type_assignable(&actual, &owner)? {
            return Err(
                invalid("ThreadPool work item does not implement IThreadPoolWorkItem").into(),
            );
        }
        let _prefer_local = args[1].as_i32()? != 0;
        let execute = ExternalMethod {
            owner,
            name: "Execute".into(),
            assembly: usize::MAX,
            method_token: None,
            method_args: vec![],
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: vec![],
                return_type: TypeSig::Void,
                calling_convention: 0,
                sentinel: None,
            },
        };
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(execute)), &callback)?;
        if !matches!(target, CallTarget::Managed(_)) {
            return Err(Error::Unsupported(
                "IThreadPoolWorkItem.Execute requires a resolved managed implementation".into(),
            )
            .into());
        }
        let receiver = match callback {
            Value::Object(object) if matches!(self.heap.get(object)?, ObjectData::Boxed { .. }) => {
                Value::ByRef(ManagedByRef::Boxed(object))
            }
            _ => callback.clone(),
        };
        self.queue_thread_pool(&[callback], move |runtime| {
            let result = runtime
                .invoke_target(target, vec![receiver])
                .map_err(|trap| runtime.public_error(trap))?;
            if result.is_some() {
                return Err(invalid("IThreadPoolWorkItem.Execute returned a value"));
            }
            Ok(())
        })?;
        Ok(Some(Value::I32(1)))
    }
}
