use super::*;fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

#[test]
fn date_formatting_checks_output_heap_limits_before_managed_publication() {
    let mut vm = Runtime::new();
    let mut limits = vm.heap.resource_limits().clone();
    limits.max_string_code_units = Some(32);
    vm.heap.set_resource_limits(limits).unwrap();
    let before = vm.heap.stats().allocated_objects;
    let failure =
        vm.time_format_date(0, &vec![121;4096], 0, None,
            &format::DateFormat::invariant());
    assert!(matches!(failure,Err(Trap::Error(Error::ResourceLimit(_)))));
    assert_eq!(before,vm.heap.stats().allocated_objects);
    assert!(vm.transient_roots.is_empty());
    assert_eq!(vm.time_format_date(0,&text("yyyy"),0,None,&format::DateFormat::invariant()).unwrap(),text("0001"));
}

#[test]
fn expanded_culture_patterns_charge_execution_work_before_formatting() {
    let mut vm =
        Runtime::with_config(RuntimeConfig {
                max_steps: Some(64),
                ..RuntimeConfig::default()
            });
    let mut info = format::DateFormat::invariant();
    info.long_date = vec![103;8192];
    let before = vm.heap.stats().allocated_objects;
    assert!(matches!(vm.time_format_date(0,&text("D"),0,None,&info),Err(Trap::Error(Error::ResourceLimit(_)))));
    assert_eq!(before,vm.heap.stats().allocated_objects);
    assert!(vm.transient_roots.is_empty());
}

#[test]
fn date_tryformat_spill_storage_obeys_array_limits_and_preserves_prefix() {
    let mut vm = Runtime::new();
    let mut limits = vm.heap.resource_limits().clone();
    limits.max_array_elements = Some(16);
    vm.heap.set_resource_limits(limits).unwrap();
    let pattern = text("'ok'yyyyyyyyyyyyyyyyyyyy");
    let before = vm.heap.stats().allocated_objects;
    let (prefix, result) =
        format::try_render(0, &pattern, 0, None,
            &format::DateFormat::invariant(), 2, false,
            |request|
                match request {
                    format::Request::Write(_, _) | format::Request::Refresh(_)
                        => Ok(0),
                    other => vm.date_format_request(other, false),
                });
    assert_eq!(prefix,text("ok"));
    assert!(matches!(result,Err(format::FormatFailure::Runtime(Error::ResourceLimit(_)))));
    assert_eq!(before,vm.heap.stats().allocated_objects);
    let mut utf8_info = format::DateFormat::invariant();
    utf8_info.time_separator = vec![0x4e2d; 8];
    let (prefix, result) = format::try_render(0, &text("'ok':"), 0, None,
        &utf8_info, 2, true, |request| match request {
            format::Request::Write(_, _) | format::Request::Refresh(_) => Ok(0),
            other => vm.date_format_request(other, false),
        });
    assert_eq!(prefix, text("ok"));
    assert!(matches!(result, Err(format::FormatFailure::Runtime(Error::ResourceLimit(_)))));
    assert_eq!(before, vm.heap.stats().allocated_objects);
    let (small, result) =
        format::try_render(0, &text("yyyy"), 0, None,
            &format::DateFormat::invariant(), 4, false,
            |request|
                match request {
                    format::Request::Write(_, _) | format::Request::Refresh(_)
                        => Ok(0),
                    other => vm.date_format_request(other, false),
                });
    assert!(matches!(result,Ok(Some(4))));
    assert_eq!(small,text("0001"));
}

#[test]
fn malformed_date_format_signatures_reject_without_creating_culture_state() {
    let mut vm = Runtime::new();
    let method =
        ExternalMethod {
            owner: vm.builtin_type("System.DateTime"),
            name: "ToString".into(),
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: vec![],
                return_type: TypeSig::String,
                calling_convention: 0,
                sentinel: None,
            },
        };
    let date = vm.time_value("System.DateTime", 0, 0, 0);
    for mode in 0..8 {
        let mut bad = method.clone();
        match mode {
            0 => bad.signature.return_type = TypeSig::I4,
            1 => bad.signature.explicit_this = true,
            2 => bad.signature.generic_arity = 1,
            3 => bad.signature.calling_convention = 5,
            4 => bad.signature.sentinel = Some(0),
            5 => bad.method_args.push(TypeHandle::builtin(8)),
            6 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
            _ => bad.signature.has_this = false,
        }
        let allocated = vm.heap.stats().allocated_objects;
        let statics = vm.statics.clone();
        assert!(matches!(vm.datetime_call(&bad,&[date.clone()],false),Err(Trap::Error(Error::Unsupported(_)))),"mode {mode}");
        assert_eq!(allocated,vm.heap.stats().allocated_objects);
        assert_eq!(statics,vm.statics);
        assert!(vm.transient_roots.is_empty());
    }
    let provider = vm.builtin_type("System.IFormatProvider");
    for malformed_parameter in [TypeSig::ValueType(provider.token), TypeSig::ValueType(14)] {
        let mut bad = method.clone();
        bad.signature.params = vec![malformed_parameter];
        let allocated = vm.heap.stats().allocated_objects;
        let statics = vm.statics.clone();
        assert!(matches!(vm.datetime_call(&bad, &[date.clone(), Value::Null], false),
            Err(Trap::Error(Error::Unsupported(_)))));
        assert_eq!(allocated, vm.heap.stats().allocated_objects);
        assert_eq!(statics, vm.statics);
        assert!(vm.transient_roots.is_empty());
    }
}

