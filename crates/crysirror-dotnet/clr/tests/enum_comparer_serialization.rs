// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn enum_comparer_serialization_matches_mono_and_coreclr() {
    let image = include_bytes!("../../tests/fixtures/EnumComparerSerialization.exe.bytes");
    for mut vm in [Runtime::new(), Runtime::with_game_config(Default::default())] {
        let asm = vm.load_assembly(image).unwrap();
        let value = vm.invoke_static(asm, "EnumComparerSerialization", "Main", &[]).unwrap();
        assert_eq!(value, Some(Value::I32(0)));
    }
}
