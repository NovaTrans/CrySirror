// SPDX-License-Identifier: MPL-2.0
use unity_clr::TypeHandle;
use unity_clr::value::ManagedByRef;
use unity_clr::{Runtime, Value};

const IMAGE: &[u8] = include_bytes!("../../tests/fixtures/ArrayBufferProfiles.exe.bytes");

fn check(vm: &mut Runtime, methods: &[&str]) {
    let asm = vm.load_assembly(IMAGE).unwrap();
    for &name in methods {
        let method = vm.find_method(asm, "ArrayBufferProfiles", name, 0).unwrap();
        assert_eq!(
            vm.invoke(method, &[]).unwrap(),
            Some(Value::I32(0)),
            "{name}"
        );
    }
}

#[test]
fn mono_and_core_buffer_and_boxed_array_assignments() {
    check(
        &mut Runtime::with_game_config(Default::default()),
        &["Transfers", "MonoSemantics"],
    );
    check(&mut Runtime::new(), &["Transfers", "CoreSemantics"]);
}

#[test]
#[ignore = "UNITY_MONO_DATA selects the original player's mscorlib"]
fn original_mscorlib_buffer_wrappers_execute_the_internal_calls() {
    let path =
        std::path::PathBuf::from(std::env::var_os("UNITY_MONO_DATA").expect("UNITY_MONO_DATA"))
            .join("Managed/mscorlib.dll");
    let mut vm = Runtime::with_game_config(Default::default());
    let corlib = vm.load_file(path).unwrap();
    vm.select_core_library_types(corlib, &["System.Buffer"])
        .unwrap();
    check(&mut vm, &["Transfers"]);
    // Call each internal MethodDef from the installed mscorlib with real
    // arrays, verifying their flat positions and FastCopy's fallback signal.
    let int = unity_clr::TypeHandle::builtin(8);
    let source = Value::Object(
        vm.new_array(
            int.clone(),
            vec![Value::I32(2), Value::I32(3), Value::I32(4)],
        )
        .unwrap(),
    );
    let _root = vm.root(source.as_object().unwrap()).unwrap();
    let dest = Value::Object(vm.new_array(int.clone(), vec![Value::I32(0); 3]).unwrap());
    let _root_dest = vm.root(dest.as_object().unwrap()).unwrap();
    let md = |name: &str, n: usize| vm.find_method(corlib, "System.Array", name, n).unwrap();
    let get = md("GetValueImpl", 1);
    let set = md("SetValueImpl", 2);
    let rank = md("GetRank", 0);
    let fast = md("FastCopy", 5);
    let clear = md("ClearInternal", 3);
    assert_eq!(
        vm.invoke(rank, std::slice::from_ref(&source)).unwrap(),
        Some(Value::I32(1))
    );
    let boxed = vm
        .invoke(get, &[source.clone(), Value::I32(2)])
        .unwrap()
        .unwrap();
    vm.invoke(set, &[source.clone(), boxed, Value::I32(0)])
        .unwrap();
    assert_eq!(vm.array_values(&source).unwrap()[0], Value::I32(4));
    let args = [
        source.clone(),
        Value::I32(0),
        dest.clone(),
        Value::I32(0),
        Value::I32(3),
    ];
    assert_eq!(vm.invoke(fast.clone(), &args).unwrap(), Some(Value::I32(1)));
    vm.invoke(clear, &[dest.clone(), Value::I32(1), Value::I32(1)])
        .unwrap();
    assert_eq!(
        vm.array_values(&dest).unwrap(),
        vec![Value::I32(4), Value::I32(0), Value::I32(4)]
    );
    let longer = Value::Object(
        vm.new_array(unity_clr::TypeHandle::builtin(10), vec![Value::I64(0); 3])
            .unwrap(),
    );
    assert_eq!(
        vm.invoke(
            fast,
            &[source, Value::I32(0), longer, Value::I32(0), Value::I32(1)]
        )
        .unwrap(),
        Some(Value::I32(0))
    );
}

