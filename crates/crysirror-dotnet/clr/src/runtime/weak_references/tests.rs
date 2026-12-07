use super::*;

fn method(owner: &TypeHandle, name: &str, params: Vec<TypeSig>, result: TypeSig) -> ExternalMethod {
    ExternalMethod {
        owner: owner.clone(),
        name: name.into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            params,
            return_type: result,
            calling_convention: 0,
            sentinel: None,
        },
    }
}
fn malformed(method: &ExternalMethod) -> Vec<ExternalMethod> {
    let mut result = Vec::new();
    let mut entry = method.clone();
    entry.signature.return_type = TypeSig::Bool;
    result.push(entry);
    let mut entry = method.clone();
    entry.signature.params[0] = TypeSig::String;
    result.push(entry);
    let mut entry = method.clone();
    entry.signature.has_this = false;
    result.push(entry);
    let mut entry = method.clone();
    entry.signature.explicit_this = true;
    result.push(entry);
    let mut entry = method.clone();
    entry.signature.generic_arity = 1;
    result.push(entry);
    let mut entry = method.clone();
    entry.method_args.push(TypeHandle::builtin(28));
    result.push(entry);
    let mut entry = method.clone();
    entry.signature.calling_convention = 5;
    result.push(entry);
    let mut entry = method.clone();
    entry.signature.sentinel = Some(0);
    result.push(entry);
    let mut entry = method.clone();
    entry.owner.generic_args.push(TypeHandle::builtin(28));
    result.push(entry);
    result
}

#[test]
fn malformed_weak_members_cannot_change_target_or_resurrection_mode() {
    let mut vm = Runtime::new();
    let weak_type = vm.builtin_type(WEAK);
    let wrapper = vm.new_object(&weak_type).unwrap();
    let target = vm.new_object(&TypeHandle::builtin(28)).unwrap();
    vm.heap
        .initialize_managed_weak(wrapper, Some(target), true)
        .unwrap();
    let setter = method(
        &weak_type,
        "set_Target",
        vec![TypeSig::Object],
        TypeSig::Void,
    );
    let stats = vm.heap.stats();
    for bad in malformed(&setter) {
        let result = vm
            .weak_references_call(&bad, &[Value::Object(wrapper), Value::Null])
            .unwrap();
        assert!(
            matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
            "{result:?}"
        );
        assert_eq!(vm.heap.managed_weak_target(wrapper).unwrap(), Some(target));
        assert!(vm.heap.managed_weak_tracks_resurrection(wrapper).unwrap());
        assert_eq!(vm.heap.stats(), stats);
    }
    assert!(matches!(
        vm.weak_references_call(&setter, &[]).unwrap(),
        Err(Trap::Error(Error::Unsupported(_)))
    ));
    assert!(matches!(
        vm.weak_references_call(&setter, &[Value::Object(wrapper), Value::Null, Value::Null])
            .unwrap(),
        Err(Trap::Error(Error::Unsupported(_)))
    ));
    assert_eq!(vm.heap.managed_weak_target(wrapper).unwrap(), Some(target));
    let mut generic = vm.builtin_type(GENERIC);
    generic.generic_args.push(TypeHandle::builtin(28));
    let typed = vm.new_object(&generic).unwrap();
    vm.heap
        .initialize_managed_weak(typed, Some(target), false)
        .unwrap();
    let not_byref = method(
        &generic,
        "TryGetTarget",
        vec![TypeSig::Var(0)],
        TypeSig::Bool,
    );
    assert!(matches!(
        vm.weak_references_call(&not_byref, &[Value::Object(typed), Value::Null])
            .unwrap(),
        Err(Trap::Error(Error::Unsupported(_)))
    ));
    // TrackResurrection is not a public WeakReference<T> property in .NET 8.
    let nonexistent = method(&generic, "get_TrackResurrection", vec![], TypeSig::Bool);
    assert!(matches!(
        vm.weak_references_call(&nonexistent, &[Value::Object(typed)])
            .unwrap(),
        Err(Trap::Error(Error::Unsupported(_)))
    ));
    let mut wrong_closed = method(&generic, "SetTarget", vec![TypeSig::Var(0)], TypeSig::Void);
    wrong_closed.owner.generic_args[0] = TypeHandle::builtin(14);
    assert!(matches!(
        vm.weak_references_call(&wrong_closed, &[Value::Object(typed), Value::Null])
            .unwrap(),
        Err(Trap::Error(Error::Unsupported(_)))
    ));
    assert_eq!(vm.heap.managed_weak_target(typed).unwrap(), Some(target));
}

