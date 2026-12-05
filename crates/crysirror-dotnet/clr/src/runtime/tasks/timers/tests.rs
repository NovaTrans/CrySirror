use super::*;

fn timer_graph(
    vm: &mut Runtime,
    keep_wrapper: bool,
    self_state: bool,
) -> (ObjectRef, ObjectRef, ObjectRef, ObjectRef) {
    let wrapper_type = vm.builtin_type(if keep_wrapper { PROVIDER_TIMER } else { TIMER });
    let wrapper = vm.new_object(&wrapper_type).unwrap();
    let root = vm.heap.root(wrapper).unwrap();
    let callback_type = vm.builtin_type("System.Threading.TimerCallback");
    let callback = vm
        .heap
        .allocate(ObjectData::Delegate {
            ty: callback_type,
            invocations: Vec::new(),
        })
        .unwrap();
    let callback_root = vm.heap.root(callback).unwrap();
    let state = vm
        .heap
        .allocate(ObjectData::Instance {
            ty: TypeHandle::builtin(28),
            fields: crate::value::FieldMap::new(),
        })
        .unwrap();
    let state_root = vm.heap.root(state).unwrap();
    vm.timer_create(
        wrapper,
        Value::Object(callback),
        Value::Object(if self_state { wrapper } else { state }),
        60_000,
        -1,
        keep_wrapper,
    )
    .unwrap();
    let control = vm.timer_control(&Value::Object(wrapper)).unwrap();
    drop((root, callback_root, state_root));
    (wrapper, control, callback, state)
}

#[test]
fn abandoned_public_timer_releases_scheduled_callback_graph() {
    for stress in [false, true] {
        let mut vm = Runtime::with_config(RuntimeConfig {
            gc_stress: stress,
            ..Default::default()
        });
        let (wrapper, control, callback, state) = timer_graph(&mut vm, false, false);
        assert_eq!(vm.task_scheduler.timers.len(), 1);
        vm.collect_garbage().unwrap();
        assert!(
            !vm.heap.is_live(wrapper),
            "Timer callbacks do not implicitly root their public wrapper"
        );
        assert!(vm.task_scheduler.timers.is_empty());
        assert!(vm.task_scheduler.timer_owners.is_empty());
        vm.collect_garbage().unwrap();
        for object in [control, callback, state] {
            assert!(!vm.heap.is_live(object));
        }
    }
}

#[test]
fn timer_self_state_and_provider_wrapper_stay_live_until_disposed() {
    for (keep, self_state) in [(false, true), (true, false)] {
        let mut vm = Runtime::with_config(RuntimeConfig {
            gc_stress: true,
            ..Default::default()
        });
        let (wrapper, control, callback, state) = timer_graph(&mut vm, keep, self_state);
        vm.collect_garbage().unwrap();
        assert!(vm.heap.is_live(wrapper));
        assert!(vm.heap.is_live(control));
        assert!(vm.heap.is_live(callback));
        assert_eq!(vm.task_scheduler.timers.len(), 1);
        vm.timer_dispose(control, None, false).unwrap();
        vm.collect_garbage().unwrap();
        vm.collect_garbage().unwrap();
        for object in [wrapper, control, callback, state] {
            assert!(!vm.heap.is_live(object));
        }
        assert!(vm.task_scheduler.timers.is_empty());
        assert!(vm.task_scheduler.timer_owners.is_empty());
    }
}

