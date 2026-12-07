use super::*;

fn method(
    vm: &mut Runtime,
    owner: &str,
    name: &str,
    params: Vec<TypeSig>,
    result: TypeSig,
    instance: bool,
) -> ExternalMethod {
    ExternalMethod {
        owner: vm.builtin_type(owner),
        name: name.into(),
        assembly: usize::MAX,
        method_token: None,
        method_args: vec![],
        signature: MethodSig {
            has_this: instance,
            explicit_this: false,
            generic_arity: 0,
            calling_convention: 0,
            sentinel: None,
            params,
            return_type: result,
        },
    }
}

fn instance(vm: &mut Runtime, name: &str) -> Value {
    let ty = vm.builtin_type(name);
    let value = Value::Object(
        vm.heap
            .allocate(ObjectData::Instance {
                ty,
                fields: crate::value::FieldMap::new(),
            })
            .unwrap(),
    );
    vm.transient_roots.push(value.clone());
    value
}

#[test]
fn constructor_signature_precedes_formatter_state_publication() {
    let mut vm = Runtime::new();
    let value = instance(&mut vm, FORMATTER);
    let e = method(&mut vm, FORMATTER, ".ctor", vec![], TypeSig::Bool, true);
    assert!(matches!(
        call(&mut vm, &e, &[value.clone()]),
        Some(Err(Trap::Error(Error::Unsupported(_))))
    ));
    assert!(get(&vm, &value, TYPE_FORMAT).unwrap().is_none());
    assert!(get(&vm, &value, CONTEXT_FIELD).unwrap().is_none());
}

#[test]
fn forbidden_method_wrong_result_is_not_accepted_as_a_policy_exception() {
    let mut vm = Runtime::new();
    let value = instance(&mut vm, PERMISSIONS);
    let e = method(&mut vm, PERMISSIONS, "Demand", vec![], TypeSig::Bool, true);
    assert!(matches!(
        call(&mut vm, &e, &[value]),
        Some(Err(Trap::Error(Error::Unsupported(_))))
    ));
}

#[test]
fn static_and_generic_cas_forgeries_are_rejected() {
    let mut vm = Runtime::new();
    let mut e = method(
        &mut vm,
        PERMISSIONS,
        "RevertAssert",
        vec![],
        TypeSig::Void,
        false,
    );
    e.signature.generic_arity = 1;
    assert!(matches!(
        call(&mut vm, &e, &[]),
        Some(Err(Trap::Error(Error::Unsupported(_))))
    ));
    e.signature.generic_arity = 0;
    e.signature.explicit_this = true;
    assert!(matches!(
        call(&mut vm, &e, &[]),
        Some(Err(Trap::Error(Error::Unsupported(_))))
    ));
}

#[test]
fn malformed_current_domain_call_does_not_allocate_a_singleton() {
    let mut vm = Runtime::new();
    let e = method(
        &mut vm,
        DOMAIN,
        "get_CurrentDomain",
        vec![],
        TypeSig::Object,
        false,
    );
    let key = FieldHandle::new(usize::MAX, CURRENT_DOMAIN, e.owner.clone());
    assert!(!vm.statics.contains_key(&key));
    assert!(matches!(
        call(&mut vm, &e, &[]),
        Some(Err(Trap::Error(Error::Unsupported(_))))
    ));
    assert!(!vm.statics.contains_key(&key));
}

#[test]
fn policy_rejections_leave_transient_roots_at_entry_depth() {
    let mut vm = Runtime::new();
    let value = instance(&mut vm, PERMISSIONS);
    let e = method(&mut vm, PERMISSIONS, "Demand", vec![], TypeSig::Void, true);
    let before = vm.transient_roots.len();
    for _ in 0..32 {
        assert!(call(&mut vm, &e, &[value.clone()]).unwrap().is_err());
        assert_eq!(vm.transient_roots.len(), before);
    }
}

#[test]
fn permission_object_virtuals_require_exact_slots() {
    let mut vm = Runtime::new();
    let actual = vm.builtin_type(PERMISSIONS);
    let valid = method(
        &mut vm,
        "System.Object",
        "ToString",
        vec![],
        TypeSig::String,
        true,
    );
    let forwarded = vm
        .legacy_policy_virtual_target(&CallTarget::External(valid.clone()), &actual)
        .unwrap()
        .unwrap();
    assert!(matches!(forwarded, CallTarget::External(ref e) if e.owner == actual));
    let mut forged = valid.clone();
    forged.signature.return_type = TypeSig::Object;
    assert!(vm
        .legacy_policy_virtual_target(&CallTarget::External(forged), &actual)
        .unwrap()
        .is_none());
    let other = vm.builtin_type(MBR);
    assert!(vm
        .legacy_policy_virtual_target(&CallTarget::External(valid), &other)
        .unwrap()
        .is_none());
    // A direct Object call is not claimed by the policy family.
    let direct = method(
        &mut vm,
        "System.Object",
        "ToString",
        vec![],
        TypeSig::String,
        true,
    );
    let receiver = instance(&mut vm, PERMISSIONS);
    assert!(call(&mut vm, &direct, &[receiver]).is_none());
}
