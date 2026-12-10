//! dev.32 signature, lifetime and resource tests are kept separate from the
//! immutable dev.31 regression corpus.
use super::*;

fn method(owner: TypeHandle, name: &str, instance: bool, params: Vec<TypeSig>, result: TypeSig) -> ExternalMethod {
    ExternalMethod { owner, name: name.into(), assembly: usize::MAX, method_args: vec![], method_token: None,
        signature: MethodSig { has_this: instance, explicit_this: false, generic_arity: 0,
            calling_convention: 0, sentinel: None, params, return_type: result } }
}

fn factory(vm: &mut Runtime, kind: usize, invariant: bool) -> ExternalMethod {
    let (owner, member, result) = match kind {
        0 => ("System.Collections.StructuralComparisons", "get_StructuralComparer", "System.Collections.IComparer"),
        1 => ("System.Collections.StructuralComparisons", "get_StructuralEqualityComparer", "System.Collections.IEqualityComparer"),
        2 => ("System.Collections.CaseInsensitiveComparer", if invariant { "get_DefaultInvariant" } else { "get_Default" }, "System.Collections.CaseInsensitiveComparer"),
        _ => ("System.Collections.CaseInsensitiveHashCodeProvider", if invariant { "get_DefaultInvariant" } else { "get_Default" }, "System.Collections.CaseInsensitiveHashCodeProvider"),
    };
    let owner = vm.builtin_type(owner);
    let result = vm.builtin_type(result);
    method(owner, member, false, vec![], TypeSig::Class(result.token))
}

#[test]
fn new_factories_reject_invalid_signatures_before_allocation_or_cache_publication() {
    for kind in 0..4 {
        let mut vm = Runtime::new();
        let good = factory(&mut vm, kind, true);
        for mode in 0..8 {
            let mut bad = good.clone();
            match mode {
                0 => bad.signature.return_type = TypeSig::Object,
                1 => bad.signature.explicit_this = true,
                2 => bad.signature.calling_convention = 5,
                3 => bad.signature.sentinel = Some(0),
                4 => bad.signature.generic_arity = 1,
                5 => bad.method_args.push(TypeHandle::builtin(8)),
                6 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
                _ => bad.signature.has_this = true,
            }
            let allocated = vm.heap.stats().allocated_objects;
            let statics = vm.statics.clone();
            assert!(matches!(vm.comparers_call(&bad, &[]), Some(Err(Trap::Error(Error::Unsupported(_))))), "kind={kind} mode={mode}");
            assert_eq!(vm.heap.stats().allocated_objects, allocated);
            assert_eq!(vm.statics, statics);
            assert!(vm.transient_roots.is_empty());
        }
    }
}

#[test]
fn new_factory_cache_lifetime_and_per_access_defaults_are_distinct() {
    for kind in 0..4 {
        let mut vm = Runtime::new();
        let good = factory(&mut vm, kind, true);
        let value = vm.comparers_call(&good, &[]).unwrap().unwrap().unwrap();
        vm.collect_garbage().unwrap();
        assert_eq!(vm.comparers_call(&good, &[]).unwrap().unwrap(), Some(value));
        if kind >= 2 {
            let fresh = factory(&mut vm, kind, false);
            let first = vm.comparers_call(&fresh, &[]).unwrap().unwrap().unwrap();
            vm.transient_roots.push(first.clone());
            vm.collect_garbage().unwrap();
            let second = vm.comparers_call(&fresh, &[]).unwrap().unwrap().unwrap();
            assert_ne!(first, second);
            vm.transient_roots.clear();
        }
    }
}

#[test]
fn rejected_factory_allocations_do_not_publish_partial_singletons() {
    for kind in 0..4 {
        let mut vm = Runtime::new();
        let good = factory(&mut vm, kind, true);
        let mut limits = crate::HeapResourceLimits::default();
        limits.max_live_objects = Some(0);
        vm.heap.set_resource_limits(limits).unwrap();
        let before = vm.heap.stats();
        assert!(matches!(vm.comparers_call(&good, &[]), Some(Err(Trap::Error(Error::ResourceLimit(_))))));
        assert_eq!(vm.heap.stats().allocated_objects, before.allocated_objects);
        assert!(vm.statics.is_empty());
        assert!(vm.transient_roots.is_empty());
        vm.heap.set_resource_limits(crate::HeapResourceLimits::default()).unwrap();
        let value = vm.comparers_call(&good, &[]).unwrap().unwrap().unwrap();
        vm.collect_garbage().unwrap();
        assert_eq!(vm.comparers_call(&good, &[]).unwrap().unwrap(), Some(value));
    }
}

