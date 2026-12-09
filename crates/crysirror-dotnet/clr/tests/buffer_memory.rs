// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, Value};

const IMAGE: &[u8] = include_bytes!("../../tests/fixtures/BufferMemory.exe.bytes");

fn exercise(vm: &mut Runtime, methods: [&str; 2]) {
    let assembly = vm.load_assembly(IMAGE).unwrap();
    for name in methods.into_iter().chain(["Offsets"]) {
        assert_eq!(
            vm.invoke_static(assembly, "BufferMemory", name, &[])
                .unwrap(),
            Some(Value::I32(0)),
            "{name}"
        );
    }
}

#[test]
fn unmanaged_and_pinned_overlap_match_coreclr_and_mono() {
    exercise(&mut Runtime::new(), ["Run", "Pinned"]);
    exercise(
        &mut Runtime::with_game_config(Default::default()),
        ["Run", "Pinned"],
    );
}

#[test]
#[ignore = "requires UNITY_MONO_DATA for the original player mscorlib"]
fn installed_player_buffer_memory() {
    let path = std::path::PathBuf::from(std::env::var_os("UNITY_MONO_DATA").unwrap())
        .join("Managed/mscorlib.dll");
    let mut vm = Runtime::with_game_config(Default::default());
    let corlib = vm.load_file(path).unwrap();
    vm.select_core_library_types(
        corlib,
        &[
            "System.Buffer",
            "System.ThrowHelper",
            "System.ExceptionArgument",
            "System.ExceptionResource",
        ],
    )
    .unwrap();
    // These retail Mono builds execute their forward-copy memcpy1 CIL.
    exercise(&mut vm, ["InstalledRun", "InstalledPinned"]);
}
