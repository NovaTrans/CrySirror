// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn net8_half_bit_converter_matches_coreclr_in_both_host_policies() {
    let image = include_bytes!("../../tests/fixtures/HalfBitConverter.dll.bytes");
    for (policy, mut vm) in [
        ("standalone", Runtime::new()),
        ("embedded", Runtime::with_game_config(Default::default())),
    ] {
        let asm = vm.load_assembly(image).unwrap();
        for name in ["AllPatterns", "Buffers", "Exceptions"] {
            let result = vm.invoke_static(asm, "HalfBitConverter", name, &[]);
            assert_eq!(
                result.unwrap_or_else(|e| panic!("{policy} {name}: {e}")),
                Some(Value::I32(0)),
                "{policy} {name}"
            );
        }
    }
}

#[test]
fn bit_converter_scalars_match_coreclr_in_both_host_policies() {
    let image = include_bytes!("../../tests/fixtures/BitConverterScalars.dll.bytes");
    for mut vm in [Runtime::new(), Runtime::with_game_config(Default::default())] {
        let asm = vm.load_assembly(image).unwrap();
        let result = vm.invoke_static(asm, "BitConverterScalars", "Main", &[]).unwrap();
        assert_eq!(result, Some(Value::I32(0)));
    }
}
