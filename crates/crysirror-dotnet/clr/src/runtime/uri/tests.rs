use super::*;#[test]
fn escaping_keeps_invalid_utf8_percent_octets_and_preserves_reserved_characters() {
    assert_eq!(codec::escape("a b/é😀",0,false),"a%20b%2F%C3%A9%F0%9F%98%80");
    assert_eq!(codec::unescape("%2F%20%C3%A9%FF",true),"%2F é%FF");
    assert_eq!(codec::unescape("%ED%A0%80",false),"%ED%A0%80");
    assert_eq!(codec::unescape("%E0%80%80",false),"%E0%80%80");
}
#[test]
fn literal_ip_normalization_is_bounded_and_portable() {
    assert_eq!(codec::ipv4("0x7f.1").unwrap().to_string(),"127.0.0.1");
    assert!(codec::ipv4("1.2.3.999").is_none());
    assert_eq!(codec::ipv6("[2001:0db8::1]").unwrap().0.to_string(),"2001:db8::1");
}
#[test]
fn uri_relative_resolution_preserves_query_and_fragment_contract() {
    let base =
        Parsed::parse(&"https://a/b/c?q=x#old".encode_utf16().collect::<Vec<_>>(),
                1, false, false).unwrap();
    let next =
        Parsed::resolve(&base, &"../d#new".encode_utf16().collect::<Vec<_>>(),
                false).unwrap();
    assert_eq!(next.full(1),"https://a/d#new");
    let next =
        Parsed::resolve(&base, &"#new".encode_utf16().collect::<Vec<_>>(),
                false).unwrap();
    assert_eq!(next.full(1),"https://a/b/c?q=x#new");
}
#[test]
fn malformed_authority_and_kind_fail_without_recovery_state() {
    for input in
        ["http://", "http://[:::1]/", "http://a:65536/", "http://a:bad/"] {
        assert_eq!(Parsed::parse(&input.encode_utf16().collect::<Vec<_>>(),1,false,false).unwrap_err(),Failure::Format);
    }
    assert_eq!(Parsed::parse(&[],33,false,false).unwrap_err(),Failure::Kind);
}
fn method(vm: &mut Runtime, owner: &str, name: &str, has_this: bool,
    params: Vec<TypeSig>, ret: TypeSig) -> ExternalMethod {
    ExternalMethod {
        owner: vm.builtin_type(owner),
        name: name.into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this,
            explicit_this: false,
            generic_arity: 0,
            params,
            return_type: ret,
            calling_convention: 0,
            sentinel: None,
        },
    }
}
fn instance(vm: &mut Runtime, owner: &str) -> Value {
    let ty = vm.builtin_type(owner);
    Value::Object(vm.heap.allocate(ObjectData::Instance {
                    ty,
                    fields: crate::value::FieldMap::new(),
                }).unwrap())
}
fn fixture_method(vm: &mut Runtime, owner: &str, name: &str,
    parameters: &[&str]) -> ExternalMethod {
    let module =
        vm.load_assembly(include_bytes!("../../../tests/fixtures/UriDev33.dll")).unwrap();
    let tokens =
        vm.assembly(module).unwrap().member_refs.iter().filter(|m|
                        m.name == name).map(|m| m.token).collect::<Vec<_>>();
    for token in tokens {
        if let Ok(CallTarget::External(e)) =
                vm.resolve_method(module, token, &[], &[]) {
            if vm.base_type_name(&e.owner).unwrap() == owner &&
                    vm.external_key(&e).unwrap().parameter_types == parameters {
                return e;
            }
        }
    }
    panic!("independent URI fixture does not contain requested declaration")
}
#[test]
fn malformed_uri_declarations_are_rejected_before_allocation_or_state_changes() {
    let mut vm = Runtime::new();
    let source = Value::Object(vm.string("a b").unwrap());
    let good =
        method(&mut vm, URI, "EscapeDataString", false, vec![TypeSig::String],
            TypeSig::String);
    for mode in 0..7 {
        let mut bad = good.clone();
        match mode {
            0 => bad.signature.return_type = TypeSig::I4,
            1 => bad.signature.explicit_this = true,
            2 => bad.signature.calling_convention = 5,
            3 => bad.signature.sentinel = Some(0),
            4 => bad.signature.generic_arity = 1,
            5 => bad.method_args.push(TypeHandle::builtin(8)),
            _ => bad.owner.generic_args.push(TypeHandle::builtin(8)),
        }
        let before = vm.heap.stats().allocated_objects;
        let statics = vm.statics.clone();
        assert!(matches!(call(&mut
        vm,&bad,std::slice::from_ref(&source)),Some(Err(Trap::Error(Error::Unsupported(_))))),"mode {mode}");
        assert_eq!(vm.heap.stats().allocated_objects,before);
        assert_eq!(vm.statics,statics);
        assert!(vm.transient_roots.is_empty());
        assert!(vm.pending_exception.is_none());
    }
    let receiver = instance(&mut vm, URI);
    let bad =
        method(&mut vm, URI, "get_AbsoluteUri", true, vec![], TypeSig::I4);
    assert!(matches!(call(&mut
    vm,&bad,&[receiver]),Some(Err(Trap::Error(Error::Unsupported(_))))));
    assert!(vm.transient_roots.is_empty());
}
#[test]
fn uri_constructor_budget_precedes_copying_and_publication() {
    let mut vm =
        Runtime::with_config(RuntimeConfig {
                max_steps: Some(32),
                ..RuntimeConfig::default()
            });
    let receiver = instance(&mut vm, URI);
    let source =
        Value::Object(vm.string(&format!("http://a/{}","x".repeat(1024))).unwrap());
    let ctor =
        method(&mut vm, URI, ".ctor", true, vec![TypeSig::String],
            TypeSig::Void);
    let allocated = vm.heap.stats().allocated_objects;
    assert!(matches!(call(&mut
    vm,&ctor,&[receiver.clone(),source]),Some(Err(Trap::Error(Error::ResourceLimit(_))))));
    let ObjectData::Instance { fields, .. } =
        vm.heap.get(receiver.as_object().unwrap()).unwrap() else {
            panic!("URI instance")
        };
    assert!(fields.is_empty());
    assert_eq!(vm.heap.stats().allocated_objects,allocated);
    assert!(vm.transient_roots.is_empty());
    assert!(vm.pending_exception.is_none());
}
#[test]
fn uri_escape_expansion_and_builder_mutation_obey_heap_limits() {
    let mut vm = Runtime::new();
    let source = Value::Object(vm.string(&" ".repeat(48)).unwrap());
    let receiver = instance(&mut vm, BUILDER);
    let ctor = method(&mut vm, BUILDER, ".ctor", true, vec![], TypeSig::Void);
    call(&mut vm, &ctor, std::slice::from_ref(&receiver)).unwrap().unwrap();
    let before = get(&vm, &receiver, PATH).unwrap();
    let mut limits = crate::HeapResourceLimits::default();
    limits.max_string_code_units = Some(64);
    vm.heap.set_resource_limits(limits).unwrap();
    let allocated = vm.heap.stats().allocated_objects;
    for (owner, name, has_this, args, ret) in
        [(URI, "EscapeDataString", false, vec![source.clone()],
                    TypeSig::String),
                (BUILDER, "set_Path", true,
                    vec![receiver.clone(),source.clone()], TypeSig::Void)] {
        let api =
            method(&mut vm, owner, name, has_this, vec![TypeSig::String],
                ret);
        assert!(matches!(call(&mut
        vm,&api,&args),Some(Err(Trap::Error(Error::ResourceLimit(_))))));
        assert_eq!(get(&vm,&receiver,PATH).unwrap(),before);
        assert_eq!(vm.heap.stats().allocated_objects,allocated);
        assert!(vm.transient_roots.is_empty());
        assert!(vm.pending_exception.is_none());
    }
}
#[test]
fn uri_format_rejects_bad_output_before_writing_destination() {
    let mut vm = Runtime::new();
    let api = fixture_method(&mut vm, URI, "TryFormat", &[SPAN, INT_REF]);
    let receiver = instance(&mut vm, URI);
    let source = Value::Object(vm.string("http://a/path").unwrap());
    let ctor =
        method(&mut vm, URI, ".ctor", true, vec![TypeSig::String],
            TypeSig::Void);
    call(&mut vm, &ctor, &[receiver.clone(), source]).unwrap().unwrap();
    let owner =
        vm.make_array(TypeHandle::builtin(3),
                vec![Value::I32(35);64]).unwrap();
    let mut span_ty = vm.builtin_type("System.Span\u{60}1");
    span_ty.generic_args = vec![TypeHandle::builtin(3)];
    let destination =
        vm.span_from_array(&span_ty, Value::Object(owner), 0, None).unwrap();
    let output =
        vm.make_array(TypeHandle::builtin(3), vec![Value::I32(7)]).unwrap();
    let text = vm.string("X").unwrap();
    for reference in
        [ManagedByRef::ArrayElement { array: output, index: 0 },
                ManagedByRef::StringElement { string: text, index: 0 }] {
        let before = vm.heap.stats().allocated_objects;
        let result =
            call(&mut vm, &api,
                &[receiver.clone(), destination.clone(),
                            Value::ByRef(reference)]);
        assert!(matches!(result,Some(Err(Trap::Error(Error::InvalidProgram(_))))),"{result:?}");
        assert_eq!(vm.array_elements(&Value::Object(owner)).unwrap(),vec![Value::I32(35);64]);
        assert_eq!(vm.array_elements(&Value::Object(output)).unwrap(),vec![Value::I32(7)]);
        assert_eq!(vm.heap.stats().allocated_objects,before);
        assert!(vm.transient_roots.is_empty());
    }
}
#[test]
fn unescape_preserves_raw_unpaired_utf16_while_decoding_valid_escape_runs() {
    assert_eq!(codec::unescape_units(&[0xd800,37,50,48,0xdc00]),vec![0xd800,32,0xdc00]);
    assert_eq!(codec::unescape_units(&"%ED%A0%80".encode_utf16().collect::<Vec<_>>()),"%ED%A0%80".encode_utf16().collect::<Vec<_>>());
}
