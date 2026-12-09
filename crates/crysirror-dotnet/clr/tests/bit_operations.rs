// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn bit_operations_match_coreclr_for_every_public_overload() {
    // The 32-bit oracle substitutes UInt32/Int32 for native integers in CoreCLR.
    let expected = if usize::BITS == 32 {
        -5166004184337697613
    } else {
        -4993490669462051229
    };
    let image = include_bytes!("../../tests/fixtures/BitOperationsProbe.dll.bytes");
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm.load_assembly(image).unwrap();
        let value = vm
            .invoke_static(asm, "BitOperationsProbe", "Sample", &[])
            .unwrap();
        assert_eq!(value, Some(Value::I64(expected)));
    }
}
