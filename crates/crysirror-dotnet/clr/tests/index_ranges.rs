// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn indices_and_ranges_match_coreclr() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let assembly = vm
            .load_assembly(include_bytes!("../../tests/fixtures/IndexRanges.dll.bytes"))
            .unwrap();
        for method in ["Identity", "Boundaries"] {
            let result = vm
                .invoke_static(assembly, "IndexRanges", method, &[])
                .unwrap();
            assert_eq!(result, Some(Value::I32(0)), "{method}");
        }
    }
}
