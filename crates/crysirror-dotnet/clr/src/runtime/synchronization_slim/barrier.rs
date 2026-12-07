use super::*;

const TOTAL: u32 = 0xf970_0030;
const PHASE: u32 = 0xf970_0031;
const COMPLETING: u32 = 0xf970_0032;
const ACTION_THREAD: u32 = 0xf970_0033;
const ACTION: u32 = 0xf970_0034;
const CONTEXT: u32 = 0xf970_0035;
const LAST_ERROR: u32 = 0xf970_0036;

impl Runtime {
    pub(super) fn barrier_check_callback(&self, object: ObjectRef) -> Result<()> {
        if self.sync_i64(object, ACTION_THREAD)? == self.thread_id as i64 {
            Err(state(
                "This operation cannot be called from the barrier post-phase action",
            ))
        } else {
            Ok(())
        }
    }
    pub(super) fn barrier_withdraw(&mut self, object: ObjectRef) -> Result<()> {
        let count = self.sync_i32(object, COUNT)?;
        if count < 1 {
            return Err(invalid("barrier participant withdrawal underflow"));
        }
        self.sync_set(object, COUNT, Value::I32(count - 1))
    }
    pub(super) fn barrier_exception(&mut self, inner: ObjectRef) -> Result<ObjectRef> {
        let _root = self.heap.root(inner)?;
        let ty = self.builtin_type("System.Threading.BarrierPostPhaseException");
        let message = self.string("The barrier post-phase action threw an exception.")?;
        let mut fields = HashMap::default();
        fields.insert(field(&ty, 0xff00_0021), Value::Object(message));
        fields.insert(field(&ty, 0xff00_0022), Value::Object(inner));
        self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })
    }
    fn barrier_complete(&mut self, object: ObjectRef) -> VmResult<Option<ObjectRef>> {
        self.sync_set(object, COMPLETING, Value::I32(1))?;
        self.sync_set(object, COUNT, Value::I32(0))?;
        let waiters = self.sync_waiters(object)?;
        // A suspended host participant can abort on an unrelated worker error
        // while the post-phase callback runs. Its cleanup unlinks the waiter,
        // so the native phase snapshot must own roots independently of the
        // queue and the participant's stack until completion is published.
        let _waiter_roots = waiters
            .iter()
            .map(|waiter| self.heap.root(*waiter))
            .collect::<Result<Vec<_>>>()?;
        for waiter in &waiters {
            self.sync_set(*waiter, STATUS, Value::I32(RESERVED))?;
        }
        let action = self.sync_get(object, ACTION)?;
        let result = if matches!(action, Value::Null) {
            Ok(None)
        } else {
            self.sync_set(object, ACTION_THREAD, Value::I64(self.thread_id as i64))?;
            let context = self.sync_get(object, CONTEXT)?;
            if matches!(context, Value::Null) {
                self.with_exception_boundary(|runtime| {
                    runtime.async_invoke_delegate(action, vec![Value::Object(object)])
                })
            } else {
                self.with_execution_context(context, |runtime| {
                    runtime.async_invoke_delegate(action, vec![Value::Object(object)])
                })
            }
        }
        .map_err(|error| self.normalize_trap(error));
        let (status, inner) = match &result {
            Ok(_) => (SUCCEEDED, Value::Null),
            Err(Trap::Exception(inner)) => (PHASE_FAILED, Value::Object(*inner)),
            Err(_) => (HOST_FAILED, Value::Null),
        };
        self.sync_set(object, LAST_ERROR, inner.clone())?;
        self.sync_set(object, ACTION_THREAD, Value::I64(0))?;
        let phase = self.sync_i64(object, PHASE)?;
        self.sync_set(object, PHASE, Value::I64(phase.wrapping_add(1)))?;
        self.sync_set(object, COMPLETING, Value::I32(0))?;
        for waiter in waiters {
            self.sync_finish_wait(waiter, status, inner.clone())?;
        }
        self.thread_notify();
        match result {
            Ok(_) => Ok(None),
            Err(Trap::Exception(inner)) => Ok(Some(inner)),
            Err(error) => Err(error),
        }
    }
    pub(super) fn sync_barrier_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        params: &[TypeHandle],
        object: ObjectRef,
    ) -> VmResult<Option<Value>> {
        match method.name.as_str() {
            ".ctor" => {
                let count = args[1].as_i32()?;
                if !(0..=32767).contains(&count) {
                    return Err(range("participantCount must be between zero and 32767").into());
                }
                self.sync_set(object, TOTAL, Value::I32(count))?;
                let action = args.get(2).cloned().unwrap_or(Value::Null);
                self.sync_set(object, ACTION, action.clone())?;
                if !matches!(action, Value::Null) {
                    let context = self.capture_execution_context()?;
                    self.sync_set(object, CONTEXT, context)?;
                }
                self.sync_set(object, DISPOSED, Value::I32(0))?;
                Ok(None)
            }
            "get_ParticipantCount" => Ok(Some(Value::I32(self.sync_i32(object, TOTAL)?))),
            "get_ParticipantsRemaining" => Ok(Some(Value::I32(
                self.sync_i32(object, TOTAL)? - self.sync_i32(object, COUNT)?,
            ))),
            "get_CurrentPhaseNumber" => Ok(Some(Value::I64(self.sync_i64(object, PHASE)?))),
            "AddParticipant" | "AddParticipants" => {
                self.sync_open(object)?;
                let amount = args.get(1).map(Value::as_i32).transpose()?.unwrap_or(1);
                if !(1..=32767).contains(&amount) {
                    return Err(range("participantCount must be between one and 32767").into());
                }
                self.barrier_check_callback(object)?;
                let total = self.sync_i32(object, TOTAL)?;
                if amount > 32767 - total {
                    return Err(if method.name == "AddParticipant" {
                        state("The barrier participant limit would be exceeded")
                    } else {
                        range("The barrier participant limit would be exceeded")
                    }
                    .into());
                }
                let completing = self.sync_i32(object, COMPLETING)? != 0;
                let phase = self
                    .sync_i64(object, PHASE)?
                    .wrapping_add(i64::from(completing));
                self.sync_set(object, TOTAL, Value::I32(total + amount))?;
                while self.sync_i32(object, COMPLETING)? != 0 {
                    self.thread_wait_park(None)?;
                }
                Ok(Some(Value::I64(phase)))
            }
            "RemoveParticipant" | "RemoveParticipants" => {
                self.sync_open(object)?;
                let amount = args.get(1).map(Value::as_i32).transpose()?.unwrap_or(1);
                if amount < 1 {
                    return Err(range("participantCount must be positive").into());
                }
                self.barrier_check_callback(object)?;
                let total = self.sync_i32(object, TOTAL)?;
                if amount > total {
                    return Err(range("participantCount exceeds the total count").into());
                }
                let next = total - amount;
                let arrived = self.sync_i32(object, COUNT)?;
                if next < arrived {
                    return Err(state("Participants already signaled cannot be removed").into());
                }
                self.sync_set(object, TOTAL, Value::I32(next))?;
                if next > 0 && arrived == next {
                    if let Some(inner) = self.barrier_complete(object)? {
                        return Err(Trap::Exception(self.barrier_exception(inner)?));
                    }
                }
                Ok(None)
            }
            "SignalAndWait" => {
                let wait = self.sync_wait_arguments(args, params, object, true)?;
                self.barrier_check_callback(object)?;
                let total = self.sync_i32(object, TOTAL)?;
                if total == 0 {
                    return Err(state("The barrier has no participants").into());
                }
                if self.sync_i32(object, COMPLETING)? != 0 {
                    return Err(state(
                        "More callers signaled than the registered participant count",
                    )
                    .into());
                }
                // Register before publishing the arrival. A failed allocation or
                // registration must not decrement an arrival that never existed.
                let waiter = self.sync_new_waiter(object, EVENT_WAIT, &wait.token)?;
                let _root = self.heap.root(waiter)?;
                self.sync_set(waiter, MODE, Value::I32(BARRIER_WAIT))?;
                let arrived = self.sync_i32(object, COUNT)? + 1;
                self.sync_set(object, COUNT, Value::I32(arrived))?;
                if arrived == total {
                    self.barrier_complete(object)?;
                }
                let result = self.sync_wait_for_result(waiter, wait.timeout, wait.token)?;
                Ok(wait.has_timeout.then_some(Value::I32(i32::from(result))))
            }
            "Dispose" => {
                if self.sync_i32(object, DISPOSED)? != 0 {
                    return Ok(None);
                }
                self.sync_no_pending(object, "Barrier.Dispose")?;
                if self.sync_i32(object, COMPLETING)? != 0 {
                    return Err(Error::Unsupported(
                        "Barrier.Dispose while a post-phase action is running".into(),
                    )
                    .into());
                }
                self.sync_set(object, DISPOSED, Value::I32(1))?;
                Ok(None)
            }
            _ => Err(unsupported(method)),
        }
    }
}
