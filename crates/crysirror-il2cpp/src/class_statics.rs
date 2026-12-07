// SPDX-License-Identifier: MPL-2.0
//! Per-domain storage for registered managed fields and runtime class initializers.
use crate::{UsageIdentity, class_layout::FieldLayout, clr, native_image::ImageRuntime};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering as MemoryOrder},
    },
};

#[derive(Default)]
pub(crate) struct Statics {
    loads: HashMap<u32, clr::MethodHandle>,
    fields: HashMap<(u32, u32), u32>,
    wide_fields: HashMap<(u32, u32), WideField>,
    initializers: HashMap<u32, Initializer>,
}

#[derive(Clone)]
pub(crate) struct WideField {
    pub read: [clr::MethodHandle; 2],
    pub write: clr::MethodHandle,
    value: Arc<AtomicU64>,
}

impl WideField {
    pub(crate) fn bits(&self) -> u64 {
        self.value.load(MemoryOrder::Relaxed)
    }
}

#[derive(Clone)]
pub(crate) struct Initializer {
    pub method: clr::MethodHandle,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
enum State {
    #[default]
    Unlinked,
    Linking,
    Ready(clr::MethodHandle),
    Running(u64),
    Complete,
    Failed(clr::Error),
}

impl Initializer {
    pub(crate) fn new(vm: &mut ImageRuntime) -> Result<Self> {
        let state = Arc::new(Mutex::new(State::Unlinked));
        let captured = state.clone();
        let method = vm
            .shared_runtime()
            .lock()?
            .define_scalar_runtime_action(move |vm| invoke_initializer(vm, &captured))
            .context("register class initialization action")?;
        Ok(Self { method, state })
    }

    pub(crate) fn begin_link(&self) -> Result<Option<Self>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("class init lock poisoned"))?;
        if matches!(*state, State::Unlinked) {
            *state = State::Linking;
            Ok(Some(self.clone()))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn finish_link(&self, target: Result<clr::MethodHandle>) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("class init lock poisoned"))?;
        match target {
            Ok(method) => *state = State::Ready(method),
            Err(error) => {
                *state = State::Unlinked;
                return Err(error);
            }
        }
        Ok(())
    }

    pub(crate) fn no_constructor(&self) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("class init lock poisoned"))?;
        ensure!(
            matches!(*state, State::Unlinked | State::Complete),
            "conflicting static constructor definition"
        );
        *state = State::Complete;
        Ok(())
    }
}

fn invoke_initializer(vm: &mut clr::Runtime, state: &Mutex<State>) -> clr::Result<()> {
    let lock = || {
        state
            .lock()
            .map_err(|_| clr::Error::Host("class init lock poisoned".into()))
    };
    let thread = vm.managed_thread_id();
    let method = loop {
        let mut state = lock()?;
        match &*state {
            State::Complete => return Ok(()),
            State::Running(owner) if *owner == thread => return Ok(()),
            State::Running(_) => {
                drop(state);
                vm.wait_for_scalar_action()?;
            }
            State::Failed(error) => return Err(error.clone()),
            State::Ready(method) => {
                let method = method.clone();
                *state = State::Running(thread);
                break method;
            }
            _ => {
                return Err(clr::Error::Host(
                    "unlinked IL2CPP static constructor".into(),
                ));
            }
        }
    };
    // Each domain executes under the CLR lock. Reentry from this constructor
    // observes Running without taking another CLR lock or calling it twice.
    let result = vm.invoke_preserving_exception(method, &[]).and_then(|v| {
        if v.is_none() {
            Ok(())
        } else {
            Err(clr::Error::Host("non-void static constructor".into()))
        }
    });
    *lock()? = match &result {
        Ok(()) => State::Complete,
        Err(e) => State::Failed(e.clone()),
    };
    vm.notify_scalar_waiters();
    result
}

