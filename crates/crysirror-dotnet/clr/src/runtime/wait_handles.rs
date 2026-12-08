//! Unnamed, process-local wait objects for the owned-domain thread profile.
//!
//! An operation registers the exact handles it is waiting on before releasing
//! the domain. Signals reserve completed waits while holding that domain, so a
//! later Reset cannot retract a wake-up. WaitAll checks every handle before
//! consuming any resource. OS threads park through the shared-domain gate.
use super::*;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const ABANDONED_INDEX: u32 = 0xf940_0001;
const ABANDONED_MUTEX: u32 = 0xf940_0002;
const WAIT_TIMEOUT: i32 = 258;
const MAX_HANDLES: usize = 64;

#[derive(Default)]
pub(super) struct WaitHandleState {
    records: HashMap<ObjectRef, HandleRecord>,
    waits: BTreeMap<u64, PendingWait>,
    next_wait: u64,
}

struct HandleRecord {
    kind: HandleKind,
    disposed: bool,
}

enum HandleKind {
    Event {
        manual: bool,
        signaled: bool,
    },
    Semaphore {
        count: i32,
        maximum: i32,
    },
    Mutex {
        owner: Option<u64>,
        recursion: u64,
        abandoned: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitKind {
    One,
    Any,
    All,
}

struct PendingWait {
    thread: u64,
    kind: WaitKind,
    handles: Vec<ObjectRef>,
    deadline: Option<Instant>,
    outcome: Option<WaitOutcome>,
}

#[derive(Clone)]
enum WaitOutcome {
    TimedOut,
    Acquired { index: usize, abandoned: bool },
    Failed(Error),
}

impl HandleRecord {
    fn available(&self, thread: u64) -> bool {
        match &self.kind {
            HandleKind::Event { signaled, .. } => *signaled,
            HandleKind::Semaphore { count, .. } => *count > 0,
            HandleKind::Mutex { owner, .. } => owner.is_none() || *owner == Some(thread),
        }
    }
}

impl WaitHandleState {
    /// Active operations retain their original handles even if the caller
    /// subsequently changes the managed WaitHandle[] array or closes a wrapper.
    pub(super) fn roots(&self, values: &mut Vec<Value>) {
        for wait in self.waits.values() {
            values.extend(wait.handles.iter().copied().map(Value::Object));
        }
    }

    /// The resource table does not keep otherwise unreachable wrappers alive.
    pub(super) fn release_unreachable(&mut self, heap: &Heap) {
        self.records.retain(|object, _| heap.is_live(*object));
    }

    pub(super) fn thread_exited(&mut self, thread: u64) {
        self.waits.retain(|_, wait| wait.thread != thread);
        for record in self.records.values_mut() {
            if let HandleKind::Mutex {
                owner,
                recursion,
                abandoned,
            } = &mut record.kind
            {
                if *owner == Some(thread) {
                    *owner = None;
                    *recursion = 0;
                    *abandoned = true;
                }
            }
        }
        self.dispatch();
    }

    fn record(&self, object: ObjectRef) -> Result<&HandleRecord> {
        let record = self
            .records
            .get(&object)
            .ok_or_else(|| disposed("wait handle has not been initialized"))?;
        if record.disposed {
            return Err(disposed("wait handle is closed"));
        }
        Ok(record)
    }

    fn record_mut(&mut self, object: ObjectRef) -> Result<&mut HandleRecord> {
        let record = self
            .records
            .get_mut(&object)
            .ok_or_else(|| disposed("wait handle has not been initialized"))?;
        if record.disposed {
            return Err(disposed("wait handle is closed"));
        }
        Ok(record)
    }

    fn complete(
        records: &mut HashMap<ObjectRef, HandleRecord>,
        wait: &PendingWait,
    ) -> Option<WaitOutcome> {
        let available = |object: &ObjectRef| {
            records
                .get(object)
                .is_some_and(|record| record.available(wait.thread))
        };
        let selected = if wait.kind == WaitKind::All {
            if !wait.handles.iter().all(available) {
                return None;
            }
            None
        } else {
            Some(wait.handles.iter().position(available)?)
        };
        // Preflight recursion before mutating even one member of a WaitAll.
        for (index, object) in wait.handles.iter().enumerate() {
            if selected.is_some_and(|selected| selected != index) {
                continue;
            }
            if let HandleKind::Mutex { recursion, .. } = &records.get(object)?.kind {
                if *recursion == u64::MAX {
                    return Some(WaitOutcome::Failed(Error::ResourceLimit(
                        "mutex recursion counter exhausted".into(),
                    )));
                }
            }
        }
        let mut was_abandoned = false;
        for (index, object) in wait.handles.iter().enumerate() {
            if selected.is_some_and(|selected| selected != index) {
                continue;
            }
            match &mut records.get_mut(object)?.kind {
                HandleKind::Event { manual, signaled } => {
                    if !*manual {
                        *signaled = false;
                    }
                }
                HandleKind::Semaphore { count, .. } => *count -= 1,
                HandleKind::Mutex {
                    owner,
                    recursion,
                    abandoned,
                } => {
                    *owner = Some(wait.thread);
                    *recursion += 1;
                    was_abandoned |= *abandoned;
                    *abandoned = false;
                }
            }
        }
        Some(WaitOutcome::Acquired {
            index: selected.unwrap_or(0),
            abandoned: was_abandoned,
        })
    }

    fn dispatch(&mut self) {
        let now = self
            .waits
            .values()
            .any(|wait| wait.outcome.is_none() && wait.deadline.is_some())
            .then(crate::platform::instant_now);
        for wait in self.waits.values_mut() {
            if wait.outcome.is_some() {
                continue;
            }
            if let (Some(deadline), Some(clock)) = (wait.deadline, now.as_ref()) {
                match clock {
                    Ok(now) if *now >= deadline => {
                        wait.outcome = Some(WaitOutcome::TimedOut);
                        continue;
                    }
                    Err(error) => {
                        wait.outcome = Some(WaitOutcome::Failed(error.clone()));
                        continue;
                    }
                    _ => {}
                }
            }
            wait.outcome = Self::complete(&mut self.records, wait);
        }
    }

    fn add_wait(
        &mut self,
        thread: u64,
        kind: WaitKind,
        handles: Vec<ObjectRef>,
        deadline: Option<Instant>,
    ) -> Result<u64> {
        let token = self.next_wait.checked_add(1).ok_or_else(|| {
            Error::ResourceLimit("wait operation identity space exhausted".into())
        })?;
        self.waits.insert(
            token,
            PendingWait {
                thread,
                kind,
                handles,
                deadline,
                outcome: None,
            },
        );
        self.next_wait = token;
        Ok(token)
    }

    fn initial_attempt(&mut self, token: u64) {
        let wait = self.waits.get_mut(&token).expect("registered wait");
        // A zero timeout still attempts acquisition once. Later signals cannot
        // rescue an operation whose timeout has already elapsed.
        wait.outcome = Self::complete(&mut self.records, wait);
        if wait.outcome.is_none() {
            if let Some(deadline) = wait.deadline {
                match crate::platform::deadline_elapsed(deadline) {
                    Ok(true) => wait.outcome = Some(WaitOutcome::TimedOut),
                    Err(error) => wait.outcome = Some(WaitOutcome::Failed(error)),
                    Ok(false) => {}
                }
            }
        }
    }

    fn signal(&mut self, object: ObjectRef, thread: u64, signal_and_wait: bool) -> Result<()> {
        match &mut self.record_mut(object)?.kind {
            HandleKind::Event { signaled, .. } => *signaled = true,
            HandleKind::Semaphore { count, maximum } => {
                if count == maximum {
                    return Err(managed(
                        if signal_and_wait {
                            "System.InvalidOperationException"
                        } else {
                            "System.Threading.SemaphoreFullException"
                        },
                        "semaphore maximum count would be exceeded",
                    ));
                }
                *count += 1;
            }
            HandleKind::Mutex {
                owner, recursion, ..
            } => {
                if *owner != Some(thread) {
                    return Err(mutex_not_owned());
                }
                *recursion -= 1;
                if *recursion == 0 {
                    *owner = None;
                }
            }
        }
        Ok(())
    }
}

fn disposed(message: &str) -> Error {
    managed("System.ObjectDisposedException", message)
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn null_argument(message: &str) -> Error {
    managed("System.ArgumentNullException", message)
}
fn mutex_not_owned() -> Error {
    managed(
        "System.ApplicationException",
        "the current thread does not own this mutex",
    )
}
fn unsupported(method: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "wait-handle overload {} {:?}",
        method.name, method.signature
    ))
    .into()
}
fn handle_type(name: &str) -> bool {
    matches!(
        name,
        "System.Threading.WaitHandle"
            | "System.Threading.EventWaitHandle"
            | "System.Threading.ManualResetEvent"
            | "System.Threading.AutoResetEvent"
            | "System.Threading.Semaphore"
            | "System.Threading.Mutex"
    )
}

impl Runtime {
    pub(super) fn wait_handle_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !method.owner.is_builtin() {
            return None;
        }
        let name = match self.base_type_name(&method.owner) {
            Ok(name) => name,
            Err(error) => return Some(Err(error.into())),
        };
        if name == "System.Threading.AbandonedMutexException"
            && matches!(method.name.as_str(), "get_Mutex" | "get_MutexIndex")
        {
            return Some(self.abandoned_mutex_property(method, args));
        }
        if name == "System.IDisposable" && method.signature.has_this && method.name == "Dispose" {
            let object = match args.first().map(|value| self.deref(value)) {
                Some(Ok(Value::Object(object))) => object,
                _ => return None,
            };
            if !self.wait_handles.records.contains_key(&object) {
                return None;
            }
        } else if !handle_type(&name) {
            return None;
        }
        // MemberRef is allowed to name a derived type for an inherited Object
        // method. These methods also remain valid after closing the wrapper;
        // resolving them must not require a live synchronization record.
        if handle_type(&name)
            && method.signature.has_this
            && !method.signature.explicit_this
            && method.signature.generic_arity == 0
            && method.method_args.is_empty()
            && method.owner.generic_args.is_empty()
            && method.signature.calling_convention == 0
            && method.signature.sentinel.is_none()
            && args.len() == method.signature.params.len() + 1
        {
            let inherited = match method.name.as_str() {
                "GetType"
                    if method.signature.params.is_empty()
                        && matches!(method.signature.return_type, TypeSig::Class(_)) =>
                {
                    let result = self.resolve_sig(
                        method.assembly,
                        &method.signature.return_type,
                        &method.owner.generic_args,
                        &method.method_args,
                    );
                    match result {
                        Ok(ty) if ty.is_builtin() => match self.base_type_name(&ty) {
                            Ok(name) => name == "System.Type",
                            Err(error) => return Some(Err(error.into())),
                        },
                        Ok(_) => false,
                        Err(error) => return Some(Err(error.into())),
                    }
                }
                "ToString" => {
                    method.signature.params.is_empty()
                        && method.signature.return_type == TypeSig::String
                }
                "GetHashCode" => {
                    method.signature.params.is_empty()
                        && method.signature.return_type == TypeSig::I4
                }
                "Equals" => {
                    method.signature.params == [TypeSig::Object]
                        && method.signature.return_type == TypeSig::Bool
                }
                _ => false,
            };
            if inherited {
                return Some(self.object_call(method, args));
            }
        }
        Some(self.wait_handle_method(method, args, &name))
    }

