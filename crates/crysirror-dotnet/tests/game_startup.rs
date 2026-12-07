// SPDX-License-Identifier: MPL-2.0
#![cfg(feature = "managed-runtime")]
use crysirror_dotnet::clr::{Runtime, RuntimeConfig, Value};

#[test]
fn game_domain_lock_and_typed_attribute_queries() {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let id = vm
        .load_assembly(include_bytes!("fixtures/StartupQueries.dll.bytes"))
        .unwrap();
    for (method, expected) in [
        ("LockAndRelease", 1),
        ("ReadAttribute", 27),
        ("ResourceSegment", 1),
        ("ReadTypeShape", 1),
    ] {
        assert_eq!(
            vm.invoke_static(id, "StartupQueries", method, &[]).unwrap(),
            Some(Value::I32(expected))
        );
    }
}

fn startup_query(method: &str) -> Option<Value> {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let id = vm.load_assembly(include_bytes!("fixtures/StartupQueries.dll.bytes")).unwrap();
    vm.invoke_static(id, "StartupQueries", method, &[]).unwrap()
}

#[test]
fn scalar_field_store_preserves_the_declared_cli_width() {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let byte = vm.define_image_byte(0).unwrap();
    let word = vm.define_scalar_field().unwrap();
    for (field, value, expected) in [(byte, -2, 254), (word, -2, -2), (byte, 0x12345678, 0x78), (word, 0x12345678, 0x12345678)] {
        let mut body = vec![0x02, 0x80]; // ldarg.0; stsfld; ldsfld; ret
        body.extend_from_slice(&field.to_le_bytes());
        body.push(0x7e);
        body.extend_from_slice(&field.to_le_bytes());
        body.push(0x2a);
        let method = vm.define_scalar_il(1, true, 1, body).unwrap();
        assert_eq!(vm.invoke(method, &[Value::I32(value)]).unwrap(), Some(Value::I32(expected)));
    }
}

#[test]
fn original_game_version_fields_and_sorted_dictionary_constraints() {
    assert_eq!(startup_query("GameSystemVersion"), Some(Value::I32(1)));
    assert_eq!(startup_query("SortedDictionaryContracts"), Some(Value::I32(1)));
}

#[test]
fn boxed_enum_keys_compare_exact_types_and_all_underlying_bits() {
    assert_eq!(startup_query("BoxedEnumKeys"), Some(Value::I32(1)));
}

#[test]
fn translated_and_managed_domain_calls_share_gc_roots_and_exact_timespan_boxes() -> anyhow::Result<()> {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let fixture = vm.load_assembly(include_bytes!("fixtures/StartupQueries.dll.bytes"))?;
    assert_eq!(vm.invoke_static(fixture, "StartupQueries", "CurrentDomain", &[])?, Some(vm.current_app_domain()?));
    let slot = "regex default timeout";
    assert_eq!(vm.app_domain_value(slot)?, Value::Null);
    let ticks = vm.boxed_timespan_ticks(-10_000)?;
    vm.set_app_domain_value(slot, ticks.clone())?;
    vm.collect_garbage()?;
    let key = Value::Object(vm.string(slot)?);
    let received = vm.invoke_static(fixture, "StartupQueries", "ReadDomainValue", std::slice::from_ref(&key))?.unwrap();
    assert_eq!(received, ticks);
    assert_eq!(vm.unbox_timespan_ticks(&received)?, Some(-10_000));
    let mut other = Runtime::with_game_config(RuntimeConfig::default());
    assert_eq!(other.app_domain_value(slot)?, Value::Null);
    let foreign = other.boxed_timespan_ticks(1)?;
    assert!(vm.set_app_domain_value(slot, foreign.clone()).is_err());
    assert!(vm.unbox_timespan_ticks(&foreign).is_err());
    assert_eq!(vm.app_domain_value(slot)?, ticks);
    let word = Value::Object(vm.string("unboxed text")?);
    vm.invoke_static(fixture, "StartupQueries", "WriteDomainValue", &[key.clone(), word.clone()])?;
    assert_eq!(vm.app_domain_value(slot)?, word);
    assert_eq!(vm.unbox_timespan_ticks(&word)?, None);
    vm.invoke_static(fixture, "StartupQueries", "WriteDomainValue", &[key, Value::Null])?;
    assert_eq!(vm.app_domain_value(slot)?, Value::Null);
    for tick in [0, i64::MIN, i64::MAX] {
        let boxed = vm.boxed_timespan_ticks(tick)?;
        assert_eq!(vm.unbox_timespan_ticks(&boxed)?, Some(tick));
    }
    Ok(())
}

