// SPDX-License-Identifier: MPL-2.0
#![cfg(feature = "managed-runtime")]
use crysirror_dotnet::clr::{Runtime, RuntimeConfig, Value};

#[test]
#[ignore = "requires MONO35_FRAMEWORK_DIR containing the installed System.Core.dll"]
fn serialized_type_uses_the_exact_guest_assembly_definition() {
    let directory = std::path::PathBuf::from(std::env::var_os("MONO35_FRAMEWORK_DIR").unwrap());
    let core = std::fs::read(directory.join("System.Core.dll")).unwrap();
    let query = |definition: Option<&[u8]>| {
        let mut runtime = Runtime::with_game_config(RuntimeConfig::default());
        let probe =
            runtime.load_assembly(include_bytes!("fixtures/SerializedFrameworkType.dll.bytes"))?;
        if let Some(image) = definition {
            runtime.load_assembly(image)?;
        }
        runtime.invoke_static(probe, "SerializedFrameworkType", "Matches", &[])
    };
    assert_eq!(query(Some(&core)).unwrap(), Some(Value::I32(1)));
    let mut missing_definition = core;
    let original = b"\0HashSet`1\0";
    let position = missing_definition
        .windows(original.len())
        .position(|s| s == original)
        .unwrap();
    missing_definition[position + 1] = b'M';
    for definition in [None, Some(missing_definition.as_slice())] {
        let error = query(definition).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("serialized intrinsic type System.Collections.Generic.HashSet"),
            "{error}"
        );
    }
}