    fn wait_timeout(&self, value: &Value, time_span: bool) -> Result<Option<Duration>> {
        let millis = if time_span {
            // WaitHandle follows TimeSpan.TotalMilliseconds, then truncates the
            // double to a whole count before validating the Int32 range.
            (self.timespan_ticks(value)? as f64 / 10_000.0) as i64
        } else {
            i64::from(value.as_i32()?)
        };
        if !(-1..=i64::from(i32::MAX)).contains(&millis) {
            return Err(range(
                "timeout must be -1 or a nonnegative Int32 millisecond count",
            ));
        }
        Ok((millis >= 0).then(|| Duration::from_millis(millis as u64)))
    }

    fn wait_object(&self, value: &Value) -> Result<ObjectRef> {
        if matches!(value, Value::Null) {
            return Err(null_argument("wait handle"));
        }
        let object = value.as_object()?;
        self.heap.get(object)?;
        self.wait_handles.record(object)?;
        Ok(object)
    }

    fn wait_array(&self, value: &Value) -> Result<Vec<Value>> {
        if matches!(value, Value::Null) {
            return Err(null_argument("waitHandles"));
        }
        let ObjectData::Array { elements, .. } = self.heap.get(value.as_object()?)? else {
            return Err(invalid("waitHandles must be an array"));
        };
        if elements.is_empty() {
            return Err(argument("waitHandles must not be empty"));
        }
        if elements.len() > MAX_HANDLES {
            return Err(managed(
                "System.NotSupportedException",
                "at most 64 wait handles may participate in an operation",
            ));
        }
        Ok(elements.to_vec())
    }

