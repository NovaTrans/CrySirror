use super::*;fn method(vm: &mut Runtime, name: &str, parameters: Vec<TypeSig>,
    returned: TypeSig) -> ExternalMethod {
    ExternalMethod {
        owner: vm.builtin_type(NAME),
        name: name.into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            params: parameters,
            return_type: returned,
            calling_convention: 0,
            sentinel: None,
        },
    }
}
fn builder(vm: &mut Runtime, text: &str, capacity: usize) -> ObjectRef {
    let owner = vm.builtin_type(NAME);
    let object =
        vm.heap.allocate(ObjectData::Instance {
                    ty: owner,
                    fields: crate::value::FieldMap::new(),
                }).unwrap();
    let mut state =
        State {
            chunks: vec![Chunk
                {
                    data: text.encode_utf16().collect(), capacity, buffer: None
                }],
            maximum: i32::MAX as usize,
        };
    publish(vm, object, &mut state).unwrap();
    object
}
fn field_snapshot(vm: &Runtime, object: ObjectRef)
    -> crate::value::FieldMap {
    let ObjectData::Instance { fields, .. } =
        vm.heap.get(object).unwrap() else { unreachable!() };
    fields.clone()
}

#[test]
fn string_builder_dev33_forged_descriptors_do_not_mutate_or_leak_roots() {
    let mut vm = Runtime::new();
    let object = builder(&mut vm, "a", 16);
    let _root = vm.heap.root(object).unwrap();
    let suffix = Value::Object(vm.string("z").unwrap());
    let owner = vm.builtin_type(NAME);
    let good =
        method(&mut vm, "Append", vec![TypeSig::String],
            TypeSig::Class(owner.token));
    vm.transient_roots.push(Value::I32(61));
    let roots = vm.transient_roots.clone();
    let fields = field_snapshot(&vm, object);
    for mutation in 0..9 {
        let mut bad = good.clone();
        match mutation {
            0 => bad.signature.has_this = false,
            1 => bad.signature.explicit_this = true,
            2 => bad.signature.calling_convention = 5,
            3 => bad.signature.sentinel = Some(0),
            4 => bad.signature.generic_arity = 1,
            5 => {
                bad.signature.generic_arity = 1;
                bad.method_args = vec![TypeHandle::builtin(8)];
            }
            6 => bad.signature.return_type = TypeSig::String,
            7 => bad.signature.params[0] = TypeSig::Class(8),
            8 => bad.owner.generic_args = vec![TypeHandle::builtin(8)],
            _ => unreachable!(),
        }
        let result =
            call(&mut vm, &bad, &[Value::Object(object), suffix.clone()]);
        assert!(matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
        "mutation {mutation}: {result:?}");
        assert_eq!(field_snapshot(&vm, object), fields);
        assert_eq!(vm.transient_roots, roots);
    }
    assert!(call(&mut vm, &good, &[Value::Object(object), suffix]).is_ok());
    assert_eq!(text(&vm, object).unwrap(), ['a' as u16, 'z' as u16]);
}

#[test]
fn string_builder_dev33_array_budget_failure_is_atomic_and_recoverable() {
    let mut vm = Runtime::new();
    let object = builder(&mut vm, "abc", 4);
    let _root = vm.heap.root(object).unwrap();
    let change =
        method(&mut vm, "set_Capacity", vec![TypeSig::I4], TypeSig::Void);
    let fields = field_snapshot(&vm, object);
    let roots = vm.transient_roots.clone();
    let mut limits = vm.heap.resource_limits().clone();
    limits.max_array_elements = Some(8);
    vm.heap.set_resource_limits(limits).unwrap();
    let result =
        call(&mut vm, &change, &[Value::Object(object), Value::I32(32)]);
    assert!(matches!(result, Err(Trap::Error(Error::ResourceLimit(_)))),
    "{result:?}");
    assert_eq!(field_snapshot(&vm, object), fields);
    assert_eq!(vm.transient_roots, roots);
    vm.heap.set_resource_limits(crate::resource_limits::HeapResourceLimits::default()).unwrap();
    call(&mut vm, &change, &[Value::Object(object), Value::I32(32)]).unwrap();
    assert_eq!(read(&vm, object).unwrap().capacity(), 32);
    assert_eq!(text(&vm, object).unwrap(),
    "abc".encode_utf16().collect::<Vec<_>>());
}