impl Statics {
    pub(crate) fn load(
        &mut self,
        vm: &mut ImageRuntime,
        slot: u32,
        id: UsageIdentity,
    ) -> Result<clr::MethodHandle> {
        ensure!(
            matches!(
                id,
                UsageIdentity::Class { .. }
                    | UsageIdentity::VectorClass { .. }
                    | UsageIdentity::GenericClass { .. }
                    | UsageIdentity::Type { .. }
                    | UsageIdentity::Method { .. }
            ),
            "unsupported metadata handle load"
        );
        if let Some(m) = self.loads.get(&slot) {
            return Ok(m.clone());
        }
        let metadata = vm.metadata.clone();
        let method = vm.shared_runtime().lock()?.define_scalar_action(move || {
            let handle = metadata.resolved_slot(slot).ok_or_else(|| {
                clr::Error::Host(format!("uninitialized IL2CPP class slot {slot:#x}"))
            })?;
            let actual = metadata
                .lookup(handle)
                .map_err(|e| clr::Error::Host(e.to_string()))?;
            if actual.identity != id {
                return Err(clr::Error::Host("IL2CPP class identity mismatch".into()));
            }
            Ok(())
        })?;
        self.loads.insert(slot, method.clone());
        Ok(method)
    }

    pub(crate) fn field(
        &mut self,
        vm: &mut ImageRuntime,
        field: &FieldLayout<'_>,
        width: u8,
    ) -> Result<u32> {
        ensure!(
            field.width == Some(u32::from(width)) && field.type_modifiers == 0,
            "static field width/type mismatch"
        );
        ensure!(
            field.attributes & 0x100 == 0,
            "static field with RVA initializer requires data binding"
        );
        let key = (field.owner, field.token);
        if let Some(&token) = self.fields.get(&key) {
            return Ok(token);
        }
        let runtime = vm.shared_runtime();
        let mut clr = runtime.lock()?;
        let token = match (field.type_tag, width) {
            (2 | 4 | 5, 1) => clr.define_image_byte(0)?,
            (3 | 6 | 7, 2) | (8 | 9, 4) => clr.define_scalar_field()?,
            _ => bail!(
                "unsupported managed static field type {:#x} (width {width})",
                field.type_tag
            ),
        };
        self.fields.insert(key, token);
        Ok(token)
    }

    /// A field write commits both halves in one callback. The two reads run
    /// consecutively in the same locked CLR, without parking or invoking guest code.
    pub(crate) fn wide_field(
        &mut self,
        vm: &mut ImageRuntime,
        field: &FieldLayout<'_>,
    ) -> Result<WideField> {
        ensure!(
            field.attributes & 0x100 == 0,
            "wide field with RVA initializer requires data binding"
        );
        let key = (field.owner, field.token);
        if let Some(field) = self.wide_fields.get(&key) {
            return Ok(field.clone());
        }
        let value = Arc::new(AtomicU64::new(0));
        let runtime = vm.shared_runtime();
        let mut vm = runtime.lock()?;
        let mut reader = |shift: u32| {
            let value = value.clone();
            vm.define_scalar_factory(
                move |_| Ok((value.load(MemoryOrder::Relaxed) >> shift) as i32),
            )
        };
        let read = [reader(0)?, reader(32)?];
        let dest = value.clone();
        let write = vm.define_scalar_callback(
            2,
            false,
            Arc::new(move |_, args| {
                let [clr::Value::I32(lo), clr::Value::I32(hi)] = args else {
                    return Err(clr::Error::Host("invalid qword store arguments".into()));
                };
                dest.store(
                    u64::from(*lo as u32) | (u64::from(*hi as u32) << 32),
                    MemoryOrder::Relaxed,
                );
                Ok(None)
            }),
        )?;
        let field = WideField { read, write, value };
        self.wide_fields.insert(key, field.clone());
        Ok(field)
    }