#[test]
fn translated_exceptions_keep_identity_and_parameter_across_managed_reentry() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::runtime::MethodKey;
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let fixture = vm.load_assembly(include_bytes!("fixtures/StartupQueries.dll.bytes"))?;
    let inner = vm.find_method(fixture, "StartupQueries", "InnerFault", 1)?;
    vm.bind(MethodKey::new("StartupQueries", "TranslatedFault", &["System.Int32"], true), |vm, args| {
        Err(if args[0] == Value::I32(0) { vm.argument_out_of_range_error("timeout") }
            else { vm.invalid_cast_error("expected a TimeSpan") })
    });
    vm.bind(MethodKey::new("StartupQueries", "Reenter", &["System.Int32"], true), move |vm, args| {
        let result = vm.invoke_preserving_exception(inner.clone(), args);
        vm.collect_garbage()?;
        result
    });
    for (kind, expected) in [(0, "timeout"), (1, "expected a TimeSpan")] {
        let value = vm.invoke_static(fixture, "StartupQueries", "CatchReentered", &[Value::I32(kind)])?.unwrap();
        assert_eq!(vm.string_value(&value)?, expected.encode_utf16().collect::<Vec<_>>());
    }
    Ok(())
}

#[test]
fn game_tables_concatenation_and_open_generic_descriptors() {
    for method in ["CompositeStrings", "RectangularTable", "GenericDescriptors", "OrderedFormattersAndSearch"] {
        assert_eq!(startup_query(method), Some(Value::I32(1)), "{method}");
    }
}

#[test]
fn any_stops_at_the_first_match_and_disposes_on_return_or_exception() {
    assert_eq!(startup_query("PredicateAny"), Some(Value::I32(1)));
}

#[test]
fn empty_arrays_are_typed_domain_local_singletons_rooted_across_collection() {
    use crysirror_dotnet::clr::{TypeHandle, heap::ObjectData};
    let load = |vm: &mut Runtime| vm.load_assembly(include_bytes!("fixtures/StartupQueries.dll.bytes")).unwrap();
    let empty = |vm: &mut Runtime, assembly, name| vm.invoke_static(assembly, "StartupQueries", name, &[])
        .unwrap().unwrap().as_object().unwrap();
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let id = load(&mut vm);
    let strings = empty(&mut vm, id, "EmptyStrings");
    let integers = empty(&mut vm, id, "EmptyInts");
    vm.collect_garbage().unwrap();
    assert_eq!(empty(&mut vm, id, "EmptyStrings"), strings);
    assert_ne!(strings, integers);
    for (reference, ty) in [(strings, TypeHandle::builtin(14)), (integers, TypeHandle::builtin(8))] {
        let ObjectData::Array { element_type, lengths, lower_bounds, elements } = vm.heap.get(reference).unwrap()
            else { panic!("expected a managed vector") };
        assert_eq!(element_type, &ty);
        assert_eq!(lengths, &[0]);
        assert_eq!(lower_bounds, &[0]);
        assert!(elements.is_empty());
    }
    let mut other = Runtime::with_game_config(RuntimeConfig::default());
    let other_id = load(&mut other);
    assert_ne!(empty(&mut other, other_id, "EmptyStrings"), strings);
}

#[test]
#[ignore = "requires UNITY_EMOTION_MANAGED and UNITY_KOIKATU_MANAGED"]
fn installed_bundle_pack_and_sirenix_open_interface_search() -> anyhow::Result<()> {
    use std::{env, fs, path::PathBuf};
    let installed = |env_key: &str, name: &str| -> anyhow::Result<Vec<u8>> {
        Ok(fs::read(PathBuf::from(env::var(env_key)?).join(name))?)
    };
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let fixture = vm.load_assembly(include_bytes!("fixtures/StartupQueries.dll.bytes"))?;
    for dependency in ["UnityEngine.CoreModule.dll", "UnityEngine.AssetBundleModule.dll", "IL.dll"] {
        vm.load_assembly(&installed("UNITY_EMOTION_MANAGED", dependency)?)?;
    }
    let game = vm.load_assembly(&installed("UNITY_EMOTION_MANAGED", "Assembly-CSharp.dll")?)?;
    let bundle = "AssetBundleManager+BundlePack";
    let ty = vm.find_type(game, bundle)?;
    let constructor = vm.find_method(game, bundle, ".ctor", 0)?;
    let array = vm.invoke_static(fixture, "StartupQueries", "EmptyStrings", &[])?.unwrap();
    let pack = vm.new_object(&ty)?;
    vm.invoke(constructor, &[Value::Object(pack)])?;
    assert_eq!(vm.get_field(pack, "m_Variants")?, array);
    assert_ne!(vm.get_field(pack, "m_Dependencies")?, Value::Null);

    let manager = vm.find_type(game, "Manager.GameSystem")?;
    let constructor = vm.find_method(game, "Manager.GameSystem", ".ctor", 0)?;
    let manager = vm.new_object(&manager)?;
    vm.invoke(constructor, &[Value::Object(manager)])?;
    let table = vm.get_field(manager, "packageNameTbl")?.as_object()?;
    let crysirror_dotnet::clr::heap::ObjectData::Array { lengths, elements, .. } = vm.heap.get(table)?
        else { panic!("missing initialized package names") };
    assert_eq!(lengths, &[4, 3]);
    assert_eq!(vm.string_value(&elements[5])?, "Free".encode_utf16().collect::<Vec<_>>());

    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let fixture = vm.load_assembly(include_bytes!("fixtures/StartupQueries.dll.bytes"))?;
    let api = vm.load_assembly(&installed("UNITY_KOIKATU_MANAGED", "Sirenix.Utilities.dll")?)?;
    let definition = vm.invoke_static(fixture, "StartupQueries", "EnumerableDefinition", &[])?.unwrap();
    for (method, expected) in [("ListType", 1), ("OrdinalType", 0)] {
        let ty = vm.invoke_static(fixture, "StartupQueries", method, &[])?.unwrap();
        assert_eq!(vm.invoke_static(api, "Sirenix.Utilities.TypeExtensions", "ImplementsOpenGenericInterface",
            &[ty, definition.clone()])?, Some(Value::I32(expected)));
    }
    for (path, expected) in [
        ("UNITY_EMOTION_MANAGED", [371857150, 1093630535, 1093630535, 922556455]),
        ("UNITY_KOIKATU_MANAGED", [0, 3105, 2984004, 38900173]),
    ] {
        let mut vm = Runtime::with_game_config(RuntimeConfig::default());
        vm.load_assembly(&installed(path, "mscorlib.dll")?)?;
        let fixture = vm.load_assembly(include_bytes!("fixtures/StartupQueries.dll.bytes"))?;
        for (word, expected) in ["", "ab", "ab\0c", "雪😀"].into_iter().zip(expected) {
            let word = Value::Object(vm.string(word)?);
            for method in ["OriginalStringHash", "OriginalComparerHash"] {
                assert_eq!(vm.invoke_static(fixture, "StartupQueries", method, std::slice::from_ref(&word))?, Some(Value::I32(expected)), "{method}");
            }
        }
    }
    Ok(())
}

