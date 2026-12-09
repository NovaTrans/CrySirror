// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn binary_primitives_match_coreclr() {
    let image = include_bytes!("../../tests/fixtures/BinaryPrimitivesProbe.dll.bytes");
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm.load_assembly(image).unwrap();
        let result = vm
            .invoke_static(asm, "BinaryPrimitivesProbe", "Main", &[])
            .unwrap();
        assert_eq!(result, Some(Value::I32(0)));
    }
}
