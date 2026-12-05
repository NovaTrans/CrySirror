//! Host-side integration mechanisms for managed game code.
//!
//! This module supplies object identities, rooted callbacks, and host-driven
//! frame scheduling. It is **not** an implementation of UnityEngine or a binary
//! replacement for Unity's Mono embedding ABI. [`TestHost`] deliberately binds
//! only the original `UnityEngine.TestShim` fixture shipped in this repository.

use std::collections::BTreeMap;
use crate::fast_hash::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use crate::heap::RootedObject;
use crate::metadata::FieldDef;
use crate::runtime::MethodKey;
use crate::value::ManagedByRef;
use crate::{Assembly, Error, MethodHandle, ObjectRef, Result, Runtime, Value};

mod serialization;
pub use serialization::{
    capture_graph, capture_state, migrate_graph, restore_graph, restore_state,
    serialized_field_handles, GraphField, GraphFieldMigration, GraphMigration, GraphNode,
    GraphTypeMigration, GraphValue, SerializationLimits, SerializedField, SerializedGraph,
    SerializedState, SerializedType, SerializedValue,
};

/// Selects fields using the core shape of Unity's managed-field serialization
/// policy. This is intentionally a *selection* helper, not a serializer: it
/// does not claim that every selected field type is serializable by Unity.
///
/// Fields are returned base-to-derived for base classes defined in the same
/// assembly. Static, readonly (`initonly`), literal/const, and
/// `[NonSerialized]` fields are excluded. Remaining public fields are selected,
/// as are non-public fields annotated with Unity's `SerializeField` or
/// `SerializeReference` attributes.
pub fn serialized_fields<'a>(assembly: &'a Assembly, type_token: u32) -> Result<Vec<&'a FieldDef>> {
    const FIELD_ACCESS_MASK: u16 = 0x0007;
    const FIELD_PUBLIC: u16 = 0x0006;
    const FIELD_STATIC: u16 = 0x0010;
    const FIELD_INIT_ONLY: u16 = 0x0020;
    const FIELD_LITERAL: u16 = 0x0040;
    const FIELD_NOT_SERIALIZED: u16 = 0x0080;

    // Validate the requested token before building the inheritance chain.
    assembly.type_def(type_token)?;

    let mut chain = Vec::new();
    let mut current = Some(type_token);
    let mut visited = HashSet::default();
    while let Some(token) = current {
        if !visited.insert(token) {
            return Err(Error::BadImage(
                "cyclic TypeDef inheritance while selecting Unity fields".into(),
            ));
        }
        let ty = assembly.type_def(token)?;
        chain.push(token);
        current = ty.extends.filter(|base| base >> 24 == 2);
    }
    chain.reverse();

    let mut selected = Vec::new();
    for token in chain {
        let ty = assembly.type_def(token)?;
        for field_token in &ty.fields {
            let field = assembly.field(*field_token)?;
            let flags = field.flags;
            if flags & (FIELD_STATIC | FIELD_INIT_ONLY | FIELD_LITERAL | FIELD_NOT_SERIALIZED) != 0
            {
                continue;
            }

            let is_public = flags & FIELD_ACCESS_MASK == FIELD_PUBLIC;
            let is_explicitly_serialized = assembly
                .has_custom_attribute(field.token, "UnityEngine.SerializeField")?
                || assembly.has_custom_attribute(field.token, "UnityEngine.SerializeReference")?;
            if is_public || is_explicitly_serialized {
                selected.push(field);
            }
        }
    }
    Ok(selected)
}

/// Native identity plus an incarnation. Reusing a native id never revives an old
/// identity token. This is independent of managed heap slot generations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NativeIdentity {
    pub id: u64,
    pub generation: u64,
}

struct ObjectEntry {
    identity: NativeIdentity,
    wrapper: RootedObject,
}