#[test]
fn game_domain_parses_versions_and_compares_resource_paths() {
    assert_eq!(startup_query("StartupStrings"), Some(Value::I32(1)));
}

#[test]
fn game_domain_materializes_formatter_queries_and_builds_text() {
    assert_eq!(startup_query("FormatterQueries"), Some(Value::I32(1)));
    assert_eq!(startup_query("FormatComposite"), Some(Value::I32(1)));
}

#[test]
fn game_domain_queries_manifest_paths_and_formatter_types() {
    assert_eq!(startup_query("StartupManifest"), Some(Value::I32(1)));
}

#[test]
#[ignore = "requires UNITY_GUID_MANAGED or UNITY_EMOTION_MANAGED with the shipped YS_Assist"]
fn installed_game_uuid_generator_emits_distinct_canonical_v4_values() -> anyhow::Result<()> {
    use std::{collections::HashSet, env, fs, path::PathBuf};
    let directory = PathBuf::from(env::var("UNITY_GUID_MANAGED").or_else(|_| env::var("UNITY_EMOTION_MANAGED"))?);
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let mut owner = None;
    for name in ["IL.dll", "Assembly-CSharp.dll"] {
        let path = directory.join(name);
        if path.try_exists()? {
            let id = vm.load_assembly(&fs::read(path)?)?;
            if vm.assembly(id)?.types.iter().any(|ty| ty.namespace.is_empty() && ty.name == "YS_Assist") {
                owner = Some(id);
                break;
            }
        }
    }
    let assembly = owner.ok_or_else(|| anyhow::anyhow!("YS_Assist missing from original game assemblies"))?;
    let mut generated = HashSet::new();
    for _ in 0..32 {
        let value = vm.invoke_static(assembly, "YS_Assist", "CreateUUID", &[])?.unwrap();
        let text = String::from_utf16(&vm.string_value(&value)?)?;
        let raw = text.as_bytes();
        assert_eq!(raw.len(), 36);
        for (offset, &byte) in raw.iter().enumerate() {
            if [8, 13, 18, 23].contains(&offset) {
                assert_eq!(byte, b'-');
            } else {
                assert!(byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
            }
        }
        assert_eq!(raw[14], b'4');
        assert!(matches!(raw[19], b'8' | b'9' | b'a' | b'b'));
        assert!(generated.insert(text));
    }
    let mut passwords = HashSet::new();
    for length in [0, 1, 16, 16, 32] {
        let value = vm.invoke_static(assembly, "YS_Assist", "GeneratePassword62", &[Value::I32(length)])?.unwrap();
        let text = String::from_utf16(&vm.string_value(&value)?)?;
        assert_eq!(text.len(), length as usize);
        assert!(text.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert!(passwords.insert(text));
    }
    Ok(())
}

#[test]
fn formatter_discovery_reads_inherited_interfaces_and_assembly_display_names() {
    assert_eq!(startup_query("RegisteredTypeNames"), Some(Value::I32(1)));
}

#[test]
fn game_domain_compares_native_handles_without_dereferencing_them() {
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let id = vm.load_assembly(include_bytes!("fixtures/StartupQueries.dll.bytes")).unwrap();
    for (a, b, bits) in [(0, 0, 1), (0, -1, 2), (-1, -1, 5), (-1, 0, 6)] {
        assert_eq!(vm.invoke_static(id, "StartupQueries", "CompareHandles",
            &[Value::NativeInt(a), Value::NativeInt(b)]).unwrap(), Some(Value::I32(bits)));
    }
}
