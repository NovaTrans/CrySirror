// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn buffer_operations_match_coreclr() {
    let image = include_bytes!("../../tests/fixtures/Base64Buffers.dll.bytes");
    for mut vm in [
        Runtime::new(),
        Runtime::with_game_config(Default::default()),
    ] {
        let asm = vm.load_assembly(image).unwrap();
        for (name, expected) in [
            ("Encode", 2072399074072055894),
            ("Validate", 8944492138152317279),
            ("Decode", -4810369745115305011),
            ("Lengths", -7986214596292477094),
            ("Random", 408235053017087972),
            ("RandomPrefix", -5593355946825053681),
        ] {
            let result = vm.invoke_static(asm, "Base64Buffers", name, &[]).unwrap();
            assert_eq!(result, Some(Value::I64(expected)), "{name}");
        }
    }
}
