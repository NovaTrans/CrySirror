// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn guid_utf8_matches_original_formats_outputs_and_exceptions() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!("../../tests/fixtures/Utf8Guid.dll.bytes"))
            .unwrap();
        for (name, expected) in [
            ("Formats", -7164235589942841947),
            ("Parses", 6727866042053780370),
        ] {
            assert_eq!(
                vm.invoke_static(asm, "Utf8Guid", name, &[]).unwrap(),
                Some(Value::I64(expected)),
                "{name}"
            );
        }
    }
}