#[test]
fn string_builder_dev33_work_budget_precedes_repeated_text_allocation() {
    let mut vm = Runtime::new();
    let object = builder(&mut vm, "a", 16);
    let _root = vm.heap.root(object).unwrap();
    let owner = vm.builtin_type(NAME);
    let append =
        method(&mut vm, "Append", vec![TypeSig::Char, TypeSig::I4],
            TypeSig::Class(owner.token));
    let fields = field_snapshot(&vm, object);
    let roots = vm.transient_roots.clone();
    vm.config.max_steps = Some(vm.steps + 8);
    let result =
        call(&mut vm, &append,
            &[Value::Object(object), Value::I32('x' as i32),
                        Value::I32(20000)]);
    assert!(matches!(result, Err(Trap::Error(Error::ResourceLimit(_)))),
    "{result:?}");
    assert_eq!(field_snapshot(&vm, object), fields);
    assert_eq!(vm.transient_roots, roots);
    vm.config.max_steps = None;
    call(&mut vm, &append,
            &[Value::Object(object), Value::I32('x' as i32),
                        Value::I32(2)]).unwrap();
    assert_eq!(text(&vm, object).unwrap(),
    "axx".encode_utf16().collect::<Vec<_>>());
}

#[test]
fn string_builder_dev33_callback_ceiling_is_checked_without_entering_recursion() {
    let mut vm = Runtime::new();
    let object = builder(&mut vm, "a", 16);
    let _root = vm.heap.root(object).unwrap();
    let owner = vm.builtin_type(NAME);
    let key = field(&owner, SCOPE_DEPTH);
    let thread = vm.thread_id;
    let append =
        method(&mut vm, "Append", vec![TypeSig::Char],
            TypeSig::Class(owner.token));
    vm.thread_statics.entry(thread).or_default().insert(key.clone(),
        Value::I32(12));
    let fields = field_snapshot(&vm, object);
    let roots = vm.transient_roots.clone();
    let result =
        call(&mut vm, &append,
            &[Value::Object(object), Value::I32('z' as i32)]);
    assert!(matches!(result, Err(Trap::Error(Error::ResourceLimit(_)))),
    "{result:?}");
    assert_eq!(field_snapshot(&vm, object), fields);
    assert_eq!(vm.transient_roots, roots);
    assert_eq!(vm.thread_statics[&thread][&key], Value::I32(12));
    vm.thread_statics.get_mut(&thread).unwrap().remove(&key);
    call(&mut vm, &append,
            &[Value::Object(object), Value::I32('z' as i32)]).unwrap();
    assert!(!vm.thread_statics[&thread].contains_key(&key));
}

#[test]
fn string_builder_dev33_extreme_indices_are_checked_without_arithmetic_panics() {
    let mut vm = Runtime::new();
    let object = builder(&mut vm, "abc", 16);
    let _root = vm.heap.root(object).unwrap();
    let owner = vm.builtin_type(NAME);
    let remove =
        method(&mut vm, "Remove", vec![TypeSig::I4, TypeSig::I4],
            TypeSig::Class(owner.token));
    let fields = field_snapshot(&vm, object);
    for (start, count) in [(i32::MIN, 0), (i32::MIN, i32::MAX), (i32::MAX, 0)]
        {
        assert!(call(&mut vm, &remove,
        &[Value::Object(object), Value::I32(start),
        Value::I32(count)]).is_err());
        assert_eq!(field_snapshot(&vm, object), fields);
    }
}
