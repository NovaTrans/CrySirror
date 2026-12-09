// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

#[test]
fn path_constructor_checks_before_truncation_and_preserves_async_flag_after_close() {
    let mut vm = Runtime::new();
    let asm = vm
        .load_assembly(include_bytes!(
            "../../tests/fixtures/FileStreamMode.exe.bytes"
        ))
        .unwrap();
    let path = std::env::temp_dir().join(format!("crys-stream-probe-{}", std::process::id()));
    let name = Value::Object(vm.string(path.to_str().unwrap()).unwrap());
    let result = vm.invoke_static(asm, "FileStreamMode", "Probe", &[name, Value::I32(0)]);
    let async_path = Value::Object(vm.string(path.to_str().unwrap()).unwrap());
    let async_result = vm.invoke_static(asm, "FileStreamMode", "AsyncRoundTrip", &[async_path]);
    let _ = std::fs::remove_file(path);
    assert_eq!(result.unwrap(), Some(Value::I32(0)));
    assert_eq!(async_result.unwrap(), Some(Value::I32(0)));
}
