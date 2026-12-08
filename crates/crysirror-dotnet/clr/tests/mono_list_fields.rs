// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, TypeHandle, Value};

#[test]
fn default_list_backing_is_rooted_once_per_closed_type() -> unity_clr::Result<()> {
    let mut vm = Runtime::new();
    let mut previous = None;
    for elem in [TypeHandle::builtin(8), TypeHandle::builtin(14)] {
        let mut list = vm.builtin("System.Collections.Generic.List`1");
        list.generic_args.push(elem);
        let first = vm.new_list(&list, vec![])?;
        let (empty, size) = vm.list_backing(first)?;
        assert_eq!(size, 0);
        assert_ne!(previous, Some(empty));
        previous = Some(empty);
        vm.collect_garbage()?;
        let second = vm.new_object(&list)?;
        assert_eq!(vm.list_backing(second)?, (empty, 0));
    }
    Ok(())
}

#[test]
#[ignore = "UNITY_MONO_DATA selects the player's original mscorlib"]
fn original_list_constructors_share_fields_with_runtime() -> Result<(), Box<dyn std::error::Error>>
{
    let mut vm = Runtime::with_game_config(Default::default());
    let path =
        std::path::PathBuf::from(std::env::var_os("UNITY_MONO_DATA").ok_or("UNITY_MONO_DATA")?);
    let asm = vm.load_file(path.join("Managed/mscorlib.dll"))?;
    vm.select_core_library_types(
        asm,
        &["System.Collections.ObjectModel.ReadOnlyDictionary`2"],
    )?;
    let name = "System.Collections.Generic.List`1";
    for elem in [TypeHandle::builtin(8), TypeHandle::builtin(14)] {
        let mut list = vm.find_type(asm, name)?;
        list.generic_args.push(elem.clone());
        let mut intrinsic = vm.builtin(name);
        intrinsic.generic_args.push(elem);
        let empty = vm.new_list(&intrinsic, vec![])?;
        let (shared, _) = vm.list_backing(empty)?;
        let raw = vm.new_object(&list)?;
        let _root = vm.root(raw)?;
        let ctor = vm.find_method_by_signature(&list, ".ctor", &[])?;
        vm.invoke(ctor, &[Value::Object(raw)])?;
        assert_eq!(vm.list_backing(raw)?, (shared, 0));
        let one = vm.find_method_by_signature(&list, ".ctor", &[TypeHandle::builtin(8)])?;
        vm.invoke(one, &[Value::Object(raw), Value::I32(7)])?;
        let (backing, used) = vm.list_backing(raw)?;
        assert_eq!(used, 0);
        assert_ne!(backing, shared);
        assert_eq!(vm.array_values(&Value::Object(backing))?.len(), 7);
    }
    Ok(())
}
