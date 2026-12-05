use super::*;fn instance(vm: &mut Runtime) -> Value {
    let ty = vm.builtin_type(GREGORIAN);
    let object =
        vm.heap.allocate(ObjectData::Instance {
                    ty,
                    fields: crate::value::FieldMap::new(),
                }).unwrap();
    Value::Object(object)
}

fn descriptor(vm: &mut Runtime, name: &str, params: &[&str], returned: &str)
    -> ExternalMethod {
    ExternalMethod {
        owner: vm.builtin_type(GREGORIAN),
        name: name.into(),
        assembly: usize::MAX,
        method_args: Vec::new(),
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            params: params.iter().map(|name| signature(vm, name)).collect(),
            return_type: signature(vm, returned),
            calling_convention: 0,
            sentinel: None,
        },
    }
}

#[test]
fn calendar_dev33_forged_descriptors_reject_before_mutation() {
    let mut vm = Runtime::new();
    let value = instance(&mut vm);
    let _root = vm.heap.root(value.as_object().unwrap()).unwrap();
    let good =
        descriptor(&mut vm, "set_CalendarType",
            &["System.Globalization.GregorianCalendarTypes"], "System.Void");
    let roots = vm.transient_roots.clone();
    for variation in 0..8 {
        let mut bad = good.clone();
        match variation {
            0 => bad.signature.has_this = false,
            1 => bad.signature.explicit_this = true,
            2 => bad.signature.sentinel = Some(0),
            3 => bad.signature.calling_convention = 5,
            4 => bad.signature.return_type = TypeSig::I4,
            5 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
            6 => {
                let TypeSig::ValueType(token) =
                    bad.signature.params[0] else { unreachable!() };
                bad.signature.params[0] = TypeSig::Class(token);
            }
            _ => bad.method_args.push(TypeHandle::builtin(8)),
        }
        let result = call(&mut vm, &bad, &[value.clone(), Value::I32(2)]);
        assert!(matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
        "{variation}: {result:?}");
        assert_eq!(get(&vm, &value, CALENDAR_TYPE, 1).unwrap(), 1);
        assert_eq!(vm.transient_roots, roots);
    }
    call(&mut vm, &good, &[value.clone(), Value::I32(2)]).unwrap();
    assert_eq!(get(&vm, &value, CALENDAR_TYPE, 1).unwrap(), 2);
}

#[test]
fn calendar_dev33_clone_allocation_failure_preserves_source_and_recovers() {
    let mut vm = Runtime::new();
    let value = instance(&mut vm);
    let _root = vm.heap.root(value.as_object().unwrap()).unwrap();
    put(&mut vm, &value, READ_ONLY, 1).unwrap();
    put(&mut vm, &value, TWO_DIGIT_YEAR, 2099).unwrap();
    let clone = descriptor(&mut vm, "Clone", &[], "System.Object");
    let roots = vm.transient_roots.clone();
    let mut limits = vm.heap.resource_limits().clone();
    limits.max_live_objects = Some(vm.heap.stats().live_objects);
    vm.heap.set_resource_limits(limits).unwrap();
    let result = call(&mut vm, &clone, &[value.clone()]);
    assert!(matches!(result, Err(Trap::Error(Error::ResourceLimit(_)))),
    "{result:?}");
    assert_eq!(get(&vm, &value, READ_ONLY, 0).unwrap(), 1);
    assert_eq!(get(&vm, &value, TWO_DIGIT_YEAR, 0).unwrap(), 2099);
    assert_eq!(vm.transient_roots, roots);
    vm.heap.set_resource_limits(crate::resource_limits::HeapResourceLimits::default()).unwrap();
    let copy = call(&mut vm, &clone, &[value.clone()]).unwrap().unwrap();
    assert_ne!(copy, value);
    assert_eq!(get(&vm, &copy, READ_ONLY, 1).unwrap(), 0);
    assert_eq!(get(&vm, &copy, TWO_DIGIT_YEAR, 0).unwrap(), 2099);
}

