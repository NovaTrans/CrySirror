// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn utf8_utf16_incremental_counts_statuses_and_written_units_match_coreclr() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/UtfTranscoding.dll.bytes"
            ))
            .unwrap();
        assert_eq!(
            vm.invoke_static(asm, "UtfTranscoding", "Run", &[]).unwrap(),
            Some(Value::I64(-4736161705300205223))
        );
    }
}