#[test]
fn new_comparer_interface_descriptors_are_checked_before_operand_dispatch() {
    for equal in [false, true] {
        let mut vm = Runtime::new();
        let get = factory(&mut vm, usize::from(equal), true);
        let value = vm.comparers_call(&get, &[]).unwrap().unwrap().unwrap();
        let owner = vm.builtin_type(if equal { "System.Collections.IEqualityComparer" } else { "System.Collections.IComparer" });
        let good = method(owner, if equal { "Equals" } else { "Compare" }, true,
            vec![TypeSig::Object, TypeSig::Object], if equal { TypeSig::Bool } else { TypeSig::I4 });
        let args = [value, Value::Null, Value::Null];
        for mode in 0..6 {
            let mut bad = good.clone();
            match mode {
                0 => bad.signature.return_type = TypeSig::I8,
                1 => bad.signature.params[1] = TypeSig::I4,
                2 => bad.signature.generic_arity = 1,
                3 => bad.signature.explicit_this = true,
                4 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
                _ => bad.signature.sentinel = Some(0),
            }
            let before = vm.steps;
            assert!(matches!(vm.comparers_call(&bad, &args), Some(Err(Trap::Error(Error::Unsupported(_))))));
            assert_eq!(vm.steps, before);
            assert!(vm.transient_roots.is_empty());
        }
    }
}

fn tuple_method(vm: &mut Runtime) -> (ExternalMethod, Vec<Value>) {
    let mut tuple = vm.builtin_type("System.ValueTuple`2");
    tuple.generic_args = vec![TypeHandle::builtin(8), TypeHandle::builtin(8)];
    let value = vm.tuple_value(&tuple, &[Value::I32(1), Value::I32(2)]).unwrap();
    let boxed = vm.box_for_type(value, &tuple).unwrap();
    let owner = vm.builtin_type("System.Collections.IStructuralEquatable");
    let comparer = vm.builtin_type("System.Collections.IEqualityComparer");
    (method(owner, "Equals", true, vec![TypeSig::Object, TypeSig::Class(comparer.token)], TypeSig::Bool),
        vec![boxed.clone(), boxed, Value::Null])
}

#[test]
fn tuple_structural_signatures_do_not_bypass_closed_types_or_interface_kind() {
    let mut vm = Runtime::new();
    let (good, args) = tuple_method(&mut vm);
    for mode in 0..7 {
        let mut bad = good.clone();
        match mode {
            0 => bad.signature.return_type = TypeSig::I4,
            1 => bad.signature.params[1] = TypeSig::Object,
            2 => bad.signature.params[1] = TypeSig::Class(vm.builtin_type("System.Collections.IComparer").token),
            3 => bad.signature.explicit_this = true,
            4 => bad.signature.generic_arity = 1,
            5 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
            _ => bad.signature.sentinel = Some(0),
        }
        let allocated = vm.heap.stats().allocated_objects;
        let before = vm.steps;
        assert!(matches!(vm.modern_virtual_call(&bad, &args), Some(Err(Trap::Error(Error::Unsupported(_))))), "mode={mode}");
        assert_eq!(vm.steps, before);
        assert_eq!(vm.heap.stats().allocated_objects, allocated);
        assert!(vm.transient_roots.is_empty());
    }
}

#[test]
fn tuple_quota_and_null_callback_failures_unwind_roots_and_callback_depth() {
    let mut vm = Runtime::new();
    let (good, args) = tuple_method(&mut vm);
    vm.config.max_steps = Some(vm.steps);
    assert!(matches!(vm.modern_virtual_call(&good, &args), Some(Err(Trap::Error(Error::ResourceLimit(_))))));
    assert!(vm.transient_roots.is_empty());
    assert!(vm.thread_statics.values().all(|values| values.is_empty()));
    vm.config.max_steps = None;
    assert!(vm.modern_virtual_call(&good, &args).unwrap().is_err());
    assert!(vm.transient_roots.is_empty());
    assert!(vm.thread_statics.values().all(|values| values.is_empty()));
}