#[test]
fn calendar_date_constructors_reject_forged_shapes_before_receiver_mutation() {
    let mut vm = Runtime::new();
    let date_type = vm.builtin_type("System.DateTime");
    let calendar_type = vm.builtin_type("System.Globalization.Calendar");
    let kind_type = vm.builtin_type("System.DateTimeKind");
    let gregorian = vm.builtin_type("System.Globalization.GregorianCalendar");
    let calendar = Value::Object(vm.heap.allocate(ObjectData::Instance {
        ty: gregorian,
        fields: crate::value::FieldMap::new(),
    }).unwrap());
    let _calendar_root = vm.heap.root(calendar.as_object().unwrap()).unwrap();
    let initial = vm.time_value("System.DateTime", 0, 0, 0);
    let storage = vm.make_array(date_type.clone(), vec![initial.clone()]).unwrap();
    let _storage_root = vm.heap.root(storage).unwrap();
    let receiver = Value::ByRef(ManagedByRef::ArrayElement { array: storage, index: 0 });
    let mut parameters = vec![TypeSig::I4; 7];
    parameters.push(TypeSig::Class(calendar_type.token));
    parameters.push(TypeSig::ValueType(kind_type.token));
    let method = ExternalMethod {
        owner: date_type,
        name: ".ctor".into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            params: parameters,
            return_type: TypeSig::Void,
            calling_convention: 0,
            sentinel: None,
        },
    };
    let args = vec![receiver, Value::I32(2024), Value::I32(2), Value::I32(3),
        Value::I32(4), Value::I32(5), Value::I32(6), Value::I32(7), calendar, Value::I32(1)];
    for variation in 0..12 {
        let mut bad = method.clone();
        let mut arguments = args.clone();
        match variation {
            0 => bad.signature.has_this = false,
            1 => bad.signature.explicit_this = true,
            2 => bad.signature.calling_convention = 5,
            3 => bad.signature.sentinel = Some(0),
            4 => bad.signature.generic_arity = 1,
            5 => bad.method_args.push(TypeHandle::builtin(8)),
            6 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
            7 => bad.signature.return_type = TypeSig::I4,
            8 => bad.signature.params[7] = TypeSig::ValueType(calendar_type.token),
            9 => bad.signature.params[8] = TypeSig::Class(kind_type.token),
            10 => bad.signature.params[0] = TypeSig::Class(8),
            _ => { arguments.pop(); }
        }
        let allocated = vm.heap.stats().allocated_objects;
        let statics = vm.statics.clone();
        let thread_statics = vm.thread_statics.clone();
        let result = vm.datetime_call(&bad, &arguments, false);
        assert!(matches!(result, Err(Trap::Error(Error::Unsupported(_)))), "variation {variation}: {result:?}");
        assert_eq!(vm.array_elements(&Value::Object(storage)).unwrap(), vec![initial.clone()]);
        assert_eq!(allocated, vm.heap.stats().allocated_objects);
        assert_eq!(statics, vm.statics);
        assert_eq!(thread_statics, vm.thread_statics);
        assert!(vm.transient_roots.is_empty());
    }
    let mut no_address = args.clone();
    no_address[0] = initial.clone();
    let before = vm.thread_statics.clone();
    assert!(matches!(vm.datetime_call(&method, &no_address, false),
        Err(Trap::Error(Error::InvalidProgram(_)))));
    assert_eq!(before, vm.thread_statics);
    assert_eq!(vm.array_elements(&Value::Object(storage)).unwrap(), vec![initial]);
    vm.datetime_call(&method, &args, false).unwrap();
    let value = vm.array_elements(&Value::Object(storage)).unwrap().remove(0);
    let expected = date_ticks(2024, 2, 3).unwrap() + 4 * HOUR + 5 * MINUTE + 6 * SECOND + 70_000;
    assert_eq!(vm.time_get(&value, TICKS).unwrap(), expected);
    assert_eq!(vm.time_get(&value, KIND).unwrap(), 1);
    assert!(vm.transient_roots.is_empty());
}