#[test]
fn calendar_dev33_native_depth_ceiling_rejects_without_recursing_and_recovers() {
    let mut vm = Runtime::new();
    let value = instance(&mut vm);
    let _root = vm.heap.root(value.as_object().unwrap()).unwrap();
    let owner = vm.builtin_type(CALENDAR);
    let key = field(&owner, NATIVE_DEPTH);
    let thread = vm.thread_id;
    vm.thread_statics.entry(thread).or_default().insert(key.clone(),
        Value::I32(12));
    let clone = descriptor(&mut vm, "Clone", &[], "System.Object");
    let roots = vm.transient_roots.clone();
    let result = call(&mut vm, &clone, &[value.clone()]);
    assert!(matches!(result, Err(Trap::Error(Error::ResourceLimit(_)))),
    "{result:?}");
    assert_eq!(vm.transient_roots, roots);
    vm.thread_statics.get_mut(&thread).unwrap().remove(&key);
    assert!(call(&mut vm, &clone, &[value]).is_ok());
    assert!(vm.thread_statics.get(&thread).unwrap().get(&key).is_none());
}


#[test]
fn calendar_dev36_wrong_concrete_receiver_rejects_before_mutation() {
    let mut vm = Runtime::new();
    let ty = vm.builtin_type("System.Globalization.ThaiBuddhistCalendar");
    let value = Value::Object(vm.heap.allocate(ObjectData::Instance {
        ty, fields: crate::value::FieldMap::new(),
    }).unwrap());
    let _root = vm.heap.root(value.as_object().unwrap()).unwrap();
    put(&mut vm, &value, TWO_DIGIT_YEAR, 2599).unwrap();
    let mut setter = descriptor(&mut vm, "set_TwoDigitYearMax", &["System.Int32"], "System.Void");
    setter.owner = vm.builtin_type("System.Globalization.KoreanCalendar");
    let roots = vm.transient_roots.clone();
    let result = call(&mut vm, &setter, &[value.clone(), Value::I32(2699)]);
    assert!(matches!(result, Err(Trap::Error(Error::Unsupported(_)))), "{result:?}");
    assert_eq!(get(&vm, &value, TWO_DIGIT_YEAR, 0).unwrap(), 2599);
    assert_eq!(vm.transient_roots, roots);
}

#[test]
fn calendar_dev36_era_array_budget_failure_preserves_calendar_and_recovers() {
    for (name, count) in [
        ("System.Globalization.ThaiBuddhistCalendar", 1),
        ("System.Globalization.KoreanCalendar", 1),
        ("System.Globalization.TaiwanCalendar", 1),
        ("System.Globalization.JapaneseCalendar", 5),
    ] {
        let mut vm = Runtime::new();
        let ty = vm.builtin_type(name);
        let value = Value::Object(vm.heap.allocate(ObjectData::Instance {
            ty: ty.clone(), fields: crate::value::FieldMap::new(),
        }).unwrap());
        let _root = vm.heap.root(value.as_object().unwrap()).unwrap();
        let mut method = descriptor(&mut vm, "get_Eras", &[], "System.Int32[]");
        method.owner = ty;
        let roots = vm.transient_roots.clone();
        let mut limits = vm.heap.resource_limits().clone();
        limits.max_live_objects = Some(vm.heap.stats().live_objects);
        vm.heap.set_resource_limits(limits).unwrap();
        let result = call(&mut vm, &method, &[value.clone()]);
        assert!(matches!(result, Err(Trap::Error(Error::ResourceLimit(_)))), "{name}: {result:?}");
        assert_eq!(vm.transient_roots, roots);
        assert_eq!(get(&vm, &value, READ_ONLY, 0).unwrap(), 0);
        vm.heap.set_resource_limits(crate::resource_limits::HeapResourceLimits::default()).unwrap();
        let eras = call(&mut vm, &method, &[value]).unwrap().unwrap().as_object().unwrap();
        match vm.heap.get(eras).unwrap() {
            ObjectData::Array { elements, .. } => assert_eq!(elements.len(), count),
            other => panic!("Expected era array, got {other:?}"),
        }
        assert_eq!(vm.transient_roots, roots);
    }
}