#[test]
#[ignore = "UNITY_MONO_DATA selects the original player's mscorlib"]
fn original_mscorlib_array_table_and_layout() {
    let path = std::path::PathBuf::from(std::env::var_os("UNITY_MONO_DATA").unwrap())
        .join("Managed/mscorlib.dll");
    let mut vm = Runtime::with_game_config(Default::default());
    let lib = vm.load_file(path).unwrap();
    // Keep public Array calls on the game adapter while calling the actual
    // internal MethodDefs below, including EC's extra native Clone.
    vm.select_core_library_types(lib, &[]).unwrap();
    let ty = vm.find_type(lib, "System.Array").unwrap();
    let asm = vm.assembly(lib).unwrap();
    let natives = asm
        .type_def(ty.token)
        .unwrap()
        .methods
        .iter()
        .filter_map(|token| asm.method(*token).ok())
        .filter(|m| m.impl_flags & 0x1000 != 0)
        .map(|m| (m.name.clone(), unity_clr::MethodHandle::new(lib, m.token)))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut expected = vec![
        "ClearInternal",
        "CreateInstanceImpl",
        "FastCopy",
        "GetGenericValueImpl",
        "GetLength",
        "GetLowerBound",
        "GetRank",
        "GetValue",
        "GetValueImpl",
        "SetGenericValueImpl",
        "SetValue",
        "SetValueImpl",
    ];
    if natives.contains_key("Clone") {
        expected.push("Clone");
    }
    expected.sort_unstable();
    assert_eq!(
        natives.keys().map(String::as_str).collect::<Vec<_>>(),
        expected
    );
    let int = TypeHandle::builtin(8);
    let string = TypeHandle::builtin(14);
    let ints = |vm: &mut Runtime, ns: &[i32]| {
        Value::Object(
            vm.new_array(int.clone(), ns.iter().copied().map(Value::I32).collect())
                .unwrap(),
        )
    };
    let strs = Value::Object(vm.type_object(&string).unwrap());
    let lens = ints(&mut vm, &[2, 3]);
    let bounds = ints(&mut vm, &[-7, 9]);
    let grid = vm
        .invoke(
            natives["CreateInstanceImpl"].clone(),
            &[strs.clone(), lens.clone(), bounds],
        )
        .unwrap()
        .unwrap();
    let _grid_root = vm.root(grid.as_object().unwrap()).unwrap();
    let get = |vm: &mut Runtime, method: &str, a: &[Value]| {
        vm.invoke(natives[method].clone(), a).unwrap()
    };
    assert_eq!(
        get(&mut vm, "GetRank", std::slice::from_ref(&grid)),
        Some(Value::I32(2))
    );
    assert_eq!(
        get(&mut vm, "GetLength", &[grid.clone(), Value::I32(1)]),
        Some(Value::I32(3))
    );
    assert_eq!(
        get(&mut vm, "GetLowerBound", &[grid.clone(), Value::I32(0)]),
        Some(Value::I32(-7))
    );
    let indices = ints(&mut vm, &[-6, 10]);
    let word = Value::Object(vm.string("reference identity").unwrap());
    get(
        &mut vm,
        "SetValue",
        &[grid.clone(), word.clone(), indices.clone()],
    );
    assert_eq!(
        get(&mut vm, "GetValue", &[grid.clone(), indices.clone()]),
        Some(word.clone())
    );
    assert_eq!(vm.array_values(&grid).unwrap()[4], word);

    let vector_lengths = ints(&mut vm, &[6]);
    let vector = get(
        &mut vm,
        "CreateInstanceImpl",
        &[strs, vector_lengths, Value::Null],
    )
    .unwrap();
    let _vector_root = vm.root(vector.as_object().unwrap()).unwrap();
    let slot = Value::ByRef(ManagedByRef::ArrayElement {
        array: vector.as_object().unwrap(),
        index: 2,
    });
    let mut generic_get = natives["GetGenericValueImpl"].clone();
    generic_get.method_args.push(string.clone());
    vm.invoke(generic_get, &[grid.clone(), Value::I32(4), slot.clone()])
        .unwrap();
    assert_eq!(vm.array_values(&vector).unwrap()[2], word);
    let mut generic_set = natives["SetGenericValueImpl"].clone();
    generic_set.method_args.push(string);
    vm.invoke(generic_set, &[grid.clone(), Value::I32(1), slot])
        .unwrap();
    assert_eq!(vm.array_values(&grid).unwrap()[1], word);
    let mut int_get = natives["GetGenericValueImpl"].clone();
    int_get.method_args.push(int.clone());
    let int_source = ints(&mut vm, &[37, -3]);
    let int_dest = ints(&mut vm, &[0]);
    let int_slot = Value::ByRef(ManagedByRef::ArrayElement {
        array: int_dest.as_object().unwrap(),
        index: 0,
    });
    vm.invoke(int_get, &[int_source, Value::I32(1), int_slot])
        .unwrap();
    assert_eq!(vm.array_values(&int_dest).unwrap(), vec![Value::I32(-3)]);

    if natives.contains_key("Clone") {
        let clone = get(&mut vm, "Clone", std::slice::from_ref(&grid)).unwrap();
        assert_ne!(clone, grid);
        assert_eq!(
            get(&mut vm, "GetLowerBound", &[clone.clone(), Value::I32(1)]),
            Some(Value::I32(9))
        );
        assert_eq!(
            get(&mut vm, "GetValue", &[clone.clone(), indices.clone()]),
            Some(word.clone())
        );
        get(&mut vm, "SetValue", &[clone, Value::Null, indices.clone()]);
        assert_eq!(get(&mut vm, "GetValue", &[grid, indices]), Some(word));
    }
    println!(
        "{} original System.Array internal methods accounted for",
        natives.len()
    );
}