    fn wait_many_objects(&self, values: &[Value], all: bool) -> Result<Vec<ObjectRef>> {
        let objects = values
            .iter()
            .map(|value| self.wait_object(value))
            .collect::<Result<Vec<_>>>()?;
        if all {
            let mut seen = HashSet::default();
            if objects.iter().any(|object| !seen.insert(*object)) {
                return Err(managed(
                    "System.DuplicateWaitObjectException",
                    "WaitAll cannot contain the same handle more than once",
                ));
            }
        }
        Ok(objects)
    }

    // FromAsync registers before publishing its worker. No signal is consumed
    // until commit, so queue/worker admission failure can remove this record
    // without changing an event or semaphore. A reserved thread identity is
    // used because registration is independent of the creating thread's life.
    pub(super) fn apm_wait_prepare(&mut self, handle: ObjectRef) -> Result<u64> {
        let record = self.wait_handles.record(handle)?;
        if matches!(record.kind, HandleKind::Mutex { .. }) {
            return Err(Error::Unsupported(
                "FromAsync pending Mutex waits require a registered-wait backend with separate mutex ownership".into(),
            ));
        }
        self.wait_handles
            .add_wait(0, WaitKind::One, vec![handle], None)
    }

    pub(super) fn apm_wait_commit(&mut self, registration: u64) {
        self.wait_handles.initial_attempt(registration);
        self.thread_notify();
    }

