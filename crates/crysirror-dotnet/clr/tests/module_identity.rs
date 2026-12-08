// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};
#[test]
fn original_module_id_survives_both_reflection_paths() {
    let expected = [
        120, 71, 16, 230, 222, 131, 42, 78, 190, 49, 148, 45, 251, 52, 4, 166,
    ];
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/ModuleIdentity.dll.bytes"
            ))
            .unwrap();
        assert_eq!(vm.assembly(asm).unwrap().module_version_id, expected);
        for (index, byte) in expected.into_iter().enumerate() {
            assert_eq!(
                vm.invoke_static(asm, "ModuleIdentity", "Read", &[Value::I32(index as i32)])
                    .unwrap(),
                Some(Value::I32(i32::from(byte)))
            );
        }
    }
}
