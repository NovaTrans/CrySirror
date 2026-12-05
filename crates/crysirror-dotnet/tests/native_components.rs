// SPDX-License-Identifier: MPL-2.0
#![cfg(feature = "managed-runtime")]
use crysirror_dotnet::clr::{Runtime, Value, runtime::native_components::ONI_PARTICLE_PHASES};

#[test]
fn managed_imports_use_the_module_symbol_and_scalar_abi() {
    let mut vm = Runtime::with_game_config(Default::default());
    let id = vm
        .load_assembly(include_bytes!("fixtures/ParticlePhaseImports.dll.bytes"))
        .unwrap();
    let mut run = |name| vm.invoke_static(id, "ParticlePhaseImports", name, &[]);
    assert_eq!(run("Validate").unwrap(), Some(Value::I32(1)));
    assert!(
        run("WrongArgument")
            .unwrap_err()
            .to_string()
            .contains("native component ABI")
    );
    for method in ["UnknownLibrary", "WrongSymbol"] {
        assert!(
            run(method)
                .unwrap_err()
                .to_string()
                .contains("denies CLR method")
        );
    }
    assert!(vm.register_native_component(&ONI_PARTICLE_PHASES).is_err());
    use crysirror_dotnet::clr::runtime::native_components::{I32Export, NativeComponent};
    static OTHER: NativeComponent = NativeComponent {
        library: "unknown.dll",
        exports: &[("GetGroupFromPhase", I32Export::Unary(|v| v + 7))],
    };
    vm.register_native_component(&OTHER).unwrap();
    assert_eq!(
        vm.invoke_static(id, "ParticlePhaseImports", "UnknownLibrary", &[])
            .unwrap(),
        Some(Value::I32(8))
    );
    let mut second = Runtime::with_game_config(Default::default());
    let id = second
        .load_assembly(include_bytes!("fixtures/ParticlePhaseImports.dll.bytes"))
        .unwrap();
    assert!(
        second
            .invoke_static(id, "ParticlePhaseImports", "UnknownLibrary", &[])
            .is_err()
    );
}

#[test]
#[ignore = "requires installed OBI_MANAGED_DIR"]
fn installed_obi_particle_phase_imports() {
    let root = std::path::PathBuf::from(std::env::var("OBI_MANAGED_DIR").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    let id = vm
        .load_assembly(&std::fs::read(root.join("Obi.dll")).unwrap())
        .unwrap();
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get().min(64) as i32);
    assert_eq!(
        vm.invoke_static(id, "Oni", "GetMaxSystemConcurrency", &[])
            .unwrap(),
        Some(Value::I32(cpus))
    );
    for (method, args, expected) in [
        ("MakePhase", vec![-1, 0x01000000], 0x01ffffff),
        ("GetGroupFromPhase", vec![-256], 0x00ffff00),
        ("GetFlagsFromPhase", vec![-256], -0x01000000),
    ] {
        let args: Vec<_> = args.into_iter().map(Value::I32).collect();
        assert_eq!(
            vm.invoke_static(id, "Oni", method, &args).unwrap(),
            Some(Value::I32(expected))
        );
    }
}