/// A host-owned association between live native objects and managed wrappers.
/// Entries hold strong roots until destroyed or cleared. A host that wants weak
/// wrappers can use `Heap::downgrade` separately and recreate wrappers itself.
#[derive(Default)]
pub struct ObjectIdentityTable {
    next_generation: u64,
    entries: HashMap<u64, ObjectEntry>,
    reverse: HashMap<ObjectRef, NativeIdentity>,
}

impl ObjectIdentityTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        runtime: &Runtime,
        id: u64,
        wrapper: ObjectRef,
    ) -> Result<NativeIdentity> {
        if self.entries.contains_key(&id) {
            return Err(Error::Host(format!(
                "native object id {id} is already registered"
            )));
        }
        if self.reverse.contains_key(&wrapper) {
            return Err(Error::Host(
                "managed wrapper already has a native identity".into(),
            ));
        }
        let root = runtime.root(wrapper)?;
        let generation = self
            .next_generation
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("native identity generation exhausted".into()))?;
        let identity = NativeIdentity { id, generation };
        self.next_generation = generation;
        self.reverse.insert(wrapper, identity);
        self.entries.insert(
            id,
            ObjectEntry {
                identity,
                wrapper: root,
            },
        );
        Ok(identity)
    }

    pub fn is_alive(&self, identity: NativeIdentity) -> bool {
        self.entries
            .get(&identity.id)
            .is_some_and(|entry| entry.identity == identity)
    }

    pub fn wrapper(&self, identity: NativeIdentity) -> Option<ObjectRef> {
        self.entries
            .get(&identity.id)
            .filter(|entry| entry.identity == identity)
            .map(|entry| entry.wrapper.object())
    }

    pub fn identity(&self, wrapper: ObjectRef) -> Option<NativeIdentity> {
        self.reverse.get(&wrapper).copied()
    }

    pub fn destroy(&mut self, identity: NativeIdentity) -> bool {
        if !self.is_alive(identity) {
            return false;
        }
        if let Some(entry) = self.entries.remove(&identity.id) {
            self.reverse.remove(&entry.wrapper.object());
        }
        true
    }

    pub fn clear(&mut self) {
        self.reverse.clear();
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// A managed invocation whose receiver and object-valued arguments remain rooted
/// while the host retains it. Deferred byref arguments are rejected because a
/// stack frame or field owner could otherwise expire before invocation.
pub struct ManagedCallback {
    heap_id: u64,
    method: MethodHandle,
    arguments: Vec<Value>,
    returns_bool: bool,
    _roots: Vec<RootedObject>,
}

impl ManagedCallback {
    pub fn new(
        runtime: &Runtime,
        method: MethodHandle,
        receiver: Option<ObjectRef>,
        arguments: Vec<Value>,
    ) -> Result<Self> {
        let definition = runtime.assembly(method.assembly)?.method(method.token)?;
        if definition.signature.has_this != receiver.is_some() {
            return Err(Error::Host(
                "callback receiver does not match static/instance method".into(),
            ));
        }
        if definition.signature.params.len() != arguments.len() {
            return Err(Error::Host(
                "callback argument count does not match method".into(),
            ));
        }
        let returns_bool = definition.signature.return_type == crate::metadata::TypeSig::Bool;
        let mut values = Vec::with_capacity(arguments.len() + usize::from(receiver.is_some()));
        if let Some(object) = receiver {
            values.push(Value::Object(object));
        }
        values.extend(arguments);
        let mut pending: Vec<&Value> = values.iter().collect();
        let mut roots = Vec::new();
        while let Some(value) = pending.pop() {
            match value {
                Value::Object(object) => roots.push(runtime.root(*object)?),
                Value::Struct(value) => pending.extend(value.fields.values()),
                Value::ByRef(_) => {
                    return Err(Error::Host(
                        "deferred callbacks cannot retain managed byrefs".into(),
                    ))
                }
                _ => {}
            }
        }
        Ok(Self {
            heap_id: runtime.heap.id(),
            method,
            arguments: values,
            returns_bool,
            _roots: roots,
        })
    }

    pub fn invoke(&self, runtime: &mut Runtime) -> Result<Option<Value>> {
        if runtime.heap.id() != self.heap_id {
            return Err(Error::InvalidHandle(
                "callback belongs to another runtime".into(),
            ));
        }
        runtime.invoke(self.method.clone(), &self.arguments)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallbackId(u64);

#[derive(Clone, Copy)]
enum Schedule {
    Once,
    Repeat(u64),
    Coroutine,
}

struct Scheduled {
    callback: ManagedCallback,
    schedule: Schedule,
}

#[derive(Debug)]
pub struct CallbackFailure {
    pub id: CallbackId,
    pub error: Error,
}

#[derive(Debug, Default)]
pub struct FrameReport {
    pub frame: u64,
    pub invoked: usize,
    pub completed: usize,
    pub failures: Vec<CallbackFailure>,
}

/// Deterministic, explicitly host-driven frame scheduling.
///
/// `tick` advances a frame and executes due callbacks in registration order.
/// Coroutines here mean "call a bool-returning MoveNext once per tick". Unity's
/// yield instructions, time scale, player-loop phases and nested enumerators
/// require an engine adapter; this generic scheduler does not invent those rules.
#[derive(Default)]
pub struct FrameScheduler {
    frame: u64,
    next_id: u64,
    queue: BTreeMap<(u64, CallbackId), Scheduled>,
    deadlines: HashMap<CallbackId, u64>,
}

impl FrameScheduler {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn current_frame(&self) -> u64 {
        self.frame
    }
    pub fn len(&self) -> usize {
        self.queue.len()
    }
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    fn schedule(
        &mut self,
        delay: u64,
        callback: ManagedCallback,
        schedule: Schedule,
    ) -> Result<CallbackId> {
        let due = self
            .frame
            .checked_add(delay.max(1))
            .ok_or_else(|| Error::ResourceLimit("frame deadline exhausted".into()))?;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("callback ids exhausted".into()))?;
        let id = CallbackId(self.next_id);
        self.queue
            .insert((due, id), Scheduled { callback, schedule });
        self.deadlines.insert(id, due);
        Ok(id)
    }

    pub fn after(&mut self, frames: u64, callback: ManagedCallback) -> Result<CallbackId> {
        self.schedule(frames, callback, Schedule::Once)
    }

    pub fn every(&mut self, frames: u64, callback: ManagedCallback) -> Result<CallbackId> {
        if frames == 0 {
            return Err(Error::Host("repeat interval must be positive".into()));
        }
        self.schedule(frames, callback, Schedule::Repeat(frames))
    }

    pub fn coroutine(&mut self, move_next: ManagedCallback) -> Result<CallbackId> {
        if !move_next.returns_bool {
            return Err(Error::Host(
                "coroutine callback must declare a Boolean return type".into(),
            ));
        }
        self.schedule(1, move_next, Schedule::Coroutine)
    }

    pub fn cancel(&mut self, id: CallbackId) -> bool {
        if let Some(frame) = self.deadlines.remove(&id) {
            self.queue.remove(&(frame, id));
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        self.deadlines.clear();
        self.queue.clear();
    }

    pub fn tick(&mut self, runtime: &mut Runtime) -> Result<FrameReport> {
        self.frame = self
            .frame
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("frame counter exhausted".into()))?;
        let due: Vec<_> = self
            .queue
            .keys()
            .take_while(|(frame, _)| *frame <= self.frame)
            .copied()
            .collect();
        let mut report = FrameReport {
            frame: self.frame,
            ..FrameReport::default()
        };
        for key @ (_, id) in due {
            let Some(scheduled) = self.queue.remove(&key) else {
                continue;
            };
            self.deadlines.remove(&id);
            report.invoked += 1;
            let next = match scheduled.callback.invoke(runtime) {
                Err(error) => {
                    report.failures.push(CallbackFailure { id, error });
                    None
                }
                Ok(result) => match scheduled.schedule {
                    Schedule::Once => {
                        report.completed += 1;
                        None
                    }
                    Schedule::Repeat(interval) => Some(interval),
                    Schedule::Coroutine => match result {
                        Some(Value::I32(0)) => {
                            report.completed += 1;
                            None
                        }
                        Some(Value::I32(_)) => Some(1),
                        _ => {
                            report.failures.push(CallbackFailure {
                                id,
                                error: Error::Host("coroutine MoveNext must return bool".into()),
                            });
                            None
                        }
                    },
                },
            };
            if let Some(interval) = next {
                if let Some(deadline) = self.frame.checked_add(interval) {
                    self.queue.insert((deadline, id), scheduled);
                    self.deadlines.insert(id, deadline);
                } else {
                    report.failures.push(CallbackFailure {
                        id,
                        error: Error::ResourceLimit("frame deadline exhausted".into()),
                    });
                }
            }
        }
        Ok(report)
    }
}

/// Snapshot of the **test fixture host**, not an emulated Unity scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TestHostSnapshot {
    pub positions: HashMap<i32, [f32; 3]>,
    pub events: Vec<i32>,
}

/// Original test-only bindings matching `tests/fixtures/UnityEngine.TestShim.cs`.
/// No binding is installed automatically. Real engine adapters must provide their
/// own API bindings, native object lifetimes, serialization and player loop.
#[derive(Clone)]
pub struct TestHost {
    state: Arc<Mutex<TestHostSnapshot>>,
}

impl TestHost {
    pub fn install(runtime: &mut Runtime) -> Self {
        Self::install_with_gc(runtime, false)
    }

    pub fn install_with_gc(runtime: &mut Runtime, collect_on_callbacks: bool) -> Self {
        let host = Self {
            state: Arc::new(Mutex::new(TestHostSnapshot::default())),
        };
        let state = host.state.clone();
        runtime.bind(
            MethodKey::new("UnityEngine.Bridge", "Reset", &[], true),
            move |runtime, _| {
                if collect_on_callbacks {
                    runtime.collect_garbage()?;
                }
                *state
                    .lock()
                    .map_err(|_| Error::Host("test host lock poisoned".into()))? =
                    TestHostSnapshot::default();
                Ok(None)
            },
        );
        let state = host.state.clone();
        runtime.bind(
            MethodKey::new("UnityEngine.Bridge", "Record", &["System.Int32"], true),
            move |runtime, values| {
                if collect_on_callbacks {
                    runtime.collect_garbage()?;
                }
                state
                    .lock()
                    .map_err(|_| Error::Host("test host lock poisoned".into()))?
                    .events
                    .push(argument(values, 0)?.as_i32()?);
                Ok(None)
            },
        );
        let state = host.state.clone();
        runtime.bind(
            MethodKey::new("UnityEngine.Bridge", "Sum", &[], true),
            move |runtime, _| {
                if collect_on_callbacks {
                    runtime.collect_garbage()?;
                }
                let sum = state
                    .lock()
                    .map_err(|_| Error::Host("test host lock poisoned".into()))?
                    .events
                    .iter()
                    .fold(0i32, |a, b| a.wrapping_add(*b));
                Ok(Some(Value::I32(sum)))
            },
        );
        runtime.bind(
            MethodKey::new("UnityEngine.Bridge", "DeltaTime", &[], true),
            move |runtime, _| {
                if collect_on_callbacks {
                    runtime.collect_garbage()?;
                }
                Ok(Some(Value::F32(0.5)))
            },
        );
        let state = host.state.clone();
        runtime.bind(
            MethodKey::new(
                "UnityEngine.Bridge",
                "GetPosition",
                &["UnityEngine.Transform", "UnityEngine.Vector3&"],
                true,
            ),
            move |runtime, values| {
                if collect_on_callbacks {
                    runtime.collect_garbage()?;
                }
                let id = runtime
                    .get_field(argument(values, 0)?.as_object()?, "NativeId")?
                    .as_i32()?;
                let position = state
                    .lock()
                    .map_err(|_| Error::Host("test host lock poisoned".into()))?
                    .positions
                    .get(&id)
                    .copied()
                    .unwrap_or([0.0; 3]);
                let byref = managed_byref(argument(values, 1)?)?;
                let mut value = runtime.read_byref(byref)?;
                write_vector(runtime, &mut value, position)?;
                runtime.write_byref(byref, value)?;
                Ok(None)
            },
        );
        let state = host.state.clone();
        runtime.bind(
            MethodKey::new(
                "UnityEngine.Bridge",
                "SetPosition",
                &["UnityEngine.Transform", "UnityEngine.Vector3&"],
                true,
            ),
            move |runtime, values| {
                if collect_on_callbacks {
                    runtime.collect_garbage()?;
                }
                let id = runtime
                    .get_field(argument(values, 0)?.as_object()?, "NativeId")?
                    .as_i32()?;
                let value = runtime.read_byref(managed_byref(argument(values, 1)?)?)?;
                let position = read_vector(runtime, &value)?;
                state
                    .lock()
                    .map_err(|_| Error::Host("test host lock poisoned".into()))?
                    .positions
                    .insert(id, position);
                Ok(None)
            },
        );
        host
    }

    pub fn snapshot(&self) -> Result<TestHostSnapshot> {
        self.state
            .lock()
            .map(|state| state.clone())
            .map_err(|_| Error::Host("test host lock poisoned".into()))
    }
}

fn managed_byref(value: &Value) -> Result<&ManagedByRef> {
    if let Value::ByRef(reference) = value {
        Ok(reference)
    } else {
        Err(Error::Host("expected managed byref host argument".into()))
    }
}

fn argument(values: &[Value], index: usize) -> Result<&Value> {
    values
        .get(index)
        .ok_or_else(|| Error::Host(format!("missing host argument {index}")))
}

fn read_vector(runtime: &Runtime, value: &Value) -> Result<[f32; 3]> {
    let Value::Struct(value) = value else {
        return Err(Error::Host("expected fixture Vector3".into()));
    };
    if runtime.type_name(&value.ty)? != "UnityEngine.Vector3" {
        return Err(Error::Host("expected fixture Vector3 type".into()));
    }
    let mut result = [0.0; 3];
    let mut present = [false; 3];
    for (field, value) in &value.fields {
        let name = &runtime.assembly(field.assembly)?.field(field.token)?.name;
        if let Some(index) = ["x", "y", "z"].iter().position(|n| *n == name) {
            result[index] = match value {
                Value::F32(n) => *n,
                Value::F64(n) => *n as f32,
                _ => {
                    return Err(Error::Host(
                        "Vector3 component is not floating-point".into(),
                    ))
                }
            };
            present[index] = true;
        }
    }
    if present != [true; 3] {
        return Err(Error::Host("incomplete fixture Vector3 layout".into()));
    }
    Ok(result)
}

fn write_vector(runtime: &Runtime, value: &mut Value, position: [f32; 3]) -> Result<()> {
    let Value::Struct(value) = value else {
        return Err(Error::Host("expected fixture Vector3".into()));
    };
    if runtime.type_name(&value.ty)? != "UnityEngine.Vector3" {
        return Err(Error::Host("expected fixture Vector3 type".into()));
    }
    let mut present = [false; 3];
    for (field, value) in &mut value.fields {
        let name = &runtime.assembly(field.assembly)?.field(field.token)?.name;
        if let Some(index) = ["x", "y", "z"].iter().position(|n| *n == name) {
            *value = Value::F32(position[index]);
            present[index] = true;
        }
    }
    if present != [true; 3] {
        return Err(Error::Host("incomplete fixture Vector3 layout".into()));
    }
    Ok(())
}
