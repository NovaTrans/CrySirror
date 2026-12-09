//! Managed finalization shared by managed execution contexts.
//! The collector retains both pending targets and their reachable object graph.
//! Hosts choose explicit pumping or a dedicated native background thread.
use super::*;
use std::collections::VecDeque;
mod background;
use background::BackgroundFinalizer;
pub(super) use background::FinalizerSignal;
#[cfg(test)]
mod completion_tests;

/// Selects how unreachable managed objects' finalizers are executed.
///
/// This embedding policy does not change the collection algorithm or the C ABI.
/// Configure it before starting managed execution. A background worker still
/// requires the domain's exclusive permit, released by `SharedRuntime` guards
/// and by managed parking/safepoints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FinalizerMode {
    /// The host or `GC.WaitForPendingFinalizers` executes the pending queue.
    #[default]
    HostPump,
    /// One dedicated native thread executes finalizers between domain handoffs.
    Background,
}

#[derive(Clone)]
enum FinalizerTarget {
    Managed(MethodHandle),
    Intrinsic(TypeHandle),
    LoadContextRelease,
}

#[derive(Clone)]
pub(crate) struct Finalizer {
    target: FinalizerTarget,
    critical: bool,
}

struct Registration {
    method: Finalizer,
    count: usize,
}

#[derive(Default)]
pub(super) struct FinalizationState {
    registered: HashMap<ObjectRef, Registration>,
    suppressed: HashSet<ObjectRef>,
    pending: VecDeque<(ObjectRef, Finalizer)>,
    // Owners produced during ALC finalization become eligible only after that
    // finalizer batch returns. GC stress within a derived destructor must not
    // collapse the separate loader-owner release phase into the same drain.
    deferred_context_releases: Vec<RootedObject>,
    running: Option<u64>,
    completed: usize,
    background: Option<BackgroundFinalizer>,
}

impl Runtime {
    pub(crate) fn finalizer_method(&mut self, ty: &TypeHandle) -> Result<Option<Finalizer>> {
        if self.is_value_type(ty)? {
            return Ok(None);
        }
        let critical = self.is_critical_finalizer_type(ty)?;
        let mut current = Some(ty.clone());
        let mut seen = HashSet::default();
        while let Some(owner) = current {
            if owner.is_builtin() {
                if self.intrinsic_safe_finalizer(&owner)? {
                    return Ok(Some(Finalizer {
                        target: FinalizerTarget::Intrinsic(owner),
                        critical: true,
                    }));
                }
                if managed_loading::is_context_finalizer(self, &owner)? {
                    return Ok(Some(Finalizer {
                        target: FinalizerTarget::Intrinsic(owner),
                        critical: false,
                    }));
                }
                break;
            }
            if !seen.insert(owner.clone()) || seen.len() > 128 {
                return Err(Error::TypeLoad("cyclic finalizer inheritance".into()));
            }
            let definition = self
                .assembly(owner.assembly)?
                .type_def(owner.token)?
                .clone();
            for token in definition.methods {
                let method = self.assembly(owner.assembly)?.method(token)?;
                // Only an override of Object.Finalize participates. A same-name
                // ordinary method or a new virtual slot is not a destructor.
                if method.name == "Finalize"
                    && method.flags & 0x0140 == 0x0040
                    && method.signature.has_this
                    && method.signature.params.is_empty()
                    && method.signature.return_type.is_void()
                {
                    let mut handle = MethodHandle::new(owner.assembly, token);
                    handle.type_args = (owner.generic_args.clone()).into();
                    return Ok(Some(Finalizer {
                        target: FinalizerTarget::Managed(handle),
                        critical,
                    }));
                }
            }
            current = definition
                .extends
                .map(|token| self.resolve_type(owner.assembly, token, &owner.generic_args, &[]))
                .transpose()?;
        }
        Ok(None)
    }

    pub(crate) fn register_allocated_finalizer(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
    ) -> Result<()> {
        if let Some(method) = self.finalizer_method(ty)? {
            self.finalization
                .registered
                .try_reserve(1)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            self.finalization
                .registered
                .insert(object, Registration { method, count: 1 });
        }
        Ok(())
    }