#[test]
fn structural_array_work_is_checked_after_inputs_exist_and_preserves_inputs() {
    let mut vm = Runtime::new();
    let get = factory(&mut vm, 0, true);
    let comparer = vm.comparers_call(&get, &[]).unwrap().unwrap().unwrap();
    let elements = vec![Value::I32(7); 512];
    let left = Value::Object(vm.make_array(TypeHandle::builtin(8), elements.to_vec()).unwrap());
    let right = Value::Object(vm.make_array(TypeHandle::builtin(8), elements.to_vec()).unwrap());
    let owner = vm.builtin_type("System.Collections.IComparer");
    let operation = method(owner, "Compare", true, vec![TypeSig::Object, TypeSig::Object], TypeSig::I4);
    let limit = vm.steps + 20;
    vm.config.max_steps = Some(limit);
    assert!(matches!(vm.comparers_call(&operation, &[comparer, left.clone(), right.clone()]),
        Some(Err(Trap::Error(Error::ResourceLimit(_))))));
    assert_eq!(vm.steps, limit + 1);
    assert_eq!(vm.array_elements(&left).unwrap(), elements);
    assert_eq!(vm.array_elements(&right).unwrap(), elements);
    assert!(vm.transient_roots.is_empty());
    assert!(vm.thread_statics.values().all(|values| values.is_empty()));
}

#[test]
fn comparer_callback_scope_obeys_host_frame_limit_and_restores_reentrant_state() {
    let mut vm = Runtime::with_config(RuntimeConfig { max_frames: 1, ..RuntimeConfig::default() });
    let outer = vm.comparer_scope_enter().unwrap();
    assert!(matches!(vm.comparer_scope_enter(), Err(Error::ResourceLimit(_))));
    vm.comparer_scope_exit(outer);
    assert!(vm.thread_statics.values().all(|values| values.is_empty()));
    let sibling = vm.comparer_scope_enter().unwrap();
    vm.comparer_scope_exit(sibling);
    assert!(vm.thread_statics.values().all(|values| values.is_empty()));
}

#[test]
fn tuple_rest_snapshot_survives_real_host_handoff_mutation_and_collection() {
    use std::sync::{atomic::{AtomicUsize, Ordering}, Arc, mpsc};
    let mut vm = Runtime::new();
    let mut rest_type = vm.builtin_type("System.ValueTuple`1");
    rest_type.generic_args = vec![TypeHandle::builtin(14)];
    let mut outer_type = vm.builtin_type("System.ValueTuple`8");
    outer_type.generic_args = vec![TypeHandle::builtin(8); 7];
    outer_type.generic_args.push(rest_type.clone());
    let text = Value::Object(vm.string("original snapshot").unwrap());
    let rest = vm.tuple_value(&rest_type, &[text]).unwrap();
    let mut values = vec![Value::I32(1); 7];
    values.push(rest);
    let value = vm.tuple_value(&outer_type, &values).unwrap();
    let boxed = vm.box_for_type(value, &outer_type).unwrap();
    let object = boxed.as_object().unwrap();
    let _root = vm.root(object).unwrap();
    let shared = vm.into_shared();
    let mut vm = shared.lock().unwrap();
    let worker_domain = shared.clone();
    let worker_type = outer_type.clone();
    let progress = Arc::new(AtomicUsize::new(0));
    let worker_progress = progress.clone();
    let (started, ready) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        started.send(()).unwrap();
        for n in 0..32 {
            let mut other = worker_domain.lock().unwrap();
            let text = Value::Object(other.string(&format!("replacement {n}")).unwrap());
            let rest = other.tuple_value(&rest_type, &[text]).unwrap();
            let mut values = vec![Value::I32(1); 7];
            values.push(rest);
            let replacement = other.tuple_value(&worker_type, &values).unwrap();
            let ObjectData::Boxed { value, .. } = other.heap.get_mut(object).unwrap() else { panic!("tuple box"); };
            *value = replacement;
            other.collect_garbage().unwrap();
            worker_progress.fetch_add(1, Ordering::SeqCst);
        }
    });
    ready.recv().unwrap();
    for _ in 0..10_000 {
        // First tick enters tuple_hash_inner; the next reaches the copied
        // Rest's length traversal, precisely the previously unrooted window.
        vm.thread_quantum = 126;
        vm.modern_hash(&boxed, &outer_type).unwrap();
        assert!(vm.transient_roots.is_empty());
        assert!(vm.thread_statics.values().all(|values| values.is_empty()));
        if progress.load(Ordering::SeqCst) == 32 { break; }
        std::thread::yield_now();
    }
    let handoffs_during_hashing = progress.load(Ordering::SeqCst);
    drop(vm);
    worker.join().unwrap();
    assert_eq!(handoffs_during_hashing, 32, "the test must actually hand off while hashing");
}
