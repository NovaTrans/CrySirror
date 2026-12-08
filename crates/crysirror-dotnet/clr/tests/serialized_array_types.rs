// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

const IMAGE: &[u8] = include_bytes!("../../tests/fixtures/SerializedArrayTypes.exe.bytes");

fn check(vm: &mut Runtime) {
    let asm = vm.load_assembly(IMAGE).unwrap();
    let value = vm
        .invoke_static(asm, "SerializedArrayTypes", "Main", &[])
        .unwrap();
    assert_eq!(value, Some(Value::I32(0)));
}

#[test]
fn serialized_type_names_preserve_vector_and_array_identity() {
    check(&mut Runtime::new());
}

#[test]
#[ignore = "UNITY_MONO_DATA selects the retail core library"]
fn short_core_names_bind_to_selected_player_with_other_reference_versions() {
    let data = std::path::PathBuf::from(std::env::var_os("UNITY_MONO_DATA").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_file(data.join("Managed/mscorlib.dll")).unwrap();
    vm.select_core_library_types(core, &[]).unwrap();
    check(&mut vm);
}