#[test]
fn malformed_conditional_members_do_not_publish_or_remove_entries() {
    let mut vm = Runtime::new();
    let mut table_type = vm.builtin_type(TABLE);
    table_type.generic_args = vec![TypeHandle::builtin(28), TypeHandle::builtin(28)];
    let table = vm.new_object(&table_type).unwrap();
    let key = vm.new_object(&TypeHandle::builtin(28)).unwrap();
    let old = vm.new_object(&TypeHandle::builtin(28)).unwrap();
    vm.heap.initialize_ephemeron_table(table).unwrap();
    vm.heap
        .ephemeron_insert(table, key, Some(old), false)
        .unwrap();
    let update = method(
        &table_type,
        "AddOrUpdate",
        vec![TypeSig::Var(0), TypeSig::Var(1)],
        TypeSig::Void,
    );
    let stats = vm.heap.stats();
    for bad in malformed(&update) {
        let result = vm
            .weak_references_call(
                &bad,
                &[Value::Object(table), Value::Object(key), Value::Null],
            )
            .unwrap();
        assert!(
            matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
            "{result:?}"
        );
        assert_eq!(vm.heap.ephemeron_get(table, key).unwrap(), Some(Some(old)));
        assert_eq!(vm.heap.stats(), stats);
    }
    for bad in [
        method(&table_type, "Clear", vec![], TypeSig::Bool),
        method(&table_type, "Remove", vec![TypeSig::Var(0)], TypeSig::Void),
        method(
            &table_type,
            "TryAdd",
            vec![TypeSig::Var(0), TypeSig::Var(1)],
            TypeSig::Void,
        ),
        method(
            &table_type,
            "TryGetValue",
            vec![TypeSig::Var(0), TypeSig::Var(1)],
            TypeSig::Bool,
        ),
        method(
            &table_type,
            "GetOrAdd",
            vec![TypeSig::Var(0), TypeSig::Var(1)],
            TypeSig::I4,
        ),
    ] {
        let mut args = vec![Value::Object(table)];
        args.extend((0..bad.signature.params.len()).map(|_| Value::Object(key)));
        assert!(matches!(
            vm.weak_references_call(&bad, &args).unwrap(),
            Err(Trap::Error(Error::Unsupported(_)))
        ));
        assert_eq!(vm.heap.ephemeron_get(table, key).unwrap(), Some(Some(old)));
        assert_eq!(vm.heap.stats(), stats);
    }
    let assembly = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/WeakReferencesFixture.dll"
        ))
        .unwrap();
    let callback_token = vm.assemblies[assembly]
        .type_refs
        .iter()
        .find(|ty| ty.name == "CreateValueCallback")
        .unwrap()
        .token;
    let bad_callback = TypeSig::GenericInst {
        is_value_type: true,
        base: callback_token,
        args: vec![TypeSig::Var(0), TypeSig::Var(1)],
    };
    let mut bad = method(
        &table_type,
        "GetValue",
        vec![TypeSig::Var(0), bad_callback],
        TypeSig::Var(1),
    );
    bad.assembly = assembly;
    let stats = vm.heap.stats();
    assert!(matches!(
        vm.weak_references_call(
            &bad,
            &[Value::Object(table), Value::Object(key), Value::Null]
        )
        .unwrap(),
        Err(Trap::Error(Error::Unsupported(_)))
    ));
    assert_eq!(vm.heap.ephemeron_get(table, key).unwrap(), Some(Some(old)));
    assert_eq!(vm.heap.stats(), stats);
}

#[test]
fn value_type_arguments_fail_before_weak_or_conditional_initialization() {
    let mut vm = Runtime::new();
    for (name, parameters, args) in [
        (GENERIC, vec![TypeHandle::builtin(8)], vec![Value::I32(0)]),
        (
            TABLE,
            vec![TypeHandle::builtin(8), TypeHandle::builtin(28)],
            vec![],
        ),
        (
            TABLE,
            vec![TypeHandle::builtin(28), TypeHandle::builtin(8)],
            vec![],
        ),
    ] {
        let mut owner = vm.builtin_type(name);
        owner.generic_args = parameters;
        let before = vm.heap.stats();
        assert!(matches!(vm.new_object(&owner), Err(Error::TypeLoad(_))));
        assert_eq!(vm.heap.stats(), before);
        // Simulate a malformed object supplied below the validated allocation
        // API, retaining the original intrinsic-constructor defensive checks.
        let object = vm
            .heap
            .allocate(ObjectData::Instance {
                ty: owner.clone(),
                fields: crate::value::FieldMap::new(),
            })
            .unwrap();
        let mut supplied = vec![Value::Object(object)];
        supplied.extend(args);
        let signature = if name == GENERIC {
            vec![TypeSig::Var(0)]
        } else {
            vec![]
        };
        let result = vm
            .weak_references_call(
                &method(&owner, ".ctor", signature, TypeSig::Void),
                &supplied,
            )
            .unwrap();
        assert!(
            matches!(result, Err(Trap::Error(Error::TypeLoad(_)))),
            "{result:?}"
        );
        assert!(vm.heap.managed_weak_target(object).is_err());
        assert!(vm.heap.ephemeron_get(object, object).is_err());
    }
}
