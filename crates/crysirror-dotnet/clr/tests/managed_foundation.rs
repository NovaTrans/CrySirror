// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/ManagedFoundation.dll.bytes");

fn domain(embedded: bool) -> unity_clr::Result<(Runtime, usize)> {
    let mut vm = if embedded {
        Runtime::with_game_config(Default::default())
    } else {
        Runtime::new()
    };
    let id = vm.load_assembly(FIXTURE)?;
    Ok((vm, id))
}

fn check(name: &str, args: &[Value]) {
    for embedded in [false, true] {
        let (mut vm, id) = domain(embedded).unwrap();
        let method = vm
            .find_method(id, "ManagedFoundation", name, args.len())
            .unwrap();
        let result = vm.invoke(method, args);
        assert_eq!(
            result.unwrap_or_else(|error| panic!("{name}, embedded={embedded}: {error}")),
            Some(Value::I32(0)),
            "{name}, embedded={embedded}"
        );
    }
}

#[test]
fn cancellation_callback_preserves_original_exception_token() {
    check("CanceledCallbackToken", &[]);
}
#[test]
fn weak_target_lifetime() {
    check("WeakTargets", &[]);
    for embedded in [false, true] {
        let (mut vm, id) = domain(embedded).unwrap();
        let make = vm
            .find_method(id, "ManagedFoundation", "UnrootedTarget", 0)
            .unwrap();
        let alive = vm.find_method(id, "ManagedFoundation", "Alive", 1).unwrap();
        let weak = vm.invoke(make, &[]).unwrap().unwrap();
        let _root = vm.root(weak.as_object().unwrap()).unwrap();
        vm.collect_garbage().unwrap();
        assert_eq!(vm.invoke(alive, &[weak]).unwrap(), Some(Value::I32(0)));
    }
}
#[test]
fn weak_table_identity_and_removal() {
    check("WeakTable", &[]);
}
#[test]
fn packed_bit_storage_and_bounds() {
    check("Bits", &[]);
}
#[test]
fn endian_and_base64_contracts() {
    check("Binary", &[]);
}
#[test]
fn normalized_text_and_typed_tuple() {
    check("TextTuple", &[]);
}
#[test]
fn decimal_and_timespan_overflow() {
    check("Values", &[Value::I32(7)]);
}
#[test]
fn domain_collection_count() {
    check("Collection", &[]);
}

#[test]
fn utf8_strict_fallback() {
    check("Encodings", &[]);
}

#[test]
fn ordered_sets_and_maps() {
    check("Ordered", &[]);
}

#[test]
fn overlapping_array_operations() {
    check("Arrays", &[]);
}

/// Load the profile metadata too, so identity resolution is covered
/// independently of the runtime's built-in facade types.
#[test]
#[ignore = "set CLR_REFERENCE_PROFILE to a Mono runtime profile directory"]
fn foundation_with_installed_profile_metadata() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::PathBuf::from(std::env::var("CLR_REFERENCE_PROFILE")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for library in ["mscorlib.dll", "System.dll", "System.Core.dll"] {
        vm.load_assembly(&std::fs::read(dir.join(library))?)?;
    }
    let assembly = vm.load_assembly(FIXTURE)?;
    for name in [
        "NullableValues",
        "Streams",
        "WeakTargets",
        "WeakTable",
        "Bits",
        "Binary",
        "TextTuple",
        "Collection",
        "Encodings",
        "Ordered",
        "Arrays",
        "Values",
    ] {
        let args: &[Value] = if name == "Values" {
            &[Value::I32(7)]
        } else {
            &[]
        };
        let method = vm.find_method(assembly, "ManagedFoundation", name, args.len())?;
        let result = vm
            .invoke(method, args)
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(result, Some(Value::I32(0)), "{name}");
    }
    Ok(())
}

#[test]
fn memory_stream_ranges_and_lifetime() {
    check("Streams", &[]);
}

#[test]
fn stream_allocation_limit_preserves_published_capacity() -> unity_clr::Result<()> {
    for embedded in [false, true] {
        let (mut vm, id) = domain(embedded)?;
        let mut limits = vm.resource_limits();
        limits.heap.max_array_elements = Some(32);
        vm.set_resource_limits(limits)?;
        let create = vm.find_method(id, "ManagedFoundation", "Buffer", 1)?;
        let resize = vm.find_method(id, "ManagedFoundation", "Resize", 2)?;
        let size = vm.find_method(id, "ManagedFoundation", "Capacity", 1)?;
        assert!(matches!(
            vm.invoke(create.clone(), &[Value::I32(33)]),
            Err(unity_clr::Error::ResourceLimit(_))
        ));
        let stream = vm.invoke(create, &[Value::I32(32)])?.unwrap();
        let _root = vm.root(stream.as_object()?)?;
        assert!(matches!(
            vm.invoke(resize, &[stream.clone(), Value::I32(33)]),
            Err(unity_clr::Error::ResourceLimit(_))
        ));
        assert_eq!(vm.invoke(size, &[stream])?, Some(Value::I32(32)));
    }
    Ok(())
}

#[test]
fn nullable_values_boxing_order_and_type_identity() {
    check("NullableValues", &[]);
}


#[test]
fn callback_with_an_unsupported_child_runs_once() {
    let (mut vm, id) = domain(true).unwrap();
    let error = vm.invoke_static(id, "ManagedFoundation", "RunUnsupportedCallback", &[]).unwrap_err();
    assert!(error.to_string().contains("System.Diagnostics.Process::GetProcesses"), "{error}");
    let count = vm.invoke_static(id, "ManagedFoundation", "CallbackCount", &[]).unwrap();
    assert_eq!(count, Some(Value::I32(1)));
}

#[test]
fn composite_format_uses_captured_text() {
    check("FormatCapture", &[]);
}

#[test]
fn rounding_specified_decimal_digits_preserves_ties_and_throws_on_invalid_precision() {
    check("RoundedDigits", &[]);
}

#[test]
fn managed_exception_hresult_and_custom_number_patterns() {
    check("ExceptionAndCustomNumbers", &[]);
}

#[test]
fn type_get_type_resolves_managed_names_and_preserves_the_failure_policy() {
    check("NamedTypeResolution", &[]);
}

#[test]
fn serialized_listener_resolves_private_overload_and_invokes_the_bound_receiver() {
    check("SerializedListener", &[]);
}
