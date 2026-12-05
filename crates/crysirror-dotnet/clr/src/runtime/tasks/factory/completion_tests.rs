use super::*;
use std::collections::HashSet;

fn methods(vm: &mut Runtime) -> Vec<ExternalMethod> {
    let assembly = vm
        .load_assembly(include_bytes!(
            "../../../../tests/fixtures/Dev18TaskFactoryFixture.dll"
        ))
        .unwrap();
    let image = vm.assembly(assembly).unwrap();
    let tokens: Vec<_> = image
        .member_refs
        .iter()
        .map(|r| r.token)
        .chain(image.method_specs.iter().map(|r| r.token))
        .collect();
    let mut result = Vec::new();
    let mut seen = HashSet::default();
    for token in tokens {
        let Ok(CallTarget::External(method)) = vm.resolve_method(assembly, token, &[], &[]) else {
            continue;
        };
        let owner = vm.base_type_name(&method.owner).unwrap();
        if !matches!(
            owner.as_str(),
            "System.Threading.Tasks.TaskFactory" | "System.Threading.Tasks.TaskFactory`1"
        ) || !matches!(
            method.name.as_str(),
            "ContinueWhenAll" | "ContinueWhenAny" | "FromAsync"
        ) {
            continue;
        }
        let Ok(key) = vm.external_key(&method) else {
            continue;
        };
        if method.method_args.len() != method.signature.generic_arity as usize {
            continue;
        }
        let identity = format!("{key:?}");
        if seen.insert(identity) {
            result.push(method);
        }
    }
    result
}

#[test]
fn platform_factory_completion_signatures_reject_before_publication() {
    let mut vm = Runtime::new();
    let methods = methods(&mut vm);
    assert!(
        methods.len() >= 81,
        "all public overloads must have a real fixture call: {}",
        methods.len()
    );
    for good in methods {
        let factory = vm.new_object(&good.owner).unwrap();
        let _factory = vm.heap.root(factory).unwrap();
        let mut arguments = vec![Value::Object(factory)];
        arguments.resize(good.signature.params.len() + 1, Value::Null);
        for variation in 0..10 {
            let mut bad = good.clone();
            match variation {
                0 => bad.signature.has_this = false,
                1 => bad.signature.explicit_this = true,
                2 => bad.signature.calling_convention = 5,
                3 => bad.signature.generic_arity += 1,
                4 => bad.method_args.push(TypeHandle::builtin(8)),
                5 => bad.signature.return_type = TypeSig::String,
                6 => bad.signature.sentinel = Some(0),
                7 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
                8 => bad.signature.params.push(TypeSig::I4),
                9 => bad.signature.params[0] = TypeSig::String,
                _ => unreachable!(),
            }
            let result = vm.task_call(&bad, &arguments);
            assert!(
                matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
                "{good:?}, variation {variation}: {result:?}"
            );
            let ObjectData::Instance { fields, .. } = vm.heap.get(factory).unwrap() else {
                unreachable!()
            };
            assert!(
                fields.is_empty(),
                "malformed factory entry modified its receiver"
            );
            assert_eq!(vm.queued_pool_resource_count(), 0);
            assert_eq!(vm.pool_resource_worker_count(), 0);
        }
    }
}

fn all_method(vm: &mut Runtime) -> ExternalMethod {
    methods(vm)
        .into_iter()
        .find(|m| {
            m.owner.generic_args.is_empty()
                && m.method_args.is_empty()
                && m.name == "ContinueWhenAll"
                && m.signature.params.len() == 5
        })
        .unwrap()
}

