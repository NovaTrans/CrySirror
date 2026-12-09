// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn hash_code_callbacks_struct_copies_combine_and_unaligned_bytes_match_coreclr() {
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/HashCodeProbe.dll.bytes"
            ))
            .unwrap();
        assert_eq!(
            vm.invoke_static(asm, "HashCodeProbe", "Run", &[]).unwrap(),
            Some(Value::I32(0))
        );
    }
}