    #[cfg(test)]
    pub(crate) fn scalar_value(
        &self,
        vm: &ImageRuntime,
        owner: u32,
        field: u32,
    ) -> Result<Option<i32>> {
        let Some(token) = self.fields.get(&(owner, field)) else {
            return Ok(None);
        };
        let mut code = vec![0x7e];
        code.extend(token.to_le_bytes());
        code.push(0x2a);
        let shared = vm.shared_runtime();
        let mut clr = shared.lock()?;
        let method = clr.define_scalar_il(0, true, 1, code)?;
        let value = clr
            .invoke(method, &[])?
            .context("static field read returned void")?
            .as_i32()?;
        Ok(Some(value))
    }

    #[cfg(test)]
    pub(crate) fn wide_value(&self, owner: u32, field: u32) -> Option<u64> {
        self.wide_fields
            .get(&(owner, field))
            .map(|f| f.value.load(MemoryOrder::Relaxed))
    }

    pub(crate) fn initializer(&mut self, vm: &mut ImageRuntime, owner: u32) -> Result<Initializer> {
        if let Some(entry) = self.initializers.get(&owner) {
            return Ok(entry.clone());
        }
        let entry = Initializer::new(vm)?;
        self.initializers.insert(owner, entry.clone());
        Ok(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn other_managed_thread_waits_for_constructor_publication() -> Result<()> {
        use std::sync::{atomic::AtomicBool, mpsc};
        let mut image = ImageRuntime::new(Default::default());
        let shared = image.shared_runtime();
        let entry = Statics::default().initializer(&mut image, 11)?;
        let (started, entered) = mpsc::channel();
        let release = Arc::new(AtomicBool::new(false));
        let complete = Arc::new(AtomicBool::new(false));
        let (gate, published) = (release.clone(), complete.clone());
        let ctor = shared.lock()?.define_scalar_runtime_action(move |vm| {
            started.send(()).unwrap();
            while !gate.load(Ordering::Acquire) {
                vm.wait_for_scalar_action()?;
            }
            published.store(true, Ordering::Release);
            Ok(())
        })?;
        entry.begin_link()?.unwrap().finish_link(Ok(ctor))?;
        std::thread::scope(|scope| -> Result<()> {
            let method = entry.method.clone();
            let domain = shared.clone();
            let first = scope.spawn(move || domain.lock()?.invoke(method, &[]).map(|_| ()));
            entered.recv()?;
            let (attempt, waiting) = mpsc::channel();
            let domain = shared.clone();
            let second = scope.spawn(move || -> clr::Result<bool> {
                let mut vm = domain.lock()?;
                attempt.send(()).unwrap();
                vm.invoke(entry.method, &[])?;
                Ok(complete.load(Ordering::Acquire))
            });
            waiting.recv()?;
            let vm = shared.lock()?;
            release.store(true, Ordering::Release);
            vm.notify_scalar_waiters();
            drop(vm);
            first.join().unwrap()?;
            assert!(second.join().unwrap()?);
            Ok(())
        })
    }

    #[test]
    fn reentrant_constructor_runs_once_and_failure_is_sticky() -> Result<()> {
        for fails in [false, true] {
            let mut runtime = ImageRuntime::new(Default::default());
            let entry = Statics::default().initializer(&mut runtime, 37)?;
            let recurse = entry.method.clone();
            let calls = Arc::new(AtomicUsize::new(0));
            let count = calls.clone();
            let ctor = runtime
                .shared_runtime()
                .lock()?
                .define_scalar_runtime_action(move |vm| {
                    count.fetch_add(1, Ordering::SeqCst);
                    vm.invoke(recurse.clone(), &[])?;
                    if fails {
                        return Err(clr::Error::Host("test static constructor failure".into()));
                    }
                    Ok(())
                })?;
            entry.begin_link()?.unwrap().finish_link(Ok(ctor))?;
            for _ in 0..2 {
                let r = runtime.invoke(entry.method.clone(), &[]);
                if fails {
                    assert!(
                        r.unwrap_err()
                            .to_string()
                            .contains("test static constructor failure")
                    );
                } else {
                    assert_eq!(r?, None);
                }
            }
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
        Ok(())
    }
}
