// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn exclusive_and_replacing_file_moves_match_original_guest_images() {
    for (name, image) in [
        (
            "FileMove",
            include_bytes!("../../tests/fixtures/FileMove.exe.bytes").as_slice(),
        ),
        (
            "FileReplace",
            include_bytes!("../../tests/fixtures/FileReplace.dll.bytes").as_slice(),
        ),
    ] {
        let dir = std::env::temp_dir().join(format!("crys-move-{}-{}", name, std::process::id()));
        let mut vm = Runtime::new();
        let asm = vm.load_assembly(image).unwrap();
        let arg = Value::Object(vm.string(dir.to_str().unwrap()).unwrap());
        let result = vm.invoke_static(asm, name, "Run", &[arg]);
        if dir.is_dir() {
            std::fs::remove_dir_all(dir).unwrap();
        }
        assert_eq!(result.unwrap(), Some(Value::I32(0)), "{name}");
    }
}
