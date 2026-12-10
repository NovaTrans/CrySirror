// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn ascii_spans_transcode_trim_compare_and_reject_overlap_like_coreclr() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/AsciiProbe.dll.bytes"
            ))
            .unwrap();
        assert_eq!(
            vm.invoke_static(asm, "AsciiProbe", "Run", &[]).unwrap(),
            Some(Value::I32(0))
        );
    }
}
