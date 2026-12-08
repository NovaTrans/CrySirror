// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};
#[test]
fn marshal_layout_matches_formatted_structs_offsets_and_coreclr_errors() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/MarshalLayouts.dll.bytes"
            ))
            .unwrap();
        for (name, expected) in [
            ("Sizes", Value::I64(5399715348736361329)),
            ("Offsets", Value::I64(3478338486184715811)),
            ("Errors", Value::I32(31)),
        ] {
            assert_eq!(
                vm.invoke_static(asm, "MarshalLayouts", name, &[]).unwrap(),
                Some(expected),
                "{name}"
            );
        }
    }
}

#[test]
fn fixed_fields_match_coreclr_width_alignment_and_zero_length_errors() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/FixedFieldSizes.exe.bytes"
            ))
            .unwrap();
        let result = vm
            .invoke_static(asm, "FixedFieldSizes", "Run", &[])
            .unwrap()
            .unwrap();
        assert_eq!(
            vm.array_values(&result).unwrap(),
            [134001132, 10002008, 22002020, 20004016, 264002262, -1, -1].map(Value::I32)
        );
    }
}
