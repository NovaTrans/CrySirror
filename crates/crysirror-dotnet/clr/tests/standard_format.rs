// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};
#[test]
fn standard_format_matches_coreclr() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/StandardFormatProbe.dll.bytes"
            ))
            .unwrap();
        assert_eq!(
            vm.invoke_static(asm, "StandardFormatProbe", "Main", &[])
                .unwrap(),
            Some(Value::I32(0))
        );
    }
}
