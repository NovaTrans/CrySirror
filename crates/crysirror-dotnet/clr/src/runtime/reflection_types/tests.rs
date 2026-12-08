use super::*;

#[test]
fn unknown_intrinsic_metadata_is_not_fabricated_from_its_name() {
    let mut vm = Runtime::new();
    for name in [
        "System.UnknownType",
        "System.Collections.Generic.Unknown`1",
        "UnityClr.UnknownAdapter",
    ] {
        let ty = vm.builtin_type(name);
        assert!(matches!(
            vm.type_attributes(&ty),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            vm.type_interfaces_inner(&ty, &mut HashSet::default(), 0),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(vm.type_nested(&ty, 0), Err(Error::Unsupported(_))));
    }
}

#[test]
fn metadata_work_is_bounded_before_publishing_reflected_objects() {
    let mut vm = Runtime::new();
    let ty = vm.builtin_type("System.String");
    let before = vm.heap.stats();
    vm.config.max_steps = Some(vm.steps);
    assert!(matches!(
        vm.type_interfaces_inner(&ty, &mut HashSet::default(), 0),
        Err(Error::ResourceLimit(_))
    ));
    assert_eq!(vm.heap.stats(), before);
    assert!(vm.transient_roots.is_empty());
}

#[test]
fn forged_type_signatures_fail_before_allocating_or_walking_metadata() {
    let mut vm = Runtime::new();
    let assembly = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/TypeReflectionDev24Fixture.dll"
        ))
        .unwrap();
    let token = vm
        .assembly(assembly)
        .unwrap()
        .member_refs
        .iter()
        .find(|m| m.name == "get_Attributes")
        .unwrap()
        .token;
    let CallTarget::External(good) = vm.resolve_method(assembly, token, &[], &[]).unwrap() else {
        panic!("expected external Type member");
    };
    let ty = vm
        .find_type(assembly, "TypeReflectionDev24Fixtures.Plain")
        .unwrap();
    let receiver = Value::Object(vm.reflection_object(RuntimeToken::Type(ty)).unwrap());
    for variation in 0..9 {
        let mut malformed = good.clone();
        match variation {
            0 => malformed.signature.has_this = false,
            1 => malformed.signature.explicit_this = true,
            2 => malformed.signature.calling_convention = 5,
            3 => malformed.signature.sentinel = Some(0),
            4 => malformed.signature.generic_arity = 1,
            5 => malformed.signature.params.push(TypeSig::I4),
            6 => malformed.owner = vm.builtin_type("System.Object"),
            7 => malformed.method_args.push(TypeHandle::builtin(8)),
            _ => {
                let TypeSig::ValueType(token) = malformed.signature.return_type else {
                    panic!("expected real enum return");
                };
                malformed.signature.return_type = TypeSig::Class(token);
            }
        }
        let key = vm.external_key(&malformed).unwrap();
        let before = vm.heap.stats();
        let roots = vm.transient_roots.len();
        let steps = vm.steps;
        let result = vm
            .reflection_type_details_call(&malformed, std::slice::from_ref(&receiver), &key)
            .unwrap();
        assert!(
            matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
            "variation {variation}: {result:?}"
        );
        assert_eq!(vm.heap.stats(), before);
        assert_eq!(vm.transient_roots.len(), roots);
        assert_eq!(vm.steps, steps);
    }
}