#[test]
fn timer_overloads_reject_malformed_metadata_before_allocating_or_scheduling() {
    let mut vm = Runtime::new();
    let assembly = vm
        .load_assembly(include_bytes!(
            "../../../../tests/fixtures/AsyncCompletion.dll"
        ))
        .unwrap();
    let tokens: Vec<_> = vm.assemblies[assembly]
        .member_refs
        .iter()
        .map(|method| method.token)
        .collect();
    let mut checked = 0;
    for token in tokens {
        let Ok(CallTarget::External(good)) = vm.resolve_method(assembly, token, &[], &[]) else {
            continue;
        };
        if vm.base_type_name(&good.owner).unwrap() != TIMER {
            continue;
        }
        let mut args = Vec::new();
        if good.signature.has_this {
            args.push(Value::Object(vm.new_object(&good.owner).unwrap()));
        }
        for parameter in &good.signature.params {
            let ty = vm.resolve_sig(assembly, parameter, &[], &[]).unwrap();
            args.push(vm.default_value(&ty).unwrap());
        }
        for variation in 0..7 {
            let mut bad = good.clone();
            match variation {
                0 => {
                    bad.signature.return_type = if bad.signature.return_type.is_void() {
                        TypeSig::I4
                    } else {
                        TypeSig::Void
                    }
                }
                1 => bad.signature.explicit_this = true,
                2 => bad.signature.calling_convention = 5,
                3 => bad.signature.sentinel = Some(0),
                4 => bad.signature.generic_arity = 1,
                5 => bad.method_args.push(TypeHandle::builtin(8)),
                6 => bad.signature.params.push(TypeSig::I4),
                _ => unreachable!(),
            }
            let stats = vm.heap.stats();
            let scheduled = vm.task_scheduler.timers.len();
            let result = vm.timer_runtime_call(&bad, &args).unwrap();
            assert!(
                matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
                "{bad:?}: {result:?}"
            );
            assert_eq!(vm.heap.stats(), stats);
            assert_eq!(vm.task_scheduler.timers.len(), scheduled);
            assert!(vm.task_scheduler.timer_owners.is_empty());
            assert!(vm.transient_roots.is_empty());
            checked += 1;
        }
    }
    assert!(checked >= 70, "only {checked} malformed overloads tested");
}

#[test]
fn unrelated_disposable_slots_cannot_change_or_dispose_a_timer() {
    let mut vm = Runtime::new();
    let assembly = vm
        .load_assembly(include_bytes!(
            "../../../../tests/fixtures/AsyncCompletion.dll"
        ))
        .unwrap();
    let (wrapper, control, _, _) = timer_graph(&mut vm, false, false);
    let _root = vm.heap.root(wrapper).unwrap();
    let tokens: Vec<_> = vm.assemblies[assembly]
        .member_refs
        .iter()
        .map(|method| method.token)
        .collect();
    let mut checked = 0;
    for token in tokens {
        let Ok(CallTarget::External(good)) = vm.resolve_method(assembly, token, &[], &[]) else {
            continue;
        };
        if vm.base_type_name(&good.owner).unwrap() != TIMER {
            continue;
        }
        let owners: &[&str] = match good.name.as_str() {
            "Change" if good.signature.params == [TypeSig::I4, TypeSig::I4] => &[
                "System.IDisposable",
                "System.IAsyncDisposable",
                "System.Threading.ITimer",
            ],
            "Dispose" if good.signature.params.is_empty() => &["System.IAsyncDisposable"],
            "Dispose" => &["System.IDisposable"],
            "DisposeAsync" => &["System.IDisposable"],
            _ => continue,
        };
        let mut args = vec![Value::Object(wrapper)];
        for parameter in &good.signature.params {
            let ty = vm.resolve_sig(assembly, parameter, &[], &[]).unwrap();
            args.push(vm.default_value(&ty).unwrap());
        }
        for owner in owners {
            let mut bad = good.clone();
            bad.owner = vm.builtin_type(owner);
            let stats = vm.heap.stats();
            let generation = vm.async_get(&Value::Object(control), GENERATION).unwrap();
            let scheduled = vm.task_scheduler.timers.len();
            let result = vm.timer_runtime_call(&bad, &args).unwrap();
            assert!(
                matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
                "{bad:?}: {result:?}"
            );
            assert_eq!(vm.heap.stats(), stats);
            assert_eq!(
                vm.async_get(&Value::Object(control), GENERATION).unwrap(),
                generation
            );
            assert_eq!(
                vm.async_i32(&Value::Object(control), DISPOSED, 0).unwrap(),
                0
            );
            assert_eq!(vm.task_scheduler.timers.len(), scheduled);
            checked += 1;
        }
    }
    assert!(checked >= 6, "missing forged interface forms: {checked}");
}