    pub(super) fn apm_wait_cancel(&mut self, registration: u64) {
        self.wait_handles.waits.remove(&registration);
    }

    pub(super) fn apm_wait_finish(&mut self, registration: u64) -> VmResult<()> {
        let result = (|| -> Result<()> {
            loop {
                let wait = self
                    .wait_handles
                    .waits
                    .get(&registration)
                    .ok_or_else(|| invalid("lost FromAsync wait registration"))?;
                match &wait.outcome {
                    Some(WaitOutcome::Acquired {
                        abandoned: false, ..
                    }) => return Ok(()),
                    Some(WaitOutcome::Failed(error)) => return Err(error.clone()),
                    Some(_) => return Err(invalid("invalid FromAsync wait outcome")),
                    None => {}
                }
                crate::platform::require_blocking_waits()?;
                self.thread_wait_park(None)?;
            }
        })();
        self.apm_wait_cancel(registration);
        result.map_err(Trap::from)
    }

    fn wait_operation(
        &mut self,
        handles: Vec<ObjectRef>,
        kind: WaitKind,
        timeout: Option<Duration>,
        signal: Option<ObjectRef>,
    ) -> VmResult<i32> {
        let thread = self.thread_id;
        // An immediate attempt (including a zero timeout) requires no clock.
        // Finite deadlines are installed only if this attempt needs to wait.
        let token = self.wait_handles.add_wait(thread, kind, handles, None)?;
        if let Err(error) = self.thread_check_interrupt() {
            self.wait_handles.waits.remove(&token);
            return Err(error.into());
        }
        if let Some(signal) = signal {
            if let Err(error) = self.wait_handles.signal(signal, thread, true) {
                self.wait_handles.waits.remove(&token);
                return Err(error.into());
            }
            // Previously registered operations get first consideration. Do not
            // expire this newly admitted zero-timeout operation before its one
            // acquisition attempt following the signal.
            let current = self
                .wait_handles
                .waits
                .remove(&token)
                .expect("registered wait");
            self.wait_handles.dispatch();
            self.wait_handles.waits.insert(token, current);
            self.thread_notify();
        }
        self.wait_handles.initial_attempt(token);
        let result = (|| -> Result<WaitOutcome> {
            loop {
                let wait = self
                    .wait_handles
                    .waits
                    .get(&token)
                    .ok_or_else(|| invalid("lost wait operation"))?;
                if let Some(outcome) = &wait.outcome {
                    return Ok(outcome.clone());
                }
                if timeout == Some(Duration::ZERO) {
                    return Ok(WaitOutcome::TimedOut);
                }
                crate::platform::require_blocking_waits()?;
                let deadline = match wait.deadline {
                    Some(deadline) => Some(deadline),
                    None => {
                        let deadline = timeout.map(crate::platform::deadline_after).transpose()?;
                        self.wait_handles
                            .waits
                            .get_mut(&token)
                            .expect("registered wait")
                            .deadline = deadline;
                        deadline
                    }
                };
                let remaining = deadline.map(crate::platform::remaining).transpose()?;
                if remaining == Some(Duration::ZERO) {
                    return Ok(WaitOutcome::TimedOut);
                }
                // This call publishes roots and returns with the domain held,
                // including on host cancellation or worker-failure paths.
                self.thread_wait_park(remaining)?;
            }
        })();
        let wait = self
            .wait_handles
            .waits
            .remove(&token)
            .ok_or_else(|| invalid("lost wait operation"))?;
        match result? {
            WaitOutcome::TimedOut => Ok(WAIT_TIMEOUT),
            WaitOutcome::Failed(error) => Err(error.into()),
            WaitOutcome::Acquired { index, abandoned } => {
                if abandoned {
                    let mutex = (kind == WaitKind::Any).then_some(wait.handles[index]);
                    return Err(self.abandoned_mutex_exception(
                        if mutex.is_some() { index as i32 } else { -1 },
                        mutex,
                    )?);
                }
                Ok(index as i32)
            }
        }
    }