#[test]
fn platform_factory_multi_admission_rolls_back_heap_and_parent_edges() {
    let mut rejected = 0;
    let mut accepted = 0;
    for allowance in 0..16 {
        let mut vm = Runtime::new();
        let method = all_method(&mut vm);
        let scheduler = vm.lifecycle_default_scheduler().unwrap();
        vm.capture_execution_context().unwrap();
        let factory = vm.new_object(&method.owner).unwrap();
        let _factory = vm.heap.root(factory).unwrap();
        let parent = vm.async_new_task(None).unwrap();
        let _parent = vm.heap.root(parent).unwrap();
        let antecedent = vm.async_new_task(None).unwrap();
        let _antecedent = vm.heap.root(antecedent).unwrap();
        let task_type = vm.async_task_type(None);
        let input = vm
            .async_array(task_type.clone(), vec![Value::Object(antecedent)])
            .unwrap();
        let _input = vm.heap.root(input).unwrap();
        let array_type = vm.value_type(&Value::Object(input)).unwrap();
        let mut callback_type = vm.builtin_type("System.Action`1");
        callback_type.generic_args = vec![array_type];
        let callback = vm
            .heap
            .allocate(ObjectData::Delegate {
                ty: callback_type,
                invocations: vec![],
            })
            .unwrap();
        let _callback = vm.heap.root(callback).unwrap();
        let source_type = vm.builtin_type("System.Threading.CancellationTokenSource");
        let source = vm.new_object(&source_type).unwrap();
        let _source = vm.heap.root(source).unwrap();
        let token_type = vm.builtin_type("System.Threading.CancellationToken");
        let token = vm.async_struct(token_type, &[(SOURCE, Value::Object(source))]);
        // Keep an unrelated registration in each list: rollback must preserve
        // them without allocating replacement arrays under an exhausted cap.
        let other = vm.async_new_task(None).unwrap();
        let _other = vm.heap.root(other).unwrap();
        let sentinel = vm
            .async_work(
                ANY,
                Value::Object(antecedent),
                Value::Null,
                Value::Object(other),
            )
            .unwrap();
        let _sentinel = vm.heap.root(sentinel).unwrap();
        vm.async_add_waiter(antecedent, sentinel).unwrap();
        let cancel_sentinel = vm
            .async_work(
                BLOCKING_COLLECTION_CANCEL,
                Value::Null,
                Value::Null,
                Value::Null,
            )
            .unwrap();
        let _cancel_sentinel = vm.heap.root(cancel_sentinel).unwrap();
        vm.async_register_work(&token, cancel_sentinel).unwrap();
        vm.collect_garbage().unwrap();
        let before = vm.heap.stats();
        let baseline = vm.resource_limits();
        let mut limited = baseline.clone();
        limited.heap.max_live_objects = Some(before.live_objects + allowance);
        vm.set_resource_limits(limited).unwrap();
        vm.lifecycle_with_current_task(parent, false, |vm| {
            let outcome = call(
                vm,
                &method,
                &[
                    Value::Object(factory),
                    Value::Object(input),
                    Value::Object(callback),
                    token.clone(),
                    Value::I32(4),
                    Value::Object(scheduler),
                ],
                "System.Threading.Tasks.TaskFactory",
            )
            .unwrap();
            vm.set_resource_limits(baseline).unwrap();
            match outcome {
                Err(Trap::Error(Error::ResourceLimit(_))) => {
                    rejected += 1;
                    assert_eq!(
                        vm.async_list(&Value::Object(antecedent), WAITERS)?,
                        vec![Value::Object(sentinel)],
                        "waiters allowance {allowance}"
                    );
                    assert_eq!(
                        vm.async_list(&Value::Object(source), CALLBACKS)?,
                        vec![Value::Object(cancel_sentinel)],
                        "callbacks allowance {allowance}"
                    );
                }
                Ok(Some(Value::Object(task))) => {
                    accepted += 1;
                    let _task = vm.heap.root(task)?;
                    vm.async_cancel_source(source, false)?;
                    assert_eq!(vm.async_status(task)?, CANCELLED);
                    vm.async_complete(antecedent, SUCCEEDED, Value::Null, Value::Null)?;
                }
                other => panic!("allowance {allowance}: {other:?}"),
            }
            vm.async_complete(parent, SUCCEEDED, Value::Null, Value::Null)?;
            assert_eq!(
                vm.async_status(parent)?,
                SUCCEEDED,
                "no inaccessible attached child at allowance {allowance}"
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(vm.queued_pool_resource_count(), 0);
        assert_eq!(vm.pool_resource_worker_count(), 0);
        assert!(vm.task_scheduler.active_tasks.is_empty());
        vm.collect_garbage().unwrap();
        assert_eq!(
            vm.heap.stats().root_registrations,
            before.root_registrations,
            "root balance at {allowance}"
        );
        // Completed/canceled success paths may release the two initial arrays.
        assert!(
            vm.heap.stats().live_objects <= before.live_objects,
            "unreachable admission objects at {allowance}: before {} after {}",
            before.live_objects,
            vm.heap.stats().live_objects
        );
    }
    assert!(
        rejected > 6 && accepted > 0,
        "allocation sweep must cross registration publication: {rejected}/{accepted}"
    );
}

#[test]
fn platform_factory_multi_queue_refusal_releases_attachment_and_registrations() {
    let mut vm = Runtime::new();
    let method = all_method(&mut vm);
    let scheduler = vm.lifecycle_default_scheduler().unwrap();
    vm.capture_execution_context().unwrap();
    let factory = vm.new_object(&method.owner).unwrap();
    let _factory = vm.heap.root(factory).unwrap();
    let parent = vm.async_new_task(None).unwrap();
    let _parent = vm.heap.root(parent).unwrap();
    let antecedent = vm.async_new_task(None).unwrap();
    let _antecedent = vm.heap.root(antecedent).unwrap();
    vm.async_complete(antecedent, SUCCEEDED, Value::Null, Value::Null)
        .unwrap();
    let task_type = vm.async_task_type(None);
    let input = vm
        .async_array(task_type, vec![Value::Object(antecedent)])
        .unwrap();
    let _input = vm.heap.root(input).unwrap();
    let mut callback_type = vm.builtin_type("System.Action`1");
    callback_type.generic_args = vec![vm.value_type(&Value::Object(input)).unwrap()];
    let callback = vm
        .heap
        .allocate(ObjectData::Delegate {
            ty: callback_type,
            invocations: vec![],
        })
        .unwrap();
    let _callback = vm.heap.root(callback).unwrap();
    let token = vm.async_token_value(&Value::Null).unwrap();
    vm.collect_garbage().unwrap();
    let before = vm.heap.stats();
    let mut limits = vm.resource_limits();
    limits.max_queued_pool_work = Some(0);
    vm.set_resource_limits(limits).unwrap();
    vm.lifecycle_with_current_task(parent, false, |vm| {
        let result = call(
            vm,
            &method,
            &[
                Value::Object(factory),
                Value::Object(input),
                Value::Object(callback),
                token,
                Value::I32(4),
                Value::Object(scheduler),
            ],
            "System.Threading.Tasks.TaskFactory",
        )
        .unwrap();
        assert!(matches!(result, Err(Trap::Error(Error::ResourceLimit(_)))));
        vm.async_complete(parent, SUCCEEDED, Value::Null, Value::Null)?;
        assert_eq!(vm.async_status(parent)?, SUCCEEDED);
        Ok(())
    })
    .unwrap();
    assert_eq!(vm.queued_pool_resource_count(), 0);
    assert_eq!(vm.pool_resource_worker_count(), 0);
    vm.collect_garbage().unwrap();
    assert_eq!(vm.heap.stats().live_objects, before.live_objects);
    assert_eq!(
        vm.heap.stats().root_registrations,
        before.root_registrations
    );
}

#[test]
fn platform_factory_apm_admission_preserves_signal_and_releases_parent() {
    for allowance in 0..9 {
        let mut vm = Runtime::new();
        let method = methods(&mut vm)
            .into_iter()
            .find(|m| {
                m.owner.generic_args.is_empty()
                    && m.method_args.is_empty()
                    && m.name == "FromAsync"
                    && m.signature.params.len() == 4
                    && vm.external_key(m).unwrap().parameter_types[0] == "System.IAsyncResult"
            })
            .unwrap();
        let assembly = method.assembly;
        let scheduler = vm.lifecycle_default_scheduler().unwrap();
        vm.capture_execution_context().unwrap();
        let result = vm
            .invoke_static(
                assembly,
                "Dev18TaskFactoryFixtures.Cases",
                "MakePendingAutoReset",
                &[],
            )
            .unwrap()
            .unwrap();
        let _result = vm.heap.root(result.as_object().unwrap()).unwrap();
        let factory = vm.new_object(&method.owner).unwrap();
        let _factory = vm.heap.root(factory).unwrap();
        let parent = vm.async_new_task(None).unwrap();
        let _parent = vm.heap.root(parent).unwrap();
        let iar = vm.builtin_type("System.IAsyncResult");
        let mut callback_type = vm.builtin_type("System.Action`1");
        callback_type.generic_args = vec![iar];
        let callback = vm
            .heap
            .allocate(ObjectData::Delegate {
                ty: callback_type,
                invocations: vec![],
            })
            .unwrap();
        let _callback = vm.heap.root(callback).unwrap();
        vm.collect_garbage().unwrap();
        let before = vm.heap.stats();
        let baseline = vm.resource_limits();
        let mut limited = baseline.clone();
        limited.max_queued_pool_work = Some(0);
        limited.heap.max_live_objects = Some(before.live_objects + allowance);
        vm.set_resource_limits(limited).unwrap();
        vm.lifecycle_with_current_task(parent, false, |vm| {
            let outcome = call(
                vm,
                &method,
                &[
                    Value::Object(factory),
                    result.clone(),
                    Value::Object(callback),
                    Value::I32(4),
                    Value::Object(scheduler),
                ],
                "System.Threading.Tasks.TaskFactory",
            )
            .unwrap();
            assert!(
                matches!(&outcome, Err(Trap::Error(Error::ResourceLimit(_)))),
                "allowance {allowance}: {outcome:?}"
            );
            vm.set_resource_limits(baseline).unwrap();
            vm.async_complete(parent, SUCCEEDED, Value::Null, Value::Null)?;
            assert_eq!(
                vm.async_status(parent)?,
                SUCCEEDED,
                "no inaccessible APM attachment"
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(
            vm.invoke_static(
                assembly,
                "Dev18TaskFactoryFixtures.Cases",
                "ConsumePendingSignal",
                &[result.clone()]
            )
            .unwrap(),
            Some(Value::I32(1)),
            "refusal must not consume AutoReset signal: {allowance}"
        );
        assert_eq!(
            vm.invoke_static(
                assembly,
                "Dev18TaskFactoryFixtures.Cases",
                "ConsumePendingSignal",
                &[result]
            )
            .unwrap(),
            Some(Value::I32(0))
        );
        assert_eq!(vm.queued_pool_resource_count(), 0);
        assert_eq!(vm.pool_resource_worker_count(), 0);
        assert!(vm.task_scheduler.active_tasks.is_empty());
        vm.collect_garbage().unwrap();
        assert_eq!(
            vm.heap.stats().live_objects,
            before.live_objects,
            "APM cleanup {allowance}"
        );
        assert_eq!(
            vm.heap.stats().root_registrations,
            before.root_registrations
        );
    }
}

#[test]
fn platform_factory_apm_pending_mutex_is_an_explicit_backend_boundary() {
    let mut vm = Runtime::new();
    let ty = vm.builtin_type("System.Threading.Mutex");
    let handle = vm.new_object(&ty).unwrap();
    let _handle = vm.heap.root(handle).unwrap();
    let ctor = ExternalMethod {
        owner: ty,
        name: ".ctor".into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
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
    vm.wait_handle_call(&ctor, &[Value::Object(handle)])
        .unwrap()
        .unwrap();
    assert!(
        matches!(vm.apm_wait_prepare(handle),Err(Error::Unsupported(message)) if message.contains("Mutex"))
    );
    assert_eq!(vm.queued_pool_resource_count(), 0);
    assert_eq!(vm.pool_resource_worker_count(), 0);
}

#[test]
fn platform_factory_precanceled_any_refusal_removes_hidden_starter() {
    let mut rejected = 0;
    let mut accepted = 0;
    for allowance in 0..10 {
        let mut vm = Runtime::new();
        let method = methods(&mut vm)
            .into_iter()
            .find(|m| {
                m.owner.generic_args.is_empty()
                    && m.method_args.is_empty()
                    && m.name == "ContinueWhenAny"
                    && m.signature.params.len() == 5
            })
            .unwrap();
        let scheduler = vm.lifecycle_default_scheduler().unwrap();
        let factory = vm.new_object(&method.owner).unwrap();
        let _factory = vm.heap.root(factory).unwrap();
        let antecedent = vm.async_new_task(None).unwrap();
        let _antecedent = vm.heap.root(antecedent).unwrap();
        let task_type = vm.async_task_type(None);
        let input = vm
            .async_array(task_type.clone(), vec![Value::Object(antecedent)])
            .unwrap();
        let _input = vm.heap.root(input).unwrap();
        let mut callback_type = vm.builtin_type("System.Action`1");
        callback_type.generic_args = vec![task_type];
        let callback = vm
            .heap
            .allocate(ObjectData::Delegate {
                ty: callback_type,
                invocations: vec![],
            })
            .unwrap();
        let _callback = vm.heap.root(callback).unwrap();
        let token_type = vm.builtin_type("System.Threading.CancellationToken");
        let token = vm.async_struct(token_type, &[(CANCELED, Value::I32(1))]);
        let other = vm.async_new_task(None).unwrap();
        let _other = vm.heap.root(other).unwrap();
        let sentinel = vm
            .async_work(
                ANY,
                Value::Object(antecedent),
                Value::Null,
                Value::Object(other),
            )
            .unwrap();
        let _sentinel = vm.heap.root(sentinel).unwrap();
        vm.async_add_waiter(antecedent, sentinel).unwrap();
        vm.collect_garbage().unwrap();
        let before = vm.heap.stats();
        let baseline = vm.resource_limits();
        let mut limited = baseline.clone();
        limited.heap.max_live_objects = Some(before.live_objects + allowance);
        vm.set_resource_limits(limited).unwrap();
        let outcome = call(
            &mut vm,
            &method,
            &[
                Value::Object(factory),
                Value::Object(input),
                Value::Object(callback),
                token,
                Value::I32(4),
                Value::Object(scheduler),
            ],
            "System.Threading.Tasks.TaskFactory",
        )
        .unwrap();
        vm.set_resource_limits(baseline).unwrap();
        match outcome {
            Err(Trap::Error(Error::ResourceLimit(_))) => {
                rejected += 1;
                assert_eq!(
                    vm.async_list(&Value::Object(antecedent), WAITERS).unwrap(),
                    vec![Value::Object(sentinel)],
                    "pre-canceled Any rollback {allowance}"
                );
            }
            Ok(Some(Value::Object(task))) => {
                accepted += 1;
                let _task = vm.heap.root(task).unwrap();
                assert_eq!(vm.async_status(task).unwrap(), CANCELLED);
                vm.async_complete(antecedent, SUCCEEDED, Value::Null, Value::Null)
                    .unwrap();
            }
            other => panic!("allowance {allowance}: {other:?}"),
        }
        vm.collect_garbage().unwrap();
        assert!(
            vm.heap.stats().live_objects <= before.live_objects,
            "hidden starter retained at {allowance}"
        );
        assert_eq!(
            vm.heap.stats().root_registrations,
            before.root_registrations
        );
        assert_eq!(vm.queued_pool_resource_count(), 0);
        assert_eq!(vm.pool_resource_worker_count(), 0);
    }
    assert!(rejected > 3 && accepted > 0);
}
