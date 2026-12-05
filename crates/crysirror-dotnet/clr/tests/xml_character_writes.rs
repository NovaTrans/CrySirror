// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn original_xml_writer_calls_preserve_attribute_entities_and_validate_slices() {
    let fixture = include_bytes!("../../tests/fixtures/XmlCharacterWrites.exe.bytes");
    for mut vm in [Runtime::new(), Runtime::with_game_config(Default::default())] {
        let asm = vm.load_assembly(fixture).unwrap();
        for name in ["MixedAttribute", "InvalidSlice", "NamespaceEntity"] {
            let method = vm.find_method(asm, "XmlCharacterWrites", name, 0).unwrap();
            assert_eq!(vm.invoke(method, &[]).unwrap(), Some(Value::I32(0)), "{name}");
        }
    }
}