    fn abandoned_mutex_exception(&mut self, index: i32, mutex: Option<ObjectRef>) -> Result<Trap> {
        let ty = self.builtin_type("System.Threading.AbandonedMutexException");
        let mut fields = HashMap::default();
        fields.insert(
            FieldHandle::new(usize::MAX, ABANDONED_INDEX, ty.clone()),
            Value::I32(index),
        );
        fields.insert(
            FieldHandle::new(usize::MAX, ABANDONED_MUTEX, ty.clone()),
            mutex.map(Value::Object).unwrap_or(Value::Null),
        );
        Ok(Trap::Exception(
            self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?,
        ))
    }

    fn abandoned_mutex_property(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if !method.signature.has_this || !method.signature.params.is_empty() || args.len() != 1 {
            return Err(unsupported(method));
        }
        let index = method.name == "get_MutexIndex";
        let return_type = self.resolve_sig(
            method.assembly,
            &method.signature.return_type,
            &method.owner.generic_args,
            &method.method_args,
        )?;
        if !return_type.is_builtin()
            || self.base_type_name(&return_type)?
                != if index {
                    "System.Int32"
                } else {
                    "System.Threading.Mutex"
                }
        {
            return Err(unsupported(method));
        }
        let object = args[0].as_object()?;
        let value = match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&FieldHandle::new(
                    usize::MAX,
                    if index {
                        ABANDONED_INDEX
                    } else {
                        ABANDONED_MUTEX
                    },
                    ty.clone(),
                ))
                .cloned(),
            ObjectData::Exception { .. } => None,
            _ => {
                return Err(invalid("abandoned mutex exception receiver is not an instance").into())
            }
        };
        Ok(Some(value.unwrap_or(if index {
            Value::I32(-1)
        } else {
            Value::Null
        })))
    }

    fn unnamed_wait_handle(&self, name: &Value, empty_allowed: bool) -> Result<()> {
        if matches!(name, Value::Null) || (empty_allowed && self.string_value(name)?.is_empty()) {
            return Ok(());
        }
        Err(Error::Unsupported(
            "named/cross-process wait handles are not implemented; use a null name (Mutex also accepts an empty name)".into(),
        ))
    }

    fn wait_handle_constructor(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        name: &str,
        params: &[String],
    ) -> VmResult<Option<Value>> {
        if !method.signature.has_this || method.signature.return_type != TypeSig::Void {
            return Err(unsupported(method));
        }
        let object = args[0].as_object()?;
        if self.wait_handles.records.contains_key(&object) {
            return Err(invalid("wait handle is already initialized").into());
        }
        let mut named_index = None;
        let mut created_index = None;
        let kind = match name {
            "System.Threading.ManualResetEvent" | "System.Threading.AutoResetEvent"
                if params == ["System.Boolean"] =>
            {
                HandleKind::Event {
                    manual: name == "System.Threading.ManualResetEvent",
                    signaled: args[1].as_i32()? != 0,
                }
            }
            "System.Threading.EventWaitHandle"
                if params == ["System.Boolean", "System.Threading.EventResetMode"]
                    || params
                        == [
                            "System.Boolean",
                            "System.Threading.EventResetMode",
                            "System.String",
                        ]
                    || params
                        == [
                            "System.Boolean",
                            "System.Threading.EventResetMode",
                            "System.String",
                            "System.Boolean&",
                        ] =>
            {
                let mode = args[2].as_i32()?;
                if !(0..=1).contains(&mode) {
                    return Err(argument("invalid EventResetMode").into());
                }
                if params.len() >= 3 {
                    named_index = Some(3);
                }
                if params.len() == 4 {
                    created_index = Some(4);
                }
                HandleKind::Event {
                    manual: mode == 1,
                    signaled: args[1].as_i32()? != 0,
                }
            }
            "System.Threading.Semaphore"
                if params == ["System.Int32", "System.Int32"]
                    || params == ["System.Int32", "System.Int32", "System.String"]
                    || params
                        == [
                            "System.Int32",
                            "System.Int32",
                            "System.String",
                            "System.Boolean&",
                        ] =>
            {
                let count = args[1].as_i32()?;
                let maximum = args[2].as_i32()?;
                if count < 0 || maximum < 1 {
                    return Err(range(
                        "initialCount must be nonnegative and maximumCount positive",
                    )
                    .into());
                }
                if count > maximum {
                    return Err(argument("initialCount exceeds maximumCount").into());
                }
                if params.len() >= 3 {
                    named_index = Some(3);
                }
                if params.len() == 4 {
                    created_index = Some(4);
                }
                HandleKind::Semaphore { count, maximum }
            }
            "System.Threading.Mutex"
                if params.is_empty()
                    || params == ["System.Boolean"]
                    || params == ["System.Boolean", "System.String"]
                    || params == ["System.Boolean", "System.String", "System.Boolean&"] =>
            {
                let owned = params.first().is_some() && args[1].as_i32()? != 0;
                if params.len() >= 2 {
                    named_index = Some(2);
                }
                if params.len() == 3 {
                    created_index = Some(3);
                }
                HandleKind::Mutex {
                    owner: owned.then_some(self.thread_id),
                    recursion: u64::from(owned),
                    abandoned: false,
                }
            }
            _ => return Err(unsupported(method)),
        };
        if let Some(index) = named_index {
            self.unnamed_wait_handle(&args[index], name == "System.Threading.Mutex")?;
        }
        if let Some(index) = created_index {
            let Value::ByRef(reference) = &args[index] else {
                return Err(invalid("createdNew requires a byref Boolean").into());
            };
            self.write_byref(reference, Value::I32(1))?;
        }
        self.wait_handles
            .records
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        self.wait_handles.records.insert(
            object,
            HandleRecord {
                kind,
                disposed: false,
            },
        );
        Ok(None)
    }

    fn wait_handle_method(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        name: &str,
    ) -> VmResult<Option<Value>> {
        if method.signature.generic_arity != 0 || !method.method_args.is_empty() {
            return Err(unsupported(method));
        }
        let params = self.external_key(method)?.parameter_types.clone();
        if method.name == ".ctor" {
            return self.wait_handle_constructor(method, args, name, &params);
        }
        if method.name == "WaitAny" || method.name == "WaitAll" {
            let all = method.name == "WaitAll";
            if method.signature.has_this
                || name != "System.Threading.WaitHandle"
                || method.signature.return_type != if all { TypeSig::Bool } else { TypeSig::I4 }
                || !(params == ["System.Threading.WaitHandle[]"]
                    || params == ["System.Threading.WaitHandle[]", "System.Int32"]
                    || params == ["System.Threading.WaitHandle[]", "System.TimeSpan"]
                    || params
                        == [
                            "System.Threading.WaitHandle[]",
                            "System.Int32",
                            "System.Boolean",
                        ]
                    || params
                        == [
                            "System.Threading.WaitHandle[]",
                            "System.TimeSpan",
                            "System.Boolean",
                        ])
            {
                return Err(unsupported(method));
            }
            let span = params.get(1).is_some_and(|name| name == "System.TimeSpan");
            let span_timeout = if span {
                Some(self.wait_timeout(&args[1], true)?)
            } else {
                None
            };
            let values = self.wait_array(&args[0])?;
            let timeout = if let Some(timeout) = span_timeout {
                timeout
            } else if params.len() > 1 {
                self.wait_timeout(&args[1], false)?
            } else {
                None
            };
            if params.len() == 3 {
                args[2].as_i32()?;
            }
            let handles = self.wait_many_objects(&values, all)?;
            let result = self.wait_operation(
                handles,
                if all { WaitKind::All } else { WaitKind::Any },
                timeout,
                None,
            )?;
            return Ok(Some(Value::I32(if all {
                i32::from(result != WAIT_TIMEOUT)
            } else {
                result
            })));
        }
        if method.name == "SignalAndWait" {
            if method.signature.has_this
                || name != "System.Threading.WaitHandle"
                || method.signature.return_type != TypeSig::Bool
                || !(params == ["System.Threading.WaitHandle", "System.Threading.WaitHandle"]
                    || params
                        == [
                            "System.Threading.WaitHandle",
                            "System.Threading.WaitHandle",
                            "System.Int32",
                            "System.Boolean",
                        ]
                    || params
                        == [
                            "System.Threading.WaitHandle",
                            "System.Threading.WaitHandle",
                            "System.TimeSpan",
                            "System.Boolean",
                        ])
            {
                return Err(unsupported(method));
            }
            let span = params.get(2).is_some_and(|name| name == "System.TimeSpan");
            let span_timeout = if span {
                Some(self.wait_timeout(&args[2], true)?)
            } else {
                None
            };
            // The integer overload validates both null references before its
            // timeout, then validates closed handles before any signal.
            if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
                return Err(null_argument("toSignal or toWaitOn").into());
            }
            let timeout = if let Some(timeout) = span_timeout {
                timeout
            } else if params.len() == 4 {
                self.wait_timeout(&args[2], false)?
            } else {
                None
            };
            if params.len() == 4 {
                args[3].as_i32()?;
            }
            let signal = self.wait_object(&args[0])?;
            let wait = self.wait_object(&args[1])?;
            let result = self.wait_operation(vec![wait], WaitKind::One, timeout, Some(signal))?;
            return Ok(Some(Value::I32(i32::from(result != WAIT_TIMEOUT))));
        }
        if !method.signature.has_this {
            return Err(unsupported(method));
        }
        let object = args[0].as_object()?;
        match method.name.as_str() {
            "WaitOne"
                if method.signature.return_type == TypeSig::Bool
                    && (params.is_empty()
                        || params == ["System.Int32"]
                        || params == ["System.TimeSpan"]
                        || params == ["System.Int32", "System.Boolean"]
                        || params == ["System.TimeSpan", "System.Boolean"]) =>
            {
                let timeout = if params.is_empty() {
                    None
                } else {
                    self.wait_timeout(&args[1], params[0] == "System.TimeSpan")?
                };
                if params.len() == 2 {
                    args[2].as_i32()?;
                }
                self.wait_handles.record(object)?;
                let result = self.wait_operation(vec![object], WaitKind::One, timeout, None)?;
                Ok(Some(Value::I32(i32::from(result != WAIT_TIMEOUT))))
            }
            "Close" | "Dispose"
                if params.is_empty() && method.signature.return_type == TypeSig::Void =>
            {
                if let Some(record) = self.wait_handles.records.get_mut(&object) {
                    record.disposed = true;
                }
                Ok(None)
            }
            "Set" | "Reset"
                if matches!(
                    name,
                    "System.Threading.EventWaitHandle"
                        | "System.Threading.ManualResetEvent"
                        | "System.Threading.AutoResetEvent"
                ) && params.is_empty()
                    && method.signature.return_type == TypeSig::Bool =>
            {
                let HandleKind::Event { signaled, .. } =
                    &mut self.wait_handles.record_mut(object)?.kind
                else {
                    return Err(unsupported(method));
                };
                *signaled = method.name == "Set";
                if *signaled {
                    self.wait_handles.dispatch();
                    self.thread_notify();
                }
                Ok(Some(Value::I32(1)))
            }
            "Release"
                if name == "System.Threading.Semaphore"
                    && method.signature.return_type == TypeSig::I4
                    && (params.is_empty() || params == ["System.Int32"]) =>
            {
                let amount = if params.is_empty() {
                    1
                } else {
                    args[1].as_i32()?
                };
                if amount < 1 {
                    return Err(range("releaseCount must be positive").into());
                }
                let HandleKind::Semaphore { count, maximum } =
                    &mut self.wait_handles.record_mut(object)?.kind
                else {
                    return Err(unsupported(method));
                };
                let previous = *count;
                if i64::from(*count) + i64::from(amount) > i64::from(*maximum) {
                    return Err(managed(
                        "System.Threading.SemaphoreFullException",
                        "semaphore maximum count would be exceeded",
                    )
                    .into());
                }
                *count += amount;
                self.wait_handles.dispatch();
                self.thread_notify();
                Ok(Some(Value::I32(previous)))
            }
            "ReleaseMutex"
                if name == "System.Threading.Mutex"
                    && params.is_empty()
                    && method.signature.return_type == TypeSig::Void =>
            {
                let thread = self.thread_id;
                if !matches!(
                    self.wait_handles.record(object)?.kind,
                    HandleKind::Mutex { .. }
                ) {
                    return Err(unsupported(method));
                }
                self.wait_handles.signal(object, thread, false)?;
                self.wait_handles.dispatch();
                self.thread_notify();
                Ok(None)
            }
            _ => Err(unsupported(method)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_wait_roots_survive_collection_but_resource_records_do_not_leak() {
        let mut runtime = Runtime::new();
        let ty = runtime.builtin_type("System.Threading.AutoResetEvent");
        let object = runtime
            .heap
            .allocate(ObjectData::Instance {
                ty,
                fields: crate::value::FieldMap::new(),
            })
            .unwrap();
        runtime.wait_handles.records.insert(
            object,
            HandleRecord {
                kind: HandleKind::Event {
                    manual: false,
                    signaled: false,
                },
                disposed: false,
            },
        );
        let token = runtime
            .wait_handles
            .add_wait(91, WaitKind::One, vec![object], None)
            .unwrap();
        runtime.wait_handles.record_mut(object).unwrap().disposed = true;
        runtime.collect_garbage().unwrap();
        assert!(runtime.heap.is_live(object));
        assert!(runtime.wait_handles.waits.contains_key(&token));
        runtime.wait_handles.thread_exited(91);
        runtime.collect_garbage().unwrap();
        assert!(!runtime.heap.is_live(object));
        assert!(runtime.wait_handles.records.is_empty());
        assert!(runtime.wait_handles.waits.is_empty());
    }
}
