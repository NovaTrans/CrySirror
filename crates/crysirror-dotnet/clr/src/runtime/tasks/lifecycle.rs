//! Deferred Task construction and lifecycle shared by managed schedulers.
//! Attached child completion is handled by the traced attachment graph.
use super::*;

pub(super) const CONSTRUCTED: u32 = 0xfe08_0001;
const DELEGATE: u32 = 0xfe08_0002;
pub(super) const CREATION_OPTIONS: u32 = 0xfe08_0003;
const DEFAULT_SCHEDULER: u32 = 0xfe08_0004;
pub(super) const CANCEL_CREATED_TASK: i32 = 20;

pub(super) struct ActiveTask {
    pub(super) root: RootedObject,
    pub(super) proxy_id: Option<i32>,
}

impl Runtime {
    fn lifecycle_new_id(&mut self) -> Result<i32> {
        self.task_scheduler.next_id = self
            .task_scheduler
            .next_id
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("Task ID space exhausted".into()))?;
        Ok(self.task_scheduler.next_id)
    }
    fn lifecycle_task_id(&mut self, task: ObjectRef) -> Result<i32> {
        let value = Value::Object(task);
        let id = self.async_i32(&value, ID, 0)?;
        if id != 0 {
            return Ok(id);
        }
        let id = self.lifecycle_new_id()?;
        self.async_set(&value, ID, Value::I32(id))?;
        Ok(id)
    }
    pub(super) fn lifecycle_with_current_task(
        &mut self,
        task: ObjectRef,
        unwrap_proxy: bool,
        callback: impl FnOnce(&mut Runtime) -> VmResult<()>,
    ) -> VmResult<()> {
        let thread = self.thread_id;
        // Task.Run(Func<Task>) executes an internal task with a distinct ID
        // from its returned unwrap promise. No public Task object is invented.
        let proxy_id = if unwrap_proxy {
            Some(self.lifecycle_new_id()?)
        } else {
            None
        };
        let root = self.heap.root(task)?;
        self.task_scheduler
            .active_tasks
            .entry(thread)
            .or_default()
            .push(ActiveTask { root, proxy_id });
        let result = callback(self);
        if let Some(stack) = self.task_scheduler.active_tasks.get_mut(&thread) {
            stack.pop();
        }
        if self
            .task_scheduler
            .active_tasks
            .get(&thread)
            .is_some_and(Vec::is_empty)
        {
            self.task_scheduler.active_tasks.remove(&thread);
        }
        result
    }
    pub(crate) fn lifecycle_thread_exited(&mut self, id: u64) {
        self.task_scheduler.active_tasks.remove(&id);
    }
    pub(super) fn lifecycle_run_worker(
        &mut self,
        task: ObjectRef,
        delegate: Value,
        cancellation: Value,
        unwrap: bool,
    ) -> VmResult<()> {
        self.lifecycle_with_current_task(task, unwrap, |runtime| {
            runtime.async_run_worker(task, delegate, cancellation, unwrap)
        })
    }
    pub(super) fn lifecycle_default_scheduler(&mut self) -> Result<ObjectRef> {
        let definition = self.builtin_type("System.Threading.Tasks.TaskScheduler");
        let key = field(&definition, DEFAULT_SCHEDULER);
        if let Some(Value::Object(object)) = self.statics.get(&key) {
            return Ok(*object);
        }
        let ty = self.builtin_type("System.Threading.Tasks.ThreadPoolTaskScheduler");
        let object = self.new_object(&ty)?;
        self.statics.insert(key, Value::Object(object));
        Ok(object)
    }
    fn lifecycle_set_many(&mut self, task: ObjectRef, values: Vec<(u32, Value)>) -> Result<()> {
        self.heap.mutate_data(task, |record| {
            let ObjectData::Instance { ty, fields } = record else {
                return Err(invalid("Task storage is not an instance"));
            };
            fields
                .try_reserve(values.len())
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            for (token, value) in values {
                fields.insert(field(ty, token), value);
            }
            Ok(())
        })
    }
    pub(super) fn lifecycle_release_capture(&mut self, task: ObjectRef) -> Result<()> {
        let receiver = Value::Object(task);
        if self.async_i32(&receiver, CONSTRUCTED, 0)? == 0 {
            return Ok(());
        }
        self.async_set(&receiver, DELEGATE, Value::Null)?;
        self.async_set(&receiver, EXECUTION_CONTEXT, Value::Null)?;
        self.async_set(&receiver, scheduler::EXECUTION_WORK, Value::Null)?;
        Ok(())
    }
    pub(super) fn lifecycle_cancel_created(&mut self, task: ObjectRef) -> VmResult<()> {
        scheduler::cancel(self, task)
    }
    pub(super) fn task_lifecycle_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
    ) -> Option<VmResult<Option<Value>>> {
        if !matches!(
            owner,
            "System.Threading.Tasks.Task" | "System.Threading.Tasks.Task`1"
        ) {
            return None;
        }
        if !matches!(
            e.name.as_str(),
            ".ctor" | "Start" | "RunSynchronously" | "get_CreationOptions" | "get_CurrentId"
        ) {
            return None;
        }
        Some((|| {
            if !e.owner.is_builtin()
                || e.owner.generic_args.len() != usize::from(owner.ends_with("`1"))
            {
                return Err(unsupported(e));
            }
            if e.name == ".ctor" {
                return self.lifecycle_construct(e, args);
            }
            if e.name == "get_CurrentId" {
                let mut nullable = self.builtin_type("System.Nullable`1");
                nullable.generic_args = (vec![TypeHandle::builtin(8)]).into();
                if owner != "System.Threading.Tasks.Task"
                    || !self.async_signature_shape(e, args, false, 0, &[], &nullable)
                {
                    return Err(unsupported(e));
                }
                let current = self
                    .task_scheduler
                    .active_tasks
                    .get(&self.thread_id)
                    .and_then(|stack| stack.last())
                    .map(|entry| (entry.root.object(), entry.proxy_id));
                let value = match current {
                    Some((_, Some(id))) => Some(Value::I32(id)),
                    Some((task, None)) => Some(Value::I32(self.lifecycle_task_id(task)?)),
                    None => None,
                };
                return Ok(Some(self.nullable_value(&nullable, value)?));
            }
            let options_type = self.builtin_type("System.Threading.Tasks.TaskCreationOptions");
            if e.name == "get_CreationOptions" {
                if !self.async_signature_shape(e, args, true, 0, &[], &options_type) {
                    return Err(unsupported(e));
                }
                let task = self.async_task_object(&args[0])?;
                return Ok(Some(Value::I32(self.async_i32(
                    &Value::Object(task),
                    CREATION_OPTIONS,
                    0,
                )?)));
            }
            let scheduler_type = self.builtin_type("System.Threading.Tasks.TaskScheduler");
            let parameters = if e.signature.params.is_empty() {
                vec![]
            } else {
                vec![scheduler_type]
            };
            if !self.async_signature_shape(e, args, true, 0, &parameters, &TypeHandle::builtin(1)) {
                return Err(unsupported(e));
            }
            let task = self.async_task_object(&args[0])?;
            // Start checks completed state before the scheduler argument;
            // RunSynchronously's public wrapper checks null scheduler first.
            if e.name == "Start" && self.async_status(task)? >= SUCCEEDED {
                return Err(state_error("Task has already completed").into());
            }
            let scheduler = if args.len() == 2 {
                scheduler::validate(self, &args[1])?
            } else {
                scheduler::current(self)?
            };
            scheduler::start(self, task, scheduler, e.name == "RunSynchronously", false)?;
            Ok(None)
        })())
    }
    fn lifecycle_construct(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let Some(first) = e.signature.params.first() else {
            return Err(unsupported(e));
        };
        let callback_type =
            self.resolve_sig(e.assembly, first, &e.owner.generic_args, &e.method_args)?;
        let generic = !e.owner.generic_args.is_empty();
        let result_type = e.owner.generic_args.first().cloned();
        let mut no_state = self.builtin_type(if generic {
            "System.Func`1"
        } else {
            "System.Action"
        });
        no_state.generic_args = result_type.clone().into_iter().collect();
        let mut with_state = self.builtin_type(if generic {
            "System.Func`2"
        } else {
            "System.Action`1"
        });
        with_state.generic_args = (vec![TypeHandle::builtin(28)]).into();
        with_state.generic_args.extend(result_type);
        let has_state = callback_type == with_state;
        if !has_state && callback_type != no_state {
            return Err(unsupported(e));
        }
        let mut parameters = vec![callback_type.clone()];
        if has_state {
            parameters.push(TypeHandle::builtin(28));
        }
        let token_type = self.builtin_type("System.Threading.CancellationToken");
        let options_type = self.builtin_type("System.Threading.Tasks.TaskCreationOptions");
        let mut token_index = None;
        let mut options_index = None;
        for (index, signature) in e.signature.params.iter().enumerate().skip(parameters.len()) {
            let ty =
                self.resolve_sig(e.assembly, signature, &e.owner.generic_args, &e.method_args)?;
            if ty == token_type && token_index.is_none() && options_index.is_none() {
                token_index = Some(index + 1);
            } else if ty == options_type && options_index.is_none() {
                options_index = Some(index + 1);
            } else {
                return Err(unsupported(e));
            }
            parameters.push(ty);
        }
        if !self.async_signature_shape(e, args, true, 0, &parameters, &TypeHandle::builtin(1)) {
            return Err(unsupported(e));
        }
        if matches!(args[1], Value::Null) {
            // Task<T> also reports the base constructor's `action` name.
            return Err(self.completion_parameter_error("System.ArgumentNullException", "action"));
        }
        let options = options_index
            .map(|index| args[index].as_i32())
            .transpose()?
            .unwrap_or(0);
        if options & !0x5f != 0 {
            return Err(self.completion_parameter_error(
                "System.ArgumentOutOfRangeException",
                "creationOptions",
            ));
        }
        let task = args[0].as_object()?;
        if self.value_type(&args[0])? != e.owner {
            return Err(Error::Unsupported(
                "derived Task construction requires its complete lifecycle contract".into(),
            )
            .into());
        }
        let actual_callback = self.value_type(&args[1])?;
        if !self.type_assignable(&actual_callback, &callback_type)?
            || !matches!(
                self.heap.get(args[1].as_object()?)?,
                ObjectData::Delegate { .. }
            )
        {
            return Err(arg_error("Task action must be the declared delegate type").into());
        }
        let cancellation = self.async_token_value(
            token_index
                .map(|index| &args[index])
                .unwrap_or(&Value::Null),
        )?;
        let state = has_state.then(|| args[2].clone());
        self.lifecycle_initialize(task, args[1].clone(), state, cancellation, options, true)?;
        Ok(None)
    }

    pub(super) fn lifecycle_initialize(
        &mut self,
        task: ObjectRef,
        delegate: Value,
        state: Option<Value>,
        cancellation: Value,
        options: i32,
        register_cancellation: bool,
    ) -> VmResult<()> {
        let context = self.capture_execution_context()?;
        let has_state = state.is_some();
        self.lifecycle_set_many(
            task,
            vec![
                (CONSTRUCTED, Value::I32(1)),
                (DELEGATE, delegate),
                (CREATION_OPTIONS, Value::I32(options)),
                (STATUS, Value::I32(0)),
                (RESULT, Value::Null),
                (ERROR, Value::Null),
                (ID, Value::I32(0)),
                (OTHER, state.unwrap_or(Value::Null)),
                (HAS_STATE, Value::I32(i32::from(has_state))),
                (EXECUTION_CONTEXT, context),
                (CANCELLATION_TOKEN, cancellation.clone()),
                (
                    ASYNC_CONTINUATIONS,
                    Value::I32(i32::from(options & 64 != 0)),
                ),
                (POOL_DISPATCH, Value::I32(1)),
                (SOURCE, Value::Null),
                (CANCELLATION_WORK, Value::Null),
                (scheduler::TASK_SCHEDULER, Value::Null),
                (scheduler::CONTINUATION_ANTECEDENT, Value::Null),
                (scheduler::EXECUTION_WORK, Value::Null),
            ],
        )?;
        let initialized: VmResult<()> = (|| {
            attachment::attach_current(self, task, options)?;
            if self.async_token_cancelled(&cancellation)? {
                self.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
            } else if register_cancellation {
                let source = self.async_get(&cancellation, SOURCE)?;
                if !matches!(source, Value::Null) {
                    let work = self.async_work(
                        CANCEL_CREATED_TASK,
                        Value::Object(task),
                        Value::Null,
                        Value::Null,
                    )?;
                    let _root = self.heap.root(work)?;
                    self.async_set(&Value::Object(task), SOURCE, source.clone())?;
                    self.async_set(&Value::Object(task), CANCELLATION_WORK, Value::Object(work))?;
                    self.async_register_work(&cancellation, work)?;
                    self.semaphore_promote_cancellation(&source)?;
                }
            }
            Ok(())
        })();
        if initialized.is_err() {
            attachment::disregard_child(self, task)?;
            self.lifecycle_release_capture(task)?;
        }
        initialized
    }
    pub(super) fn lifecycle_execute(&mut self, task: ObjectRef) -> VmResult<()> {
        let receiver = Value::Object(task);
        if self.async_status(task)? >= SUCCEEDED {
            return Ok(());
        }
        let cancellation = self.async_get(&receiver, CANCELLATION_TOKEN)?;
        if self.async_token_cancelled(&cancellation)? {
            self.async_complete(task, CANCELLED, Value::Null, Value::Null)?;
            return Ok(());
        }
        let context = self.async_get(&receiver, EXECUTION_CONTEXT)?;
        self.lifecycle_with_current_task(task, false, |runtime| {
            runtime.async_set(&receiver, STATUS, Value::I32(3))?;
            let callback = runtime.async_get(&receiver, DELEGATE)?;
            let antecedent = runtime.async_get(&receiver, scheduler::CONTINUATION_ANTECEDENT)?;
            let _antecedent = if let Value::Object(object) = antecedent {
                let root = runtime.heap.root(object)?;
                runtime.async_set(&receiver, scheduler::CONTINUATION_ANTECEDENT, Value::Null)?;
                Some(root)
            } else {
                None
            };
            let mut arguments = if matches!(antecedent, Value::Null) {
                vec![]
            } else {
                vec![antecedent]
            };
            if runtime.async_i32(&receiver, HAS_STATE, 0)? != 0 {
                arguments.push(runtime.async_get(&receiver, OTHER)?);
            }
            let work = runtime.async_get(&receiver, scheduler::EXECUTION_WORK)?;
            // CurrentId is installed before context transition notifications.
            // Completion occurs after restoring the caller's context, while
            // CurrentId still denotes this task, as in ExecuteWithThreadLocal.
            let outcome = if matches!(context, Value::Null) {
                runtime.with_exception_boundary(|runtime| {
                    if let Value::Object(work) = work {
                        scheduler::execute_work_body(runtime, work)
                    } else {
                        runtime.async_invoke_delegate(callback, arguments)
                    }
                })
            } else {
                runtime.with_execution_context(context, |runtime| {
                    if let Value::Object(work) = work {
                        scheduler::execute_work_body(runtime, work)
                    } else {
                        runtime.async_invoke_delegate(callback, arguments)
                    }
                })
            };
            match outcome.map_err(|trap| runtime.normalize_trap(trap)) {
                Ok(value) => {
                    runtime.async_complete(
                        task,
                        SUCCEEDED,
                        value.unwrap_or(Value::Null),
                        Value::Null,
                    )?;
                }
                Err(Trap::Exception(error)) => {
                    let actual = runtime.value_type(&Value::Object(error))?;
                    let oce = runtime.builtin_type("System.OperationCanceledException");
                    let token = runtime.async_exception_token(error)?;
                    let canceled = runtime.type_assignable(&actual, &oce)?
                        && runtime.async_token_cancelled(&cancellation)?
                        && runtime.async_get(&token, SOURCE)?
                            == runtime.async_get(&cancellation, SOURCE)?
                        && runtime.async_token_cancelled(&token)?
                            == runtime.async_token_cancelled(&cancellation)?;
                    if canceled {
                        runtime.async_set(&receiver, CANCELLATION_TOKEN, token)?;
                    }
                    runtime.async_complete(
                        task,
                        if canceled { CANCELLED } else { FAULTED },
                        Value::Null,
                        Value::Object(error),
                    )?;
                }
                Err(error) => return Err(error),
            }
            Ok(())
        })
    }
    pub(super) fn lifecycle_set_run_options(
        &mut self,
        task: ObjectRef,
        unwrap: bool,
    ) -> Result<()> {
        // The returned unwrap promise has no creation options; Task.Run(Action)
        // and Task.Run(Func<T>) carry DenyChildAttach.
        self.async_set(
            &Value::Object(task),
            CREATION_OPTIONS,
            Value::I32(if unwrap { 0 } else { 8 }),
        )
    }
}

#[cfg(test)]
mod tests;