    pub(crate) fn reserve_finalizer_suppression(&mut self) -> Result<()> {
        self.finalization.suppressed.try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))
    }

    pub(crate) fn register_load_context_release(&mut self, object: ObjectRef) -> Result<()> {
        if self.finalization.running.is_some() {
            self.finalization.deferred_context_releases.try_reserve(1)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            let root = self.heap.root(object)?;
            self.finalization.deferred_context_releases.push(root);
            return Ok(());
        }
        self.finalization.registered.try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        self.finalization.registered.insert(object, Registration {
            method: Finalizer { target: FinalizerTarget::LoadContextRelease, critical: false },
            count: 1,
        });
        Ok(())
    }

    fn publish_context_release_finalizers(&mut self) -> Result<()> {
        let count = self.finalization.deferred_context_releases.len();
        self.finalization.registered.try_reserve(count)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        // On reservation failure the owned roots remain available for a later
        // host retry. Publication after a successful reserve is infallible.
        let roots = std::mem::take(&mut self.finalization.deferred_context_releases);
        for root in roots {
            self.finalization.registered.insert(root.object(), Registration {
                method: Finalizer { target: FinalizerTarget::LoadContextRelease, critical: false },
                count: 1,
            });
        }
        Ok(())
    }

    /// The caller reserves before committing its object's constructor fields.
    pub(crate) fn commit_finalizer_suppression(&mut self, object: ObjectRef) {
        self.finalization.suppressed.insert(object);
    }

    /// Objects a minor collection keeps: registered and queued finalizable
    /// objects, finalized only by a full collection.
    pub(super) fn finalization_retained(&self) -> Vec<ObjectRef> {
        let mut out: Vec<ObjectRef> = self.finalization.registered.keys().copied().collect();
        out.extend(self.finalization.pending.iter().map(|(object, _)| *object));
        out
    }
    pub(super) fn collect_with_finalization(&mut self, roots: &mut Vec<Value>, metadata: &crate::heap::MetadataRoots) -> Result<GcStats> {
        // Reserve the optional worker before any collection mutation, so an OS
        // spawn failure cannot turn a committed collection into a failed one.
        self.prepare_background_finalizer()?;
        // Heap is public for low-level embedders. Discard registration identities
        // invalidated by an intentional direct Heap::collect call.
        let domain = self.domain.as_mut().expect("owned managed domain");
        domain
            .finalization
            .registered
            .retain(|object, _| domain.heap.is_live(*object));
        domain
            .finalization
            .pending
            .retain(|(object, _)| domain.heap.is_live(*object));
        domain
            .finalization
            .suppressed
            .retain(|object| domain.heap.is_live(*object));
        roots.extend(
            self.finalization
                .pending
                .iter()
                .map(|(object, _)| Value::Object(*object)),
        );
        // Suppression is a single object bit, not cancellation of every
        // registration. Only a candidate unreachable in the first strong
        // mark consumes a suppressed entry. The heap decides this before
        // finalizer promotion; commit after the collection succeeds.
        let mut candidates = Vec::new();
        let mut suppressed = HashMap::default();
        candidates
            .try_reserve(self.finalization.registered.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        suppressed
            .try_reserve(self.finalization.registered.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let mut total = 0usize;
        for (&object, registration) in &self.finalization.registered {
            let skip = usize::from(self.finalization.suppressed.contains(&object));
            if skip != 0 {
                suppressed.insert(object, registration.count == 1);
            }
            let effective = registration.count - skip;
            candidates.push(object);
            total = total.checked_add(effective).ok_or_else(|| {
                Error::ResourceLimit("finalization registration count overflow".into())
            })?;
        }
        self.finalization
            .pending
            .try_reserve(total)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let (stats, ready, consumed_suppression) =
            self.heap
                .collect_with_metadata_policy(roots, &candidates, &suppressed, metadata)?;
        for object in consumed_suppression {
            self.finalization.suppressed.remove(&object);
            let registration = self
                .finalization
                .registered
                .get_mut(&object)
                .expect("stable finalization registration");
            registration.count -= 1;
            if registration.count == 0 {
                self.finalization.registered.remove(&object);
            }
        }
        for object in ready {
            if let Some(registration) = self.finalization.registered.remove(&object) {
                for _ in 0..registration.count {
                    self.finalization
                        .pending
                        .push_back((object, registration.method.clone()));
                }
            }
        }
        let domain = self.domain.as_mut().expect("owned managed domain");
        domain.io_state.release_unreachable(&domain.heap);
        domain.compression_state.release_unreachable(&domain.heap);
        self.request_background_finalization();
        Ok(stats)
    }

    /// Complete the currently pending finalization queue without initiating a
    /// collection. In HostPump mode the invoking thread executes it. Background
    /// mode yields the execution permit and waits for the dedicated OS thread.
    ///
    /// HostPump failures remain recoverable host errors. An unhandled failure in
    /// Background mode closes the domain and wakes waiting hosts; it does not
    /// terminate the embedding process. Recursive finalizer waits return zero.
    /// Background returns the number of successful finalizers observed during
    /// this wait; work completed before admission is not counted again.
    pub fn run_pending_finalizers(&mut self) -> Result<usize> {
        if self.config.finalizer_mode == FinalizerMode::Background {
            return self.wait_for_background_finalizers();
        }
        self.prepare_background_finalizer()?;
        self.drain_finalizers_here()
    }

    pub(super) fn drain_finalizers_here(&mut self) -> Result<usize> {
        while let Some(owner) = self.finalization.running {
            if owner == self.thread_id {
                return Ok(0);
            }
            self.thread_park(None)?;
        }
        let top = self.frames.is_empty();
        if top {
            self.reset_step_budget();
        }
        self.finalization.running = Some(self.thread_id);
        let result = (|| {
            let mut count = 0;
            while !self.finalization.pending.is_empty() {
                // CoreCLR has separate ordinary/critical finalizer segments.
                // Drain ordinary work before critical work already queued,
                // including ordinary entries added by a nested collection.
                let index = self
                    .finalization
                    .pending
                    .iter()
                    .position(|(_, method)| !method.critical)
                    .unwrap_or(0);
                let (object, method) = self
                    .finalization
                    .pending
                    .remove(index)
                    .expect("nonempty finalization queue");
                if self.is_background_finalizer_thread(self.thread_id) {
                    self.thread_status_check()?;
                }
                if self.finalization.suppressed.remove(&object) {
                    continue;
                }
                let _root = self.heap.root(object)?;
                // Even when a host explicitly drains from a managed call, the
                // destructor has an independent exception-search boundary.
                // The caller's catch/filter must not observe a destructor fault.
                let outcome = self
                    .with_exception_boundary(|runtime| match method.target {
                        FinalizerTarget::Managed(method) => {
                            runtime.invoke_managed(method, vec![Value::Object(object)])
                        }
                        FinalizerTarget::Intrinsic(owner) => {
                            if managed_loading::is_context_finalizer(runtime, &owner)? {
                                managed_loading::finalize_context(runtime, object)?;
                            } else {
                                runtime.safe_handle_finalize(object, &owner)?;
                            }
                            Ok(None)
                        }
                        FinalizerTarget::LoadContextRelease => {
                            // The finalizable owner participates in the normal
                            // next-GC queue. Releasing its managed edge here
                            // preserves long-weak lifetime across ALC.Finalize.
                            if let ObjectData::Instance { fields, .. } = runtime.heap.get_mut(object)? {
                                fields.clear();
                            }
                            Ok(None)
                        }
                    })
                    .map_err(|error| {
                        let error = self.public_error(error);
                        Error::Host(format!("unhandled managed finalizer failure: {error}"))
                    });
                outcome?;
                count += 1;
                self.finalization.completed = self.finalization.completed.saturating_add(1);
            }
            Ok(count)
        })();
        let published = self.publish_context_release_finalizers();
        self.finalization.running = None;
        self.thread_notify();
        if top {
            self.pending_exception = None;
        }
        match result {
            Ok(count) => published.map(|()| count),
            Err(error) => Err(error),
        }
    }

    /// Number of queued requests, excluding any currently executing finalizer.
    pub fn pending_finalizer_count(&self) -> usize {
        self.finalization.pending.len()
    }

    pub(crate) fn gc_finalization_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let signature = &e.signature;
        let count = match e.name.as_str() {
            "Collect" | "WaitForPendingFinalizers" => Some(0),
            "KeepAlive" | "SuppressFinalize" | "ReRegisterForFinalize" => Some(1),
            _ => None,
        };
        let mut valid = e.owner.is_builtin()
            && self.base_type_name(&e.owner)? == "System.GC"
            && e.owner.generic_args.is_empty()
            && !signature.has_this
            && !signature.explicit_this
            && signature.generic_arity == 0
            && e.method_args.is_empty()
            && signature.calling_convention == 0
            && signature.sentinel.is_none()
            && signature.return_type == TypeSig::Void
            && count == Some(signature.params.len())
            && count == Some(args.len());
        for parameter in &signature.params {
            valid &= matches!(parameter, TypeSig::Object | TypeSig::Class(_))
                && self.resolve_sig(e.assembly, parameter, &[], &[]).ok()
                    == Some(TypeHandle::builtin(28));
        }
        if !valid {
            return Err(Error::Unsupported(format!("GC::{} member signature", e.name)).into());
        }
        match (e.name.as_str(), args.len()) {
            ("Collect", 0) => {
                self.collect_garbage()?;
                Ok(None)
            }
            ("WaitForPendingFinalizers", 0) => {
                self.run_pending_finalizers()?;
                Ok(None)
            }
            // invoke_target keeps the argument rooted through this call.
            ("KeepAlive", 1) => Ok(None),
            ("SuppressFinalize" | "ReRegisterForFinalize", 1) => {
                if matches!(args[0], Value::Null) {
                    return Err(managed("System.ArgumentNullException", "obj").into());
                }
                let object = args[0].as_object()?;
                let ty = self.object_type_data(self.heap.get(object)?);
                if let Some(method) = self.finalizer_method(&ty)? {
                    if e.name == "SuppressFinalize" {
                        self.finalization
                            .suppressed
                            .try_reserve(1)
                            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
                        self.finalization.suppressed.insert(object);
                    } else if !self.finalization.suppressed.remove(&object) {
                        // CoreCLR clears an existing suppression bit without
                        // adding a registration. Otherwise each call appends a
                        // distinct request, including while an older one is
                        // pending or currently executing.
                        if let Some(registration) = self.finalization.registered.get_mut(&object) {
                            registration.count =
                                registration.count.checked_add(1).ok_or_else(|| {
                                    Error::ResourceLimit(
                                        "finalization registration count overflow".into(),
                                    )
                                })?;
                        } else {
                            self.finalization
                                .registered
                                .try_reserve(1)
                                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
                            self.finalization
                                .registered
                                .insert(object, Registration { method, count: 1 });
                        }
                    }
                }
                Ok(None)
            }
            _ => Err(Error::Unsupported(format!("GC::{} overload", e.name)).into()),
        }
    }
}
