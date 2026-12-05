//! Host retirement must clean attachment state even when error reporting is
//! pending or the domain is already closed. These tests do not execute guest
//! IL, spawn a worker, or rely on timing to manufacture those states.
use super::*;

struct Attachment {
    id: u64,
    execution: ObjectRef,
    synchronization: ObjectRef,
    mutex: ObjectRef,
    _mutex_root: RootedObject,
}

fn wait_call(
    runtime: &mut Runtime,
    owner: &str,
    name: &str,
    parameters: Vec<TypeSig>,
    result: TypeSig,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let method = ExternalMethod {
        owner: runtime.builtin_type(owner),
        name: name.into(),
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            return_type: result,
            params: parameters,
            calling_convention: 0,
            sentinel: None,
        },
        assembly: 0,
        method_args: Vec::new(),
        method_token: None,
    };
    runtime
        .wait_handle_call(&method, args)
        .expect("WaitHandle builtin must be routed")
}

fn attached_runtime() -> (Runtime, Attachment) {
    let mut runtime = Runtime::new();
    let id = runtime.thread_id;
    let execution_type = runtime.builtin_type("System.Threading.ExecutionContext");
    let synchronization_type = runtime.builtin_type("System.Threading.SynchronizationContext");
    let execution = runtime.new_object(&execution_type).unwrap();
    let synchronization = runtime.new_object(&synchronization_type).unwrap();
    runtime.execution_context = Value::Object(execution);
    runtime.synchronization_context = Value::Object(synchronization);
    let field = FieldHandle::new(usize::MAX, 0xf9ff_0001, execution_type.clone());
    runtime
        .thread_statics
        .insert(id, HashMap::from_iter([(field, Value::Object(execution))]));
    runtime.type_init_waits.insert(id, (execution_type, 99));
    runtime.thread_object(id, false, true).unwrap();
    let mutex_type = runtime.builtin_type("System.Threading.Mutex");
    let mutex = runtime.new_object(&mutex_type).unwrap();
    wait_call(
        &mut runtime,
        "System.Threading.Mutex",
        ".ctor",
        vec![TypeSig::Bool],
        TypeSig::Void,
        &[Value::Object(mutex), Value::I32(1)],
    )
    .unwrap();
    let root = runtime.heap.root(mutex).unwrap();
    (
        runtime,
        Attachment {
            id,
            execution,
            synchronization,
            mutex,
            _mutex_root: root,
        },
    )
}

fn assert_detached(shared: &SharedRuntime, attachment: &Attachment) {
    let state = shared.gate.lock();
    assert!(!state.host_ids.contains_key(&thread::current().id()));
    assert!(!state.active_native.contains(&thread::current().id()));
    assert!(!state.roots.contains_key(&attachment.id));
    let domain = state
        .available
        .as_ref()
        .expect("detachment returns the domain");
    assert!(!domain.thread_statics.contains_key(&attachment.id));
    assert!(!domain.type_init_waits.contains_key(&attachment.id));
    assert!(!domain.host_contexts.contains_key(&attachment.id));
    let info = domain.threading.threads.get(&attachment.id).unwrap();
    assert!(info.status == ThreadStatus::Stopped);
    assert!(info.root.is_none());
}

#[test]
fn detachment_cleans_context_and_abandons_mutex_without_consuming_worker_failure() {
    let (mut runtime, attachment) = attached_runtime();
    runtime
        .threading
        .host_failures
        .push_back(Error::Host("queued detach regression".into()));
    let shared = runtime.into_shared();
    shared.detach_current_thread().unwrap();
    assert_detached(&shared, &attachment);
    {
        let state = shared.gate.lock();
        assert_eq!(
            state
                .available
                .as_ref()
                .unwrap()
                .threading
                .host_failures
                .front(),
            Some(&Error::Host("queued detach regression".into()))
        );
    }
    // Normal acquisition must still report the queued worker failure once.
    match shared.lock() {
        Err(Error::Host(message)) => assert_eq!(message, "queued detach regression"),
        Err(error) => panic!("unexpected error: {error}"),
        Ok(_) => panic!("normal acquisition swallowed the queued worker failure"),
    }
    let mut runtime = shared.lock().unwrap();
    assert_ne!(runtime.thread_id, attachment.id);
    assert_eq!(runtime.execution_context, Value::Null);
    assert_eq!(runtime.synchronization_context, Value::Null);
    let abandoned = wait_call(
        &mut runtime,
        "System.Threading.WaitHandle",
        "WaitOne",
        vec![TypeSig::I4],
        TypeSig::Bool,
        &[Value::Object(attachment.mutex), Value::I32(0)],
    )
    .expect_err("retiring a host owner must abandon its mutex");
    let Trap::Exception(exception) = abandoned else {
        panic!("abandonment must be a managed exception");
    };
    let (ty, _, _, _) = runtime.exception_details(exception).unwrap();
    assert_eq!(
        runtime.type_name(&ty).unwrap(),
        "System.Threading.AbandonedMutexException"
    );
    // The exception follows acquisition; the new owner can release the mutex.
    wait_call(
        &mut runtime,
        "System.Threading.Mutex",
        "ReleaseMutex",
        Vec::new(),
        TypeSig::Void,
        &[Value::Object(attachment.mutex)],
    )
    .unwrap();
    runtime.collect_garbage().unwrap();
    assert!(!runtime.heap.is_live(attachment.execution));
    assert!(!runtime.heap.is_live(attachment.synchronization));
    assert!(runtime.heap.is_live(attachment.mutex));
}

#[test]
fn detachment_remains_available_for_cleanup_after_domain_close() {
    let (runtime, attachment) = attached_runtime();
    runtime.poison_domain("closed detach regression".into());
    let shared = runtime.into_shared();
    match shared.lock() {
        Err(Error::Host(message)) => assert_eq!(message, "closed detach regression"),
        Err(error) => panic!("unexpected error: {error}"),
        Ok(_) => panic!("closed domain admitted a normal execution guard"),
    }
    shared.detach_current_thread().unwrap();
    assert_detached(&shared, &attachment);
    assert!(shared.gate.lock().closing);
    match shared.lock() {
        Err(Error::Host(message)) => assert_eq!(message, "closed detach regression"),
        Err(error) => panic!("unexpected error after detachment: {error}"),
        Ok(_) => panic!("detachment reopened a closed domain"),
    }
}

#[test]
fn detaching_an_unattached_host_is_a_no_op_even_when_closed() {
    let runtime = Runtime::new();
    let shared = runtime.into_shared();
    shared.detach_current_thread().unwrap();
    let next_id = shared.gate.lock().next_id;
    shared.detach_current_thread().unwrap();
    {
        let mut state = shared.gate.lock();
        assert_eq!(state.next_id, next_id);
        assert!(state.host_ids.is_empty());
        assert!(state.available.as_ref().unwrap().host_contexts.is_empty());
        state.closing = true;
    }
    shared.detach_current_thread().unwrap();
    let state = shared.gate.lock();
    assert_eq!(state.next_id, next_id);
    assert!(state.host_ids.is_empty());
    assert!(state.available.as_ref().unwrap().host_contexts.is_empty());
}
